//! Commandes intégrées au noyau. Leur référence est tenue dans `docs/commands.md`.

mod breakpoint;
mod completion;
mod config;
mod debug;
mod diagnostics;
mod edit;
mod explorer;
mod file;
mod folds;
mod format;
mod git;
mod goto;
mod hover;
mod keys;
mod layout;
mod lines;
mod lsp;
mod navigation;
mod notifications;
mod pairs;
mod panel;
mod pkg;
mod plugin;
mod profile;
mod recovery;
mod refactor;
mod search;
mod structure;
mod syntax;
mod tab;
mod task;
mod terminal;
mod theme;
mod ui;
mod view;
mod window;

pub(crate) use structure::Expansions;
pub(crate) use syntax::outline;

use super::{CommandError, CommandRegistry};
use crate::document::Document;
use crate::editor::{DocumentId, Editor};

/// Enregistre toutes les commandes intégrées.
pub(crate) fn register_all(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    file::register(registry)?;
    edit::register(registry)?;
    config::register(registry)?;
    view::register(registry)?;
    ui::register(registry)?;
    notifications::register(registry)?;
    keys::register(registry)?;
    theme::register(registry)?;
    panel::register(registry)?;
    terminal::register(registry)?;
    task::register(registry)?;
    plugin::register(registry)?;
    profile::register(registry)?;
    pkg::register(registry)?;
    debug::register(registry)?;
    breakpoint::register(registry)?;
    tab::register(registry)?;
    layout::register(registry)?;
    explorer::register(registry)?;
    window::register(registry)?;
    search::register(registry)?;
    recovery::register(registry)?;
    lines::register(registry)?;
    syntax::register(registry)?;
    structure::register(registry)?;
    pairs::register(registry)?;
    folds::register(registry)?;
    lsp::register(registry)?;
    diagnostics::register(registry)?;
    completion::register(registry)?;
    hover::register(registry)?;
    navigation::register(registry)?;
    goto::register(registry)?;
    refactor::register(registry)?;
    format::register(registry)?;
    git::register(registry)?;
    Ok(())
}

/// Document actif et son identifiant, ou erreur s'il n'y en a pas.
pub(crate) fn active(editor: &mut Editor) -> Result<(DocumentId, &mut Document), CommandError> {
    let id = editor.active_id().ok_or(CommandError::NoActiveDocument)?;
    let document = editor
        .document_mut(id)
        .ok_or(CommandError::NoActiveDocument)?;
    Ok((id, document))
}
