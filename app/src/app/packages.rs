//! Paquets : les commandes `pkg …` exécutées dans un thread (réseau, archives), puis les paquets
//! installés branchés dans l'IDE (plugins, thèmes, jeux de raccourcis, langages).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use cupride_core::PackageAction;
use cupride_core::notifications::Level;
use cupride_pkg::{Kind, Manager, Plan, parse_request};
use semver::Version;
use winit::event_loop::EventLoopProxy;

use super::App;
use crate::file_index::AppEvent;

/// Résultat d'une opération faite en arrière-plan.
#[derive(Debug, Default)]
struct Outcome {
    messages: Vec<(Level, String)>,
    /// Des paquets ont été installés, mis à jour ou désinstallés.
    changed: bool,
    /// Plugins dont l'utilisateur a accepté les permissions.
    granted: Vec<String>,
    /// Opération qui modifie les paquets (et occupait le gestionnaire).
    mutating: bool,
}

impl Outcome {
    fn info(&mut self, message: impl Into<String>) {
        self.messages.push((Level::Info, message.into()));
    }

    fn error(&mut self, message: impl Into<String>) {
        self.messages.push((Level::Error, message.into()));
    }
}

/// Paquets de l'application.
pub(crate) struct Packages {
    proxy: Option<EventLoopProxy<AppEvent>>,
    tx: Sender<Outcome>,
    rx: Receiver<Outcome>,
    /// Une opération est en cours.
    busy: bool,
    /// Paquets branchés dans l'IDE, et leur version.
    loaded: BTreeMap<String, (Kind, Version)>,
    /// Raccourcis des jeux de raccourcis installés.
    pub(super) keymaps: Vec<(String, String)>,
    /// Versions retirées du registre déjà signalées.
    warned: BTreeSet<(String, Version)>,
    /// Les paquets installés au démarrage sont déjà branchés : les suivants sont annoncés.
    started: bool,
    /// Paquets désactivés lors du dernier branchement.
    pub(super) disabled: Vec<String>,
}

impl std::fmt::Debug for Packages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Packages")
            .field("loaded", &self.loaded)
            .finish_non_exhaustive()
    }
}

impl Packages {
    pub(crate) fn new(proxy: Option<EventLoopProxy<AppEvent>>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            proxy,
            tx,
            rx,
            busy: false,
            loaded: BTreeMap::new(),
            keymaps: Vec::new(),
            warned: BTreeSet::new(),
            started: false,
            disabled: Vec::new(),
        }
    }
}

/// Permissions d'une installation, à accepter avec `--yes`.
fn ask_permissions(plan: &Plan, command: &str, out: &mut Outcome) -> bool {
    let asked = plan.permissions();
    if asked.is_empty() {
        return false;
    }
    let mut lines = vec!["Permissions demandées :".to_owned()];
    for (name, permissions) in asked {
        lines.push(format!("  {name} : {}", permissions.join(", ")));
    }
    lines.push(format!("Pour les accepter et installer : {command} --yes"));
    out.messages.push((Level::Warning, lines.join("\n")));
    true
}

