//! Session de terminal : un processus dans son pseudo-terminal, et l'émulation de sa sortie.
//!
//! La session relève la sortie, l'interprète, écrit au processus les réponses qu'il attend, et
//! garde le titre et la fin du processus. Un processus terminé (ou qui n'a pas pu être lancé)
//! est relancé avec Entrée.

use std::path::{Path, PathBuf};

use crate::emulator::{Effect, Emulator};
use crate::keys::{KeyModifiers, TermKey, encode_key, encode_paste, encode_text};
use crate::mouse::MouseEvent;
use crate::pty::{Event, ExitStatus, Pty, Size, Waker};
use crate::shell::Shell;

/// Ce qui a changé depuis la dernière relève.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Update {
    /// La grille a changé : à redessiner.
    pub changed: bool,
    /// Le titre a changé.
    pub title_changed: bool,
    /// Le programme a fait sonner le terminal.
    pub bell: bool,
    /// Texte que le programme a copié (OSC 52), et s'il vise la sélection primaire.
    pub copied: Option<(bool, String)>,
    /// Le processus vient de se terminer.
    pub exited: Option<ExitStatus>,
}

/// Session de terminal.
#[derive(Debug)]
pub struct Session {
    shell: Shell,
    cwd: Option<PathBuf>,
    waker: Waker,
    pty: Option<Pty>,
    emulator: Emulator,
    title: Option<String>,
    /// Titre imposé (nom d'une tâche), prioritaire sur celui du programme.
    label: Option<String>,
    exit: Option<ExitStatus>,
}

impl Session {
    /// Lance `shell` dans `cwd`, dans un terminal de taille `size` gardant `scrollback` lignes
    /// d'historique. Un échec du lancement est affiché dans le terminal, qui pourra être relancé.
    pub fn spawn(
        shell: Shell,
        cwd: Option<&Path>,
        size: Size,
        scrollback: usize,
        waker: Waker,
    ) -> Self {
        let mut session = Self {
            shell,
            cwd: cwd.map(Path::to_path_buf),
            waker,
            pty: None,
            emulator: Emulator::new(size, scrollback),
            title: None,
            label: None,
            exit: None,
        };
        session.start();
        session
    }

    fn start(&mut self) {
        let size = self.emulator.size();
        match Pty::spawn(&self.shell, self.cwd.as_deref(), size, self.waker.clone()) {
            Ok(pty) => {
                self.pty = Some(pty);
                self.exit = None;
            }
            Err(error) => {
                tracing::warn!("{error}");
                self.pty = None;
                self.exit = Some(ExitStatus {
                    code: 127,
                    signal: None,
                });
                let message = format!("\r\n\x1b[31m{error}\x1b[0m\r\n{}\r\n", RESTART_HINT);
                self.emulator.advance(message.as_bytes());
            }
        }
    }

    /// Remplace le programme par `shell`, lancé dans `cwd` (le précédent est arrêté) ;
    /// l'historique est gardé.
    pub fn replace(&mut self, shell: Shell, cwd: Option<&Path>) {
        self.shell = shell;
        self.cwd = cwd.map(Path::to_path_buf);
        self.restart();
    }

    /// Titre imposé (nom d'une tâche), à la place de celui du programme.
    pub fn set_label(&mut self, label: Option<String>) {
        self.label = label;
    }

    /// Dossier où le programme a été lancé.
    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    /// Toute la sortie, historique compris, en texte.
    pub fn output_text(&self) -> String {
        self.emulator.all_text()
    }

    /// Relance le programme (après sa fin, ou pour repartir de zéro) ; l'historique est gardé.
    pub fn restart(&mut self) {
        self.pty = None;
        self.emulator.advance(b"\r\n");
        self.title = None;
        self.start();
    }

