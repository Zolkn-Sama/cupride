//! Serveurs de langage (LSP) : un par langage et par racine de projet, partagé par toutes les
//! fenêtres.
//!
//! Le noyau ne bloque jamais sur un serveur : les messages partent tout de suite, et ce qui
//! revient est traité par [`crate::Editor::poll_lsp`], appelé quand l'application est
//! réveillée. Les documents ouverts sont annoncés aux serveurs après chaque commande
//! ([`crate::Editor::flush_events`]).

pub mod features;
pub mod servers;
pub mod sync;
pub mod uri;
pub mod workspace_edit;

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cupride_lsp::jsonrpc::codes;
use cupride_lsp::{Connection, Event, Message, RequestId, ResponseError};
use serde_json::{Value, json};

pub use cupride_lsp::Waker;

use crate::editor::DocumentId;
use crate::notifications::Level;
pub use servers::{ServerSpec, root_for, spec_for};

/// Plantages tolérés dans [`RESTART_WINDOW`] avant d'abandonner un serveur.
pub const MAX_RESTARTS: usize = 3;
/// Fenêtre de temps des plantages comptés.
pub const RESTART_WINDOW: Duration = Duration::from_secs(180);

/// Lance un serveur : programme de `spec`, dans le dossier racine, avec le réveil et le
/// journal du trafic. Remplaçable pour les tests.
pub type Launcher =
    Box<dyn FnMut(&ServerSpec, &Path, Waker, bool) -> io::Result<Connection> + Send>;

/// Un serveur : un langage, une racine.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServerKey {
    /// Langage (nom affiché).
    pub language: String,
    /// Racine du projet.
    pub root: PathBuf,
}

/// Encodage des colonnes négocié avec le serveur.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PositionEncoding {
    /// Octets UTF-8.
    Utf8,
    /// Unités UTF-16 : la valeur par défaut du protocole.
    #[default]
    Utf16,
}

/// État d'un serveur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerState {
    /// Lancé, en cours d'initialisation.
    Starting,
    /// Prêt.
    Running,
    /// Arrêt demandé.
    ShuttingDown,
    /// Arrêté, avec la raison (introuvable, trop de plantages, arrêté).
    Stopped(String),
}

impl std::fmt::Display for ServerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Starting => f.write_str("démarrage"),
            Self::Running => f.write_str("actif"),
            Self::ShuttingDown => f.write_str("arrêt en cours"),
            Self::Stopped(reason) => write!(f, "arrêté ({reason})"),
        }
    }
}

/// Ce qu'attend une requête envoyée : la réponse sera traitée selon lui.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Les requêtes des fonctions (diagnostics, complétion…) s'y ajoutent.
pub(crate) enum Pending {
    /// `shutdown`, à l'arrêt.
    Shutdown,
    /// Propositions de complétion pour le document, demande numéro `generation`.
    Completion {
        document: DocumentId,
        generation: u64,
    },
    /// Détails de la proposition `index` des propositions numéro `generation`.
    CompletionResolve { generation: u64, index: usize },
    /// Emplacements (définition, références…) du symbole `symbol`.
    Locations {
        kind: features::LocationKind,
        symbol: String,
        generation: u64,
    },
    /// Symboles du projet, demande numéro `generation`.
    WorkspaceSymbols { generation: u64 },
    /// Renommage du symbole `old` en `new`.
    Rename {
        old: String,
        new: String,
        generation: u64,
        apply: bool,
    },
    /// Actions de code proposées au curseur.
    CodeActions { generation: u64 },
    /// Action de code complétée (`codeAction/resolve`), à appliquer.
    CodeActionResolve,
    /// Commande exécutée par le serveur (`workspace/executeCommand`).
    ExecuteCommand,
    /// Mise en forme du document à la révision `revision` ; enregistré ensuite si `save`.
    Format {
        document: DocumentId,
        revision: u64,
        save: bool,
    },
    /// Aide à la signature au curseur, demande numéro `generation`.
    Signature {
        document: DocumentId,
        generation: u64,
    },
    /// Indices du document à la révision `revision`.
    InlayHints { document: DocumentId, revision: u64 },
    /// Informations de survol à la position `offset` du document.
    Hover {
        document: DocumentId,
        offset: usize,
        generation: u64,
        from_mouse: bool,
    },
}

