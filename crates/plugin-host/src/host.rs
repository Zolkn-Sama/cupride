//! Chargement et exécution des plugins, chacun dans son `Store` : mémoire et temps de chaque
//! appel limités. Un plugin qui plante, se bloque ou dépasse ses limites est désactivé (son
//! instance est libérée) et l'IDE continue.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use cupride_plugin_api::{API_VERSION, ApiVersion, Incompatibility};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store};

use crate::bindings::Plugin as Bindings;
use crate::bindings::exports::cupride::plugin::guest;
use crate::manifest::{MANIFEST_FILE, Manifest, Trigger};
use crate::permissions::{Effective, Grants, PathVars, Permission};
use crate::state::{Documents, Effect, HostState, Limiter, SharedClipboard};

/// Limites de chaque plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Mémoire maximale du plugin.
    pub memory: usize,
    /// Durée maximale d'un appel (commande, événement…).
    pub call: Duration,
    /// Durée maximale de l'activation (premier appel).
    pub activation: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory: 64 << 20,
            call: Duration::from_secs(1),
            activation: Duration::from_secs(5),
        }
    }
}

/// Échec du chargement d'un plugin.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// Manifeste absent ou invalide.
    #[error("{0}")]
    Manifest(String),
    /// Version d'API incompatible.
    #[error("plugin « {plugin} » : {source}")]
    Incompatible {
        /// Plugin.
        plugin: String,
        /// Explication.
        #[source]
        source: Incompatibility,
    },
    /// Un plugin de ce nom est déjà chargé.
    #[error("plugin « {0} » déjà chargé")]
    Duplicate(String),
    /// Composant illisible, invalide, ou qui ne réalise pas l'API.
    #[error("plugin « {plugin} » : composant refusé : {reason}")]
    Component {
        /// Plugin.
        plugin: String,
        /// Raison.
        reason: String,
    },
}

/// Échec d'un appel à un plugin.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// Aucun plugin de ce nom.
    #[error("plugin inconnu : « {0} »")]
    Unknown(String),
    /// Le plugin est désactivé.
    #[error("plugin « {plugin} » désactivé : {reason}")]
    Disabled {
        /// Plugin.
        plugin: String,
        /// Raison de la désactivation.
        reason: String,
    },
    /// Le plugin a renvoyé une erreur (il reste actif).
    #[error("{0}")]
    Failed(String),
}

/// État d'un plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginState {
    /// Installé, pas encore chargé : seul son manifeste est lu, aucun coût mémoire ni CPU.
    Installed,
    /// Chargé et actif : ses commandes et ses panneaux fonctionnent.
    Active,
    /// Désactivé, pour cette raison.
    Disabled(String),
}

/// Plugin installé : son manifeste, et son instance une fois chargé.
struct Plugin {
    manifest: Manifest,
    /// Composant fourni directement (tests, développement) ; sinon lu depuis le manifeste.
    bytes: Option<Vec<u8>>,
    instance: Option<(Store<HostState>, Bindings)>,
    state: PluginState,
    /// Durée du chargement (compilation, instanciation, activation).
    load_time: Duration,
}

/// Moteur WebAssembly, créé au premier plugin chargé.
struct Runtime {
    engine: Engine,
    linker: Linker<HostState>,
    watchdog: Watchdog,
}

impl Runtime {
    fn new() -> Result<Self, String> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config).map_err(|e| e.to_string())?;
        let mut linker = Linker::new(&engine);
        Bindings::add_to_linker::<HostState, HasSelf<HostState>>(&mut linker, |state| state)
            .map_err(|e| e.to_string())?;
        let watchdog = Watchdog::new(engine.clone());
        Ok(Self {
            engine,
            linker,
            watchdog,
        })
    }
}

/// Hôte des plugins.
pub struct PluginHost {
    runtime: Option<Runtime>,
    limits: Limits,
    plugins: BTreeMap<String, Plugin>,
    documents: Arc<Documents>,
    effects: Vec<Effect>,
    grants: Grants,
    vars: PathVars,
    clipboard: Option<SharedClipboard>,
    config: Arc<BTreeMap<String, String>>,
    packages: Arc<Vec<crate::state::PackageInfo>>,
    /// Statut Git du projet.
    git: Option<Arc<cupride_git::Snapshot>>,
}

