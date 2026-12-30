//! État global de l'éditeur.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use cupride_layout::{PanelId, PanelKind, Workspace};
use slotmap::{SecondaryMap, SlotMap};

use crate::clipboard::{Clipboard, LastCopy, MemoryClipboard};
use crate::command::{
    CommandError, CommandOutput, CommandRegistry, CommandResult, builtin, parser,
};
use crate::config::{self, Config};
use crate::document::{Document, DocumentError};
use crate::events::{Event, EventBus};
use crate::keymap::{Keymap, KeymapIssue, Platform, default_bindings};
use crate::notifications::{Level, Notifications};
use crate::ui_request::UiRequest;

slotmap::new_key_type! {
    /// Identifiant stable d'un document ouvert. Il reste valide tant que le document est ouvert,
    /// et n'est jamais réutilisé pour un autre document.
    pub struct DocumentId;
}

/// Met un fichier ou un dossier à la corbeille de l'OS.
pub type TrashFn = Box<dyn FnMut(&Path) -> io::Result<()> + Send>;

/// Corbeille fournie par l'application.
struct Trash(TrashFn);

impl std::fmt::Debug for Trash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Trash")
    }
}

/// Crans de zoom de l'interface, de 50 % à 300 %.
pub(crate) const ZOOM_STEPS: [f32; 13] = [
    0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0,
];

/// Lignes d'une page tant que l'interface n'en a pas fourni le nombre.
const DEFAULT_PAGE_LINES: usize = 30;

/// État complet de l'éditeur, sans aucune dépendance graphique.
///
/// Tout ce que l'interface affiche et tout ce que les commandes modifient vit ici : documents
/// ouverts, document actif, workspace (fenêtres et layout), registre des commandes. Un fichier
/// ouvert plusieurs fois correspond toujours à un seul document en mémoire.
#[derive(Debug)]
pub struct Editor {
    pub(crate) documents: SlotMap<DocumentId, Document>,
    active: Option<DocumentId>,
    workspace: Workspace,
    /// Document affiché par chaque panneau éditeur.
    pub(crate) panel_documents: BTreeMap<PanelId, DocumentId>,
    /// Défilement à donner aux vues des panneaux (session restaurée, ou mémorisé pour la
    /// session).
    pub(crate) panel_scrolls: BTreeMap<PanelId, crate::session::ScrollPosition>,
    /// Types de panneaux connus (intégrés, puis ceux de l'interface et des plugins).
    panel_kinds: BTreeSet<String>,
    commands: CommandRegistry,
    keymap: Keymap,
    /// Raccourcis par défaut des plugins, entre ceux de l'IDE et ceux de l'utilisateur.
    pub(crate) plugin_bindings: Vec<(String, String)>,
    /// Raccourcis du script d'initialisation (`cupride.bind`), après ceux des plugins.
    pub(crate) script_bindings: Vec<(String, String)>,
    /// Groupes de commandes qui appartiennent à des plugins.
    pub(crate) plugin_groups: std::collections::BTreeSet<String>,
    /// Éléments de la barre d'état des plugins (`<plugin>.<id>` → texte).
    pub(crate) plugin_status: BTreeMap<String, String>,
    config: Config,
    config_path: Option<PathBuf>,
    /// Le fichier de configuration a déjà été lu : un fichier invalide ne remplace plus rien.
    config_loaded: bool,
    /// Réglages du projet qui lancent des programmes, ignorés faute d'avoir été acceptés.
    untrusted: Option<String>,
    /// Profil actif.
    profile: Option<String>,
    /// Thème d'avant l'aperçu en cours (`theme preview`), rétabli par `theme cancel`.
    pub(crate) theme_preview: Option<String>,
    /// Dossier des données (sessions, layouts, historique des commandes).
    data_dir: Option<PathBuf>,
    /// Dossier des layouts nommés (un sous-dossier par projet).
    layouts_dir: Option<PathBuf>,
    events: EventBus,
    /// État déjà publié : (révision, enregistrements) de chaque document, et document actif.
    published: SecondaryMap<DocumentId, (u64, u64)>,
    published_active: Option<DocumentId>,
    /// Nombre de lignes d'une page, pour `edit move page-up` : fourni par la vue.
    page_lines: usize,
    /// Géométrie des zones : fournie par l'interface.
    pub(crate) layout_metrics: crate::panels::LayoutMetrics,
    clipboard: Box<dyn Clipboard>,
    /// Corbeille de l'OS, fournie par l'application.
    trash: Trash,
    /// Réveil de l'interface quand une analyse syntaxique en arrière-plan est finie.
    syntax_waker: Option<cupride_syntax::Waker>,
    /// Serveurs de langage.
    pub(crate) lsp: crate::lsp::Lsp,
    /// Débogage.
    pub(crate) debug: crate::debug::Debugger,
    /// Diagnostics des serveurs, par fichier.
    pub(crate) diagnostics: crate::diagnostics::Diagnostics,
    /// Statut Git et changements des documents.
    pub(crate) git: crate::git::Git,
    /// Propositions de complétion ouvertes.
    pub(crate) completion: Option<crate::completion::Completion>,
    /// Numéro de la dernière demande de complétion : les réponses plus anciennes sont ignorées.
    pub(crate) completion_generation: u64,
    /// Informations de survol reçues.
    pub(crate) hover: Option<crate::lsp::features::Hover>,
    /// Numéro de la dernière demande de survol.
    pub(crate) hover_generation: u64,
    /// Historique de navigation.
    pub(crate) jumps: crate::navigation::Jumps,
    /// Emplacements du panneau des références.
    pub(crate) references: crate::diagnostics::LocationList,
    /// Erreurs reconnues dans la sortie de la dernière tâche terminée.
    pub(crate) task_problems: crate::diagnostics::LocationList,
    /// Dernière tâche lancée, pour `task rerun`.
    pub(crate) last_task: Option<String>,
    /// Numéro de la dernière demande d'emplacements.
    pub(crate) locations_generation: u64,
    /// Symboles du projet reçus, et numéro de leur demande.
    pub(crate) workspace_symbols: Vec<crate::lsp::features::WorkspaceSymbol>,
    pub(crate) workspace_symbols_generation: u64,
    /// Modifications en aperçu (renommage), à appliquer avec `lsp apply`.
    pub(crate) pending_change: Option<crate::lsp::workspace_edit::WorkspaceChange>,
    /// Actions de code reçues : serveur, titre, action brute.
    pub(crate) code_actions: Vec<(crate::lsp::ServerKey, String, serde_json::Value)>,
    /// Aide à la signature affichée, et numéro de sa dernière demande.
    pub(crate) signature: Option<crate::lsp::features::SignatureHelp>,
    pub(crate) signature_generation: u64,
    /// Indices dans le texte imposés pour la session (`view inlay-hints`).
    pub(crate) inlay_override: Option<bool>,
    /// Documents à enregistrer après leur mise en forme, au plus tard à l'instant donné.
    pub(crate) format_saves: Vec<(DocumentId, std::time::Instant)>,
    /// Commandes en cours d'exécution (une commande peut en lancer d'autres).
    command_depth: usize,
    /// Dernière copie faite dans l'IDE, pour redistribuer ses fragments entre les curseurs.
    last_copy: Option<LastCopy>,
    /// Zoom de l'interface (1 : taille normale), multiplié par l'échelle de l'écran.
    zoom: f32,
    /// Retour à la ligne imposé pour la session (`view wrap`), à la place de la configuration.
    wrap_override: Option<bool>,
    /// Dossier ouvert comme projet, s'il y en a un.
    project: Option<PathBuf>,
    /// Dossier d'où partent les chemins relatifs de la commande en cours (commande venue d'un
    /// terminal) ; sinon, le dossier courant du processus.
    base_dir: Option<PathBuf>,
    /// Demandes à l'interface, pas encore lues.
    ui_requests: Vec<UiRequest>,
    notifications: Notifications,
    /// Recherche en cours.
    pub(crate) search: crate::search::SearchState,
    /// Recherche dans le projet.
    pub(crate) project_search: Option<crate::project_search::ProjectSearch>,
    /// Copies des documents non enregistrés.
    pub(crate) recovery: crate::recovery::Recovery,
    /// Copies d'une session interrompue, trouvées au lancement.
    pub(crate) recovery_found: Vec<crate::recovery::Backup>,
    /// Écrans, dans l'ordre de leur numérotation (fournis par l'interface).
    monitors: Vec<crate::monitors::MonitorInfo>,
    /// Thème en cours, et thèmes disponibles (fournis par l'interface).
    theme: String,
    themes: Vec<String>,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    /// Éditeur sans document, avec les commandes intégrées.
    pub fn new() -> Self {
        let mut editor = Self::without_builtins();
        builtin::register_all(&mut editor.commands)
            .expect("les commandes intégrées ont des noms uniques");
        editor.keymap = Keymap::with_defaults(Platform::current());
        editor.config_path = config::default_path();
        editor.set_data_dir(
            directories::ProjectDirs::from("", "", "cupride")
                .map(|dirs| dirs.data_dir().to_path_buf()),
        );
        editor
    }