    /// Relève et interprète la sortie arrivée.
    pub fn poll(&mut self) -> Update {
        let mut update = Update::default();
        let Some(pty) = &self.pty else {
            return update;
        };
        let mut replies = Vec::new();
        let mut effects = Vec::new();
        for event in pty.events() {
            match event {
                Event::Output(bytes) => {
                    update.changed = true;
                    effects.extend(self.emulator.advance(&bytes));
                }
                Event::Exited(status) => {
                    update.changed = true;
                    update.exited = Some(status.clone());
                    self.exit = Some(status);
                }
            }
        }
        effects.extend(self.emulator.flush_sync());
        for effect in effects {
            match effect {
                Effect::Reply(bytes) => replies.push(bytes),
                Effect::Title(title) => {
                    update.title_changed |= title != self.title;
                    self.title = title;
                }
                Effect::Bell => update.bell = true,
                Effect::Copy { primary, text } => update.copied = Some((primary, text)),
            }
        }
        if let Some(pty) = &self.pty {
            for reply in replies {
                pty.write(reply);
            }
        }
        if let Some(status) = &update.exited {
            self.pty = None;
            self.title = None;
            update.title_changed = true;
            let message =
                format!("\r\n\x1b[0;2m[processus terminé, {status}] {RESTART_HINT}\x1b[0m\r\n");
            self.emulator.advance(message.as_bytes());
        }
        update
    }

    /// Envoie des octets au processus, et revient en bas de l'historique.
    fn send(&mut self, bytes: Vec<u8>) {
        if let Some(pty) = &self.pty {
            self.emulator.scroll_to_bottom();
            self.emulator.clear_selection();
            pty.write(bytes);
        }
    }

    /// Touche tapée. Faux si elle n'a pas de sens pour le terminal (elle peut servir de
    /// raccourci). Entrée relance un processus terminé.
    pub fn key(&mut self, key: TermKey, mods: KeyModifiers) -> bool {
        if self.pty.is_none() {
            if key == TermKey::Enter && !mods.ctrl && !mods.alt {
                self.restart();
            }
            return true;
        }
        let application = self.emulator.application_cursor();
        match encode_key(key, mods, application) {
            Some(bytes) => {
                self.send(bytes);
                true
            }
            None => false,
        }
    }

    /// Texte tapé (caractères, méthode de saisie).
    pub fn text(&mut self, text: &str) {
        self.send(encode_text(text));
    }

    /// Texte collé, entouré de marqueurs si le programme le demande.
    pub fn paste(&mut self, text: &str) {
        let bytes = encode_paste(text, self.emulator.bracketed_paste());
        self.send(bytes);
    }

    /// Événement de la souris : vrai s'il a été envoyé au programme (qui demande la souris).
    pub fn mouse(&mut self, event: MouseEvent) -> bool {
        match self.emulator.mouse(event) {
            Some(bytes) if self.pty.is_some() => {
                if let Some(pty) = &self.pty {
                    pty.write(bytes);
                }
                true
            }
            _ => false,
        }
    }

    /// Le terminal gagne ou perd le focus.
    pub fn set_focus(&mut self, focused: bool) {
        if let Some(bytes) = self.emulator.set_focus(focused)
            && let Some(pty) = &self.pty
        {
            pty.write(bytes);
        }
    }

    /// Nouvelle taille, transmise à l'émulation et au processus.
    pub fn resize(&mut self, size: Size) {
        if size == self.emulator.size() {
            return;
        }
        self.emulator.resize(size);
        if let Some(pty) = &mut self.pty
            && let Err(error) = pty.resize(size)
        {
            tracing::debug!("{error}");
        }
    }

    /// Émulation : grille, curseur, sélection, recherche.
    pub fn emulator(&self) -> &Emulator {
        &self.emulator
    }

    /// Émulation, modifiable.
    pub fn emulator_mut(&mut self) -> &mut Emulator {
        &mut self.emulator
    }

    /// Titre : celui donné par le programme, sinon le nom du shell.
    pub fn title(&self) -> String {
        if let Some(label) = &self.label {
            return label.clone();
        }
        if let Some(title) = self.title.as_deref().filter(|t| !t.trim().is_empty()) {
            return title.to_owned();
        }
        let program = self.shell.program();
        let name = Path::new(&program)
            .file_stem()
            .map_or(program.clone(), |n| n.to_string_lossy().into_owned());
        name.trim_start_matches('-').to_owned()
    }

