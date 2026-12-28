//! Session de débogage : le dialogue avec un adaptateur, de l'initialisation à la fin du
//! programme.
//!
//! Déroulé : `initialize`, puis `launch` ou `attach` ; quand l'adaptateur annonce
//! `initialized`, les points d'arrêt lui sont donnés, puis `configurationDone`. À chaque arrêt
//! (`stopped`), la pile du thread arrêté est demandée, puis les portées du cadre choisi et leurs
//! variables. La session ne bloque jamais : les réponses sont traitées par
//! [`Session::poll`], qui renvoie ce qui a changé.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::connection::{Connection, Event};
use crate::protocol::Message;

/// Cadres de pile demandés à chaque arrêt.
const STACK_LEVELS: u64 = 100;

/// Lancement ou rattachement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartKind {
    /// Lancer le programme sous le débogueur.
    Launch,
    /// Se rattacher à un processus qui tourne.
    Attach,
}

impl StartKind {
    /// Commande DAP.
    pub fn command(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Attach => "attach",
        }
    }
}

/// Comment démarrer la session.
#[derive(Debug, Clone, PartialEq)]
pub struct StartOptions {
    /// Identifiant de l'adaptateur (`adapterID` d'`initialize`).
    pub adapter_id: String,
    /// Lancement ou rattachement.
    pub kind: StartKind,
    /// Arguments de `launch` ou `attach`, propres à l'adaptateur.
    pub arguments: Value,
}

/// Point d'arrêt demandé dans un fichier.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceBreakpoint {
    /// Ligne, à partir de 1.
    pub line: usize,
    /// Condition : le programme ne s'arrête que si elle est vraie.
    pub condition: Option<String>,
    /// Compteur : le programme ne s'arrête qu'au passage indiqué (`3`, `>= 10`… selon
    /// l'adaptateur).
    pub hit_condition: Option<String>,
    /// Point de journalisation : le message est écrit, sans arrêt (`{expression}` remplacé).
    pub log_message: Option<String>,
}

/// État d'un point d'arrêt d'après l'adaptateur.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BreakpointStatus {
    /// Identifiant donné par l'adaptateur.
    pub id: Option<i64>,
    /// Le point d'arrêt est posé (code trouvé à cette ligne).
    pub verified: bool,
    /// Ligne effective, à partir de 1 (l'adaptateur a pu le déplacer).
    pub line: Option<usize>,
    /// Explication, s'il n'est pas posé.
    pub message: Option<String>,
}

/// Thread du programme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    /// Identifiant.
    pub id: i64,
    /// Nom.
    pub name: String,
}

/// Cadre de la pile d'appels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Identifiant.
    pub id: i64,
    /// Fonction.
    pub name: String,
    /// Fichier source, s'il est sur le disque.
    pub path: Option<PathBuf>,
    /// Nom de la source (sans fichier : code désassemblé…).
    pub source: Option<String>,
    /// Ligne, à partir de 1 (0 : inconnue).
    pub line: usize,
    /// Colonne, à partir de 1.
    pub column: usize,
}

/// Portée de variables d'un cadre (locales, arguments, registres…).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// Nom.
    pub name: String,
    /// Référence de ses variables.
    pub reference: i64,
    /// Coûteuse à lire : ses variables ne sont demandées qu'à l'ouverture.
    pub expensive: bool,
}

/// Variable, ou résultat d'une évaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    /// Nom (ou expression évaluée).
    pub name: String,
    /// Valeur affichée.
    pub value: String,
    /// Type, si l'adaptateur le donne.
    pub type_name: Option<String>,
    /// Référence de ses enfants : 0 s'il n'en a pas.
    pub reference: i64,
}

/// Arrêt du programme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    /// Raison (`breakpoint`, `step`, `pause`, `exception`, `entry`…).
    pub reason: String,
    /// Explication.
    pub description: Option<String>,
    /// Détail (texte de l'exception…).
    pub text: Option<String>,
    /// Thread arrêté.
    pub thread: Option<i64>,
}

/// État de la session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// `initialize`, puis lancement et configuration.
    Starting,
    /// Le programme tourne.
    Running,
    /// Le programme est arrêté.
    Stopped,
    /// Terminée.
    Terminated,
}