/// Réponse à une requête, à traiter par l'éditeur.
#[derive(Debug)]
#[allow(dead_code)] // Lue par les fonctions (diagnostics, complétion…).
pub(crate) struct Answer {
    pub(crate) server: ServerKey,
    pub(crate) pending: Pending,
    pub(crate) result: Result<Value, ResponseError>,
}

/// Un serveur de langage.
pub(crate) struct Server {
    pub(crate) key: ServerKey,
    pub(crate) spec: ServerSpec,
    connection: Option<Connection>,
    pub(crate) state: ServerState,
    /// Capacités annoncées par le serveur.
    pub(crate) capabilities: Value,
    pub(crate) encoding: PositionEncoding,
    initialize: Option<RequestId>,
    /// Notifications en attente de la fin de l'initialisation.
    queued: Vec<(String, Value)>,
    /// Instants des derniers plantages.
    crashes: Vec<Instant>,
    pending: HashMap<RequestId, Pending>,
    /// Dernier message de progression (indexation…).
    pub(crate) progress: Option<String>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("key", &self.key)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl Server {
    fn pid(&self) -> Option<u32> {
        self.connection.as_ref().and_then(Connection::pid)
    }

    /// Synchronisation des documents voulue : 0 aucune, 1 texte complet, 2 incrémentale (avant
    /// la fin de l'initialisation : incrémentale).
    pub(crate) fn sync_kind(&self) -> u64 {
        if self.state == ServerState::Starting {
            return 2;
        }
        let sync = &self.capabilities["textDocumentSync"];
        sync.as_u64()
            .or_else(|| sync["change"].as_u64())
            .unwrap_or(0)
    }

    /// L'enregistrement doit-il envoyer le texte ?
    pub(crate) fn save_includes_text(&self) -> bool {
        self.capabilities["textDocumentSync"]["save"]["includeText"]
            .as_bool()
            .unwrap_or(false)
    }

    /// Envoie une notification, ou la garde jusqu'à la fin de l'initialisation.
    pub(crate) fn notify(&mut self, method: &str, params: Value) {
        match (&self.state, &self.connection) {
            (ServerState::Running, Some(connection)) => connection.notify(method, params),
            (ServerState::Starting, Some(_)) => self.queued.push((method.to_owned(), params)),
            _ => {}
        }
    }

    /// Envoie une requête, si le serveur est prêt ; sa réponse reviendra avec `pending`.
    #[allow(dead_code)] // Utilisée par les fonctions (complétion, navigation…).
    pub(crate) fn request(&mut self, method: &str, params: Value, pending: Pending) -> bool {
        match (&self.state, &mut self.connection) {
            (ServerState::Running, Some(connection)) => {
                let id = connection.request(method, params);
                self.pending.insert(id, pending);
                true
            }
            _ => false,
        }
    }
}

/// Document annoncé à un serveur.
#[derive(Debug, Clone)]
pub(crate) struct OpenDocument {
    pub(crate) server: ServerKey,
    pub(crate) uri: String,
    pub(crate) path: PathBuf,
    pub(crate) revision: u64,
    pub(crate) saves: u64,
}

/// Les serveurs de langage de l'éditeur.
pub struct Lsp {
    pub(crate) servers: BTreeMap<ServerKey, Server>,
    pub(crate) documents: HashMap<DocumentId, OpenDocument>,
    waker: Waker,
    launcher: Launcher,
    trace: bool,
    /// Messages pour l'utilisateur, relevés par l'éditeur.
    pub(crate) notices: Vec<(Level, String)>,
    /// Requêtes des serveurs à traiter par l'éditeur (`workspace/applyEdit`).
    pub(crate) requests: Vec<(ServerKey, RequestId, String, Value)>,
}

impl std::fmt::Debug for Lsp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lsp")
            .field("servers", &self.servers)
            .finish_non_exhaustive()
    }
}