impl std::fmt::Debug for PluginHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginHost")
            .field("plugins", &self.plugins.keys().collect::<Vec<_>>())
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

/// Interrompt l'appel en cours quand il dépasse sa durée. Le thread dort tant qu'aucun appel
/// n'est en cours : aucun coût au repos.
struct Watchdog {
    tx: Sender<Option<Instant>>,
}

impl Watchdog {
    fn new(engine: Engine) -> Self {
        let (tx, rx) = mpsc::channel::<Option<Instant>>();
        let spawned = thread::Builder::new()
            .name("plugins-chien-de-garde".to_owned())
            .spawn(move || {
                while let Ok(message) = rx.recv() {
                    let Some(mut deadline) = message else {
                        continue;
                    };
                    loop {
                        let now = Instant::now();
                        if now >= deadline {
                            // L'appel en cours atteint sa limite d'époque : interrompu.
                            engine.increment_epoch();
                            break;
                        }
                        match rx.recv_timeout(deadline - now) {
                            Ok(None) => break,
                            Ok(Some(next)) => deadline = next,
                            Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                }
            });
        if let Err(error) = spawned {
            tracing::error!("chien de garde des plugins non lancé : {error}");
        }
        Self { tx }
    }

    fn start(&self, limit: Duration) {
        let _ = self.tx.send(Some(Instant::now() + limit));
    }

    fn stop(&self) {
        let _ = self.tx.send(None);
    }
}

impl PluginHost {
    /// Hôte vide, avec ces limites pour chaque plugin. Le moteur WebAssembly n'est créé qu'au
    /// premier plugin chargé.
    pub fn new(limits: Limits) -> Self {
        Self {
            runtime: None,
            limits,
            plugins: BTreeMap::new(),
            documents: Arc::new(Documents::default()),
            effects: Vec::new(),
            grants: Grants::default(),
            vars: PathVars::default(),
            clipboard: None,
            config: Arc::new(BTreeMap::new()),
            packages: Arc::new(Vec::new()),
            git: None,
        }
    }

    /// Le moteur WebAssembly a-t-il été créé (au moins un plugin chargé) ?
    pub fn runtime_started(&self) -> bool {
        self.runtime.is_some()
    }

    /// Droits effectifs d'un plugin : déclarés dans `manifest`, accordés dans les accords.
    fn effective(&self, manifest: &Manifest) -> Effective {
        let vars = PathVars {
            plugin: Some(manifest.dir.clone()),
            ..self.vars.clone()
        };
        Effective::new(
            &manifest.permissions,
            &self.grants.of(&manifest.name),
            &vars,
        )
    }

    /// Permissions accordées par l'utilisateur. Les plugins chargés ont aussitôt leurs
    /// nouveaux droits.
    pub fn set_grants(&mut self, grants: Grants) {
        self.grants = grants;
        self.refresh_permissions();
    }

    /// Accords en cours, à enregistrer après un changement.
    pub fn grants(&self) -> &Grants {
        &self.grants
    }

    /// Accorde au plugin `plugin` toutes les permissions de son manifeste (validation par
    /// l'utilisateur, à l'installation). Renvoie celles accordées.
    pub fn grant_all(&mut self, plugin: &str) -> Option<Vec<Permission>> {
        let declared: Vec<Permission> = self
            .plugins
            .get(plugin)?
            .manifest
            .permissions
            .declared()
            .into_iter()
            .collect();
        self.grants.grant(plugin, declared.clone());
        self.refresh_permissions();
        Some(declared)
    }

    /// Retire une permission au plugin `plugin` ; il la perd aussitôt.
    pub fn revoke(&mut self, plugin: &str, permission: &Permission) -> bool {
        let removed = self.grants.revoke(plugin, permission);
        self.refresh_permissions();
        removed
    }

    /// Permissions déclarées par le plugin, et si chacune est accordée.
    pub fn permissions(&self, plugin: &str) -> Option<Vec<(Permission, bool)>> {
        let loaded = self.plugins.get(plugin)?;
        let effective = self.effective(&loaded.manifest);
        Some(
            loaded
                .manifest
                .permissions
                .declared()
                .into_iter()
                .map(|p| {
                    let granted = effective.has(&p);
                    (p, granted)
                })
                .collect(),
        )
    }

    /// Dossiers des variables des portées (`${project}`, `${config}`, `${home}`).
    pub fn set_path_vars(&mut self, vars: PathVars) {
        self.vars = vars;
        self.refresh_permissions();
    }

    /// Presse-papiers prêté aux plugins qui en ont la permission.
    pub fn set_clipboard(&mut self, clipboard: SharedClipboard) {
        self.clipboard = Some(Arc::clone(&clipboard));
        for loaded in self.plugins.values_mut() {
            if let Some((store, _)) = &mut loaded.instance {
                store.data_mut().clipboard = Some(Arc::clone(&clipboard));
            }
        }
    }

    /// Recalcule les droits des plugins chargés.
    fn refresh_permissions(&mut self) {
        let effective: Vec<(String, Effective)> = self
            .plugins
            .values()
            .map(|p| (p.manifest.name.clone(), self.effective(&p.manifest)))
            .collect();
        for (name, rights) in effective {
            if let Some(Plugin {
                instance: Some((store, _)),
                ..
            }) = self.plugins.get_mut(&name)
            {
                store.data_mut().permissions = rights;
                store.data_mut().project = self.vars.project.clone();
            }
        }
    }

    /// Installe les plugins des sous-dossiers de `dir` (ceux qui ont un `plugin.toml`) : seuls
    /// leurs manifestes sont lus. Renvoie les plugins installés et les erreurs.
    pub fn discover(&mut self, dir: &Path) -> (Vec<String>, Vec<LoadError>) {
        let mut installed = Vec::new();
        let mut errors = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return (installed, errors);
        };
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.join(MANIFEST_FILE).is_file())
            .collect();
        dirs.sort();
        for plugin in dirs {
            match Manifest::load(&plugin)
                .map_err(LoadError::Manifest)
                .and_then(|m| self.install(m))
            {
                Ok(name) => installed.push(name),
                Err(error) => errors.push(error),
            }
        }
        (installed, errors)
    }

