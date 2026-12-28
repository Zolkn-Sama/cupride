//! Groupe `terminal` : terminaux intégrés, dans des panneaux.
//!
//! Le processus et son émulation vivent dans l'interface ; ces commandes ouvrent les panneaux et
//! demandent à l'interface d'agir sur le terminal du panneau actif.

use clap::Arg;
use clap::builder::PossibleValuesParser;

use super::panel::{DIRECTIONS, direction};
use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry, CommandResult};
use crate::editor::Editor;
use crate::layout::{PanelId, PanelKind};
use crate::panels::NewPanel;
use crate::ui_request::{TerminalAction, UiRequest};

/// Hauteur d'une nouvelle zone de terminaux, en part de la fenêtre.
const TERMINAL_HEIGHT: f32 = 0.3;

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(
        CommandDef::new(
            "terminal",
            "new",
            "Ouvre un terminal : en onglet à côté des autres terminaux, sinon dans une zone en bas",
            |editor, args| {
                match direction(args, "split") {
                    Some(direction) => {
                        editor.open_panel(
                            PanelKind::new(PanelKind::TERMINAL),
                            NewPanel::Split(direction),
                        );
                    }
                    None => {
                        editor.open_terminal_panel(TERMINAL_HEIGHT);
                    }
                }
                Ok(CommandOutput::None)
            },
        )
        .arg(
            Arg::new("split")
                .long("split")
                .value_name("direction")
                .value_parser(PossibleValuesParser::new(DIRECTIONS))
                .help("Ouvre le terminal dans une nouvelle zone, de ce côté de la zone active"),
        ),
    )?;

    for (name, description, action) in [
        (
            "copy",
            "Copie la sélection du terminal actif",
            TerminalAction::Copy,
        ),
        (
            "paste",
            "Colle le presse-papiers dans le terminal actif",
            TerminalAction::Paste,
        ),
        (
            "clear",
            "Efface l'écran et l'historique du terminal actif",
            TerminalAction::Clear,
        ),
        (
            "restart",
            "Relance le shell du terminal actif (l'ancien processus est arrêté)",
            TerminalAction::Restart,
        ),
        (
            "find-next",
            "Occurrence suivante (plus bas) de la recherche dans le terminal actif",
            TerminalAction::FindNext,
        ),
        (
            "find-previous",
            "Occurrence précédente (plus haut) de la recherche dans le terminal actif",
            TerminalAction::FindPrevious,
        ),
    ] {
        registry.register(CommandDef::new(
            "terminal",
            name,
            description,
            move |editor, _| request(editor, action.clone()),
        ))?;
    }

    registry.register(
        CommandDef::new(
            "terminal",
            "find",
            "Cherche un texte dans la sortie et l'historique du terminal actif, en remontant (casse ignorée en minuscules)",
            |editor, args| {
                let pattern = args
                    .get_many::<String>("motif")
                    .map(|words| words.cloned().collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                if pattern.is_empty() {
                    active_terminal(editor)?;
                    editor.request_ui(UiRequest::CommandLine("terminal find ".to_owned()));
                    return Ok(CommandOutput::None);
                }
                request(editor, TerminalAction::Find(pattern))
            },
        )
        .arg(
            Arg::new("motif")
                .num_args(0..)
                .trailing_var_arg(true)
                .help("Texte à chercher ; sans texte, ouvre la ligne de commande pour le saisir"),
        ),
    )?;
    Ok(())
}

/// Panneau actif, s'il est un terminal.
fn active_terminal(editor: &Editor) -> Result<PanelId, CommandError> {
    editor
        .active_panel()
        .filter(|panel| {
            editor
                .workspace()
                .panel(*panel)
                .is_some_and(|p| p.kind().as_str() == PanelKind::TERMINAL)
        })
        .ok_or_else(|| CommandError::Failed("le panneau actif n'est pas un terminal".to_owned()))
}

fn request(editor: &mut Editor, action: TerminalAction) -> CommandResult {
    let panel = active_terminal(editor)?;
    editor.request_ui(UiRequest::Terminal { panel, action });
    Ok(CommandOutput::None)
}

#[cfg(test)]
mod tests {
    use crate::editor::Editor;
    use crate::layout::{Axis, Node, PanelKind};
    use crate::ui_request::{TerminalAction, UiRequest};

    fn kind(editor: &Editor, panel: crate::layout::PanelId) -> String {
        editor
            .workspace()
            .panel(panel)
            .map(|p| p.kind().as_str().to_owned())
            .unwrap_or_default()
    }

    #[test]
    fn nouveau_terminal_en_bas_puis_en_onglet() {
        let mut e = Editor::new();
        e.new_document();
        let first_editor = e.active_panel().unwrap();
        e.execute("terminal new").unwrap();
        let first = e.active_panel().unwrap();
        assert_eq!(kind(&e, first), PanelKind::TERMINAL);
        assert!(matches!(
            e.workspace().tree().root(),
            Node::Split(split) if split.axis() == Axis::Vertical
        ));
        // Le second terminal rejoint le premier, en onglet.
        e.focus_panel(first_editor);
        e.execute("terminal new").unwrap();
        let second = e.active_panel().unwrap();
        assert_ne!(first, second);
        let group = e.workspace().tree().group_of(second).unwrap();
        assert!(group.panels().contains(&first));
        // Aussi par panel open.
        e.execute("panel open terminal").unwrap();
        assert_eq!(kind(&e, e.active_panel().unwrap()), PanelKind::TERMINAL);
    }

    #[test]
    fn actions_sur_le_terminal_actif() {
        let mut e = Editor::new();
        assert!(e.execute("terminal copy").is_err(), "pas de terminal actif");
        e.execute("terminal new").unwrap();
        let panel = e.active_panel().unwrap();
        e.take_ui_requests();
        e.execute("terminal copy").unwrap();
        e.execute("terminal find erreur de compilation").unwrap();
        e.execute("terminal find").unwrap();
        assert_eq!(
            e.take_ui_requests(),
            [
                UiRequest::Terminal {
                    panel,
                    action: TerminalAction::Copy
                },
                UiRequest::Terminal {
                    panel,
                    action: TerminalAction::Find("erreur de compilation".to_owned())
                },
                UiRequest::CommandLine("terminal find ".to_owned()),
            ]
        );
    }
}