/// Installe ou met à jour, dans le thread : résolution, archives vérifiées, puis mise en place.
fn install(
    manager: &Manager,
    names: &[String],
    upgrade: Option<&[String]>,
    yes: bool,
    out: &mut Outcome,
) {
    let (index, report) = match manager.update_index() {
        Ok(result) => result,
        Err(error) => return out.error(error.to_string()),
    };
    if let Some(reason) = report.offline {
        out.messages.push((
            Level::Warning,
            format!("registre inaccessible, index en cache : {reason}"),
        ));
    }
    let mut requests = Vec::new();
    for name in names {
        match parse_request(name) {
            Ok(request) => requests.push(request),
            Err(error) => return out.error(error.to_string()),
        }
    }
    let upgrade: BTreeSet<String> = match upgrade {
        Some([]) => manager
            .store()
            .installed()
            .into_iter()
            .map(|i| i.manifest.name)
            .collect(),
        Some(names) => names.iter().cloned().collect(),
        None => BTreeSet::new(),
    };
    let plan = match manager.plan(&index, &requests, &upgrade) {
        Ok(plan) => plan,
        Err(error) => return out.error(error.to_string()),
    };
    if plan.packages.is_empty() {
        out.info("rien à installer : tout est à jour");
        plan.abort();
        return;
    }
    let command = if upgrade.is_empty() {
        format!("pkg install {}", names.join(" "))
    } else {
        format!("pkg update {}", names.join(" "))
    };
    if !yes && ask_permissions(&plan, command.trim_end(), out) {
        plan.abort();
        return;
    }
    let granted: Vec<String> = plan
        .packages
        .iter()
        .filter(|p| !p.permissions.is_empty())
        .map(|p| p.name.clone())
        .collect();
    let summary: Vec<String> = plan
        .packages
        .iter()
        .map(|p| match &p.previous {
            Some(previous) => format!("{} {previous} → {}", p.name, p.version),
            None => format!("{} {}", p.name, p.version),
        })
        .collect();
    match manager.commit(plan) {
        Ok(_) => {
            out.changed = true;
            out.granted = granted;
            out.info(format!("installé : {}", summary.join(", ")));
        }
        Err(error) => out.error(error.to_string()),
    }
}

/// Fichiers parcourus au plus pour les suggestions.
const SUGGESTION_FILES: usize = 20_000;

/// `pkg suggest` et la suggestion à l'ouverture d'un projet, dans le thread : les paquets de
/// langage des fichiers du projet que l'IDE ne prend pas encore en charge. Rien n'est
/// installé.
fn suggest(manager: &Manager, project: &Path, automatic: bool, out: &mut Outcome) {
    let mut index = manager.cached_index().unwrap_or_default();
    if index.packages().next().is_none() {
        // Première ouverture : l'index n'est pas encore en cache.
        match manager.update_index() {
            Ok((fresh, _)) => index = fresh,
            Err(error) if !automatic => return out.error(format!("registre : {error}")),
            Err(_) => return,
        }
    }
    let installed: BTreeSet<String> = manager
        .store()
        .installed()
        .into_iter()
        .map(|i| i.manifest.name)
        .collect();
    let files = cupride_pkg::project_files(project, SUGGESTION_FILES);
    let found = cupride_pkg::suggestions(
        &index,
        &files,
        &installed,
        &cupride_core::syntax::supported(),
    );
    if found.is_empty() {
        if !automatic {
            out.info("aucun paquet à suggérer pour ce projet");
        }
        return;
    }
    let list: Vec<String> = found
        .iter()
        .map(|s| format!("{} ({} fichier(s) {})", s.package, s.files, s.language))
        .collect();
    let names: Vec<&str> = found.iter().map(|s| s.package.as_str()).collect();
    let mut message = format!(
        "Paquets suggérés pour ce projet : {}. Pour les installer : pkg install {}",
        list.join(", "),
        names.join(" ")
    );
    if automatic {
        message.push_str(" — désactiver : [packages] suggestions = false");
    }
    out.info(message);
}

/// `pkg publish`, dans le thread : archive signée et entrée d'index préparées, puis la marche
/// à suivre.
fn publish(
    manager: &Manager,
    dir: Option<PathBuf>,
    key_id: &str,
    archives: Option<&str>,
    out: &mut Outcome,
) {
    let Some(dir) = dir else {
        return out.error("pkg publish : dossier du paquet attendu (aucun projet ouvert)");
    };
    let data = manager
        .root()
        .parent()
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    let (key, created) =
        match cupride_registry::author_key(&data.join("keys").join(format!("{key_id}.key"))) {
            Ok(key) => key,
            Err(error) => return out.error(format!("clé de l'auteur : {error:#}")),
        };
    let text = std::fs::read_to_string(dir.join(cupride_pkg::MANIFEST_FILE)).unwrap_or_default();
    let name = cupride_pkg::PackageManifest::parse(&text)
        .map(|m| m.name)
        .unwrap_or_default();
    let index = manager.cached_index().unwrap_or_default();
    let existing = index.package(&name).cloned();
    let target = data.join("publications").join(&name);
    match cupride_registry::publish(
        &dir,
        &target,
        &key,
        key_id,
        archives,
        existing,
        &cupride_registry::today(),
    ) {
        Ok(publication) => {
            let m = &publication.manifest;
            let mut lines = vec![
                format!("{} {} prêt à publier :", m.name, m.version),
                format!("  archive : {}", publication.archive.display()),
                format!("  entrée d'index : {}", publication.entry.display()),
                "Pour publier : déposer l'archive à son adresse, puis proposer l'entrée par une pull request sur le dépôt de l'index (packages/).".to_owned(),
            ];
            if created {
                lines.push(format!(
                    "Nouvelle clé « {key_id} » : ajouter `{key_id} = \"{}\"` à keys.toml dans la même pull request.",
                    key.public_hex()
                ));
            }
            for warning in publication.warnings {
                lines.push(format!("attention : {warning}"));
            }
            out.info(lines.join("\n"));
        }
        Err(error) => out.error(format!("pkg publish : {error:#}")),
    }
}