    /// Installe un plugin sans le charger : son composant sera compilé à son premier
    /// déclencheur. Une API incompatible est refusée tout de suite.
    pub fn install(&mut self, manifest: Manifest) -> Result<String, LoadError> {
        self.install_with(manifest, None)
    }

    fn install_with(
        &mut self,
        manifest: Manifest,
        bytes: Option<Vec<u8>>,
    ) -> Result<String, LoadError> {
        let name = manifest.name.clone();
        if self.plugins.contains_key(&name) {
            return Err(LoadError::Duplicate(name));
        }
        API_VERSION
            .accepts(manifest.api)
            .map_err(|source| LoadError::Incompatible {
                plugin: name.clone(),
                source,
            })?;
        self.plugins.insert(
            name.clone(),
            Plugin {
                manifest,
                bytes,
                instance: None,
                state: PluginState::Installed,
                load_time: Duration::ZERO,
            },
        );
        Ok(name)
    }

    /// Installe le plugin du dossier `dir` et le charge aussitôt.
    pub fn load(&mut self, dir: &Path) -> Result<String, LoadError> {
        let manifest = Manifest::load(dir).map_err(LoadError::Manifest)?;
        let name = self.install(manifest)?;
        self.activate(&name).map(|()| name)
    }

    /// Installe un plugin depuis son manifeste et son composant, et le charge aussitôt.
    pub fn load_bytes(&mut self, manifest: Manifest, bytes: &[u8]) -> Result<String, LoadError> {
        let name = self.install_with(manifest, Some(bytes.to_vec()))?;
        match self.activate(&name) {
            Ok(()) => Ok(name),
            Err(error) => {
                self.plugins.remove(&name);
                Err(error)
            }
        }
    }

    /// Charge les plugins installés que `trigger` déclenche ; renvoie ceux chargés. Un
    /// plugin qui ne se charge pas est désactivé, avec son explication.
    pub fn trigger(&mut self, trigger: &Trigger) -> Vec<String> {
        let names: Vec<String> = self
            .plugins
            .values()
            .filter(|p| p.state == PluginState::Installed && p.manifest.triggered_by(trigger))
            .map(|p| p.manifest.name.clone())
            .collect();
        let mut loaded = Vec::new();
        for name in names {
            match self.activate(&name) {
                Ok(()) => loaded.push(name),
                Err(error) => self.disable(&name, error.to_string()),
            }
        }
        loaded
    }

