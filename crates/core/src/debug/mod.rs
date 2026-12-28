//! Débogage (DAP) : une session à la fois, avec un adaptateur de débogage lancé pour une
//! configuration du projet.
//!
//! Comme pour les serveurs de langage, le noyau ne bloque jamais : les requêtes partent tout de
//! suite, et ce qui revient est traité par [`Editor::poll_debug`], appelé quand l'application est
//! réveillée.

pub mod adapters;
pub mod breakpoints;
pub mod configs;
pub mod inspect;

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use cupride_dap::{Connection, Session, SessionEvent, SourceBreakpoint, StartOptions, State};
pub use cupride_dap::{State as SessionState, Waker};

pub use adapters::{AdapterSpec, adapter_for};
pub use breakpoints::{Breakpoint, Breakpoints, SavedBreakpoint};
pub use configs::{DEBUG_FILE, DebugConfig, DebugFile, Request, Variables};
pub use inspect::{VariableRow, expression_at};

use crate::editor::Editor;
use crate::notifications::Level;

/// Lance un adaptateur : programme de `spec` (`${port}` déjà remplacé), dans le dossier
/// `cwd`, avec le réveil. Remplaçable pour les tests.
pub type Launcher = Box<dyn FnMut(&AdapterSpec, &Path, Waker) -> io::Result<Connection> + Send>;

/// Début des types des panneaux du débogueur.
pub const PANEL_PREFIX: &str = "debug.";
/// Panneau de la pile d'appels.
pub const PANEL_STACK: &str = "debug.pile";
/// Panneau des variables.
pub const PANEL_VARIABLES: &str = "debug.variables";
/// Panneau des expressions surveillées.
pub const PANEL_WATCH: &str = "debug.surveillance";
/// Panneau de la console de débogage.
pub const PANEL_CONSOLE: &str = "debug.console";

/// Largeur des panneaux latéraux du débogueur, en part de la fenêtre.
const SIDE_WIDTH: f32 = 0.25;
/// Hauteur de la console de débogage, en part de la fenêtre.
const CONSOLE_HEIGHT: f32 = 0.3;

/// Lignes de la console gardées.
const CONSOLE_LINES: usize = 5_000;

/// Sorte de ligne de la console de débogage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsoleKind {
    /// Sortie du programme ou de l'adaptateur (`stdout`, `stderr`, `console`…).
    Output(String),
    /// Expression tapée par l'utilisateur.
    Input,
    /// Résultat d'une évaluation.
    Result,
    /// Erreur.
    Error,
    /// Information de l'IDE (session lancée, terminée…).
    Info,
}

/// Ligne de la console de débogage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleLine {
    /// Sorte.
    pub kind: ConsoleKind,
    /// Texte, sans fin de ligne.
    pub text: String,
}

/// Lanceur par défaut : le programme de l'adaptateur, sur son entrée et sa sortie standard, ou
/// en TCP s'il écoute sur un port.
fn default_launcher() -> Launcher {
    Box::new(|spec, cwd, waker| {
        if spec.uses_port() {
            let port = cupride_dap::free_port()?;
            let args: Vec<String> = spec
                .args
                .iter()
                .map(|a| a.replace("${port}", &port.to_string()))
                .collect();
            Connection::spawn_tcp(&spec.id, &spec.command, &args, cwd, port, waker)
        } else {
            Connection::spawn(&spec.id, &spec.command, &spec.args, cwd, waker)
        }
    })
}

/// État du débogage.
pub struct Debugger {
    session: Option<Session>,
    waker: Waker,
    launcher: Launcher,
    /// Dernière configuration lancée, pour relancer.
    last: Option<DebugConfig>,
    console: Vec<ConsoleLine>,
    breakpoints: Breakpoints,
    /// Relancer la dernière configuration dès la fin de la session en cours.
    restart: bool,
    /// Expressions surveillées, évaluations en attente, arbre des variables.
    pub(crate) inspection: inspect::Inspection,
    /// Change à chaque modification visible (pour redessiner les panneaux).
    generation: u64,
}

/// Commande d'exécution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Continuer jusqu'au prochain arrêt.
    Continue,
    /// Mettre en pause.
    Pause,
    /// Ligne suivante, sans entrer dans les appels.
    StepOver,
    /// Entrer dans l'appel.
    StepIn,
    /// Sortir de la fonction.
    StepOut,
}