/// Fait une opération `pkg …`, dans le thread.
fn run(manager: &Manager, action: PackageAction) -> Outcome {
    let mut out = Outcome {
        mutating: !matches!(
            action,
            PackageAction::List
                | PackageAction::Info(_)
                | PackageAction::Search(_)
                | PackageAction::Publish { .. }
                | PackageAction::Suggest { .. }
        ),
        ..Outcome::default()
    };
    match action {
        PackageAction::Install { names, yes } => install(manager, &names, None, yes, &mut out),
        PackageAction::Update { names, yes } => install(manager, &[], Some(&names), yes, &mut out),
        PackageAction::Remove(name) => match manager.remove(&name) {
            Ok(removed) => {
                out.changed = true;
                out.info(format!("désinstallé : {}", removed.join(", ")));
            }
            Err(error) => out.error(error.to_string()),
        },
        PackageAction::Rollback(name) => match manager.rollback(&name) {
            Ok((from, to)) => {
                out.changed = true;
                out.info(format!("{name} : {from} → {to}"));
            }
            Err(error) => out.error(error.to_string()),
        },
        PackageAction::Search(query) => {
            let index = match manager.update_index() {
                Ok((index, _)) => index,
                Err(error) => {
                    return Outcome {
                        messages: vec![(Level::Error, error.to_string())],
                        ..Outcome::default()
                    };
                }
            };
            let found = Manager::search(&index, &query);
            let lines: Vec<String> = found
                .iter()
                .map(|(name, release)| {
                    format!(
                        "{name} {} [{}] — {}",
                        release.version, release.kind, release.description
                    )
                })
                .collect();
            out.info(if lines.is_empty() {
                format!("aucun paquet pour « {query} »")
            } else {
                lines.join("\n")
            });
        }
        PackageAction::List => {
            let index = manager.cached_index().unwrap_or_default();
            let withdrawn = manager.withdrawn(&index);
            let lines: Vec<String> = manager
                .list(&index)
                .iter()
                .map(|(package, newer)| {
                    let m = &package.manifest;
                    let newer = newer
                        .as_ref()
                        .map(|v| format!(" (mise à jour : {v})"))
                        .unwrap_or_default();
                    let yanked = withdrawn
                        .iter()
                        .find(|w| w.name == m.name)
                        .map(|w| format!(" — RETIRÉ DU REGISTRE : {}", w.reason))
                        .unwrap_or_default();
                    format!("{} {} [{}]{newer}{yanked}", m.name, m.version, m.kind)
                })
                .collect();
            out.info(if lines.is_empty() {
                "aucun paquet installé".to_owned()
            } else {
                lines.join("\n")
            });
        }
        PackageAction::Refresh { suggest: project } => {
            // Hors ligne ou registre injoignable : l'index en cache suffit.
            let _ = manager.update_index();
            if let Some(project) = project {
                suggest(manager, &project, true, &mut out);
            }
        }
        PackageAction::Suggest { project, automatic } => {
            suggest(manager, &project, automatic, &mut out);
        }
        PackageAction::Publish {
            dir,
            key_id,
            archives,
        } => publish(manager, dir, &key_id, archives.as_deref(), &mut out),
        PackageAction::Info(name) => {
            let index = manager
                .update_index()
                .map(|(index, _)| index)
                .or_else(|_| manager.cached_index())
                .unwrap_or_default();
            match manager.info(&index, &name) {
                None => out.error(format!("paquet inconnu : « {name} »")),
                Some(info) => {
                    let mut lines = Vec::new();
                    if let Some(latest) = info.releases.first() {
                        lines.push(format!("{name} — {}", latest.description));
                        lines.push(format!(
                            "type : {}, catégorie : {}, licence : {}",
                            latest.kind, latest.category, latest.license
                        ));
                        if !latest.authors.is_empty() {
                            lines.push(format!("auteurs : {}", latest.authors.join(", ")));
                        }
                        if !latest.dependencies.is_empty() {
                            let deps: Vec<String> = latest
                                .dependencies
                                .iter()
                                .map(|(n, r)| format!("{n} {r}"))
                                .collect();
                            lines.push(format!("dépendances : {}", deps.join(", ")));
                        }
                        if !latest.permissions.is_empty() {
                            lines.push(format!("permissions : {}", latest.permissions.join(", ")));
                        }
                        let versions: Vec<String> = info
                            .releases
                            .iter()
                            .map(|r| {
                                if r.yanked {
                                    format!("{} (retirée)", r.version)
                                } else {
                                    r.version.to_string()
                                }
                            })
                            .collect();
                        lines.push(format!("versions : {}", versions.join(", ")));
                    }
                    lines.push(match &info.installed {
                        Some(version) => format!("installé : {version}"),
                        None => "pas installé".to_owned(),
                    });
                    out.info(lines.join("\n"));
                }
            }
        }
    }
    out
}