    /// Charge le plugin `name` s'il ne l'est pas encore : compilation, instanciation, puis
    /// `activate`. Un plugin qui plante ou se bloque à l'activation reste désactivé
    /// ([`Effect::Disabled`]) ; un composant refusé est une erreur.
    pub fn activate(&mut self, name: &str) -> Result<(), LoadError> {
        let Some(plugin) = self.plugins.get(name) else {
            return Err(LoadError::Manifest(format!("plugin inconnu : « {name} »")));
        };
        if plugin.state != PluginState::Installed {
            return Ok(());
        }
        let start = Instant::now();
        let refused = |reason: String| LoadError::Component {
            plugin: name.to_owned(),
            reason,
        };
        let bytes = match &plugin.bytes {
            Some(bytes) => bytes.clone(),
            None => std::fs::read(&plugin.manifest.component)
                .map_err(|e| refused(format!("{} : {e}", plugin.manifest.component.display())))?,
        };
        let permissions = self.effective(&plugin.manifest);
        if self.runtime.is_none() {
            self.runtime = Some(Runtime::new().map_err(&refused)?);
        }
        let Some(runtime) = &self.runtime else {
            return Err(refused("moteur indisponible".to_owned()));
        };
        let component =
            Component::new(&runtime.engine, bytes).map_err(|e| refused(e.to_string()))?;
        let limits = Limiter {
            max: self.limits.memory,
            used: 0,
        };
        let mut store = Store::new(
            &runtime.engine,
            HostState {
                plugin: name.to_owned(),
                limits,
                documents: Arc::clone(&self.documents),
                effects: Vec::new(),
                permissions,
                project: self.vars.project.clone(),
                clipboard: self.clipboard.clone(),
                panels: std::collections::BTreeSet::new(),
                config: Arc::clone(&self.config),
                watches: Vec::new(),
                packages: Arc::clone(&self.packages),
                git: self.git.clone(),
            },
        );
        store.limiter(|state| &mut state.limits);
        store.epoch_deadline_trap();
        store.set_epoch_deadline(1);
        runtime.watchdog.start(self.limits.activation);
        let instantiated = Bindings::instantiate(&mut store, &component, &runtime.linker);
        runtime.watchdog.stop();
        let bindings = instantiated.map_err(|e| refused(format!("{e:#}")))?;
        if let Some(plugin) = self.plugins.get_mut(name) {
            plugin.instance = Some((store, bindings));
            plugin.state = PluginState::Active;
        }
        let version = API_VERSION.to_string();
        let activation = self.limits.activation;
        let result = self.call(name, activation, |store, guest| {
            guest.call_activate(store, &version)
        });
        if let Some(plugin) = self.plugins.get_mut(name) {
            plugin.load_time = start.elapsed();
        }
        tracing::info!(plugin = name, durée = ?start.elapsed(), "plugin chargé");
        if let Ok(Err(message)) = result {
            self.disable(name, format!("activation refusée : {message}"));
        }
        Ok(())
    }

    /// Exécute la commande `command` du plugin `plugin`, avec ses arguments.
    pub fn run_command(
        &mut self,
        plugin: &str,
        command: &str,
        arguments: &[String],
    ) -> Result<Option<String>, CallError> {
        // Commande d'un plugin pas encore chargé : elle le charge.
        if self.state(plugin) == Some(&PluginState::Installed)
            && let Err(error) = self.activate(plugin)
        {
            self.disable(plugin, error.to_string());
        }
        let limit = self.limits.call;
        let result = self.call(plugin, limit, |store, guest| {
            guest.call_run_command(store, command, arguments)
        })?;
        result.map_err(CallError::Failed)
    }