/// Ce qui a changé, à refléter dans l'IDE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// Configuration finie : le programme démarre.
    Ready,
    /// Le programme est arrêté, et le cadre en haut de la pile connu.
    Stopped,
    /// Le programme repart.
    Continued,
    /// Sortie du programme ou de l'adaptateur.
    Output {
        /// `stdout`, `stderr`, `console`, `important`…
        category: String,
        /// Texte.
        text: String,
    },
    /// L'état des points d'arrêt a changé.
    Breakpoints,
    /// Pile, portées ou variables mises à jour.
    Variables,
    /// Résultat de l'évaluation numéro `token`.
    Evaluated {
        /// Numéro donné par [`Session::evaluate`].
        token: u64,
    },
    /// Le programme s'est terminé, avec ce code.
    Exited {
        /// Code de sortie.
        code: i64,
    },
    /// La session est finie ; `reason` : explication si elle s'est mal finie.
    Terminated {
        /// Explication (adaptateur arrêté brutalement…).
        reason: Option<String>,
    },
    /// Une requête a échoué.
    Failed {
        /// Commande.
        command: String,
        /// Message de l'adaptateur.
        message: String,
    },
}

/// Ce qu'attend une requête envoyée.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Initialize,
    Start,
    SetBreakpoints(PathBuf),
    ConfigurationDone,
    Threads,
    StackTrace { thread: i64 },
    Scopes { frame: i64 },
    Variables { reference: i64 },
    Evaluate { token: u64, expression: String },
    Disconnect,
    Other,
}

/// Session de débogage.
#[derive(Debug)]
pub struct Session {
    connection: Connection,
    options: StartOptions,
    state: State,
    capabilities: Value,
    /// L'adaptateur a annoncé `initialized` : les points d'arrêt lui sont envoyés au fil des
    /// changements.
    configured: bool,
    disconnecting: bool,
    pending: HashMap<i64, Pending>,
    breakpoints: BTreeMap<PathBuf, Vec<SourceBreakpoint>>,
    statuses: BTreeMap<PathBuf, Vec<BreakpointStatus>>,
    threads: Vec<Thread>,
    stop: Option<Stop>,
    thread: Option<i64>,
    frames: Vec<Frame>,
    frame: Option<i64>,
    scopes: Vec<Scope>,
    variables: HashMap<i64, Vec<Variable>>,
    evaluations: HashMap<u64, Result<Variable, String>>,
    next_token: u64,
    exit_code: Option<i64>,
    events: Vec<SessionEvent>,
}

/// Texte d'un champ JSON.
fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

fn int(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64)
}

fn variable(value: &Value) -> Variable {
    Variable {
        name: text(value, "name").unwrap_or_default(),
        value: text(value, "value").unwrap_or_default(),
        type_name: text(value, "type").filter(|t| !t.is_empty()),
        reference: int(value, "variablesReference").unwrap_or_default(),
    }
}

fn status(value: &Value) -> BreakpointStatus {
    BreakpointStatus {
        id: int(value, "id"),
        verified: value
            .get("verified")
            .and_then(Value::as_bool)
            .unwrap_or_default(),
        line: int(value, "line").and_then(|l| usize::try_from(l).ok()),
        message: text(value, "message"),
    }
}

impl Session {
    /// Démarre une session sur `connection` : `initialize` part tout de suite. `breakpoints` :
    /// les points d'arrêt à poser dès la configuration.
    pub fn start(
        mut connection: Connection,
        options: StartOptions,
        breakpoints: BTreeMap<PathBuf, Vec<SourceBreakpoint>>,
    ) -> Self {
        let seq = connection.request(
            "initialize",
            json!({
                "clientID": "cupride",
                "clientName": "CuprIDE",
                "adapterID": options.adapter_id,
                "locale": "fr",
                "linesStartAt1": true,
                "columnsStartAt1": true,
                "pathFormat": "path",
                "supportsVariableType": true,
                "supportsVariablePaging": false,
                "supportsRunInTerminalRequest": false,
                "supportsProgressReporting": false,
            }),
        );
        let mut pending = HashMap::new();
        pending.insert(seq, Pending::Initialize);
        Self {
            connection,
            options,
            state: State::Starting,
            capabilities: Value::Null,
            configured: false,
            disconnecting: false,
            pending,
            breakpoints,
            statuses: BTreeMap::new(),
            threads: Vec::new(),
            stop: None,
            thread: None,
            frames: Vec::new(),
            frame: None,
            scopes: Vec::new(),
            variables: HashMap::new(),
            evaluations: HashMap::new(),
            next_token: 1,
            exit_code: None,
            events: Vec::new(),
        }
    }

