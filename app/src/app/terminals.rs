//! Terminaux intégrés : sessions partagées par les fenêtres, relève de leur sortie, actions des
//! commandes `terminal …`.

use std::rc::Rc;
use std::time::Instant;

use cupride_core::TerminalAction;
use cupride_core::clipboard::ClipboardKind;
use cupride_core::layout::{PanelId, PanelKind};
use cupride_core::notifications::Level;
use cupride_terminal::Shell;
use cupride_ui::{SharedTerminals, TerminalLaunch, TerminalView, ViewRegistry};

use super::App;

/// Registre des vues, avec celle des terminaux, qui partage les sessions de l'application.
pub(super) fn view_registry(terminals: &SharedTerminals) -> ViewRegistry {
    let mut registry = ViewRegistry::default();
    let terminals = Rc::clone(terminals);
    registry.register(
        PanelKind::TERMINAL,
        Box::new(move |panel, settings, scale| {
            Box::new(TerminalView::new(
                panel,
                Rc::clone(&terminals),
                settings.clone(),
                scale,
            ))
        }),
    );
    registry
}

impl App {
    /// Réglages des prochains terminaux : shell de la configuration, dossier du projet.
    pub(super) fn sync_terminal_launch(&mut self) {
        let config = &self.editor.config().terminal;
        let launch = TerminalLaunch {
            shell: Shell::from_config(&config.shell, &config.shell_args),
            cwd: self.editor.project().map(ToOwned::to_owned),
            scrollback: config.scrollback,
        };
        self.terminals.borrow_mut().set_launch(launch);
    }

    /// Ferme les sessions des terminaux dont le panneau a été fermé.
    pub(super) fn prune_terminals(&mut self) {
        let workspace = self.editor.workspace();
        self.terminals
            .borrow_mut()
            .retain(|panel| workspace.panel(panel).is_some());
    }

    /// Un terminal a écrit : sortie interprétée, et fenêtres qui l'affichent redessinées.
    pub(super) fn poll_terminals(&mut self) {
        self.prune_terminals();
        let updates = self.terminals.borrow_mut().poll();
        for (panel, update) in updates {
            if let Some((primary, text)) = update.copied {
                let kind = if primary {
                    ClipboardKind::Primary
                } else {
                    ClipboardKind::Standard
                };
                if let Err(error) = self.editor.clipboard_mut().set(kind, text) {
                    tracing::warn!("copie demandée par le terminal : {error}");
                }
            }
            for (id, state) in &self.windows {
                let shows = self
                    .editor
                    .workspace()
                    .window(*id)
                    .is_some_and(|w| w.tree().panels().contains(&panel));
                if shows {
                    state.window.request_redraw();
                }
            }
        }
    }

    /// Action d'une commande `terminal …` sur le terminal du panneau `panel`.
    pub(super) fn terminal_action(&mut self, panel: PanelId, action: TerminalAction) {
        let mut notice = None;
        {
            let paste = match action {
                TerminalAction::Paste => self.editor.clipboard_mut().get(ClipboardKind::Standard),
                _ => None,
            };
            let mut terminals = self.terminals.borrow_mut();
            let Some(session) = terminals.get_mut(panel) else {
                return;
            };
            match action {
                TerminalAction::Copy => match session.emulator().selection_text() {
                    Some(text) => {
                        if let Err(error) = self
                            .editor
                            .clipboard_mut()
                            .set(ClipboardKind::Standard, text)
                        {
                            notice = Some((Level::Error, format!("copie impossible : {error}")));
                        }
                    }
                    None => notice = Some((Level::Info, "rien n'est sélectionné".to_owned())),
                },
                TerminalAction::Paste => {
                    if let Some(text) = paste {
                        session.paste(&text);
                    }
                }
                TerminalAction::Clear => session.emulator_mut().clear(),
                TerminalAction::Restart => session.restart(),
                TerminalAction::Find(pattern) => {
                    notice = find(session, Some(&pattern), true);
                }
                TerminalAction::FindNext => notice = find(session, None, false),
                TerminalAction::FindPrevious => notice = find(session, None, true),
            }
        }
        if let Some((level, message)) = notice {
            self.editor.notify(level, message);
        }
        self.blink.reset(Instant::now());
        self.redraw_all();
    }
}

/// Recherche dans le terminal ; message à afficher s'il n'y a pas d'occurrence.
fn find(
    session: &mut cupride_terminal::Session,
    pattern: Option<&str>,
    backward: bool,
) -> Option<(Level, String)> {
    let emulator = session.emulator_mut();
    let Some(pattern) = pattern
        .map(ToOwned::to_owned)
        .or_else(|| emulator.search_pattern().map(ToOwned::to_owned))
    else {
        return Some((
            Level::Info,
            "aucune recherche en cours : terminal find <texte>".to_owned(),
        ));
    };
    match emulator.find(&pattern, backward) {
        Ok(true) => None,
        Ok(false) => Some((Level::Info, format!("« {pattern} » introuvable"))),
        Err(error) => Some((Level::Error, error.to_string())),
    }
}