impl App {
    /// Gestionnaire de paquets d'après la configuration : paquets et index dans le dossier de
    /// données.
    fn package_manager(&self) -> Option<Manager> {
        let data = self.editor.data_dir()?;
        Some(Manager::new(
            data.join("packages"),
            data.join("registry"),
            &self.editor.config().packages.registry,
        ))
    }

    /// `pkg …` : l'opération est faite dans un thread ; son résultat arrive par
    /// `AppEvent::Packages`.
    pub(super) fn package_action(&mut self, action: PackageAction) {
        let Some(manager) = self.package_manager() else {
            self.editor.notify(
                Level::Error,
                "dossier de données introuvable : paquets indisponibles",
            );
            return;
        };
        let read_only = matches!(
            action,
            PackageAction::List
                | PackageAction::Info(_)
                | PackageAction::Search(_)
                | PackageAction::Publish { .. }
                | PackageAction::Suggest { .. }
        );
        if self.packages.busy && !read_only {
            self.editor.notify(
                Level::Warning,
                "une opération sur les paquets est déjà en cours",
            );
            return;
        }
        if !read_only {
            self.packages.busy = true;
        }
        let tx = self.packages.tx.clone();
        let proxy = self.packages.proxy.clone();
        let spawned = std::thread::Builder::new()
            .name("paquets".to_owned())
            .spawn(move || {
                let outcome = run(&manager, action);
                let _ = tx.send(outcome);
                if let Some(proxy) = proxy {
                    let _ = proxy.send_event(AppEvent::Packages);
                }
            });
        if let Err(error) = spawned {
            self.packages.busy = false;
            self.editor
                .notify(Level::Error, format!("paquets : {error}"));
        }
    }

    /// Au lancement : index relu (versions retirées signalées), puis suggestion des paquets
    /// de langage du projet ouvert (`[packages] suggestions`).
    pub(super) fn refresh_packages(&mut self) {
        let suggest = self
            .editor
            .project()
            .filter(|_| self.editor.config().packages.suggestions)
            .map(ToOwned::to_owned);
        self.package_action(PackageAction::Refresh { suggest });
    }