    /// Nom de l'adaptateur.
    pub fn name(&self) -> &str {
        self.connection.name()
    }

    /// Lancement ou rattachement.
    pub fn kind(&self) -> StartKind {
        self.options.kind
    }

    /// État.
    pub fn state(&self) -> State {
        self.state
    }

    /// Capacité `name` de l'adaptateur (`supportsConditionalBreakpoints`…).
    pub fn supports(&self, name: &str) -> bool {
        self.capabilities
            .get(name)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Arrêt en cours.
    pub fn stop(&self) -> Option<&Stop> {
        self.stop.as_ref()
    }

    /// Threads connus.
    pub fn threads(&self) -> &[Thread] {
        &self.threads
    }

    /// Thread suivi (l'arrêté, sinon le premier).
    pub fn thread(&self) -> Option<i64> {
        self.thread.or_else(|| self.threads.first().map(|t| t.id))
    }

    /// Pile d'appels du thread arrêté.
    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    /// Cadre choisi.
    pub fn frame(&self) -> Option<&Frame> {
        let id = self.frame?;
        self.frames.iter().find(|f| f.id == id)
    }

    /// Portées du cadre choisi.
    pub fn scopes(&self) -> &[Scope] {
        &self.scopes
    }

    /// Variables de la référence `reference`, si elles sont arrivées.
    pub fn variables(&self, reference: i64) -> Option<&[Variable]> {
        self.variables.get(&reference).map(Vec::as_slice)
    }

    /// Résultat de l'évaluation numéro `token`, s'il est arrivé.
    pub fn evaluation(&self, token: u64) -> Option<&Result<Variable, String>> {
        self.evaluations.get(&token)
    }

    /// État des points d'arrêt du fichier `path`, dans l'ordre où ils ont été donnés.
    pub fn breakpoint_statuses(&self, path: &Path) -> &[BreakpointStatus] {
        self.statuses.get(path).map_or(&[], Vec::as_slice)
    }

    /// Code de sortie du programme, s'il s'est terminé.
    pub fn exit_code(&self) -> Option<i64> {
        self.exit_code
    }

    fn request(&mut self, command: &str, arguments: Value, pending: Pending) -> i64 {
        let seq = self.connection.request(command, arguments);
        self.pending.insert(seq, pending);
        seq
    }

    /// Change les points d'arrêt du fichier `path` (liste vide : tous retirés).
    pub fn set_breakpoints(&mut self, path: &Path, breakpoints: Vec<SourceBreakpoint>) {
        if breakpoints.is_empty() {
            self.breakpoints.remove(path);
        } else {
            self.breakpoints
                .insert(path.to_path_buf(), breakpoints.clone());
        }
        if self.configured && self.state != State::Terminated {
            self.send_breakpoints(path, &breakpoints);
        }
    }

    fn send_breakpoints(&mut self, path: &Path, breakpoints: &[SourceBreakpoint]) {
        let list: Vec<Value> = breakpoints
            .iter()
            .map(|b| {
                let mut value = json!({ "line": b.line });
                if let Some(condition) = &b.condition {
                    value["condition"] = json!(condition);
                }
                if let Some(hit) = &b.hit_condition {
                    value["hitCondition"] = json!(hit);
                }
                if let Some(message) = &b.log_message {
                    value["logMessage"] = json!(message);
                }
                value
            })
            .collect();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.request(
            "setBreakpoints",
            json!({
                "source": { "name": name, "path": path },
                "breakpoints": list,
                "lines": breakpoints.iter().map(|b| b.line).collect::<Vec<_>>(),
                "sourceModified": false,
            }),
            Pending::SetBreakpoints(path.to_path_buf()),
        );
    }

    /// Le programme repart : arrêt, pile et variables oubliés.
    fn resumed(&mut self) {
        if self.state == State::Stopped {
            self.state = State::Running;
        }
        self.stop = None;
        self.frames.clear();
        self.frame = None;
        self.scopes.clear();
        self.variables.clear();
        self.events.push(SessionEvent::Continued);
    }

    fn step(&mut self, command: &str) -> bool {
        let Some(thread) = self.thread() else {
            return false;
        };
        if self.state != State::Stopped {
            return false;
        }
        self.request(command, json!({ "threadId": thread }), Pending::Other);
        self.resumed();
        true
    }

    /// Continue jusqu'au prochain arrêt. `false` si le programme n'est pas arrêté.
    pub fn resume(&mut self) -> bool {
        self.step("continue")
    }

    /// Passe à la ligne suivante, sans entrer dans les appels.
    pub fn step_over(&mut self) -> bool {
        self.step("next")
    }

    /// Entre dans l'appel de la ligne.
    pub fn step_in(&mut self) -> bool {
        self.step("stepIn")
    }

    /// Sort de la fonction en cours.
    pub fn step_out(&mut self) -> bool {
        self.step("stepOut")
    }

    /// Met le programme en pause. `false` s'il ne tourne pas.
    pub fn pause(&mut self) -> bool {
        if self.state != State::Running {
            return false;
        }
        let thread = self.thread().unwrap_or(0);
        self.request("pause", json!({ "threadId": thread }), Pending::Other);
        true
    }

    /// Relance la session par l'adaptateur, s'il sait le faire (`supportsRestartRequest`).
    /// `false` sinon : c'est à l'IDE d'arrêter puis de relancer.
    pub fn restart(&mut self) -> bool {
        if !self.supports("supportsRestartRequest") || self.state == State::Terminated {
            return false;
        }
        let arguments = json!({ "arguments": self.options.arguments });
        self.request("restart", arguments, Pending::Other);
        self.resumed();
        true
    }

    /// Termine la session : le programme lancé est arrêté, celui auquel on s'est rattaché
    /// continue sans le débogueur.
    pub fn disconnect(&mut self) {
        if self.disconnecting || self.state == State::Terminated {
            return;
        }
        self.disconnecting = true;
        let terminate = self.options.kind == StartKind::Launch;
        self.request(
            "disconnect",
            json!({ "restart": false, "terminateDebuggee": terminate }),
            Pending::Disconnect,
        );
    }

    /// Arrête l'adaptateur de force (il ne répond plus).
    pub fn kill(&mut self) {
        self.connection.kill();
    }

    /// Choisit le cadre `id` de la pile : ses portées et variables sont demandées.
    pub fn select_frame(&mut self, id: i64) {
        if !self.frames.iter().any(|f| f.id == id) {
            return;
        }
        self.frame = Some(id);
        self.scopes.clear();
        self.variables.clear();
        self.request(
            "scopes",
            json!({ "frameId": id }),
            Pending::Scopes { frame: id },
        );
    }

    /// Demande les variables de la référence `reference` (enfants d'une variable, portée
    /// coûteuse), si elles ne sont pas déjà là.
    pub fn expand(&mut self, reference: i64) {
        let asked = self
            .pending
            .values()
            .any(|p| *p == Pending::Variables { reference });
        if reference <= 0 || self.variables.contains_key(&reference) || asked {
            return;
        }
        self.request(
            "variables",
            json!({ "variablesReference": reference }),
            Pending::Variables { reference },
        );
    }

    /// Évalue `expression` dans le cadre choisi ; `context` : `repl` (console), `watch`
    /// (expressions surveillées), `hover` (survol). Le résultat arrivera en
    /// [`SessionEvent::Evaluated`] avec le numéro renvoyé.
    pub fn evaluate(&mut self, expression: &str, context: &str) -> u64 {
        let token = self.next_token;
        self.next_token += 1;
        let mut arguments = json!({ "expression": expression, "context": context });
        if let Some(frame) = self.frame {
            arguments["frameId"] = json!(frame);
        }
        self.request(
            "evaluate",
            arguments,
            Pending::Evaluate {
                token,
                expression: expression.to_owned(),
            },
        );
        token
    }

    /// Traite ce qui est arrivé de l'adaptateur ; renvoie ce qui a changé.
    pub fn poll(&mut self) -> Vec<SessionEvent> {
        for event in self.connection.poll() {
            match event {
                Event::Message(message) => self.handle(message),
                Event::Closed { stderr } => {
                    if self.state != State::Terminated {
                        self.state = State::Terminated;
                        let reason = (!self.disconnecting).then(|| {
                            if stderr.trim().is_empty() {
                                "l'adaptateur s'est arrêté".to_owned()
                            } else {
                                format!("l'adaptateur s'est arrêté : {}", stderr.trim())
                            }
                        });
                        self.events.push(SessionEvent::Terminated { reason });
                    }
                }
            }
        }
        std::mem::take(&mut self.events)
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Response {
                request_seq,
                command,
                success,
                message,
                body,
                ..
            } => {
                let pending = self.pending.remove(&request_seq).unwrap_or(Pending::Other);
                if success {
                    self.answer(pending, body);
                } else {
                    let message = message.unwrap_or_else(|| "échec".to_owned());
                    let message = body
                        .pointer("/error/format")
                        .and_then(Value::as_str)
                        .map_or(message, ToOwned::to_owned);
                    match pending {
                        Pending::Evaluate { token, .. } => {
                            self.evaluations.insert(token, Err(message));
                            self.events.push(SessionEvent::Evaluated { token });
                        }
                        // L'adaptateur s'arrête de toute façon.
                        Pending::Disconnect => {}
                        _ => self.events.push(SessionEvent::Failed { command, message }),
                    }
                }
            }
            Message::Event { event, body, .. } => self.event(&event, body),
            Message::Request { seq, command, .. } => {
                // `runInTerminal`, `startDebugging` : non pris en charge (annoncé à
                // l'initialisation).
                self.connection.respond(
                    seq,
                    &command,
                    Err(format!("{command} : non pris en charge")),
                );
            }
        }
    }