    /// Appelle `f` sur l'instance du plugin, dans ses limites. Un piège (plantage, durée ou
    /// mémoire dépassée) désactive le plugin.
    fn call<R>(
        &mut self,
        name: &str,
        limit: Duration,
        f: impl FnOnce(&mut Store<HostState>, &guest::Guest) -> wasmtime::Result<R>,
    ) -> Result<R, CallError> {
        let loaded = self
            .plugins
            .get_mut(name)
            .ok_or_else(|| CallError::Unknown(name.to_owned()))?;
        let Some((store, bindings)) = &mut loaded.instance else {
            let reason = match &loaded.state {
                PluginState::Disabled(reason) => reason.clone(),
                PluginState::Installed => "pas encore chargé".to_owned(),
                PluginState::Active => "instance perdue".to_owned(),
            };
            return Err(CallError::Disabled {
                plugin: name.to_owned(),
                reason,
            });
        };
        let Some(runtime) = &self.runtime else {
            return Err(CallError::Unknown(name.to_owned()));
        };
        store.data_mut().documents = Arc::clone(&self.documents);
        store.set_epoch_deadline(1);
        runtime.watchdog.start(limit);
        let result = f(store, bindings.cupride_plugin_guest());
        runtime.watchdog.stop();
        self.effects.append(&mut store.data_mut().effects);
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                let reason = trap_reason(&error, limit);
                self.disable(name, reason.clone());
                Err(CallError::Disabled {
                    plugin: name.to_owned(),
                    reason,
                })
            }
        }
    }

    /// Désactive le plugin `name` : son instance est libérée.
    fn disable(&mut self, name: &str, reason: String) {
        let Some(plugin) = self.plugins.get_mut(name) else {
            return;
        };
        tracing::warn!(plugin = name, "plugin désactivé : {reason}");
        plugin.instance = None;
        plugin.state = PluginState::Disabled(reason.clone());
        self.effects.push(Effect::Disabled {
            plugin: name.to_owned(),
            reason,
        });
    }

    /// Remplace l'instantané des documents vu par les plugins.
    pub fn set_documents(&mut self, documents: Documents) {
        self.documents = Arc::new(documents);
    }

    /// Effets demandés par les plugins depuis le dernier appel.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// État du plugin `name`.
    pub fn state(&self, name: &str) -> Option<&PluginState> {
        self.plugins.get(name).map(|p| &p.state)
    }

    /// Événement de l'IDE, transmis aux plugins chargés qui s'y sont abonnés. Les fichiers
    /// changés ne vont qu'aux plugins qui surveillent leur dossier.
    pub fn dispatch(&mut self, event: &PluginEvent) {
        let names: Vec<String> = self
            .plugins
            .values()
            .filter(|p| p.state == PluginState::Active)
            .filter(|p| p.manifest.events.iter().any(|e| e == event.name()))
            .map(|p| p.manifest.name.clone())
            .collect();
        let limit = self.limits.call;
        for name in names {
            let event = match event {
                PluginEvent::FilesChanged(paths) => {
                    let watches = self
                        .plugins
                        .get(&name)
                        .and_then(|p| p.instance.as_ref())
                        .map(|(store, _)| store.data().watches.clone())
                        .unwrap_or_default();
                    let paths: Vec<String> = paths
                        .iter()
                        .filter(|p| watches.iter().any(|w| p.starts_with(w)))
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect();
                    if paths.is_empty() {
                        continue;
                    }
                    guest::Event::FilesChanged(paths)
                }
                other => other.to_guest(),
            };
            let _ = self.call(&name, limit, |store, guest| {
                guest.call_on_event(store, &event)
            });
        }
    }

    /// Configuration de l'IDE lue par les plugins : `section.option` → valeur TOML.
    pub fn set_config(&mut self, config: BTreeMap<String, String>) {
        self.config = Arc::new(config);
        for plugin in self.plugins.values_mut() {
            if let Some((store, _)) = &mut plugin.instance {
                store.data_mut().config = Arc::clone(&self.config);
            }
        }
    }

    /// Paquets du registre que voient les plugins (`packages.all`).
    pub fn set_packages(&mut self, packages: Vec<crate::state::PackageInfo>) {
        self.packages = Arc::new(packages);
        for plugin in self.plugins.values_mut() {
            if let Some((store, _)) = &mut plugin.instance {
                store.data_mut().packages = Arc::clone(&self.packages);
            }
        }
    }

    /// Statut Git du projet que voient les plugins (`files.list-dir`).
    pub fn set_git(&mut self, git: Option<Arc<cupride_git::Snapshot>>) {
        self.git = git;
        for plugin in self.plugins.values_mut() {
            if let Some((store, _)) = &mut plugin.instance {
                store.data_mut().git = self.git.clone();
            }
        }
    }

    /// Dossiers surveillés pour les plugins chargés.
    pub fn watched_dirs(&self) -> Vec<PathBuf> {
        self.plugins
            .values()
            .filter_map(|p| p.instance.as_ref())
            .flat_map(|(store, _)| store.data().watches.iter().cloned())
            .collect()
    }

    /// Un panneau `kind` du plugin s'ouvre dans l'IDE (ou change de taille) : le plugin est
    /// chargé s'il ne l'est pas, puis peut le remplir.
    pub fn panel_opened(&mut self, plugin: &str, panel: u64, kind: &str) -> Result<(), CallError> {
        if self.state(plugin) == Some(&PluginState::Installed)
            && let Err(error) = self.activate(plugin)
        {
            self.disable(plugin, error.to_string());
        }
        if let Some(Plugin {
            instance: Some((store, _)),
            ..
        }) = self.plugins.get_mut(plugin)
        {
            store.data_mut().panels.insert(panel);
        }
        let limit = self.limits.call;
        self.call(plugin, limit, |store, guest| {
            guest.call_panel_opened(store, panel, kind)
        })
    }

    /// Touche déclarée par un panneau du plugin, avec la valeur de la ligne choisie.
    pub fn panel_key(
        &mut self,
        plugin: &str,
        panel: u64,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), CallError> {
        let limit = self.limits.call;
        let value = value.map(ToOwned::to_owned);
        self.call(plugin, limit, |store, guest| {
            guest.call_panel_key(store, panel, key, value.as_deref())
        })
    }

    /// Ligne choisie dans un panneau du plugin : sa valeur.
    pub fn panel_activated(
        &mut self,
        plugin: &str,
        panel: u64,
        value: &str,
    ) -> Result<(), CallError> {
        let limit = self.limits.call;
        self.call(plugin, limit, |store, guest| {
            guest.call_panel_activated(store, panel, value)
        })
    }

    /// Le panneau a été fermé : le plugin ne peut plus le remplir.
    pub fn panel_closed(&mut self, panel: u64) {
        for plugin in self.plugins.values_mut() {
            if let Some((store, _)) = &mut plugin.instance {
                store.data_mut().panels.remove(&panel);
            }
        }
    }

    /// Mémoire linéaire utilisée par le plugin (0 s'il n'est pas chargé).
    pub fn memory(&self, name: &str) -> usize {
        self.plugins
            .get(name)
            .and_then(|p| p.instance.as_ref())
            .map_or(0, |(store, _)| store.data().limits.used)
    }

    /// Désactive le plugin à la demande de l'utilisateur : il est déchargé.
    pub fn disable_by_user(&mut self, name: &str) -> bool {
        if !self.plugins.contains_key(name) {
            return false;
        }
        if matches!(self.state(name), Some(PluginState::Active)) {
            let limit = self.limits.call;
            let _ = self.call(name, limit, |store, guest| guest.call_deactivate(store));
        }
        if let Some(plugin) = self.plugins.get_mut(name) {
            plugin.instance = None;
            plugin.state = PluginState::Disabled("désactivé par l'utilisateur".to_owned());
        }
        true
    }

    /// Réactive un plugin désactivé : il sera chargé à son prochain déclencheur.
    pub fn enable(&mut self, name: &str) -> bool {
        match self.plugins.get_mut(name) {
            Some(plugin) => {
                if matches!(plugin.state, PluginState::Disabled(_)) {
                    plugin.state = PluginState::Installed;
                }
                true
            }
            None => false,
        }
    }

    /// Recharge le plugin depuis son dossier (manifeste et composant relus). S'il était chargé,
    /// il l'est de nouveau. Renvoie son nouveau manifeste.
    pub fn reload(&mut self, name: &str) -> Result<Manifest, LoadError> {
        let plugin = self
            .plugins
            .get(name)
            .ok_or_else(|| LoadError::Manifest(format!("plugin inconnu : « {name} »")))?;
        let was_active = plugin.state == PluginState::Active;
        let dir = plugin.manifest.dir.clone();
        let manifest = Manifest::load(&dir).map_err(LoadError::Manifest)?;
        if manifest.name != name {
            return Err(LoadError::Manifest(format!(
                "le plugin « {name} » s'appelle maintenant « {} »",
                manifest.name
            )));
        }
        self.unload(name);
        let new_name = self.install(manifest.clone())?;
        if was_active {
            self.activate(&new_name)?;
        }
        Ok(manifest)
    }

    /// Dossier du plugin.
    pub fn dir(&self, name: &str) -> Option<&Path> {
        self.plugins.get(name).map(|p| p.manifest.dir.as_path())
    }

    /// Manifestes des plugins installés (chargés ou non).
    pub fn manifests(&self) -> impl Iterator<Item = &Manifest> {
        self.plugins.values().map(|p| &p.manifest)
    }

    /// Plugins installés : nom, version, état, durée du chargement.
    pub fn plugins(&self) -> impl Iterator<Item = (&str, &str, &PluginState, Duration)> {
        self.plugins.values().map(|p| {
            (
                p.manifest.name.as_str(),
                p.manifest.version.as_str(),
                &p.state,
                p.load_time,
            )
        })
    }

    /// Version de l'API fournie aux plugins.
    pub fn api_version(&self) -> ApiVersion {
        API_VERSION
    }

    /// Décharge le plugin `name` (après lui avoir laissé finir, s'il est actif).
    pub fn unload(&mut self, name: &str) -> bool {
        if matches!(self.state(name), Some(PluginState::Active)) {
            let limit = self.limits.call;
            let _ = self.call(name, limit, |store, guest| guest.call_deactivate(store));
        }
        self.plugins.remove(name).is_some()
    }
}