    /// Éditeur sans document, sans commande et sans raccourci : pour les tests, ou pour composer
    /// son propre jeu de commandes.
    pub fn without_builtins() -> Self {
        Self {
            documents: SlotMap::with_key(),
            active: None,
            workspace: Workspace::new(),
            panel_documents: BTreeMap::new(),
            panel_scrolls: BTreeMap::new(),
            panel_kinds: [
                PanelKind::EDITOR,
                PanelKind::EXPLORER,
                PanelKind::SEARCH,
                PanelKind::DIAGNOSTICS,
                PanelKind::REFERENCES,
                PanelKind::TERMINAL,
                PanelKind::PROBLEMS,
            ]
            .into_iter()
            .map(ToOwned::to_owned)
            .collect(),
            commands: CommandRegistry::new(),
            keymap: Keymap::new(),
            plugin_bindings: Vec::new(),
            script_bindings: Vec::new(),
            plugin_groups: std::collections::BTreeSet::new(),
            plugin_status: BTreeMap::new(),
            config: Config::default(),
            config_path: None,
            config_loaded: false,
            untrusted: None,
            theme_preview: None,
            profile: None,
            data_dir: None,
            layouts_dir: None,
            events: EventBus::new(),
            published: SecondaryMap::new(),
            published_active: None,
            page_lines: DEFAULT_PAGE_LINES,
            layout_metrics: crate::panels::LayoutMetrics::default(),
            clipboard: Box::new(MemoryClipboard::default()),
            trash: Trash(Box::new(|_| {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "corbeille indisponible",
                ))
            })),
            syntax_waker: None,
            lsp: crate::lsp::Lsp::default(),
            debug: crate::debug::Debugger::default(),
            diagnostics: crate::diagnostics::Diagnostics::default(),
            git: crate::git::Git::default(),
            completion: None,
            completion_generation: 0,
            hover: None,
            hover_generation: 0,
            jumps: crate::navigation::Jumps::default(),
            command_depth: 0,
            format_saves: Vec::new(),
            signature: None,
            signature_generation: 0,
            inlay_override: None,
            pending_change: None,
            code_actions: Vec::new(),
            references: crate::diagnostics::LocationList::default(),
            task_problems: crate::diagnostics::LocationList::default(),
            last_task: None,
            locations_generation: 0,
            workspace_symbols: Vec::new(),
            workspace_symbols_generation: 0,
            last_copy: None,
            zoom: 1.0,
            wrap_override: None,
            project: None,
            base_dir: None,
            ui_requests: Vec::new(),
            notifications: Notifications::default(),
            monitors: Vec::new(),
            search: crate::search::SearchState::default(),
            project_search: None,
            recovery: crate::recovery::Recovery::default(),
            recovery_found: Vec::new(),
            theme: crate::config::ViewConfig::default().theme,
            themes: Vec::new(),
        }
    }

    /// Ouvre le fichier `path` et en fait le document actif, affiché dans la zone active. Si ce
    /// fichier est déjà ouvert (même sous un autre chemin menant au même fichier), le document
    /// existant est réutilisé.
    pub fn open(&mut self, path: impl AsRef<Path>) -> Result<DocumentId, DocumentError> {
        let id = self.load(path.as_ref())?;
        self.show_document(id);
        Ok(id)
    }

    /// Comme [`Editor::open`], dans l'onglet d'aperçu de la zone active si l'option
    /// `[tabs] preview` est activée (voir [`Editor::show_document_preview`]).
    pub fn open_preview(&mut self, path: impl AsRef<Path>) -> Result<DocumentId, DocumentError> {
        let id = self.load(path.as_ref())?;
        self.show_document_preview(id);
        Ok(id)
    }

    /// Document du fichier `path` : celui déjà ouvert, ou un nouveau, sans l'afficher.
    pub(crate) fn load(&mut self, path: &Path) -> Result<DocumentId, DocumentError> {
        let path = normalize(path).map_err(|source| DocumentError::Io {
            path: path.to_owned(),
            source,
        })?;
        let id = match self.find_by_path(&path) {
            Some(id) => id,
            None => {
                let mut document = Document::open(path)?;
                self.configure(&mut document);
                self.documents.insert(document)
            }
        };
        Ok(id)
    }

    /// Crée un document vide sans fichier et en fait le document actif, dans un nouvel onglet.
    pub fn new_document(&mut self) -> DocumentId {
        let id = self.create_document();
        self.show_document(id);
        id
    }

    /// Crée un document vide sans fichier, sans l'afficher (le montrer ensuite avec
    /// [`Editor::show_document`] ou dans un panneau choisi).
    pub fn create_document(&mut self) -> DocumentId {
        let mut document = Document::new();
        document.set_line_ending(self.config.editor.line_ending.for_new_document());
        self.configure(&mut document);
        self.documents.insert(document)
    }

    /// Types de panneaux connus : `editor`, `explorer`, puis ceux ajoutés par l'interface et les
    /// plugins.
    pub fn panel_kinds(&self) -> impl Iterator<Item = &str> {
        self.panel_kinds.iter().map(String::as_str)
    }

    /// Fait connaître le type de panneau `kind` (fourni par l'interface ou un plugin), pour
    /// `panel open`.
    pub fn register_panel_kind(&mut self, kind: impl Into<String>) {
        self.panel_kinds.insert(kind.into());
    }

    /// Ajoute un document déjà construit et en fait le document actif, dans un nouvel onglet.
    pub fn insert_document(&mut self, document: Document) -> DocumentId {
        let id = self.documents.insert(document);
        self.show_document(id);
        id
    }

    /// Document ouvert sur le fichier `path`, s'il y en a un.
    pub fn find_by_path(&self, path: &Path) -> Option<DocumentId> {
        let path = normalize(path).ok()?;
        self.documents
            .iter()
            .find(|(_, doc)| doc.path() == Some(path.as_path()))
            .map(|(id, _)| id)
    }

    /// Ferme le document `id`, et les panneaux qui l'affichent, et le renvoie. Si c'était le
    /// document actif, celui du panneau qui reçoit le focus le devient.
    pub fn close(&mut self, id: DocumentId) -> Option<Document> {
        self.documents.get(id)?;
        for panel in self.panels_showing(id) {
            self.remove_panel(panel);
        }
        let document = self.remove_document(id);
        self.sync_active_document();
        self.flush_events();
        document
    }

    /// Retire le document `id`, sans toucher aux panneaux.
    pub(crate) fn remove_document(&mut self, id: DocumentId) -> Option<Document> {
        let document = self.documents.remove(id)?;
        if self.active == Some(id) {
            self.active = None;
        }
        Some(document)
    }

    /// Change le document actif, sans toucher aux panneaux.
    pub(crate) fn set_active_raw(&mut self, id: Option<DocumentId>) {
        self.active = id;
    }

    /// Document `id`.
    pub fn document(&self, id: DocumentId) -> Option<&Document> {
        self.documents.get(id)
    }

    /// Document `id`, modifiable.
    pub fn document_mut(&mut self, id: DocumentId) -> Option<&mut Document> {
        self.documents.get_mut(id)
    }

    /// Documents ouverts.
    pub fn documents(&self) -> impl Iterator<Item = (DocumentId, &Document)> {
        self.documents.iter()
    }

    /// Nombre de documents ouverts.
    pub fn document_count(&self) -> usize {
        self.documents.len()
    }

    /// Identifiant du document actif.
    pub fn active_id(&self) -> Option<DocumentId> {
        self.active
    }

    /// Document actif.
    pub fn active_document(&self) -> Option<&Document> {
        self.documents.get(self.active?)
    }

    /// Document actif, modifiable.
    pub fn active_document_mut(&mut self) -> Option<&mut Document> {
        self.documents.get_mut(self.active?)
    }

    /// Fait de `id` le document actif, affiché dans la zone active. Renvoie `false` si ce
    /// document n'existe pas.
    pub fn set_active(&mut self, id: DocumentId) -> bool {
        self.show_document(id).is_some()
    }

    /// Registre des commandes.
    pub fn commands(&self) -> &CommandRegistry {
        &self.commands
    }

    /// Registre des commandes, modifiable (pour en enregistrer de nouvelles).
    pub fn commands_mut(&mut self) -> &mut CommandRegistry {
        &mut self.commands
    }

    /// Exécute une ligne de commande, telle que tapée par l'utilisateur :
    /// `file open "mon fichier.rs"`. `<commande> --help` renvoie l'aide de la commande.
    /// Une ligne vide ne fait rien.
    pub fn execute(&mut self, line: &str) -> CommandResult {
        let _span = tracing::trace_span!("commande", ligne = line).entered();
        match parser::parse(&self.commands, line)? {
            Some(parsed) => self.run(&parsed.name, &parsed.args),
            None => Ok(CommandOutput::None),
        }
    }

    /// Exécute la commande `full_name` (`file open`) avec les arguments `args`, déjà découpés.
    pub fn run(&mut self, full_name: &str, args: &[String]) -> CommandResult {
        let command = self
            .commands
            .get(full_name)
            .ok_or_else(|| CommandError::Unknown {
                name: full_name.to_owned(),
                suggestion: parser::suggest(&self.commands, full_name),
            })?;
        if args.iter().any(|a| a == "--help" || a == "-h") {
            return Ok(CommandOutput::Message(command.help_text()));
        }
        let matches = command
            .parse(args)
            .map_err(|error| parser::describe_clap_error(full_name, &error))?;
        let handler = command.handler();
        self.command_depth += 1;
        let result = handler(self, &matches);
        self.command_depth -= 1;
        self.flush_events();
        result
    }

    /// Abonnements aux événements du noyau.
    pub fn events(&self) -> &EventBus {
        &self.events
    }

    /// Abonnements aux événements du noyau, modifiables (pour s'abonner).
    pub fn events_mut(&mut self) -> &mut EventBus {
        &mut self.events
    }

    /// Publie les événements survenus depuis la dernière publication : documents ouverts,
    /// modifiés, enregistrés, fermés, puis changement de document actif. Appelé automatiquement
    /// après chaque commande et chaque ouverture, fermeture ou activation.
    pub fn flush_events(&mut self) {
        self.keep_modified_previews();
        self.sync_breakpoints();
        let mut events = Vec::new();
        for (id, document) in &self.documents {
            let now = (document.revision(), document.save_count());
            match self.published.insert(id, now) {
                None => events.push(Event::DocumentOpened(id)),
                Some((revision, saves)) => {
                    if revision != now.0 {
                        events.push(Event::DocumentModified(id));
                    }
                    if saves != now.1 {
                        events.push(Event::DocumentSaved(id));
                    }
                }
            }
        }
        let closed: Vec<DocumentId> = self
            .published
            .keys()
            .filter(|id| !self.documents.contains_key(*id))
            .collect();
        for id in closed {
            self.published.remove(id);
            events.push(Event::DocumentClosed(id));
        }
        if self.published_active != self.active {
            events.push(Event::FocusChanged {
                from: self.published_active,
                to: self.active,
            });
            self.published_active = self.active;
        }
        for event in events {
            self.events.publish(event);
        }
        self.refresh_completion();
        // Sauts : hors d'une commande, ou à la fin de celle de plus haut niveau (pas entre deux
        // étapes d'une commande).
        if self.command_depth == 0 {
            self.track_jumps();
        }
        self.sync_lsp();
        self.request_inlay_hints();
    }

    /// Serveurs de langage.
    pub fn lsp(&self) -> &crate::lsp::Lsp {
        &self.lsp
    }

    /// Serveurs de langage, modifiables (réveil, lanceur des tests).
    pub fn lsp_mut(&mut self) -> &mut crate::lsp::Lsp {
        &mut self.lsp
    }

    /// Annonce aux serveurs de langage les documents ouverts, modifiés, enregistrés et fermés,
    /// en lançant les serveurs nécessaires.
    pub(crate) fn sync_lsp(&mut self) {
        use crate::lsp::{OpenDocument, ServerKey, ServerState, root_for, spec_for, uri};
        use serde_json::json;

        let Self {
            lsp,
            documents,
            config,
            project,
            ..
        } = self;
        let close = |lsp: &mut crate::lsp::Lsp, id: DocumentId| {
            if let Some(open) = lsp.documents.remove(&id)
                && let Some(server) = lsp.servers.get_mut(&open.server)
            {
                server.notify(
                    "textDocument/didClose",
                    json!({ "textDocument": { "uri": open.uri } }),
                );
            }
        };
        let closed: Vec<DocumentId> = lsp
            .documents
            .keys()
            .filter(|id| !documents.contains_key(**id))
            .copied()
            .collect();
        for id in closed {
            close(lsp, id);
        }
        for (id, document) in documents.iter_mut() {
            let target = document
                .path()
                .zip(document.language())
                .and_then(|(path, language)| Some((path.to_owned(), spec_for(config, language)?)));
            if let Some(open) = lsp.documents.get(&id).cloned() {
                let same = target.as_ref().is_some_and(|(path, spec)| {
                    open.path == *path && open.server.language == spec.language
                });
                if same {
                    let Some(server) = lsp.servers.get_mut(&open.server) else {
                        continue;
                    };
                    let mut open = open;
                    if open.revision != document.revision() {
                        open.revision = document.revision();
                        let changes = document.take_lsp_changes();
                        let encoding = server.encoding;
                        let content: Vec<serde_json::Value> = match (server.sync_kind(), changes) {
                            // Le serveur ne veut pas des modifications.
                            (0, _) => Vec::new(),
                            (2, Some(changes)) => {
                                changes.iter().map(|c| c.to_json(encoding)).collect()
                            }
                            _ => vec![json!({ "text": document.buffer().to_string() })],
                        };
                        if !content.is_empty() {
                            server.notify(
                                "textDocument/didChange",
                                json!({
                                    "textDocument": { "uri": open.uri, "version": open.revision },
                                    "contentChanges": content,
                                }),
                            );
                        }
                    }
                    if open.saves != document.save_count() {
                        open.saves = document.save_count();
                        let mut params = json!({ "textDocument": { "uri": open.uri } });
                        if server.save_includes_text() {
                            params["text"] = json!(document.buffer().to_string());
                        }
                        server.notify("textDocument/didSave", params);
                    }
                    lsp.documents.insert(id, open);
                    continue;
                }
                // Renommé, ou langage changé : fermé, puis rouvert ci-dessous.
                close(lsp, id);
            }
            let Some((path, spec)) = target else {
                continue;
            };
            let key = ServerKey {
                language: spec.language.clone(),
                root: root_for(&spec, &path, project.as_deref()),
            };
            let server = lsp.ensure(&key, &spec);
            if matches!(server.state, ServerState::Stopped(_)) {
                continue;
            }
            let uri = uri::path_to_uri(&path);
            document.track_lsp_changes();
            server.notify(
                "textDocument/didOpen",
                json!({
                    "textDocument": {
                        "uri": uri,
                        "languageId": spec.language_id,
                        "version": document.revision(),
                        "text": document.buffer().to_string(),
                    },
                }),
            );
            lsp.documents.insert(
                id,
                OpenDocument {
                    server: key,
                    uri,
                    path,
                    revision: document.revision(),
                    saves: document.save_count(),
                },
            );
        }
        for (level, message) in std::mem::take(&mut lsp.notices) {
            self.notifications.push(level, message);
        }
    }

    /// Traite les messages arrivés des serveurs de langage (à appeler quand l'application est
    /// réveillée). Renvoie `true` s'il s'est passé quelque chose (les vues sont à redessiner).
    pub fn poll_lsp(&mut self) -> bool {
        let (answers, notifications) = self.lsp.poll();
        // Modifications demandées par les serveurs (après une commande de leur part).
        for (server, id, _, params) in std::mem::take(&mut self.lsp.requests) {
            let encoding = self
                .lsp
                .servers
                .get(&server)
                .map(|s| s.encoding)
                .unwrap_or_default();
            let change =
                crate::lsp::workspace_edit::WorkspaceChange::from_lsp(&params["edit"], encoding);
            let result = match self.apply_change(&change) {
                Ok(_) => serde_json::json!({ "applied": true }),
                Err(error) => {
                    serde_json::json!({ "applied": false, "failureReason": error.to_string() })
                }
            };
            self.lsp.respond(&server, id, Ok(result));
        }
        let changed =
            !answers.is_empty() || !notifications.is_empty() || !self.lsp.notices.is_empty();
        for answer in answers {
            self.lsp_answer(answer);
        }
        for (server, method, params) in notifications {
            self.lsp_notification(&server, &method, params);
        }
        // Serveurs relancés : leurs documents leur sont réannoncés.
        self.sync_lsp();
        self.request_inlay_hints();
        changed
    }

    /// Réponse d'un serveur à une requête de l'éditeur.
    fn lsp_answer(&mut self, answer: crate::lsp::Answer) {
        use crate::lsp::Pending;
        match answer.pending {
            Pending::Shutdown => {}
            Pending::Completion {
                document,
                generation,
            } => self.completion_answer(&answer.server, document, generation, answer.result),
            Pending::Locations {
                kind,
                symbol,
                generation,
            } => self.locations_answer(&answer.server, kind, &symbol, generation, answer.result),
            Pending::WorkspaceSymbols { generation } => {
                self.workspace_symbols_answer(&answer.server, generation, answer.result);
            }
            Pending::Rename {
                old,
                new,
                generation,
                apply,
            } => self.rename_answer(&answer.server, &old, &new, generation, apply, answer.result),
            Pending::CodeActions { generation } => {
                self.code_actions_answer(&answer.server, generation, answer.result);
            }
            Pending::CodeActionResolve => {
                if let Ok(action) = answer.result {
                    self.run_code_action(&answer.server, &action);
                }
            }
            Pending::ExecuteCommand => {
                if let Err(error) = answer.result {
                    self.notify(crate::notifications::Level::Warning, error.message);
                }
            }
            Pending::Format {
                document,
                revision,
                save,
            } => self.format_answer(&answer.server, document, revision, save, answer.result),
            Pending::Signature {
                document,
                generation,
            } => self.signature_answer(document, generation, answer.result),
            Pending::InlayHints { document, revision } => {
                self.inlay_hints_answer(&answer.server, document, revision, answer.result);
            }
            Pending::Hover {
                document,
                offset,
                generation,
                from_mouse,
            } => self.hover_answer(document, offset, generation, from_mouse, answer.result),
            Pending::CompletionResolve { generation, index } => {
                if let (Some(completion), Ok(value)) = (&mut self.completion, &answer.result)
                    && generation == self.completion_generation
                    && let Some(item) = completion.items.get_mut(index)
                {
                    item.resolve(value);
                }
            }
        }
    }

    /// Notification d'un serveur (diagnostics…).
    pub(crate) fn lsp_notification(
        &mut self,
        server: &crate::lsp::ServerKey,
        method: &str,
        params: serde_json::Value,
    ) {
        match method {
            "textDocument/publishDiagnostics" => {
                let Some(path) = params["uri"]
                    .as_str()
                    .and_then(crate::lsp::uri::uri_to_path)
                else {
                    return;
                };
                let encoding = self
                    .lsp
                    .servers
                    .get(server)
                    .map(|s| s.encoding)
                    .unwrap_or_default();
                let diagnostics = params["diagnostics"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| crate::diagnostics::Diagnostic::from_lsp(d, encoding))
                    .collect();
                // Même fichier sous un autre chemin (lien) : celui du document ouvert.
                let path = self
                    .find_by_path(&path)
                    .and_then(|id| self.documents.get(id))
                    .and_then(|d| d.path().map(ToOwned::to_owned))
                    .unwrap_or(path);
                self.diagnostics.set(path, diagnostics);
            }
            _ => tracing::debug!(méthode = method, "notification de serveur ignorée"),
        }
    }

    /// Remplace les diagnostics du fichier `path` (comme le fait un serveur de langage).
    pub fn set_diagnostics(
        &mut self,
        path: std::path::PathBuf,
        diagnostics: Vec<crate::diagnostics::Diagnostic>,
    ) {
        self.diagnostics.set(path, diagnostics);
    }

    /// Diagnostics des serveurs de langage.
    pub fn diagnostics(&self) -> &crate::diagnostics::Diagnostics {
        &self.diagnostics
    }

    /// Liste d'emplacements du panneau `kind` (`diagnostics`, `references`…), s'il y en a une.
    pub fn location_list(&self, kind: &str) -> Option<crate::diagnostics::LocationList> {
        match kind {
            crate::layout::PanelKind::DIAGNOSTICS => Some(self.diagnostics_list()),
            crate::layout::PanelKind::REFERENCES => Some(self.references.clone()),
            crate::layout::PanelKind::PROBLEMS => Some(self.task_problems.clone()),
            _ => None,
        }
    }

    /// Sortie de la tâche `task` terminée : ses erreurs sont reconnues (formats de la tâche) et
    /// remplacent celles du panneau des problèmes. Renvoie le nombre d'erreurs et
    /// d'avertissements trouvés.
    pub fn set_task_output(&mut self, task: &str, output: &str) -> usize {
        let root = self.task_root();
        let file = crate::tasks::TaskFile::load(&root).unwrap_or_default();
        let (matchers, dir) = match file.get(task) {
            Some(t) => (
                file.matchers_for(t),
                t.cwd.as_ref().map_or(root.clone(), |c| root.join(c)),
            ),
            None => (
                file.matchers_for(&crate::tasks::Task {
                    name: task.to_owned(),
                    command: String::new(),
                    cwd: None,
                    matchers: Vec::new(),
                    env: std::collections::BTreeMap::new(),
                }),
                root,
            ),
        };
        let problems = crate::tasks::find_problems(output, &matchers, &dir);
        self.locations_generation += 1;
        self.task_problems =
            crate::tasks::problems_list(task, &problems, self.locations_generation);
        self.flush_events();
        problems.len()
    }

    /// Racine des tâches : le projet ouvert, sinon le dossier courant.
    pub(crate) fn task_root(&self) -> std::path::PathBuf {
        self.project()
            .map(ToOwned::to_owned)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default()
    }

    /// Diagnostics du projet, en liste d'emplacements.
    fn diagnostics_list(&self) -> crate::diagnostics::LocationList {
        use crate::diagnostics::{Location, LocationFile, LocationList, char_column};

        let mut files = Vec::new();
        for (path, diagnostics) in self.diagnostics.iter() {
            let document = self
                .find_by_path(path)
                .and_then(|id| self.documents.get(id));
            let items = diagnostics
                .iter()
                .map(|d| {
                    // Colonne exacte si le document est ouvert, sinon celle du serveur.
                    let column = document
                        .and_then(|doc| {
                            Some(char_column(doc.buffer(), d.byte_range(doc.buffer())?.start))
                        })
                        .unwrap_or_else(|| {
                            d.range["start"]["character"].as_u64().unwrap_or(0) as usize + 1
                        });
                    Location {
                        line: d.line + 1,
                        column,
                        text: d.label(),
                        severity: Some(d.severity),
                    }
                })
                .collect();
            files.push(LocationFile {
                path: path.to_owned(),
                items,
            });
        }
        let (errors, warnings, others) = self.diagnostics.counts();
        let plural = |n: usize| if n > 1 { "s" } else { "" };
        let title = if errors + warnings + others == 0 {
            "Aucun diagnostic".to_owned()
        } else {
            format!(
                "{errors} erreur{}, {warnings} avertissement{}, {others} autre{}",
                plural(errors),
                plural(warnings),
                plural(others)
            )
        };
        LocationList {
            title,
            files,
            generation: self.diagnostics.generation(),
        }
    }

    /// Arrête proprement les serveurs de langage (à la fermeture de l'application), en
    /// attendant au plus une seconde.
    pub fn shutdown_lsp(&mut self) {
        self.lsp.shutdown(std::time::Duration::from_secs(1));
    }

    /// Raccourcis clavier.
    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    /// Raccourcis clavier, modifiables.
    pub fn keymap_mut(&mut self) -> &mut Keymap {
        &mut self.keymap
    }

    /// Configuration en vigueur.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Emplacement du fichier de configuration (par défaut, celui du dossier de configuration de
    /// l'OS).
    pub fn config_path(&self) -> Option<&Path> {
        self.config_path.as_deref()
    }

    /// Change l'emplacement du fichier de configuration.
    pub fn set_config_path(&mut self, path: Option<PathBuf>) {
        self.config_path = path;
    }

    /// Dossier des données : sessions, layouts nommés, historique des commandes (par défaut,
    /// celui de l'OS).
    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    /// Change le dossier des données (instance indépendante) ; les layouts nommés vont dans son
    /// sous-dossier `layouts`.
    pub fn set_data_dir(&mut self, dir: Option<PathBuf>) {
        self.data_dir = dir;
        // Profil choisi lors d'une session précédente.
        self.profile = self
            .data_dir
            .as_ref()
            .and_then(|d| std::fs::read_to_string(d.join(PROFILE_FILE)).ok())
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        self.refresh_layouts_dir();
    }

    /// Layouts nommés : propres au profil actif.
    fn refresh_layouts_dir(&mut self) {
        self.layouts_dir = self.data_dir.as_ref().map(|d| match &self.profile {
            Some(profile) => d.join("profiles").join(profile).join("layouts"),
            None => d.join("layouts"),
        });
    }

    /// Profil actif ; `None` : aucun (la configuration de l'utilisateur seule).
    pub fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }

    /// Dossier des profils, à côté de la configuration.
    pub fn profiles_dir(&self) -> Option<PathBuf> {
        Some(self.config_path.as_ref()?.parent()?.join("profiles"))
    }

    /// Fichier de configuration du profil actif.
    pub fn profile_config_path(&self) -> Option<PathBuf> {
        Some(
            self.profiles_dir()?
                .join(self.profile.as_ref()?)
                .join("config.toml"),
        )
    }

    /// Profils existants : les dossiers de `profiles/`, triés.
    pub fn profiles(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .profiles_dir()
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().to_str().map(ToOwned::to_owned))
            .collect();
        names.sort();
        names
    }

    /// Passe au profil `name` (`None` : aucun profil), le garde pour les prochaines sessions et
    /// recharge la configuration. Le profil doit exister (`profile create`).
    pub fn switch_profile(&mut self, name: Option<&str>) -> Result<Vec<String>, CommandError> {
        if let Some(name) = name
            && !self.profiles().iter().any(|p| p == name)
        {
            return Err(CommandError::Failed(format!(
                "profil inconnu : « {name} » ; « profile create {name} » pour le créer"
            )));
        }
        self.profile = name.map(ToOwned::to_owned);
        self.refresh_layouts_dir();
        if let Some(dir) = &self.data_dir {
            let file = dir.join(PROFILE_FILE);
            let result = match &self.profile {
                Some(name) => {
                    std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&file, name))
                }
                None => std::fs::remove_file(&file).or_else(|e| match e.kind() {
                    io::ErrorKind::NotFound => Ok(()),
                    _ => Err(e),
                }),
            };
            result.map_err(|e| CommandError::Failed(format!("{} : {e}", file.display())))?;
        }
        Ok(self.reload_config())
    }

    /// Crée le profil `name` : un dossier avec un fichier de configuration à compléter.
    pub fn create_profile(&mut self, name: &str) -> Result<PathBuf, CommandError> {
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
        if !valid {
            return Err(CommandError::Failed(format!(
                "nom de profil invalide : « {name} » (lettres, chiffres, - et _)"
            )));
        }
        let dir = self
            .profiles_dir()
            .ok_or_else(|| CommandError::Failed("dossier de configuration introuvable".into()))?
            .join(name);
        if dir.exists() {
            return Err(CommandError::Failed(format!(
                "le profil « {name} » existe déjà"
            )));
        }
        let file = dir.join("config.toml");
        let text = format!(
            "# Profil « {name} » : ces options s'ajoutent à config.toml (et le projet passe après).\n\
             # Mêmes sections que config.toml. Paquets actifs : [packages] disabled = [\"nom\"].\n\n"
        );
        std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&file, text))
            .map_err(|e| CommandError::Failed(format!("{} : {e}", file.display())))?;
        Ok(file)
    }

    /// Dossier des sessions, dans le dossier des données.
    pub fn sessions_dir(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join("sessions"))
    }

    /// Dossier des layouts nommés (par défaut, `layouts/` dans le dossier de données de l'OS).
    pub fn layouts_dir(&self) -> Option<&Path> {
        self.layouts_dir.as_deref()
    }

    /// Change le dossier des layouts nommés.
    pub fn set_layouts_dir(&mut self, dir: Option<PathBuf>) {
        self.layouts_dir = dir;
    }

    /// Applique une configuration : raccourcis par défaut complétés par ceux de l'utilisateur,
    /// réglages appliqués aux documents ouverts. Renvoie les problèmes de raccourcis à signaler.
    pub fn apply_config(&mut self, config: Config) -> Vec<KeymapIssue> {
        let platform = Platform::current();
        let defaults = default_bindings(platform)
            .into_iter()
            .map(|(keys, command)| (keys.to_owned(), command.to_owned()));
        let user = config
            .keys
            .iter()
            .filter(|(_, command)| !command.trim().is_empty())
            .map(|(keys, command)| (keys.clone(), command.clone()));
        let plugins = self
            .plugin_bindings
            .clone()
            .into_iter()
            .chain(self.script_bindings.clone());
        let (mut keymap, issues) =
            Keymap::from_entries(defaults.chain(plugins).chain(user), platform);
        // Les doublons sont voulus : un raccourci de l'utilisateur remplace celui par défaut.
        let mut issues: Vec<KeymapIssue> = issues
            .into_iter()
            .filter(|issue| !matches!(issue, KeymapIssue::Duplicate { .. }))
            .collect();
        for (keys, _) in config.keys.iter().filter(|(_, c)| c.trim().is_empty()) {
            match crate::keymap::KeySequence::parse(keys, platform) {
                Ok(sequence) => {
                    keymap.unbind(&sequence);
                }
                Err(error) => issues.push(KeymapIssue::Invalid {
                    keys: keys.clone(),
                    error,
                }),
            }
        }
        self.keymap = keymap;
        self.theme = config.view.theme.clone();
        self.lsp.set_trace(config.lsp.trace);
        self.config = config;
        let config = &self.config;
        for (_, document) in &mut self.documents {
            document
                .history_mut()
                .set_group_delay(config.editor.undo_group_delay());
            let (style, width) = config.indent_for(document.language());
            let sample = document_sample(document);
            document.set_indent(crate::indent::resolve(style, width, &sample), false);
        }
        issues
    }

    /// Lit le fichier de configuration et l'applique. Renvoie les messages à afficher : erreur
    /// (avec ligne et colonne), avertissements et problèmes de raccourcis. En cas d'erreur, les
    /// valeurs par défaut sont appliquées.
    pub fn reload_config(&mut self) -> Vec<String> {
        let Some(path) = self.config_path.clone() else {
            return vec!["dossier de configuration introuvable : valeurs par défaut".to_owned()];
        };
        let profile = self.profile_config_path();
        let project = self.project_config_path();
        let mut layers = Vec::new();
        if let Some(path) = &profile {
            layers.push(config::Layer {
                path,
                needs_trust: false,
            });
        }
        if let Some(path) = &project {
            layers.push(config::Layer {
                path,
                needs_trust: true,
            });
        }
        let trusted = self.trusted_programs();
        let layered = config::load_layered(&path, &layers, |programs| {
            trusted.as_deref() == Some(programs)
        });
        let loaded = layered.loaded;
        let first = !std::mem::replace(&mut self.config_loaded, true);
        // Fichier invalide après un premier chargement (rechargement à chaud, `config reload`) :
        // rien ne change ; au démarrage, les valeurs par défaut.
        if let Some(error) = &loaded.error
            && !first
        {
            return vec![error.kept()];
        }
        let mut messages: Vec<String> = loaded.error.iter().map(ToString::to_string).collect();
        messages.extend(loaded.warnings);
        if let Some(programs) = &layered.untrusted
            && self.untrusted.as_ref() != Some(programs)
        {
            let list = programs.lines().collect::<Vec<_>>().join(", ");
            messages.push(format!(
                "le projet veut lancer des programmes ({list}) : réglages ignorés tant que \
                 « config trust » ne les a pas acceptés"
            ));
        }
        self.untrusted = layered.untrusted;
        messages.extend(
            self.apply_config(loaded.config)
                .iter()
                .map(ToString::to_string),
        );
        messages
    }

    /// Fichier de configuration du projet ouvert (`.cupride/config.toml`), qu'il existe ou non.
    pub fn project_config_path(&self) -> Option<PathBuf> {
        Some(self.project.as_ref()?.join(config::PROJECT_FILE))
    }

    /// Réglages du projet qui lancent des programmes, ignorés faute d'avoir été acceptés.
    pub fn untrusted_settings(&self) -> Option<&str> {
        self.untrusted.as_deref()
    }

    /// Fichier des projets de confiance : pour chaque dossier, les réglages acceptés.
    fn trusted_projects_file(&self) -> Option<PathBuf> {
        Some(self.data_dir.as_ref()?.join("trusted-projects.toml"))
    }

    /// Réglages acceptés pour le projet ouvert.
    fn trusted_programs(&self) -> Option<String> {
        let file = self.trusted_projects_file()?;
        let project = self.project.as_ref()?.to_string_lossy().into_owned();
        let table: toml::Table = toml::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        table.get(&project)?.as_str().map(ToOwned::to_owned)
    }

    /// Accepte les réglages du projet qui lancent des programmes, tels qu'ils sont maintenant :
    /// s'ils changent, il faudra les accepter de nouveau. Recharge la configuration.
    pub fn trust_project(&mut self) -> Result<Vec<String>, CommandError> {
        let programs = self
            .untrusted
            .clone()
            .ok_or_else(|| CommandError::Failed("aucun réglage du projet à accepter".into()))?;
        let project = self
            .project
            .as_ref()
            .ok_or_else(|| CommandError::Failed("aucun projet ouvert".into()))?
            .to_string_lossy()
            .into_owned();
        let file = self
            .trusted_projects_file()
            .ok_or_else(|| CommandError::Failed("dossier des données introuvable".into()))?;
        let mut table: toml::Table = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
        table.insert(project, toml::Value::String(programs));
        let write = || -> io::Result<()> {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let text = toml::to_string(&table).map_err(io::Error::other)?;
            std::fs::write(&file, text)
        };
        write().map_err(|e| CommandError::Failed(format!("{} : {e}", file.display())))?;
        Ok(self.reload_config())
    }

    /// Le fichier de configuration a été chargé au moins une fois.
    pub fn config_loaded(&self) -> bool {
        self.config_loaded
    }

    /// Applique la configuration à un document qui vient d'être créé ou ouvert.
    fn configure(&self, document: &mut Document) {
        document
            .history_mut()
            .set_group_delay(self.config.editor.undo_group_delay());
        let (style, width) = self.config.indent_for(document.language());
        let sample = document_sample(document);
        document.set_indent(crate::indent::resolve(style, width, &sample), false);
        document.set_syntax_waker(self.syntax_waker.clone());
        document.start_syntax();
    }

    /// Fonction appelée depuis un autre thread quand une analyse syntaxique en arrière-plan est
    /// finie : l'interface y réveille sa boucle d'événements, puis appelle
    /// [`Editor::poll_syntax`]. Sans elle (tests, console), l'analyse est faite sur place.
    pub fn set_syntax_waker(&mut self, waker: cupride_syntax::Waker) {
        for (_, document) in &mut self.documents {
            document.set_syntax_waker(Some(waker.clone()));
        }
        self.syntax_waker = Some(waker);
    }

    /// Récupère les analyses syntaxiques finies en arrière-plan. Renvoie `true` si un arbre a
    /// changé (les vues sont à redessiner).
    pub fn poll_syntax(&mut self) -> bool {
        let mut changed = false;
        for (_, document) in &mut self.documents {
            changed |= document.poll_syntax();
        }
        changed
    }

    /// Identifiant du thème en cours.
    pub fn theme(&self) -> &str {
        &self.theme
    }

    /// Écrans, numérotés à partir de 1 dans l'ordre de la liste (de gauche à droite, puis de
    /// haut en bas) ; vide tant que l'interface ne les a pas donnés.
    pub fn monitors(&self) -> &[crate::monitors::MonitorInfo] {
        &self.monitors
    }

    /// Donne la liste des écrans (l'interface les énumère) ; elle est triée pour la
    /// numérotation.
    pub fn set_monitors(&mut self, mut monitors: Vec<crate::monitors::MonitorInfo>) {
        crate::monitors::sort_monitors(&mut monitors);
        self.monitors = monitors;
    }

    /// Thèmes disponibles, fournis par l'interface ; vide tant qu'elle ne les a pas donnés.
    pub fn themes(&self) -> &[String] {
        &self.themes
    }

    /// Donne la liste des thèmes disponibles (l'interface les charge).
    pub fn set_themes(&mut self, themes: Vec<String>) {
        self.themes = themes;
    }

    /// Change de thème. Erreur, avec le nom le plus proche, si la liste des thèmes est connue et
    /// ne le contient pas.
    pub fn set_theme(&mut self, theme: &str) -> Result<(), CommandError> {
        let theme = theme.to_lowercase();
        if !self.themes.is_empty() && !self.themes.contains(&theme) {
            let closest = self
                .themes
                .iter()
                .map(|t| (strsim::levenshtein(t, &theme), t))
                .min()
                .filter(|(distance, _)| *distance <= 3)
                .map(|(_, t)| format!(" (vouliez-vous dire « {t} » ?)"))
                .unwrap_or_default();
            return Err(CommandError::Failed(format!(
                "thème inconnu : « {theme} »{closest} ; voir « theme list »"
            )));
        }
        self.theme = theme;
        Ok(())
    }

    /// Émet une notification, affichée par l'interface et gardée dans l'historique.
    pub fn notify(&mut self, level: Level, message: impl Into<String>) -> u64 {
        self.notifications.push(level, message)
    }

    /// Notifications émises.
    pub fn notifications(&self) -> &Notifications {
        &self.notifications
    }

    /// Notifications émises, modifiables.
    pub fn notifications_mut(&mut self) -> &mut Notifications {
        &mut self.notifications
    }

    /// Dépose une demande pour l'interface (ouvrir la ligne de commande…).
    pub fn request_ui(&mut self, request: UiRequest) {
        self.ui_requests.push(request);
    }

    /// Demandes à l'interface déposées depuis le dernier appel.
    pub fn take_ui_requests(&mut self) -> Vec<UiRequest> {
        std::mem::take(&mut self.ui_requests)
    }

    /// Exécute la ligne `args` (déjà découpée : groupe, commande, arguments) avec `dir` comme
    /// point de départ des chemins relatifs : une commande tapée dans un terminal.
    pub fn run_in(&mut self, dir: &Path, args: &[String]) -> CommandResult {
        let line: Vec<String> = args.iter().map(|a| crate::command::quote(a)).collect();
        let previous = self.base_dir.replace(dir.to_owned());
        let result = self.execute(&line.join(" "));
        self.base_dir = previous;
        result
    }

    /// Place le curseur du document actif à la ligne `line` et à la colonne `column` (à partir
    /// de 1, colonne en caractères affichés), bornées au texte.
    pub fn goto(&mut self, line: usize, column: usize) -> Result<(), CommandError> {
        use cupride_text::TextBuffer;
        let document = self
            .active_document_mut()
            .ok_or(CommandError::NoActiveDocument)?;
        let buffer = document.buffer();
        let line = line.max(1).min(buffer.len_lines()) - 1;
        let range = buffer.line_content_range(line)?;
        let start = cupride_text::position::grapheme_point_to_offset(
            buffer,
            cupride_text::Point::new(line, column.max(1) - 1),
        )
        .unwrap_or(range.end)
        .min(range.end);
        document.set_selections(cupride_text::Selections::cursor(start));
        Ok(())
    }

    /// Chemin absolu : un chemin relatif part du dossier de la commande en cours (terminal), sinon
    /// du dossier courant.
    pub fn resolve_path(&self, path: &Path) -> PathBuf {
        match &self.base_dir {
            Some(base) if path.is_relative() => base.join(path),
            _ => path.to_owned(),
        }
    }

    /// Dossier d'où partent les chemins relatifs de la commande en cours, s'il est imposé.
    pub fn base_dir(&self) -> Option<&Path> {
        self.base_dir.as_deref()
    }

    /// Dossier ouvert comme projet.
    pub fn project(&self) -> Option<&Path> {
        self.project.as_deref()
    }

    /// Ouvre le dossier `path` comme projet (chemin absolu et canonique). Erreur si ce n'est
    /// pas un dossier existant.
    pub fn set_project(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref().canonicalize()?;
        if !path.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "ce n'est pas un dossier",
            ));
        }
        self.project = Some(path);
        // La configuration du projet s'ajoute à celle de l'utilisateur.
        if self.config_loaded {
            for message in self.reload_config() {
                tracing::warn!("configuration : {message}");
                self.notify(Level::Warning, format!("configuration : {message}"));
            }
        }
        Ok(())
    }

    /// Retour à la ligne pour un document de langage `language` : celui imposé par `view wrap`,
    /// sinon la configuration.
    pub fn wrap_for(&self, language: Option<&str>) -> bool {
        self.wrap_override
            .unwrap_or_else(|| self.config.display_for(language).0)
    }

    /// Impose le retour à la ligne pour la session (`None` : celui de la configuration).
    pub fn set_wrap_override(&mut self, wrap: Option<bool>) {
        self.wrap_override = wrap;
    }

    /// Zoom de l'interface : 1 pour la taille normale.
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Change le zoom de l'interface, borné de 50 % à 300 %.
    pub fn set_zoom(&mut self, zoom: f32) {
        let (min, max) = (ZOOM_STEPS[0], ZOOM_STEPS[ZOOM_STEPS.len() - 1]);
        self.zoom = if zoom.is_finite() {
            zoom.clamp(min, max)
        } else {
            1.0
        };
    }

    /// Presse-papiers utilisé par `edit copy`, `cut` et `paste`.
    pub fn clipboard_mut(&mut self) -> &mut dyn Clipboard {
        self.clipboard.as_mut()
    }

    /// Remplace le presse-papiers : l'application y met celui de l'OS.
    pub fn set_clipboard(&mut self, clipboard: Box<dyn Clipboard>) {
        self.clipboard = clipboard;
    }

    /// Met `path` à la corbeille de l'OS.
    pub fn trash(&mut self, path: &Path) -> io::Result<()> {
        (self.trash.0)(path)
    }

    /// Fournit la corbeille : l'application y met celle de l'OS. Sans elle, supprimer est refusé.
    pub fn set_trash(&mut self, trash: TrashFn) {
        self.trash = Trash(trash);
    }

    pub(crate) fn last_copy(&self) -> Option<&LastCopy> {
        self.last_copy.as_ref()
    }

    pub(crate) fn set_last_copy(&mut self, copy: LastCopy) {
        self.last_copy = Some(copy);
    }

    /// Nombre de lignes parcourues par `edit move page-up` et `page-down`.
    pub fn page_lines(&self) -> usize {
        self.page_lines
    }

    /// Change le nombre de lignes d'une page : l'interface y met le nombre de lignes visibles.
    pub fn set_page_lines(&mut self, lines: usize) {
        self.page_lines = lines.max(1);
    }

    /// Géométrie des zones, pour le redimensionnement au clavier et la navigation.
    pub fn layout_metrics(&self) -> crate::panels::LayoutMetrics {
        self.layout_metrics
    }

    /// Change la géométrie des zones : l'interface y met la place réelle des zones.
    pub fn set_layout_metrics(&mut self, metrics: crate::panels::LayoutMetrics) {
        self.layout_metrics = metrics;
    }

    /// Fenêtres et layout.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Fenêtres et layout, modifiables.
    pub fn workspace_mut(&mut self) -> &mut Workspace {
        &mut self.workspace
    }
}