    /// Catalogue du registre (index en cache) et versions installées, pour les bibliothèques
    /// de paquets (`packages.all`).
    pub(super) fn refresh_catalog(&mut self) {
        let Some(manager) = self.package_manager() else {
            return;
        };
        let index = manager.cached_index().unwrap_or_default();
        let installed: BTreeMap<String, String> = manager
            .store()
            .installed()
            .into_iter()
            .map(|i| (i.manifest.name, i.manifest.version.to_string()))
            .collect();
        let catalog = index
            .packages()
            .filter_map(|(name, entry)| {
                let latest = entry.latest()?;
                let mut versions: Vec<&cupride_pkg::Release> =
                    entry.releases.iter().filter(|r| !r.yanked).collect();
                versions.sort_by(|a, b| b.version.cmp(&a.version));
                Some(cupride_plugin_host::PackageInfo {
                    name: name.to_owned(),
                    version: latest.version.to_string(),
                    kind: latest.kind.as_str().to_owned(),
                    description: latest.description.clone(),
                    category: latest.category.clone(),
                    keywords: latest.keywords.clone(),
                    license: latest.license.clone(),
                    authors: latest.authors.clone(),
                    downloads: entry.releases.iter().map(|r| r.downloads).sum(),
                    published: latest.published.clone(),
                    versions: versions.iter().map(|r| r.version.to_string()).collect(),
                    dependencies: latest
                        .dependencies
                        .iter()
                        .map(|(n, r)| format!("{n} {r}"))
                        .collect(),
                    permissions: latest.permissions.clone(),
                    installed: installed.get(name).cloned(),
                })
            })
            .collect();
        self.plugins.host.set_packages(catalog);
        // Versions installées retirées du registre (compromises ou cassées) : signalées une
        // fois.
        for withdrawn in manager.withdrawn(&index) {
            if !self
                .packages
                .warned
                .insert((withdrawn.name.clone(), withdrawn.version.clone()))
            {
                continue;
            }
            let action = match &withdrawn.replacement {
                Some(version) => format!(
                    "pkg update {} (vers {version}) ou pkg remove {}",
                    withdrawn.name, withdrawn.name
                ),
                None => format!("pkg remove {}", withdrawn.name),
            };
            self.editor.notify(
                Level::Warning,
                format!(
                    "{} {} a été retiré du registre : {}. À faire : {action}",
                    withdrawn.name, withdrawn.version, withdrawn.reason
                ),
            );
        }
    }

    /// Résultats des opérations sur les paquets.
    pub(super) fn packages_done(&mut self) {
        let outcomes: Vec<Outcome> = self.packages.rx.try_iter().collect();
        for outcome in outcomes {
            for (level, message) in outcome.messages {
                self.editor.notify(level, message);
            }
            if outcome.mutating {
                self.packages.busy = false;
            }
            if outcome.changed {
                self.load_installed_packages(&outcome.granted);
            }
        }
        // L'index ou les paquets installés ont pu changer.
        self.refresh_catalog();
        self.request_redraw();
    }