impl std::fmt::Debug for Debugger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Debugger")
            .field("session", &self.session)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Default for Debugger {
    fn default() -> Self {
        Self {
            session: None,
            waker: Waker::none(),
            launcher: default_launcher(),
            last: None,
            console: Vec::new(),
            breakpoints: Breakpoints::default(),
            restart: false,
            inspection: inspect::Inspection::default(),
            generation: 0,
        }
    }
}

impl Debugger {
    /// Réveil des sessions à venir (l'application y relève leurs messages).
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = waker;
    }

    /// Lanceur des adaptateurs (tests).
    pub fn set_launcher(&mut self, launcher: Launcher) {
        self.launcher = launcher;
    }

    /// Session en cours.
    pub fn session(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    /// Session en cours, modifiable.
    pub fn session_mut(&mut self) -> Option<&mut Session> {
        self.session.as_mut()
    }

    /// Une session est en cours.
    pub fn is_active(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.state() != State::Terminated)
    }

    /// Point d'exécution à montrer : fichier, ligne (à partir de 0) du cadre choisi, et s'il
    /// est en haut de la pile (sinon : un appelant).
    pub fn execution_point(&self) -> Option<(&Path, usize, bool)> {
        let session = self.session.as_ref()?;
        let frame = session.frame()?;
        let path = frame.path.as_deref()?;
        let top = session
            .frames()
            .iter()
            .find(|f| f.path.is_some() && f.line > 0)
            .is_some_and(|f| f.id == frame.id);
        Some((path, frame.line.checked_sub(1)?, top))
    }

    /// Points d'arrêt.
    pub fn breakpoints(&self) -> &Breakpoints {
        &self.breakpoints
    }

    /// État du point d'arrêt du fichier `path` à la ligne `line` d'après l'adaptateur : `None`
    /// sans session (ou pas encore de réponse).
    pub fn breakpoint_status(
        &self,
        path: &Path,
        line: usize,
    ) -> Option<&cupride_dap::BreakpointStatus> {
        let session = self
            .session
            .as_ref()
            .filter(|s| s.state() != State::Terminated)?;
        let index = self
            .breakpoints
            .for_path(path)
            .iter()
            .filter(|b| b.enabled)
            .position(|b| b.line == line)?;
        session.breakpoint_statuses(path).get(index)
    }

    /// Console de débogage.
    pub fn console(&self) -> &[ConsoleLine] {
        &self.console
    }

    /// Génération : change à chaque modification visible.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Dernière configuration lancée.
    pub fn last_config(&self) -> Option<&DebugConfig> {
        self.last.as_ref()
    }

    pub(crate) fn touch(&mut self) {
        self.generation += 1;
    }

    /// Ajoute à la console (texte découpé en lignes).
    pub(crate) fn print(&mut self, kind: ConsoleKind, text: &str) {
        let text = text.strip_suffix('\n').unwrap_or(text);
        for line in text.split('\n') {
            self.console.push(ConsoleLine {
                kind: kind.clone(),
                text: line.trim_end_matches('\r').to_owned(),
            });
        }
        let excess = self.console.len().saturating_sub(CONSOLE_LINES);
        self.console.drain(..excess);
        self.touch();
    }

    /// Vide la console.
    pub fn clear_console(&mut self) {
        self.console.clear();
        self.touch();
    }
}

impl Editor {
    /// État du débogage.
    pub fn debugger(&self) -> &Debugger {
        &self.debug
    }

    /// État du débogage, modifiable.
    pub fn debugger_mut(&mut self) -> &mut Debugger {
        &mut self.debug
    }

    /// Valeurs des variables des configurations : projet, fichier actif.
    pub fn debug_variables(&self) -> Variables {
        Variables {
            project: self.project().map(ToOwned::to_owned),
            file: self
                .active_document()
                .and_then(|d| d.path())
                .map(ToOwned::to_owned),
        }
    }

    /// Configurations de débogage du projet (sans projet : du dossier courant).
    pub fn debug_configs(&self) -> Result<DebugFile, String> {
        DebugFile::load(&self.task_root())
    }