    /// Le processus est terminé (ou n'a pas pu être lancé) : fin et code.
    pub fn exit_status(&self) -> Option<&ExitStatus> {
        self.exit.as_ref()
    }

    /// Le processus tourne.
    pub fn is_running(&self) -> bool {
        self.pty.is_some()
    }
}

/// Indication affichée quand le processus s'est arrêté.
const RESTART_HINT: &str = "Entrée pour relancer.";

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    /// Relève jusqu'à ce que `until` soit vrai.
    fn poll_until(session: &mut Session, until: impl Fn(&Session) -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            session.poll();
            if until(session) {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn shell(script: &str) -> Shell {
        if cfg!(windows) {
            Shell::new("cmd.exe", ["/C", script])
        } else {
            Shell::new("/bin/sh", ["-c", script])
        }
    }

    #[test]
    fn processus_termine_puis_relance() {
        let mut session = Session::spawn(
            shell("echo premier"),
            None,
            Size::new(10, 60),
            100,
            Waker::none(),
        );
        assert!(poll_until(&mut session, |s| !s.is_running()));
        let screen = session.emulator().screen_text();
        assert!(screen.contains("premier"), "{screen:?}");
        assert!(
            screen.contains("processus terminé, code de sortie 0"),
            "{screen:?}"
        );
        assert!(session.exit_status().is_some_and(ExitStatus::success));
        // Une touche autre qu'Entrée ne fait rien ; Entrée relance.
        assert!(session.key(TermKey::Char('a'), KeyModifiers::default()));
        assert!(!session.is_running());
        session.key(TermKey::Enter, KeyModifiers::default());
        assert!(session.is_running() || session.exit_status().is_some());
        assert!(poll_until(&mut session, |s| {
            s.emulator().screen_text().matches("premier").count() == 2
        }));
    }

    #[test]
    fn programme_introuvable_affiche() {
        let mut session = Session::spawn(
            Shell::new("cupride-programme-absent", Vec::<String>::new()),
            None,
            Size::new(10, 80),
            100,
            Waker::none(),
        );
        assert!(!session.is_running());
        assert!(
            session
                .emulator()
                .screen_text()
                .contains("cupride-programme-absent")
        );
        assert_eq!(session.poll(), Update::default());
    }

    #[cfg(unix)]
    #[test]
    fn titre_et_saisie() {
        let mut session = Session::spawn(
            shell("printf '\\033]2;mon titre\\007'; read l; echo \"lu:$l\""),
            None,
            Size::new(10, 60),
            100,
            Waker::none(),
        );
        assert!(poll_until(&mut session, |s| s.title() == "mon titre"));
        session.text("abc");
        session.paste("é\n");
        assert!(poll_until(&mut session, |s| !s.is_running()));
        assert!(session.emulator().screen_text().contains("lu:abcé"));
        assert!(session.title().starts_with("sh"), "{}", session.title());
    }

    #[test]
    fn tache_remplacee_et_sortie_complete() {
        let mut session = Session::spawn(
            Shell::command_line("echo premiere"),
            None,
            Size::new(5, 40),
            100,
            Waker::none(),
        );
        session.set_label(Some("build".to_owned()));
        assert_eq!(session.title(), "build");
        assert!(poll_until(&mut session, |s| !s.is_running()));
        let variable = if cfg!(windows) { "%TACHE%" } else { "$TACHE" };
        session.replace(
            Shell::command_line(&format!("echo seconde {variable}"))
                .with_env([("TACHE".to_owned(), "ok".to_owned())]),
            None,
        );
        assert!(poll_until(&mut session, |s| !s.is_running()));
        let text = session.output_text();
        assert!(
            text.contains("premiere") && text.contains("seconde ok"),
            "{text:?}"
        );
    }

    #[test]
    fn titre_par_defaut_nom_du_shell() {
        let session = Session::spawn(
            Shell::new("/usr/bin/fish-absent", Vec::<String>::new()),
            None,
            Size::default(),
            0,
            Waker::none(),
        );
        assert_eq!(session.title(), "fish-absent");
    }
}