impl Default for Lsp {
    fn default() -> Self {
        Self {
            servers: BTreeMap::new(),
            documents: HashMap::new(),
            waker: Waker::none(),
            launcher: Box::new(|spec, root, waker, trace| {
                Connection::spawn(
                    &spec.language,
                    &spec.command,
                    &spec.args,
                    root,
                    waker,
                    trace,
                )
            }),
            trace: false,
            notices: Vec::new(),
            requests: Vec::new(),
        }
    }
}

/// Capacités de CuprIDE annoncées aux serveurs.
fn client_capabilities() -> Value {
    let markup = json!(["markdown", "plaintext"]);
    json!({
        "general": { "positionEncodings": ["utf-8", "utf-16"] },
        "window": { "workDoneProgress": true, "showMessage": {} },
        "workspace": {
            "applyEdit": true,
            "workspaceEdit": { "documentChanges": true },
            "configuration": true,
            "workspaceFolders": true,
            "symbol": {},
        },
        "textDocument": {
            "synchronization": { "didSave": true, "dynamicRegistration": false },
            "publishDiagnostics": { "relatedInformation": true, "versionSupport": true },
            "completion": {
                "contextSupport": true,
                "completionItem": {
                    "snippetSupport": true,
                    "documentationFormat": markup,
                    "resolveSupport": { "properties": ["documentation", "detail"] },
                },
            },
            "hover": { "contentFormat": markup },
            "signatureHelp": {
                "signatureInformation": {
                    "documentationFormat": markup,
                    "parameterInformation": { "labelOffsetSupport": true },
                },
            },
            "definition": {},
            "declaration": {},
            "implementation": {},
            "references": {},
            "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
            "formatting": {},
            "rangeFormatting": {},
            "rename": { "prepareSupport": true },
            "codeAction": {
                "codeActionLiteralSupport": {
                    "codeActionKind": {
                        "valueSet": ["", "quickfix", "refactor", "refactor.extract",
                            "refactor.inline", "refactor.rewrite", "source",
                            "source.organizeImports"],
                    },
                },
            },
            "inlayHint": {},
        },
    })
}

