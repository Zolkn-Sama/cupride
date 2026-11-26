//! Groupe `nav` : historique de navigation.

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "nav",
        "back",
        "Revient à l'endroit d'avant le dernier saut (définition, autre fichier, ligne éloignée)",
        |editor, _| {
            Ok(if editor.navigate(true) {
                CommandOutput::None
            } else {
                CommandOutput::message("rien avant dans l'historique de navigation")
            })
        },
    ))?;
    registry.register(CommandDef::new(
        "nav",
        "forward",
        "Repart vers l'endroit quitté par nav back",
        |editor, _| {
            Ok(if editor.navigate(false) {
                CommandOutput::None
            } else {
                CommandOutput::message("rien après dans l'historique de navigation")
            })
        },
    ))?;
    Ok(())
}