/// Début d'un document, assez pour détecter son indentation.
fn document_sample(document: &Document) -> String {
    use cupride_text::TextBuffer;
    let buffer = document.buffer();
    let end = buffer
        .line_to_byte(buffer.len_lines().min(2_000).saturating_sub(1))
        .unwrap_or(0);
    let end = buffer
        .line_content_range(buffer.byte_to_line(end).unwrap_or(0))
        .map_or(end, |r| r.end);
    buffer.slice(0..end).unwrap_or_default()
}

/// Fichier du dossier des données qui garde le profil actif.
const PROFILE_FILE: &str = "profile";

/// Chemin absolu et canonique : deux chemins menant au même fichier donnent le même résultat.
/// Un fichier qui n'existe pas encore est résolu à partir de son dossier.
pub(crate) fn normalize(path: &Path) -> io::Result<PathBuf> {
    if let Ok(canonical) = path.canonicalize() {
        return Ok(canonical);
    }
    let absolute = std::path::absolute(path)?;
    match (absolute.parent(), absolute.file_name()) {
        (Some(parent), Some(name)) => match parent.canonicalize() {
            Ok(parent) => Ok(parent.join(name)),
            Err(_) => Ok(absolute),
        },
        _ => Ok(absolute),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn meme_fichier_un_seul_document() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        let path = dir.path().join("src").join("lib.rs");
        fs::write(&path, "// lib").unwrap();

        let mut editor = Editor::new();
        let a = editor.open(&path).unwrap();
        let b = editor
            .open(
                dir.path()
                    .join("src")
                    .join(".")
                    .join("..")
                    .join("src/lib.rs"),
            )
            .unwrap();
        assert_eq!(a, b);
        assert_eq!(editor.document_count(), 1);
    }

    #[test]
    fn nouveau_fichier_ouvert_deux_fois() {
        let dir = tempfile::tempdir().unwrap();
        let mut editor = Editor::new();
        let a = editor.open(dir.path().join("nouveau.txt")).unwrap();
        let b = editor
            .open(dir.path().join(".").join("nouveau.txt"))
            .unwrap();
        assert_eq!(a, b);
    }

    #[cfg(unix)]
    #[test]
    fn lien_symbolique_meme_document() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("vrai.txt");
        let link = dir.path().join("lien.txt");
        fs::write(&real, "x").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut editor = Editor::new();
        assert_eq!(editor.open(&real).unwrap(), editor.open(&link).unwrap());
    }

    #[test]
    fn document_actif_et_fermeture() {
        let mut editor = Editor::new();
        assert!(editor.active_document().is_none());
        let a = editor.new_document();
        let b = editor.new_document();
        assert_eq!(editor.active_id(), Some(b));
        assert!(editor.set_active(a));
        assert_eq!(editor.active_id(), Some(a));
        assert!(editor.close(a).is_some());
        assert_eq!(editor.active_id(), Some(b));
        assert!(!editor.set_active(a), "identifiant fermé");
        assert!(editor.document(a).is_none());
        editor.close(b);
        assert_eq!(editor.active_id(), None);
        // Les identifiants ne sont jamais réutilisés.
        let c = editor.new_document();
        assert_ne!(c, a);
        assert_ne!(c, b);
    }

    #[test]
    fn erreur_d_ouverture_ne_cree_pas_de_document() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("binaire.bin");
        fs::write(&path, b"\0\0\0").unwrap();
        let mut editor = Editor::new();
        assert!(editor.open(&path).is_err());
        assert_eq!(editor.document_count(), 0);
    }

    #[test]
    fn commande_d_un_terminal() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("note.txt"), "x").unwrap();
        let mut editor = Editor::new();
        let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        editor
            .run_in(dir.path(), &args(&["file", "open", "note.txt"]))
            .unwrap();
        assert_eq!(editor.active_document().unwrap().display_name(), "note.txt");
        assert!(editor.base_dir().is_none(), "seulement pendant la commande");
        // Arguments avec espaces et guillemets : transmis tels quels.
        editor
            .run_in(dir.path(), &args(&["file", "save-as", "mon fichier'.txt"]))
            .unwrap();
        assert!(dir.path().join("mon fichier'.txt").exists());
        assert!(editor.run_in(dir.path(), &args(&["nope", "x"])).is_err());
    }

    #[test]
    fn aller_a_une_ligne() {
        let mut editor = Editor::new();
        editor.insert_document(Document::from_text("un\ndéjà vu\ntrois"));
        let head = |e: &Editor| e.active_document().unwrap().selections().primary().head;
        editor.goto(2, 3).unwrap();
        assert_eq!(
            head(&editor),
            6,
            "colonne en caractères : après « dé » (é : 2 octets)"
        );
        editor.goto(2, 99).unwrap();
        assert_eq!(head(&editor), 12, "fin de la ligne");
        editor.goto(99, 1).unwrap();
        assert_eq!(head(&editor), 13, "dernière ligne");
        editor.goto(0, 0).unwrap();
        assert_eq!(head(&editor), 0);
    }
}