    /// Points d'arrêt à donner à l'adaptateur, par fichier.
    pub(crate) fn source_breakpoints(&self) -> BTreeMap<PathBuf, Vec<SourceBreakpoint>> {
        self.debug.breakpoints.all_sources()
    }

    /// Les points d'arrêt des fichiers `paths` ont changé : l'adaptateur en est informé, les
    /// documents ouverts reprennent leurs positions.
    fn breakpoints_changed(&mut self, paths: &[PathBuf]) {
        if let Some(session) = self.debug.session.as_mut() {
            for path in paths {
                session.set_breakpoints(path, self.debug.breakpoints.source(path));
            }
        }
        self.sync_breakpoints();
        self.debug.touch();
    }

    /// Pose un point d'arrêt simple à la ligne `line` du fichier `path`, ou retire celui qui
    /// y est ; renvoie vrai s'il est posé.
    pub fn toggle_breakpoint(&mut self, path: &Path, line: usize) -> bool {
        self.sync_breakpoints();
        let set = self.debug.breakpoints.toggle(path, line);
        self.breakpoints_changed(&[path.to_path_buf()]);
        set
    }

    /// Pose ou remplace un point d'arrêt du fichier `path`.
    pub fn set_breakpoint(&mut self, path: &Path, breakpoint: Breakpoint) {
        self.sync_breakpoints();
        self.debug.breakpoints.set(path, breakpoint);
        self.breakpoints_changed(&[path.to_path_buf()]);
    }

    /// Retire les points d'arrêt du fichier `path` (tous sans fichier) ; renvoie leur nombre.
    pub fn clear_breakpoints(&mut self, path: Option<&Path>) -> usize {
        self.sync_breakpoints();
        let count = path.map_or(self.debug.breakpoints.len(), |p| {
            self.debug.breakpoints.for_path(p).len()
        });
        let cleared = self.debug.breakpoints.clear(path);
        if let Some(session) = self.debug.session.as_mut() {
            for path in &cleared {
                session.set_breakpoints(path, Vec::new());
            }
        }
        self.sync_breakpoints();
        self.debug.touch();
        count
    }

    /// Remplace tous les points d'arrêt (session restaurée).
    pub(crate) fn restore_breakpoints(&mut self, saved: Vec<SavedBreakpoint>) {
        let before: Vec<PathBuf> = self
            .debug
            .breakpoints
            .paths()
            .map(ToOwned::to_owned)
            .collect();
        self.debug.breakpoints.restore(saved);
        let mut paths: Vec<PathBuf> = self
            .debug
            .breakpoints
            .paths()
            .map(ToOwned::to_owned)
            .collect();
        paths.extend(before);
        paths.sort();
        paths.dedup();
        self.breakpoints_changed(&paths);
    }

    /// Les points d'arrêt suivent les modifications des documents ouverts : leurs nouvelles
    /// lignes sont relevées (et données à l'adaptateur), puis les positions de chaque document
    /// reprises du modèle. Appelé après chaque commande.
    pub(crate) fn sync_breakpoints(&mut self) {
        use cupride_text::TextBuffer;
        let generation = self.debug.breakpoints.generation();
        let mut moves = Vec::new();
        for document in self.documents.values() {
            let (Some(path), Some((marked, marks))) = (document.path(), &document.breakpoint_marks)
            else {
                continue;
            };
            if *marked != generation {
                continue;
            }
            let buffer = document.buffer();
            let last = buffer.len_lines().saturating_sub(1);
            let lines: Vec<usize> = marks
                .iter()
                .map(|offset| buffer.byte_to_line(*offset).unwrap_or(last))
                .collect();
            moves.push((path.to_owned(), lines));
        }
        let mut moved = Vec::new();
        for (path, lines) in moves {
            if self.debug.breakpoints.move_lines(&path, &lines) {
                moved.push(path);
            }
        }
        let generation = self.debug.breakpoints.generation();
        for document in self.documents.values_mut() {
            if document
                .breakpoint_marks
                .as_ref()
                .is_some_and(|(marked, _)| *marked == generation)
            {
                continue;
            }
            let Some(path) = document.path() else {
                continue;
            };
            let buffer = document.buffer();
            let last = buffer.len_lines().saturating_sub(1);
            let marks = self
                .debug
                .breakpoints
                .for_path(path)
                .iter()
                .map(|b| buffer.line_to_byte(b.line.min(last)).unwrap_or_default())
                .collect();
            document.breakpoint_marks = Some((generation, marks));
        }
        if !moved.is_empty() {
            if let Some(session) = self.debug.session.as_mut() {
                for path in &moved {
                    session.set_breakpoints(path, self.debug.breakpoints.source(path));
                }
            }
            self.debug.touch();
        }
    }