/// Raison d'un piège, en clair.
fn trap_reason(error: &wasmtime::Error, limit: Duration) -> String {
    match error.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::Interrupt) => {
            format!("bloqué : appel interrompu après {} ms", limit.as_millis())
        }
        Some(wasmtime::Trap::StackOverflow) => "pile d'appels épuisée".to_owned(),
        Some(trap) => format!("planté : {trap}"),
        None => {
            let text = format!("{error:#}");
            if text.contains("memory") && text.contains("limit") || text.contains("grow") {
                format!("mémoire dépassée : {text}")
            } else {
                format!("planté : {text}")
            }
        }
    }
}

/// Événement de l'IDE pour les plugins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginEvent {
    /// Document ouvert.
    Opened(u64),
    /// Document enregistré.
    Saved(u64),
    /// Document fermé.
    Closed(u64),
    /// Texte d'un document changé.
    Changed(u64),
    /// Document actif changé.
    FocusChanged(Option<u64>),
    /// Fichiers ou dossiers changés sur le disque.
    FilesChanged(Vec<PathBuf>),
    /// Montrer ce fichier ou ce dossier.
    Reveal(PathBuf),
    /// Statut Git du projet changé.
    GitChanged,
}

impl PluginEvent {
    /// Nom de l'abonnement (`events` du manifeste).
    pub fn name(&self) -> &'static str {
        match self {
            Self::Opened(_) => "opened",
            Self::Saved(_) => "saved",
            Self::Closed(_) => "closed",
            Self::Changed(_) => "changed",
            Self::FocusChanged(_) => "focus-changed",
            Self::FilesChanged(_) => "files-changed",
            Self::Reveal(_) => "reveal",
            Self::GitChanged => "git-changed",
        }
    }

    fn to_guest(&self) -> guest::Event {
        match self {
            Self::Opened(id) => guest::Event::Opened(*id),
            Self::Saved(id) => guest::Event::Saved(*id),
            Self::Closed(id) => guest::Event::Closed(*id),
            Self::Changed(id) => guest::Event::Changed(*id),
            Self::FocusChanged(id) => guest::Event::FocusChanged(*id),
            Self::FilesChanged(paths) => guest::Event::FilesChanged(
                paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
            ),
            Self::Reveal(path) => guest::Event::Reveal(path.to_string_lossy().into_owned()),
            Self::GitChanged => guest::Event::GitChanged,
        }
    }
}