    /// Branche dans l'IDE les paquets installés : plugins, thèmes, jeux de raccourcis,
    /// langages ; débranche ceux qui ne le sont plus. `granted` : plugins dont les permissions
    /// viennent d'être acceptées.
    pub(super) fn load_installed_packages(&mut self, granted: &[String]) {
        let Some(manager) = self.package_manager() else {
            return;
        };
        // Paquets désactivés ([packages] disabled, par exemple dans un profil) : débranchés.
        let disabled = self.editor.config().packages.disabled.clone();
        let installed: Vec<_> = manager
            .store()
            .installed()
            .into_iter()
            .filter(|i| !disabled.contains(&i.manifest.name))
            .collect();
        self.packages.disabled = disabled;
        let now: BTreeMap<String, (Kind, Version, PathBuf)> = installed
            .iter()
            .map(|i| {
                (
                    i.manifest.name.clone(),
                    (i.manifest.kind, i.manifest.version.clone(), i.dir.clone()),
                )
            })
            .collect();
        // Paquets partis ou changés de version : débranchés.
        let stale: Vec<(String, Kind)> = self
            .packages
            .loaded
            .iter()
            .filter(|(name, (_, version))| now.get(*name).is_none_or(|(_, v, _)| v != version))
            .map(|(name, (kind, _))| (name.clone(), *kind))
            .collect();
        for (name, kind) in &stale {
            if *kind == Kind::Plugin {
                self.unload_package_plugin(name);
            }
            self.packages.loaded.remove(name);
        }
        let mut keymaps = Vec::new();
        let mut themes = Vec::new();
        for package in &installed {
            let m = &package.manifest;
            if m.kind == Kind::Keymap
                && let Some(section) = &m.keymap
            {
                let path = package.dir.join(&section.file);
                match std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|t| {
                        toml::from_str::<BTreeMap<String, String>>(&t).map_err(|e| e.to_string())
                    }) {
                    Ok(keys) => keymaps.extend(keys),
                    Err(error) => {
                        self.editor.notify(
                            Level::Warning,
                            format!("raccourcis de « {} » : {error}", m.name),
                        );
                    }
                }
            }
            if self.packages.loaded.contains_key(&m.name) {
                continue;
            }
            match m.kind {
                Kind::Plugin => self.load_package_plugin(&m.name, &package.dir),
                Kind::Theme => {
                    if let Some(section) = &m.theme {
                        for problem in self
                            .themes
                            .load_file(&package.dir.join(&section.file), &m.name)
                        {
                            self.editor.notify(Level::Warning, problem);
                        }
                        themes.push(m.name.to_lowercase());
                    }
                }
                Kind::Language => self.load_package_language(package),
                Kind::Keymap => {}
            }
            self.packages
                .loaded
                .insert(m.name.clone(), (m.kind, m.version.clone()));
        }
        self.packages.keymaps = keymaps;
        if !themes.is_empty() {
            // Thèmes des paquets : choisissables comme les autres.
            self.editor
                .set_themes(self.themes.ids().map(ToOwned::to_owned).collect());
            // Thème de la configuration fourni par un paquet, chargé après le démarrage.
            if themes.contains(&self.theme_id) {
                self.apply_theme();
            }
            if std::mem::replace(&mut self.packages.started, true) {
                for theme in &themes {
                    self.editor.notify(
                        Level::Info,
                        format!(
                            "thème « {theme} » installé : « theme preview {theme} » pour l'essayer"
                        ),
                    );
                }
            }
        }
        self.packages.started = true;
        self.refresh_catalog();
        for name in granted {
            self.plugin_action(cupride_core::PluginAction::Grant(name.clone()));
        }
        self.apply_package_bindings();
    }

    /// Langage d'un paquet de langage : grammaire WebAssembly et requêtes, reconnaissance des
    /// fichiers, commentaire, indentation, serveur de langage.
    fn load_package_language(&mut self, package: &cupride_pkg::Installed) {
        let Some(section) = &package.manifest.language else {
            return;
        };
        let files = language_files(package, section);
        let name = files.language.name.clone();
        match cupride_core::language::install_language(&files) {
            Ok(()) => {
                self.editor.language_installed(&name);
                tracing::info!(paquet = %package.manifest.name, langage = %name, "langage installé");
            }
            Err(error) => {
                self.editor
                    .notify(Level::Error, format!("{} : {error}", package.manifest.name));
            }
        }
    }
}

/// Fichiers et réglages du langage d'un paquet.
fn language_files(
    package: &cupride_pkg::Installed,
    section: &cupride_pkg::LanguageSection,
) -> cupride_core::language::LanguageFiles {
    use cupride_core::indent::IndentStyle;
    let indent = match (&section.indent_style, section.indent_width) {
        (Some(style), width) => Some((
            if style == "tabs" {
                IndentStyle::Tabs
            } else {
                IndentStyle::Spaces
            },
            width.unwrap_or(4),
        )),
        (None, Some(width)) => Some((IndentStyle::Spaces, width)),
        (None, None) => None,
    };
    cupride_core::language::LanguageFiles {
        language: cupride_core::language::PackageLanguage {
            name: section.name.clone(),
            extensions: section.extensions.clone(),
            filenames: section.filenames.clone(),
            comment: section.comment.clone(),
            indent,
            server: section
                .lsp
                .as_ref()
                .map(|l| (l.command.clone(), l.args.clone(), l.install.clone())),
            debugger: section
                .dap
                .as_ref()
                .map(|d| (d.command.clone(), d.args.clone(), d.install.clone())),
        },
        grammar: section.grammar.as_ref().map(|g| package.dir.join(g)),
        queries: Some(
            package
                .dir
                .join(section.queries.as_deref().unwrap_or("queries")),
        ),
    }
}
