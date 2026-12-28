//! Pseudo-terminal et son processus : un thread lit la sortie, un autre écrit l'entrée, un
//! troisième attend la fin du processus. Le thread principal écrit sans attendre et relève la
//! sortie ([`Pty::events`]) quand il est réveillé.

use std::fmt;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use portable_pty::{ChildKiller, MasterPty, PtySize, native_pty_system};

use crate::shell::Shell;

/// Taille du tampon de lecture de la sortie.
const READ_BUFFER: usize = 64 * 1024;

/// Attente de la fin de la lecture une fois le processus terminé, pour que [`Event::Exited`]
/// arrive après toute la sortie. Sous Windows, ConPTY ne ferme la sortie qu'à la fermeture du
/// pseudo-terminal : l'attente s'arrête à ce délai.
const DRAIN_TIMEOUT: Duration = Duration::from_millis(300);

/// Erreur source venue de `portable-pty`.
type Source = Box<dyn std::error::Error + Send + Sync>;

/// Problème de pseudo-terminal.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Le système n'a pas pu créer de pseudo-terminal.
    #[error("création du pseudo-terminal impossible : {0}")]
    Open(#[source] Source),
    /// Le programme n'a pas pu être lancé (introuvable, non exécutable…).
    #[error("lancement de « {program} » impossible : {reason}")]
    Spawn {
        /// Programme lancé.
        program: String,
        /// Raison, en clair et courte (sans la liste du `PATH`).
        reason: String,
        /// Cause.
        #[source]
        source: Source,
    },
    /// La nouvelle taille n'a pas pu être transmise.
    #[error("redimensionnement du terminal impossible : {0}")]
    Resize(#[source] Source),
    /// Accès à l'entrée ou à la sortie du pseudo-terminal, ou thread, impossible.
    #[error("pseudo-terminal inaccessible : {0}")]
    Io(#[source] Source),
}

/// Appelé depuis les threads quand de la sortie arrive : l'application y réveille sa boucle
/// d'événements.
#[derive(Clone)]
pub struct Waker(Arc<dyn Fn() + Send + Sync>);

impl Waker {
    /// Réveil qui appelle `wake`.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(wake))
    }

    /// Réveil qui ne fait rien (tests, console).
    pub fn none() -> Self {
        Self::new(|| {})
    }

    fn wake(&self) {
        (self.0)();
    }
}

impl fmt::Debug for Waker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Waker")
    }
}

/// Taille du terminal, en cellules (et en pixels par cellule, que certains programmes lisent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Lignes.
    pub rows: u16,
    /// Colonnes.
    pub cols: u16,
    /// Largeur d'une cellule en pixels, 0 si inconnue.
    pub cell_width: u16,
    /// Hauteur d'une cellule en pixels, 0 si inconnue.
    pub cell_height: u16,
}

impl Size {
    /// `rows` lignes de `cols` colonnes, cellules de taille inconnue.
    pub fn new(rows: u16, cols: u16) -> Self {
        Self {
            rows,
            cols,
            cell_width: 0,
            cell_height: 0,
        }
    }

    /// Taille transmise au système : au moins une ligne et une colonne.
    fn to_pty(self) -> PtySize {
        PtySize {
            rows: self.rows.max(1),
            cols: self.cols.max(1),
            pixel_width: self.cols.max(1).saturating_mul(self.cell_width),
            pixel_height: self.rows.max(1).saturating_mul(self.cell_height),
        }
    }
}

impl Default for Size {
    fn default() -> Self {
        Self::new(24, 80)
    }
}

/// Fin du processus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitStatus {
    /// Code de sortie (1 pour un processus arrêté par un signal).
    pub code: u32,
    /// Signal qui a arrêté le processus (Unix), en clair.
    pub signal: Option<String>,
}

impl ExitStatus {
    /// Fin normale, avec le code 0.
    pub fn success(&self) -> bool {
        self.signal.is_none() && self.code == 0
    }
}

impl From<portable_pty::ExitStatus> for ExitStatus {
    fn from(status: portable_pty::ExitStatus) -> Self {
        Self {
            code: status.exit_code(),
            signal: status.signal().map(str::to_owned),
        }
    }
}