    /// Adaptateur de la configuration `config` : son programme, sinon celui de son langage,
    /// sinon celui du langage du fichier actif.
    fn adapter_of(&self, config: &DebugConfig) -> Result<AdapterSpec, String> {
        if let Some(command) = &config.adapter {
            return Ok(AdapterSpec::program(command, config.adapter_args.clone()));
        }
        let language = config
            .language
            .clone()
            .or_else(|| {
                self.active_document()
                    .and_then(|d| d.language())
                    .map(ToOwned::to_owned)
            })
            .ok_or_else(|| {
                format!(
                    "{} : adaptateur inconnu (préciser language ou adapter dans {DEBUG_FILE})",
                    config.name
                )
            })?;
        adapter_for(&language).ok_or_else(|| {
            format!(
                "{} : pas d'adaptateur de débogage pour {language} (préciser adapter dans {DEBUG_FILE})",
                config.name
            )
        })
    }

    /// Lance la session de la configuration `config`. Erreur si une session est déjà en
    /// cours, ou si l'adaptateur est introuvable.
    pub fn debug_start(&mut self, config: &DebugConfig) -> Result<(), String> {
        if self.debug.is_active() {
            return Err("une session de débogage est déjà en cours (debug stop)".to_owned());
        }
        let spec = self.adapter_of(config)?;
        let vars = self.debug_variables();
        let arguments = config.start_arguments(&vars, &spec.defaults);
        let cwd = self.task_root();
        let waker = self.debug.waker.clone();
        let connection = (self.debug.launcher)(&spec, &cwd, waker).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                let install = spec
                    .install
                    .as_ref()
                    .map(|i| format!(" ; l'installer : {i}"))
                    .unwrap_or_default();
                format!(
                    "adaptateur de débogage « {} » introuvable{install}",
                    spec.command
                )
            } else {
                format!("adaptateur de débogage « {} » : {error}", spec.command)
            }
        })?;
        let options = StartOptions {
            adapter_id: spec.id.clone(),
            kind: config.request.into(),
            arguments,
        };
        let breakpoints = self.source_breakpoints();
        self.debug.session = Some(Session::start(connection, options, breakpoints));
        self.debug.last = Some(config.clone());
        let verb = match config.request {
            Request::Launch => "lancement",
            Request::Attach => "rattachement",
        };
        self.debug.print(
            ConsoleKind::Info,
            &format!("▶ {} ({verb}, {})", config.name, spec.id),
        );
        Ok(())
    }

    /// Commande d'exécution `control`. Erreur sans session, ou si le programme n'est pas dans
    /// le bon état (pas arrêté pour avancer, pas en marche pour la pause).
    pub fn debug_control(&mut self, control: Control) -> Result<(), String> {
        let session = self
            .debug
            .session
            .as_mut()
            .filter(|s| s.state() != State::Terminated)
            .ok_or_else(|| "aucune session de débogage".to_owned())?;
        let done = match control {
            Control::Continue => session.resume(),
            Control::Pause => session.pause(),
            Control::StepOver => session.step_over(),
            Control::StepIn => session.step_in(),
            Control::StepOut => session.step_out(),
        };
        if !done {
            return Err(match control {
                Control::Pause => "le programme n'est pas en marche".to_owned(),
                _ => "le programme n'est pas arrêté".to_owned(),
            });
        }
        self.debug.touch();
        Ok(())
    }

    /// Relance la session : par l'adaptateur s'il sait le faire, sinon en la terminant puis en
    /// relançant sa configuration. Sans session : relance la dernière configuration.
    pub fn debug_restart(&mut self) -> Result<(), String> {
        let last = self
            .debug
            .last
            .clone()
            .ok_or_else(|| "aucune session lancée : debug start".to_owned())?;
        let active = self
            .debug
            .session
            .as_mut()
            .filter(|s| s.state() != State::Terminated);
        match active {
            Some(session) => {
                if session.restart() {
                    self.debug
                        .print(ConsoleKind::Info, &format!("↻ {}", last.name));
                } else {
                    session.disconnect();
                    self.debug.restart = true;
                }
            }
            None => self.debug_start(&last)?,
        }
        self.debug.touch();
        Ok(())
    }

    /// Choisit le cadre `id` de la pile : ses variables sont demandées, et sa ligne montrée.
    pub fn debug_select_frame(&mut self, id: i64) {
        if let Some(session) = self.debug.session.as_mut() {
            session.select_frame(id);
        }
        self.reveal_execution_point();
        self.evaluate_watches();
        self.debug.touch();
    }

    /// Ouvre le fichier du cadre choisi et y place le curseur.
    fn reveal_execution_point(&mut self) {
        let Some(session) = self.debug.session.as_ref() else {
            return;
        };
        let Some(frame) = session.frame() else {
            return;
        };
        let (Some(path), line, column) = (frame.path.clone(), frame.line, frame.column) else {
            return;
        };
        if line == 0 || !path.exists() {
            return;
        }
        let Ok(id) = self.load(&path) else {
            return;
        };
        self.show_document(id);
        let _ = self.goto(line, column);
    }

    /// Affiche les panneaux du débogueur : variables, expressions surveillées et pile à côté de
    /// l'explorateur, console en bas. Le focus reste sur le panneau actif.
    pub fn open_debug_panels(&mut self) {
        let previous = self.active_panel();
        for kind in [PANEL_VARIABLES, PANEL_WATCH, PANEL_STACK] {
            self.show_side_panel(kind, SIDE_WIDTH);
        }
        self.show_bottom_panel(PANEL_CONSOLE, CONSOLE_HEIGHT);
        if let Some(previous) = previous {
            self.focus_panel(previous);
        }
    }

    /// Les panneaux du débogueur sont-ils ouverts ?
    pub fn debug_panels_open(&self) -> bool {
        self.workspace()
            .panels()
            .any(|p| p.kind().as_str().starts_with(PANEL_PREFIX))
    }

    /// Termine la session en cours. Erreur s'il n'y en a pas.
    pub fn debug_stop(&mut self) -> Result<(), String> {
        let session = self
            .debug
            .session
            .as_mut()
            .filter(|s| s.state() != State::Terminated)
            .ok_or_else(|| "aucune session de débogage".to_owned())?;
        session.disconnect();
        Ok(())
    }

    /// Traite les messages arrivés de l'adaptateur (à appeler quand l'application est
    /// réveillée). Renvoie `true` s'il s'est passé quelque chose.
    pub fn poll_debug(&mut self) -> bool {
        let Some(session) = self.debug.session.as_mut() else {
            return false;
        };
        let events = session.poll();
        if events.is_empty() {
            return false;
        }
        for event in events {
            self.debug_event(event);
        }
        self.debug.touch();
        true
    }

    fn debug_event(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::Output { category, text } => {
                self.debug.print(ConsoleKind::Output(category), &text);
            }
            SessionEvent::Failed { command, message } => {
                self.debug
                    .print(ConsoleKind::Error, &format!("{command} : {message}"));
                self.notify(Level::Error, format!("débogage : {command} : {message}"));
                // Sans lancement, la session ne mène nulle part.
                if matches!(command.as_str(), "launch" | "attach")
                    && let Some(session) = self.debug.session.as_mut()
                {
                    session.disconnect();
                }
            }
            SessionEvent::Exited { code } => {
                self.debug.print(
                    ConsoleKind::Info,
                    &format!("■ programme terminé (code {code})"),
                );
            }
            SessionEvent::Stopped => {
                let Some(session) = self.debug.session.as_ref() else {
                    return;
                };
                let stop = session.stop().cloned();
                let place = session.frame().map(|f| {
                    let file = f
                        .path
                        .as_deref()
                        .and_then(Path::file_name)
                        .map(|n| n.to_string_lossy().into_owned())
                        .or_else(|| f.source.clone())
                        .unwrap_or_default();
                    format!("{file}:{} ({})", f.line, f.name)
                });
                if let Some(stop) = stop {
                    let detail = stop
                        .text
                        .clone()
                        .or(stop.description.clone())
                        .map(|d| format!(" : {d}"))
                        .unwrap_or_default();
                    self.debug.print(
                        ConsoleKind::Info,
                        &format!(
                            "⏸ arrêt ({}{detail}){}",
                            stop.reason,
                            place.map(|p| format!(" — {p}")).unwrap_or_default()
                        ),
                    );
                    if stop.reason == "exception" {
                        self.notify(Level::Warning, format!("débogage : exception{detail}"));
                    }
                }
                self.reveal_execution_point();
                self.evaluate_watches();
            }
            SessionEvent::Evaluated { token } => self.evaluated(token),
            SessionEvent::Continued => self.debug.inspection.hover = None,
            SessionEvent::Terminated { reason } => match reason {
                Some(reason) => {
                    self.debug.print(ConsoleKind::Error, &reason);
                    self.notify(Level::Warning, format!("débogage : {reason}"));
                }
                None => {
                    self.debug.print(ConsoleKind::Info, "■ session terminée");
                    if std::mem::take(&mut self.debug.restart)
                        && let Some(last) = self.debug.last.clone()
                        && let Err(error) = self.debug_start(&last)
                    {
                        self.notify(Level::Error, format!("débogage : {error}"));
                    }
                }
            },
            SessionEvent::Ready | SessionEvent::Breakpoints | SessionEvent::Variables => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! Faux adaptateur branché sur l'éditeur.

    use std::time::{Duration, Instant};

    use cupride_dap::fake::{Received, adapter};
    use serde_json::Value;

    use super::*;

    /// Branche le faux adaptateur (programme `program`) ; renvoie ce qu'il reçoit (de la
    /// dernière session lancée).
    pub(crate) fn fake(
        editor: &mut Editor,
        program: PathBuf,
    ) -> std::sync::Arc<std::sync::Mutex<Option<Received>>> {
        let last = std::sync::Arc::new(std::sync::Mutex::new(None));
        let store = std::sync::Arc::clone(&last);
        editor
            .debugger_mut()
            .set_launcher(Box::new(move |spec, _, waker| {
                if spec.command == "introuvable" {
                    return Err(io::Error::from(io::ErrorKind::NotFound));
                }
                let (connection, received) = adapter(program.clone(), Value::Null, waker)?;
                *store.lock().expect("verrou") = Some(received);
                Ok(connection)
            }));
        last
    }

    /// Relève les messages de l'adaptateur jusqu'à ce que `done` soit vrai (5 s au plus).
    pub(crate) fn wait_until(editor: &mut Editor, mut done: impl FnMut(&Editor) -> bool) {
        let start = Instant::now();
        loop {
            editor.poll_debug();
            if done(editor) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "attente trop longue"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{fake, wait_until};
    use super::*;

    fn config(program: &str) -> DebugConfig {
        DebugConfig {
            name: "essai".to_owned(),
            adapter: Some("faux".to_owned()),
            program: Some(program.to_owned()),
            ..DebugConfig::default()
        }
    }

    #[test]
    fn lancer_jusqu_a_la_fin() {
        let mut editor = Editor::new();
        let received = fake(&mut editor, PathBuf::from("/src/main.c"));
        editor.debug_start(&config("/src/a.out")).unwrap();
        assert!(editor.debugger().is_active());
        assert!(
            editor
                .debug_start(&config("/src/a.out"))
                .unwrap_err()
                .contains("déjà")
        );
        // Sans point d'arrêt, le faux programme se termine tout de suite.
        wait_until(&mut editor, |e| !e.debugger().is_active());
        let console: Vec<&str> = editor
            .debugger()
            .console()
            .iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(
            console,
            [
                "▶ essai (lancement, faux)",
                "■ programme terminé (code 0)",
                "■ session terminée"
            ]
        );
        let received = received.lock().unwrap().clone().unwrap();
        let launch = received.lock().unwrap()[1].clone();
        assert_eq!(launch.0, "launch");
        assert_eq!(launch.1["program"], "/src/a.out");
        assert!(editor.debug_stop().is_err());
        assert_eq!(editor.debugger().last_config().unwrap().name, "essai");
    }

    #[test]
    fn arret_pas_a_pas_et_relance() {
        use cupride_text::TextBuffer;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("main.c");
        std::fs::write(&program, "l1\nl2\nl3\nl4\nl5\n").unwrap();
        let program = program.canonicalize().unwrap();
        let mut editor = Editor::new();
        let received = fake(&mut editor, program.clone());
        assert!(editor.debug_restart().is_err(), "rien à relancer");
        editor.toggle_breakpoint(&program, 2);
        editor.debug_start(&config("/a.out")).unwrap();
        assert!(
            editor.debug_control(Control::StepOver).is_err(),
            "pas encore arrêté"
        );
        wait_until(&mut editor, |e| e.debugger().execution_point().is_some());
        // Arrêt : le fichier est ouvert, le curseur à la ligne de l'arrêt.
        let (path, line, top) = editor.debugger().execution_point().unwrap();
        assert_eq!((path, line, top), (program.as_path(), 2, true));
        let cursor_line = |e: &Editor| {
            let document = e.active_document().unwrap();
            document
                .buffer()
                .byte_to_line(document.selections().primary().head)
                .unwrap()
        };
        assert_eq!(
            editor.active_document().unwrap().path(),
            Some(program.as_path())
        );
        assert_eq!(cursor_line(&editor), 2);
        assert!(
            editor
                .debugger()
                .console()
                .iter()
                .any(|l| l.text.starts_with("⏸ arrêt (breakpoint) — main.c:3"))
        );
        assert!(editor.debug_control(Control::Pause).is_err(), "déjà arrêté");

        // Ligne suivante.
        editor.debug_control(Control::StepOver).unwrap();
        assert!(editor.debugger().execution_point().is_none(), "en marche");
        wait_until(&mut editor, |e| e.debugger().execution_point().is_some());
        assert_eq!(editor.debugger().execution_point().unwrap().1, 3);
        assert_eq!(cursor_line(&editor), 3);
        // Cadre appelant : montré, pas en haut de la pile.
        editor.debug_select_frame(2);
        let point = editor.debugger().execution_point().unwrap();
        assert_eq!((point.1, point.2), (0, false));

        // Continuer : fin ; puis relance de la même configuration.
        editor.debug_control(Control::Continue).unwrap();
        wait_until(&mut editor, |e| !e.debugger().is_active());
        editor.debug_restart().unwrap();
        wait_until(&mut editor, |e| e.debugger().execution_point().is_some());
        // Relance pendant la session (l'adaptateur ne sait pas relancer) : arrêt puis relance.
        editor.debug_restart().unwrap();
        wait_until(&mut editor, |e| {
            e.debugger()
                .console()
                .iter()
                .filter(|l| l.text.starts_with("▶"))
                .count()
                == 3
        });
        // La nouvelle session s'arrête au même point d'arrêt.
        wait_until(&mut editor, |e| e.debugger().execution_point().is_some());
        let received = received.lock().unwrap().clone().unwrap();
        assert_eq!(fake_commands(&received)[..2], ["initialize", "launch"]);
        editor.debug_stop().unwrap();
        wait_until(&mut editor, |e| !e.debugger().is_active());
    }

    #[test]
    fn inspection() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("main.c");
        std::fs::write(&program, "int x = 1;\nint y = x;\nreturn y;\n").unwrap();
        let program = program.canonicalize().unwrap();
        let mut editor = Editor::new();
        fake(&mut editor, program.clone());
        editor.debug_watch("x * 2");
        editor.debug_watch("erreur");
        editor.debug_watch("x * 2");
        assert_eq!(editor.debugger().watches().len(), 2, "pas de doublon");
        assert!(editor.debug_evaluate("x").is_err(), "sans session");
        editor.toggle_breakpoint(&program, 1);
        editor.debug_start(&config("/a.out")).unwrap();
        wait_until(&mut editor, |e| {
            e.debugger().watches().iter().all(|(_, r)| r.is_some())
        });
        let watches = editor.debugger().watches();
        assert_eq!(watches[0].1.unwrap().unwrap().value, "x * 2 = 84");
        assert_eq!(watches[1].1.unwrap().unwrap_err(), "expression invalide");

        // Arbre : la portée bon marché dépliée, la coûteuse repliée ; `v` se déplie.
        let names = |rows: &[VariableRow]| {
            rows.iter()
                .map(|r| {
                    format!(
                        "{}{}{}",
                        "  ".repeat(r.depth as usize),
                        r.name,
                        if r.open { "▾" } else { "" }
                    )
                })
                .collect::<Vec<_>>()
        };
        wait_until(&mut editor, |e| {
            e.debug
                .session
                .as_ref()
                .is_some_and(|s| s.variables(10).is_some())
        });
        let rows = editor.debug_variable_tree();
        assert_eq!(names(&rows), ["Locals▾", "  x", "  v", "Registres"]);
        assert!(rows[2].expandable && !rows[1].expandable);
        editor.debug_toggle_variable("Locals/v");
        editor.debug_toggle_variable("Registres");
        assert!(editor.debug_variable_tree()[2].loading);
        wait_until(&mut editor, |e| {
            e.debug
                .session
                .as_ref()
                .is_some_and(|s| s.variables(11).is_some() && s.variables(99).is_some())
        });
        let rows = editor.debug_variable_tree();
        assert_eq!(
            names(&rows),
            ["Locals▾", "  x", "  v▾", "    [0]", "Registres▾", "  pc"]
        );
        editor.debug_toggle_variable("Locals");
        assert_eq!(
            names(&editor.debug_variable_tree()),
            ["Locals", "Registres▾", "  pc"]
        );

        // Console.
        editor.debug_evaluate("x + 1").unwrap();
        wait_until(&mut editor, |e| {
            e.debugger()
                .console()
                .last()
                .is_some_and(|l| l.kind == ConsoleKind::Result)
        });
        let console = editor.debugger().console();
        assert_eq!(console[console.len() - 2].text, "› x + 1");
        assert_eq!(console[console.len() - 1].text, "x + 1 = 84");

        // Survol de `x` à la ligne 2.
        let document = editor.load(&program).unwrap();
        let offset = "int x = 1;\nint y = ".len();
        assert!(editor.debug_hover(document, offset));
        wait_until(&mut editor, |e| e.debugger().hover_value().is_some());
        let (_, at, range, text) = editor.debugger().hover_value().unwrap();
        assert_eq!((at, range.len(), text.as_str()), (offset, 1, "x = x = 84"));
        // Sur un nombre : rien à évaluer.
        assert!(!editor.debug_hover(document, "int x = ".len()));

        // Session : les expressions surveillées sont gardées.
        let session = editor.capture_session();
        assert_eq!(
            session.watches.as_deref(),
            Some(&["x * 2".to_owned(), "erreur".to_owned()][..])
        );
        assert!(editor.debug_unwatch(1) && !editor.debug_unwatch(5));
        editor.debug_stop().unwrap();
        wait_until(&mut editor, |e| !e.debugger().is_active());
        assert!(
            editor.debugger().watches()[0].1.is_none(),
            "plus de session"
        );
    }

    fn fake_commands(received: &cupride_dap::fake::Received) -> Vec<String> {
        cupride_dap::fake::commands(received)
    }

    #[test]
    fn lancement_rate_et_adaptateur_introuvable() {
        let mut editor = Editor::new();
        fake(&mut editor, PathBuf::from("/src/main.c"));
        editor.debug_start(&config("introuvable")).unwrap();
        wait_until(&mut editor, |e| !e.debugger().is_active());
        assert!(editor.debugger().console().iter().any(|l| l.kind == ConsoleKind::Error
            && l.text == "launch : programme introuvable"));
        assert!(editor.notifications().history().next().is_some());
        let mut missing = config("x");
        missing.adapter = Some("introuvable".to_owned());
        assert!(
            editor
                .debug_start(&missing)
                .unwrap_err()
                .contains("introuvable")
        );
        let mut unknown = config("x");
        unknown.adapter = None;
        assert!(
            editor
                .debug_start(&unknown)
                .unwrap_err()
                .contains("adaptateur inconnu")
        );
        unknown.language = Some("Markdown".to_owned());
        assert!(
            editor
                .debug_start(&unknown)
                .unwrap_err()
                .contains("pas d'adaptateur")
        );
    }
}