    fn answer(&mut self, pending: Pending, body: Value) {
        match pending {
            Pending::Initialize => {
                self.capabilities = body;
                let command = self.options.kind.command();
                let arguments = self.options.arguments.clone();
                self.request(command, arguments, Pending::Start);
            }
            Pending::Start | Pending::ConfigurationDone | Pending::Other => {}
            Pending::Disconnect => {
                self.state = State::Terminated;
                self.events.push(SessionEvent::Terminated { reason: None });
            }
            Pending::SetBreakpoints(path) => {
                let statuses = body
                    .get("breakpoints")
                    .and_then(Value::as_array)
                    .map(|list| list.iter().map(status).collect())
                    .unwrap_or_default();
                self.statuses.insert(path, statuses);
                self.events.push(SessionEvent::Breakpoints);
            }
            Pending::Threads => {
                self.threads = body
                    .get("threads")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .map(|t| Thread {
                                id: int(t, "id").unwrap_or_default(),
                                name: text(t, "name").unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if self.state == State::Stopped && self.frames.is_empty() {
                    let pending_stack = self
                        .pending
                        .values()
                        .any(|p| matches!(p, Pending::StackTrace { .. }));
                    if let (Some(thread), false) = (self.thread(), pending_stack) {
                        self.thread = Some(thread);
                        self.stack_trace(thread);
                    }
                }
                self.events.push(SessionEvent::Variables);
            }
            Pending::StackTrace { thread } => {
                if self.state != State::Stopped || self.thread != Some(thread) {
                    return;
                }
                self.frames = body
                    .get("stackFrames")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .map(|f| {
                                let source = f.get("source").cloned().unwrap_or(Value::Null);
                                Frame {
                                    id: int(f, "id").unwrap_or_default(),
                                    name: text(f, "name").unwrap_or_default(),
                                    // Chemin réel (liens résolus), comme celui des documents ouverts.
                                    path: text(&source, "path").map(|p| {
                                        std::fs::canonicalize(&p)
                                            .unwrap_or_else(|_| PathBuf::from(p))
                                    }),
                                    source: text(&source, "name"),
                                    line: int(f, "line")
                                        .and_then(|l| usize::try_from(l).ok())
                                        .unwrap_or_default(),
                                    column: int(f, "column")
                                        .and_then(|c| usize::try_from(c).ok())
                                        .unwrap_or(1),
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                // Le premier cadre qui a une source, sinon le premier.
                let top = self
                    .frames
                    .iter()
                    .find(|f| f.path.is_some() && f.line > 0)
                    .or(self.frames.first())
                    .map(|f| f.id);
                if let Some(top) = top {
                    self.select_frame(top);
                }
                self.events.push(SessionEvent::Stopped);
            }
            Pending::Scopes { frame } => {
                if self.frame != Some(frame) {
                    return;
                }
                self.scopes = body
                    .get("scopes")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .map(|s| Scope {
                                name: text(s, "name").unwrap_or_default(),
                                reference: int(s, "variablesReference").unwrap_or_default(),
                                expensive: s
                                    .get("expensive")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let cheap: Vec<i64> = self
                    .scopes
                    .iter()
                    .filter(|s| !s.expensive)
                    .map(|s| s.reference)
                    .collect();
                for reference in cheap {
                    self.expand(reference);
                }
                self.events.push(SessionEvent::Variables);
            }
            Pending::Variables { reference } => {
                if self.state != State::Stopped {
                    return;
                }
                let list = body
                    .get("variables")
                    .and_then(Value::as_array)
                    .map(|list| list.iter().map(variable).collect())
                    .unwrap_or_default();
                self.variables.insert(reference, list);
                self.events.push(SessionEvent::Variables);
            }
            Pending::Evaluate { token, expression } => {
                let mut result = variable(&body);
                result.name = expression;
                result.value = text(&body, "result").unwrap_or_default();
                self.evaluations.insert(token, Ok(result));
                self.events.push(SessionEvent::Evaluated { token });
            }
        }
    }

    fn stack_trace(&mut self, thread: i64) {
        self.request(
            "stackTrace",
            json!({ "threadId": thread, "startFrame": 0, "levels": STACK_LEVELS }),
            Pending::StackTrace { thread },
        );
    }

    fn event(&mut self, event: &str, body: Value) {
        match event {
            "initialized" => {
                self.configured = true;
                let all: Vec<(PathBuf, Vec<SourceBreakpoint>)> = self
                    .breakpoints
                    .iter()
                    .map(|(p, b)| (p.clone(), b.clone()))
                    .collect();
                for (path, breakpoints) in all {
                    self.send_breakpoints(&path, &breakpoints);
                }
                if self
                    .capabilities
                    .get("exceptionBreakpointFilters")
                    .is_some()
                {
                    self.request(
                        "setExceptionBreakpoints",
                        json!({ "filters": [] }),
                        Pending::Other,
                    );
                }
                if self.supports("supportsConfigurationDoneRequest") {
                    self.request("configurationDone", Value::Null, Pending::ConfigurationDone);
                }
                if self.state == State::Starting {
                    self.state = State::Running;
                }
                self.events.push(SessionEvent::Ready);
            }
            "stopped" => {
                self.state = State::Stopped;
                let thread = int(&body, "threadId").or(self.thread);
                self.stop = Some(Stop {
                    reason: text(&body, "reason").unwrap_or_default(),
                    description: text(&body, "description"),
                    text: text(&body, "text"),
                    thread,
                });
                self.thread = thread;
                self.frames.clear();
                self.frame = None;
                self.scopes.clear();
                self.variables.clear();
                self.request("threads", Value::Null, Pending::Threads);
                if let Some(thread) = thread {
                    self.stack_trace(thread);
                }
            }
            "continued" => {
                let all = body
                    .get("allThreadsContinued")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let thread = int(&body, "threadId");
                if self.state == State::Stopped && (all || thread == self.thread) {
                    self.resumed();
                }
            }
            "output" => {
                let category = text(&body, "category").unwrap_or_else(|| "console".to_owned());
                // Télémétrie de l'adaptateur : sans intérêt pour l'utilisateur.
                if category != "telemetry"
                    && let Some(text) = text(&body, "output")
                {
                    self.events.push(SessionEvent::Output { category, text });
                }
            }
            "breakpoint" => {
                let Some(changed) = body.get("breakpoint").map(status) else {
                    return;
                };
                let Some(id) = changed.id else {
                    return;
                };
                for statuses in self.statuses.values_mut() {
                    for status in statuses.iter_mut() {
                        if status.id == Some(id) {
                            *status = changed.clone();
                        }
                    }
                }
                self.events.push(SessionEvent::Breakpoints);
            }
            "thread" => {
                self.request("threads", Value::Null, Pending::Threads);
            }
            "exited" => {
                let code = int(&body, "exitCode").unwrap_or_default();
                self.exit_code = Some(code);
                self.events.push(SessionEvent::Exited { code });
            }
            "terminated" => {
                // Le programme est fini : l'adaptateur attend la déconnexion.
                self.stop = None;
                self.frames.clear();
                self.disconnect();
            }
            _ => {}
        }
    }
}