impl Lsp {
    /// Fonction de réveil de l'application, appelée à chaque message d'un serveur.
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = waker;
    }

    /// Remplace la façon de lancer les serveurs (tests).
    pub fn set_launcher(&mut self, launcher: Launcher) {
        self.launcher = launcher;
    }

    /// Répond à la requête `id` du serveur `key`.
    pub(crate) fn respond(
        &self,
        key: &ServerKey,
        id: RequestId,
        result: Result<Value, ResponseError>,
    ) {
        if let Some(connection) = self.servers.get(key).and_then(|s| s.connection.as_ref()) {
            connection.respond(id, result);
        }
    }

    /// Active ou coupe le journal du trafic, y compris pour les serveurs déjà lancés.
    pub fn set_trace(&mut self, trace: bool) {
        self.trace = trace;
        for server in self.servers.values() {
            if let Some(connection) = &server.connection {
                connection.set_trace(trace);
            }
        }
    }

    /// Journal du trafic activé.
    pub fn trace(&self) -> bool {
        self.trace
    }

    /// Serveur `key`, lancé s'il ne l'est pas encore (sauf s'il est arrêté pour de bon).
    pub(crate) fn ensure(&mut self, key: &ServerKey, spec: &ServerSpec) -> &mut Server {
        if !self.servers.contains_key(key) {
            let server = Server {
                key: key.clone(),
                spec: spec.clone(),
                connection: None,
                state: ServerState::Starting,
                capabilities: Value::Null,
                encoding: PositionEncoding::default(),
                initialize: None,
                queued: Vec::new(),
                crashes: Vec::new(),
                pending: HashMap::new(),
                progress: None,
            };
            self.servers.insert(key.clone(), server);
            self.start(key);
        }
        self.servers
            .get_mut(key)
            .expect("serveur inséré juste avant")
    }

    /// Lance le processus du serveur `key` et l'initialise.
    fn start(&mut self, key: &ServerKey) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        server.state = ServerState::Starting;
        server.queued.clear();
        server.pending.clear();
        server.progress = None;
        match (self.launcher)(&server.spec, &key.root, self.waker.clone(), self.trace) {
            Ok(mut connection) => {
                let root_uri = uri::path_to_uri(&key.root);
                let name = key
                    .root
                    .file_name()
                    .map_or_else(|| key.root.to_string_lossy(), |n| n.to_string_lossy())
                    .into_owned();
                let id = connection.request(
                    "initialize",
                    json!({
                        "processId": std::process::id(),
                        "clientInfo": { "name": "CuprIDE", "version": env!("CARGO_PKG_VERSION") },
                        "locale": "fr",
                        "rootUri": root_uri,
                        "rootPath": key.root,
                        "workspaceFolders": [{ "uri": root_uri, "name": name }],
                        "capabilities": client_capabilities(),
                    }),
                );
                server.initialize = Some(id);
                server.connection = Some(connection);
                tracing::info!(langage = key.language, racine = %key.root.display(), "serveur de langage lancé");
            }
            Err(error) => {
                let message = if error.kind() == io::ErrorKind::NotFound {
                    let mut message = format!(
                        "serveur de langage « {} » introuvable pour {}",
                        server.spec.command, key.language
                    );
                    if let Some(install) = &server.spec.install {
                        message.push_str(&format!(" : {install}"));
                    }
                    message.push_str(&format!(
                        " (ou réglez [languages.{}] lsp_command, ou lsp = false)",
                        key.language
                    ));
                    server.state = ServerState::Stopped("introuvable".to_owned());
                    message
                } else {
                    server.state = ServerState::Stopped(error.to_string());
                    format!(
                        "serveur de langage « {} » impossible à lancer : {error}",
                        server.spec.command
                    )
                };
                self.notices.push((Level::Error, message));
            }
        }
    }

    /// Relance le serveur `key` (commande `lsp restart`) : ses documents lui seront annoncés de
    /// nouveau.
    pub(crate) fn restart(&mut self, key: &ServerKey) {
        if let Some(server) = self.servers.get_mut(key) {
            stop_gracefully(server);
            server.crashes.clear();
        }
        self.forget_documents(key);
        self.start(key);
    }

    /// Les documents annoncés au serveur `key` sont oubliés : ils lui seront réannoncés.
    fn forget_documents(&mut self, key: &ServerKey) {
        self.documents.retain(|_, open| &open.server != key);
    }

    /// Traite les messages reçus de tous les serveurs. Renvoie les réponses aux requêtes de
    /// l'éditeur, et les notifications des serveurs (diagnostics…).
    pub(crate) fn poll(&mut self) -> (Vec<Answer>, Vec<(ServerKey, String, Value)>) {
        let mut answers = Vec::new();
        let mut notifications = Vec::new();
        self.requests.clear();
        let keys: Vec<ServerKey> = self.servers.keys().cloned().collect();
        for key in keys {
            let events = match self.servers.get(&key).and_then(|s| s.connection.as_ref()) {
                Some(connection) => connection.poll(),
                None => continue,
            };
            for event in events {
                match event {
                    Event::Message(message) => {
                        self.handle(&key, message, &mut answers, &mut notifications);
                    }
                    Event::Closed { stderr } => self.closed(&key, &stderr),
                }
            }
        }
        (answers, notifications)
    }

    fn handle(
        &mut self,
        key: &ServerKey,
        message: Message,
        answers: &mut Vec<Answer>,
        notifications: &mut Vec<(ServerKey, String, Value)>,
    ) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        match message {
            Message::Response { id, result } => {
                if server.initialize.as_ref() == Some(&id) {
                    server.initialize = None;
                    match result {
                        Ok(value) => initialized(server, value),
                        Err(error) => {
                            server.state =
                                ServerState::Stopped(format!("initialisation : {error}"));
                            self.notices.push((
                                Level::Error,
                                format!(
                                    "serveur de langage {} : initialisation refusée : {error}",
                                    key.language
                                ),
                            ));
                        }
                    }
                } else if let Some(pending) = server.pending.remove(&id) {
                    answers.push(Answer {
                        server: key.clone(),
                        pending,
                        result,
                    });
                }
            }
            Message::Notification { method, params } => match method.as_str() {
                "window/showMessage" => {
                    let level = match params["type"].as_i64() {
                        Some(1) => Level::Error,
                        Some(2) => Level::Warning,
                        _ => Level::Info,
                    };
                    let text = params["message"].as_str().unwrap_or_default();
                    self.notices
                        .push((level, format!("{} : {text}", key.language)));
                }
                "window/logMessage" => {
                    tracing::debug!(
                        serveur = key.language,
                        "{}",
                        params["message"].as_str().unwrap_or_default()
                    );
                }
                "$/progress" => {
                    let value = &params["value"];
                    server.progress = match value["kind"].as_str() {
                        Some("end") => None,
                        _ => {
                            let title = value["title"].as_str().map(ToOwned::to_owned);
                            let message = value["message"].as_str().map(ToOwned::to_owned);
                            match (title, message, server.progress.take()) {
                                (Some(t), Some(m), _) => Some(format!("{t} : {m}")),
                                (Some(t), None, _) => Some(t),
                                (None, Some(m), _) => Some(m),
                                (None, None, previous) => previous,
                            }
                        }
                    };
                }
                _ => notifications.push((key.clone(), method, params)),
            },
            Message::Request { id, method, params } => {
                let Some(connection) = &server.connection else {
                    return;
                };
                // Modifications demandées par le serveur : appliquées par l'éditeur, qui répond.
                if method == "workspace/applyEdit" {
                    self.requests.push((key.clone(), id, method, params));
                    return;
                }
                let result = match method.as_str() {
                    // Pas de réglages propres à CuprIDE : chaque élément demandé vaut null.
                    "workspace/configuration" => {
                        let count = params["items"].as_array().map_or(0, Vec::len);
                        Ok(Value::Array(vec![Value::Null; count]))
                    }
                    "client/registerCapability"
                    | "client/unregisterCapability"
                    | "window/workDoneProgress/create"
                    | "window/showMessageRequest" => Ok(Value::Null),
                    "workspace/workspaceFolders" => Ok(json!([{
                        "uri": uri::path_to_uri(&key.root),
                        "name": key.root.file_name().map(|n| n.to_string_lossy().into_owned()),
                    }])),
                    _ => Err(ResponseError {
                        code: codes::METHOD_NOT_FOUND,
                        message: format!("méthode non prise en charge : {method}"),
                        data: None,
                    }),
                };
                connection.respond(id, result);
            }
        }
    }

    /// Le flux du serveur `key` s'est fermé : arrêt voulu, ou plantage (relancé quelques fois).
    fn closed(&mut self, key: &ServerKey, stderr: &str) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let status = server
            .connection
            .as_mut()
            .and_then(Connection::exit_status)
            .map(|s| s.to_string());
        server.connection = None;
        server.progress = None;
        if matches!(
            server.state,
            ServerState::ShuttingDown | ServerState::Stopped(_)
        ) {
            server.state = ServerState::Stopped("arrêté".to_owned());
            return;
        }
        let now = Instant::now();
        server
            .crashes
            .retain(|t| now.duration_since(*t) < RESTART_WINDOW);
        server.crashes.push(now);
        let reason = status.unwrap_or_else(|| "flux fermé".to_owned());
        let last = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or_default();
        let detail = if last.is_empty() {
            reason
        } else {
            format!("{reason} — {last}")
        };
        tracing::warn!(
            langage = key.language,
            détail = detail,
            sortie = stderr,
            "serveur de langage arrêté"
        );
        if server.crashes.len() > MAX_RESTARTS {
            server.state = ServerState::Stopped("plantages répétés".to_owned());
            self.notices.push((
                Level::Error,
                format!(
                    "serveur de langage {} arrêté après {} plantages ({detail}) : lsp restart pour le relancer",
                    key.language,
                    server.crashes.len()
                ),
            ));
            self.forget_documents(key);
            return;
        }
        self.notices.push((
            Level::Warning,
            format!(
                "serveur de langage {} planté ({detail}) : relancé",
                key.language
            ),
        ));
        self.forget_documents(key);
        self.start(key);
    }

    /// Arrête proprement tous les serveurs (`shutdown`, puis `exit`), en attendant au plus
    /// `timeout` en tout ; ceux qui ne répondent pas sont arrêtés de force.
    pub fn shutdown(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut waiting = Vec::new();
        for server in self.servers.values_mut() {
            if let (ServerState::Running | ServerState::Starting, Some(connection)) =
                (&server.state, &mut server.connection)
            {
                let id = connection.request("shutdown", Value::Null);
                server.state = ServerState::ShuttingDown;
                waiting.push((server.key.clone(), id));
            }
        }
        for (key, id) in waiting {
            let Some(server) = self.servers.get_mut(&key) else {
                continue;
            };
            let Some(connection) = &mut server.connection else {
                continue;
            };
            // Réponse à `shutdown`, puis `exit`, puis fermeture.
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                match connection.wait(left) {
                    Some(Event::Message(Message::Response { id: answered, .. }))
                        if answered == id =>
                    {
                        connection.notify("exit", Value::Null);
                    }
                    Some(Event::Closed { .. }) | None => break,
                    Some(_) => {}
                }
            }
            connection.kill();
            server.connection = None;
            server.state = ServerState::Stopped("arrêté".to_owned());
        }
        self.documents.clear();
    }

    /// État des serveurs, une ligne par serveur.
    pub fn status(&self) -> Vec<String> {
        self.servers
            .values()
            .map(|server| {
                let mut line = format!(
                    "{} — {} : {} ({}",
                    server.key.language,
                    server.key.root.display(),
                    server.state,
                    server.spec.command
                );
                if let Some(pid) = server.pid() {
                    line.push_str(&format!(", pid {pid}"));
                }
                if server.state == ServerState::Running {
                    line.push_str(match server.encoding {
                        PositionEncoding::Utf8 => ", UTF-8",
                        PositionEncoding::Utf16 => ", UTF-16",
                    });
                }
                let documents = self
                    .documents
                    .values()
                    .filter(|d| d.server == server.key)
                    .count();
                line.push_str(&format!(
                    ", {documents} document{})",
                    if documents > 1 { "s" } else { "" }
                ));
                if let Some(progress) = &server.progress {
                    line.push_str(&format!(" — {progress}"));
                }
                line
            })
            .collect()
    }
}

/// Le serveur a répondu à `initialize` : il est prêt.
fn initialized(server: &mut Server, result: Value) {
    server.capabilities = result["capabilities"].clone();
    server.encoding = match server.capabilities["positionEncoding"].as_str() {
        Some("utf-8") => PositionEncoding::Utf8,
        _ => PositionEncoding::Utf16,
    };
    server.state = ServerState::Running;
    if let Some(connection) = &server.connection {
        connection.notify("initialized", json!({}));
        for (method, params) in server.queued.drain(..) {
            connection.notify(&method, params);
        }
    }
}

/// Demande l'arrêt du serveur sans attendre : `shutdown`, `exit`, puis le processus est arrêté
/// s'il est encore là.
fn stop_gracefully(server: &mut Server) {
    if let Some(mut connection) = server.connection.take() {
        if server.state == ServerState::Running {
            connection.request("shutdown", Value::Null);
            connection.notify("exit", Value::Null);
            // Laisse un instant au serveur pour se terminer de lui-même.
            let _ = connection.wait(Duration::from_millis(200));
        }
        connection.kill();
    }
    server.state = ServerState::Stopped("arrêté".to_owned());
}

#[cfg(test)]
pub(crate) mod testing;