impl fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.signal {
            Some(signal) => write!(f, "arrêté par un signal ({signal})"),
            None => write!(f, "code de sortie {}", self.code),
        }
    }
}

/// Ce qui arrive du pseudo-terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Octets écrits par le processus, séquences d'échappement comprises.
    Output(Vec<u8>),
    /// Le processus s'est terminé. Arrive après sa sortie (sous Windows, un reste peut encore
    /// suivre) ; plus rien n'est écrit au processus.
    Exited(ExitStatus),
}

/// Pseudo-terminal et son processus. Le processus est arrêté quand le `Pty` est détruit.
pub struct Pty {
    master: Box<dyn MasterPty + Send>,
    input: Sender<Vec<u8>>,
    events: Receiver<Event>,
    /// Un réveil a été demandé et les événements pas encore relevés : pas de nouveau réveil.
    pending: Arc<AtomicBool>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    exited: Arc<AtomicBool>,
    size: Size,
    program: String,
    process_id: Option<u32>,
}

impl fmt::Debug for Pty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pty")
            .field("program", &self.program)
            .field("process_id", &self.process_id)
            .field("size", &self.size)
            .field("exited", &self.has_exited())
            .finish_non_exhaustive()
    }
}

impl Pty {
    /// Lance `shell` dans un nouveau pseudo-terminal de taille `size`, dans le dossier `cwd`
    /// (le dossier personnel sans dossier, ou s'il n'existe pas). `waker` est appelé quand de la
    /// sortie arrive ou que le processus se termine.
    ///
    /// L'environnement est celui de l'IDE, avec `TERM=xterm-256color`, `COLORTERM=truecolor` et
    /// `TERM_PROGRAM=CuprIDE`.
    pub fn spawn(
        shell: &Shell,
        cwd: Option<&Path>,
        size: Size,
        waker: Waker,
    ) -> Result<Self, Error> {
        let program = shell.program();
        let pair = native_pty_system()
            .openpty(size.to_pty())
            .map_err(|e| Error::Open(e.into()))?;

        let mut command = shell.command();
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("TERM_PROGRAM", "CuprIDE");
        command.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        // Lancé depuis le Finder, l'IDE n'a pas de langue : sans elle, les shells affichent mal
        // les caractères non ASCII.
        #[cfg(target_os = "macos")]
        if command.get_env("LANG").is_none() {
            command.env("LANG", "en_US.UTF-8");
        }
        if let Some(cwd) = cwd {
            command.cwd(cwd);
        }

        let mut child = pair
            .slave
            .spawn_command(command)
            .map_err(|source| Error::Spawn {
                program: program.clone(),
                reason: spawn_reason(&source.to_string()),
                source: source.into(),
            })?;
        // Le processus garde son côté du pseudo-terminal : fermé ici, la sortie se termine avec
        // lui (Unix).
        drop(pair.slave);

        let master = pair.master;
        let process_id = child.process_id();
        let killer = child.clone_killer();
        let reader = master.try_clone_reader().map_err(|e| Error::Io(e.into()))?;
        let writer = master.take_writer().map_err(|e| Error::Io(e.into()))?;

        let (event_tx, events) = mpsc::channel();
        let (input, input_rx) = mpsc::channel();
        let (drained_tx, drained_rx) = mpsc::channel::<()>();
        let pending = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));
        let notify = Notify {
            events: event_tx,
            pending: Arc::clone(&pending),
            waker,
        };

        spawn_thread("pty-lecture", {
            let notify = notify.clone();
            move || read_output(reader, &notify, drained_tx)
        })?;
        spawn_thread("pty-écriture", move || write_input(writer, &input_rx))?;
        spawn_thread("pty-attente", {
            let exited = Arc::clone(&exited);
            move || {
                let status = match child.wait() {
                    Ok(status) => ExitStatus::from(status),
                    Err(error) => {
                        tracing::warn!("attente du processus du terminal : {error}");
                        ExitStatus {
                            code: 1,
                            signal: None,
                        }
                    }
                };
                exited.store(true, Ordering::Release);
                // Toute la sortie d'abord : la lecture s'arrête (ou le délai passe).
                let _ = drained_rx.recv_timeout(DRAIN_TIMEOUT);
                tracing::debug!("processus du terminal terminé : {status}");
                notify.send(Event::Exited(status));
            }
        })?;

        tracing::debug!(%program, ?process_id, "terminal lancé");
        Ok(Self {
            master,
            input,
            events,
            pending,
            killer,
            exited,
            size,
            program,
            process_id,
        })
    }

    /// Événements arrivés depuis le dernier appel, dans l'ordre.
    pub fn events(&self) -> Vec<Event> {
        // Remis à zéro avant de relever : un événement arrivé pendant la relève redemande un
        // réveil.
        self.pending.store(false, Ordering::Release);
        self.events.try_iter().collect()
    }

    /// Envoie `bytes` au processus (frappe, collage), sans attendre. Ignoré une fois le
    /// processus terminé.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let bytes = bytes.into();
        if !bytes.is_empty() && self.input.send(bytes).is_err() {
            tracing::debug!("écriture ignorée : entrée du terminal fermée");
        }
    }

    /// Transmet une nouvelle taille au processus (qui reçoit `SIGWINCH` sous Unix). Sans effet
    /// si la taille n'a pas changé.
    pub fn resize(&mut self, size: Size) -> Result<(), Error> {
        if size == self.size {
            return Ok(());
        }
        self.master
            .resize(size.to_pty())
            .map_err(|e| Error::Resize(e.into()))?;
        self.size = size;
        Ok(())
    }

    /// Taille actuelle.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Programme lancé.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// Identifiant du processus, si le système le donne.
    pub fn process_id(&self) -> Option<u32> {
        self.process_id
    }

    /// Le processus s'est terminé.
    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    /// Arrête le processus (`SIGHUP` sous Unix). [`Event::Exited`] suit.
    pub fn kill(&mut self) {
        if !self.has_exited()
            && let Err(error) = self.killer.kill()
        {
            tracing::debug!("arrêt du processus du terminal : {error}");
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Envoi des événements au thread principal, avec un seul réveil tant qu'ils ne sont pas
/// relevés.
#[derive(Clone)]
struct Notify {
    events: Sender<Event>,
    pending: Arc<AtomicBool>,
    waker: Waker,
}

impl Notify {
    /// Faux si le `Pty` a été détruit.
    fn send(&self, event: Event) -> bool {
        if self.events.send(event).is_err() {
            return false;
        }
        if !self.pending.swap(true, Ordering::AcqRel) {
            self.waker.wake();
        }
        true
    }
}

/// Raison d'un échec de lancement, sans la liste du `PATH` que donne `portable-pty`.
fn spawn_reason(message: &str) -> String {
    let lower = message.to_lowercase();
    // Unix : « not found in PATH », « No such file » ; Windows : « cannot find the file »
    // (os error 2).
    let missing = [
        "in path",
        "not found",
        "no such file",
        "cannot find the file",
        "os error 2",
    ];
    if missing.iter().any(|m| lower.contains(m)) {
        return "programme introuvable (vérifier [terminal] shell et le PATH)".to_owned();
    }
    let first = message.lines().next().unwrap_or(message);
    match first.char_indices().nth(160) {
        Some((end, _)) => format!("{}…", &first[..end]),
        None => first.to_owned(),
    }
}

fn spawn_thread(name: &str, body: impl FnOnce() + Send + 'static) -> Result<(), Error> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(body)
        .map(drop)
        .map_err(|e| Error::Io(e.into()))
}

/// Lit la sortie jusqu'à sa fermeture. `drained` est fermé en sortant.
fn read_output(mut reader: Box<dyn Read + Send>, notify: &Notify, drained: Sender<()>) {
    let mut buffer = vec![0; READ_BUFFER];
    loop {
        match reader.read(&mut buffer) {
            // Fin de la sortie ; sous Linux, une erreur EIO quand le processus a fermé son côté.
            Ok(0) => break,
            Ok(n) => {
                if !notify.send(Event::Output(buffer[..n].to_vec())) {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => {
                tracing::trace!("fin de la lecture du terminal : {error}");
                break;
            }
        }
    }
    drop(drained);
}

/// Écrit l'entrée jusqu'à la destruction du `Pty` ou une erreur (processus terminé).
fn write_input(mut writer: Box<dyn Write + Send>, input: &Receiver<Vec<u8>>) {
    for bytes in input {
        if let Err(error) = writer.write_all(&bytes).and_then(|()| writer.flush()) {
            tracing::debug!("fin de l'écriture au terminal : {error}");
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    use super::*;

    /// Délai maximal d'un test : les machines de CI sont parfois lentes.
    const TIMEOUT: Duration = Duration::from_secs(20);

    /// Programme qui affiche `text` puis se termine.
    fn echo(text: &str) -> Shell {
        if cfg!(windows) {
            Shell::new("cmd.exe", ["/C", &format!("echo {text}")])
        } else {
            Shell::new("/bin/sh", ["-c", &format!("echo {text}")])
        }
    }

    /// Demande de la position du curseur. ConPTY l'envoie au démarrage et attend la réponse
    /// avant d'afficher la sortie ; l'émulateur y répondra, ici les tests.
    const CURSOR_POSITION_REQUEST: &[u8] = b"\x1b[6n";

    /// Sortie jusqu'à la fin du processus (ou jusqu'à ce que `until` la trouve).
    fn collect(pty: &Pty, until: impl Fn(&str) -> bool) -> (String, Option<ExitStatus>) {
        let start = Instant::now();
        let mut output = Vec::new();
        while start.elapsed() < TIMEOUT {
            for event in pty.events() {
                match event {
                    Event::Output(bytes) => {
                        if bytes
                            .windows(CURSOR_POSITION_REQUEST.len())
                            .any(|w| w == CURSOR_POSITION_REQUEST)
                        {
                            pty.write(b"\x1b[1;1R".to_vec());
                        }
                        output.extend(bytes);
                    }
                    Event::Exited(status) => {
                        return (String::from_utf8_lossy(&output).into_owned(), Some(status));
                    }
                }
            }
            if until(&String::from_utf8_lossy(&output)) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        (String::from_utf8_lossy(&output).into_owned(), None)
    }

    #[test]
    fn sortie_puis_fin_du_processus() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let waker = Waker::new({
            let wakes = Arc::clone(&wakes);
            move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            }
        });
        let pty = Pty::spawn(&echo("bonjour"), None, Size::default(), waker).unwrap();
        assert!(pty.process_id().is_some());
        let (output, status) = collect(&pty, |_| false);
        assert!(output.contains("bonjour"), "{output:?}");
        assert!(status.expect("processus terminé").success());
        assert!(pty.has_exited());
        assert!(wakes.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn code_de_sortie_transmis() {
        let shell = if cfg!(windows) {
            Shell::new("cmd.exe", ["/C", "exit 3"])
        } else {
            Shell::new("/bin/sh", ["-c", "exit 3"])
        };
        let pty = Pty::spawn(&shell, None, Size::default(), Waker::none()).unwrap();
        let (_, status) = collect(&pty, |_| false);
        let status = status.expect("processus terminé");
        assert_eq!(status.code, 3);
        assert!(!status.success());
    }

    #[test]
    fn programme_introuvable() {
        let shell = Shell::new("cupride-programme-qui-n-existe-pas", Vec::<String>::new());
        let error = Pty::spawn(&shell, None, Size::default(), Waker::none()).unwrap_err();
        assert!(matches!(error, Error::Spawn { .. }), "{error}");
        assert!(error.to_string().contains("introuvable"), "{error}");
        assert!(!error.to_string().contains("PATH \""), "{error}");
        assert!(
            error
                .to_string()
                .contains("cupride-programme-qui-n-existe-pas")
        );
    }

    #[test]
    fn dossier_de_travail() {
        // Chemin réel sous Unix (/tmp est un lien sous macOS) ; tel quel sous Windows, où
        // canonicalize donne un chemin \\?\ que cmd.exe n'affiche pas ainsi.
        let dir = std::env::temp_dir();
        let dir = if cfg!(unix) {
            dir.canonicalize().unwrap()
        } else {
            dir
        };
        let shell = if cfg!(windows) {
            Shell::new("cmd.exe", ["/C", "cd"])
        } else {
            Shell::new("/bin/sh", ["-c", "pwd -P"])
        };
        let pty = Pty::spawn(&shell, Some(&dir), Size::default(), Waker::none()).unwrap();
        let (output, _) = collect(&pty, |_| false);
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            output.contains(&name),
            "{output:?} ne contient pas {name:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn entree_transmise_au_processus() {
        let shell = Shell::new("/bin/sh", ["-c", "read ligne; echo \"reçu:$ligne\""]);
        let pty = Pty::spawn(&shell, None, Size::default(), Waker::none()).unwrap();
        pty.write("café\r");
        let (output, status) = collect(&pty, |_| false);
        assert!(output.contains("reçu:café"), "{output:?}");
        assert!(status.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn redimensionnement_transmis_au_processus() {
        // Taille lue avant puis après le redimensionnement, à chaque ligne reçue.
        let shell = Shell::new("/bin/sh", ["-c", "stty size; read x; stty size"]);
        let mut pty = Pty::spawn(&shell, None, Size::new(24, 80), Waker::none()).unwrap();
        let (output, _) = collect(&pty, |o| o.contains("24 80"));
        assert!(output.contains("24 80"), "{output:?}");
        pty.resize(Size::new(33, 120)).unwrap();
        assert_eq!(pty.size(), Size::new(33, 120));
        pty.write("\r");
        let (output, status) = collect(&pty, |_| false);
        assert!(output.contains("33 120"), "{output:?}");
        assert!(status.is_some());
    }

    #[cfg(windows)]
    #[test]
    fn redimensionnement_transmis_au_processus() {
        let shell = Shell::new(
            "powershell.exe",
            [
                "-NoProfile",
                "-Command",
                "[void][Console]::ReadLine(); $s = $Host.UI.RawUI.WindowSize; \"taille:$($s.Height)x$($s.Width)\"",
            ],
        );
        let mut pty = Pty::spawn(&shell, None, Size::new(24, 80), Waker::none()).unwrap();
        pty.resize(Size::new(33, 120)).unwrap();
        pty.write("\r");
        let (output, _) = collect(&pty, |o| o.contains("taille:"));
        assert!(output.contains("33x120"), "{output:?}");
    }

    #[test]
    fn arret_du_processus() {
        let shell = if cfg!(windows) {
            Shell::new("cmd.exe", Vec::<String>::new())
        } else {
            Shell::new("/bin/sh", Vec::<String>::new())
        };
        let mut pty = Pty::spawn(&shell, None, Size::default(), Waker::none()).unwrap();
        assert!(!pty.has_exited());
        pty.kill();
        let (_, status) = collect(&pty, |_| false);
        assert!(status.is_some(), "le processus aurait dû s'arrêter");
        // Écrire à un processus terminé est sans effet.
        pty.write("echo\r");
    }

    #[test]
    fn raison_courte_d_un_lancement_impossible() {
        let windows = "CreateProcessW in cwd C:\\U failed: The system cannot find the file specified. (os error 2)";
        assert!(spawn_reason(windows).contains("introuvable"));
        let unix = "Unable to spawn x because it was not found in PATH \"/bin\"";
        assert!(spawn_reason(unix).contains("introuvable"));
        assert_eq!(spawn_reason("accès refusé"), "accès refusé");
    }

    #[test]
    fn taille_minimale_et_pixels() {
        let size = Size {
            rows: 0,
            cols: 10,
            cell_width: 8,
            cell_height: 16,
        };
        let pty_size = size.to_pty();
        assert_eq!((pty_size.rows, pty_size.cols), (1, 10));
        assert_eq!((pty_size.pixel_width, pty_size.pixel_height), (80, 16));
    }

    #[cfg(unix)]
    #[test]
    fn variables_du_terminal() {
        let shell = Shell::new("/bin/sh", ["-c", "echo \"$TERM $COLORTERM $TERM_PROGRAM\""]);
        let pty = Pty::spawn(&shell, None, Size::default(), Waker::none()).unwrap();
        let (output, _) = collect(&pty, |_| false);
        assert!(
            output.contains("xterm-256color truecolor CuprIDE"),
            "{output:?}"
        );
    }
}
