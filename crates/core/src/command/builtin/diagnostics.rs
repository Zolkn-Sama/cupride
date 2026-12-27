//! Groupe `diagnostic` : erreurs et avertissements des serveurs de langage.

use cupride_text::Selections;

use super::active;
use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry, CommandResult};
use crate::editor::Editor;

/// Largeur du panneau des diagnostics, en part de la fenêtre.
const DIAGNOSTICS_WIDTH: f32 = 0.3;

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "diagnostic",
        "next",
        "Va au diagnostic suivant du document (en revenant au début), et affiche son message",
        |editor, _| goto(editor, true),
    ))?;
    registry.register(CommandDef::new(
        "diagnostic",
        "previous",
        "Va au diagnostic précédent du document (en revenant à la fin)",
        |editor, _| goto(editor, false),
    ))?;
    registry.register(CommandDef::new(
        "diagnostic",
        "list",
        "Diagnostics du projet : fichier, ligne, colonne, gravité et message",
        |editor, _| {
            let list = editor
                .location_list(crate::layout::PanelKind::DIAGNOSTICS)
                .unwrap_or_default();
            let mut lines = vec![list.title];
            for file in &list.files {
                for item in &file.items {
                    lines.push(format!(
                        "{}:{}:{} {}",
                        file.path.display(),
                        item.line,
                        item.column,
                        item.text
                    ));
                }
            }
            Ok(CommandOutput::message(lines.join("\n")))
        },
    ))?;
    registry.register(CommandDef::new(
        "ui",
        "diagnostics",
        "Affiche le panneau des diagnostics du projet",
        |editor, _| {
            editor.show_side_panel(crate::layout::PanelKind::DIAGNOSTICS, DIAGNOSTICS_WIDTH);
            Ok(CommandOutput::None)
        },
    ))?;
    Ok(())
}

/// `diagnostic next`, `diagnostic previous`.
fn goto(editor: &mut Editor, forward: bool) -> CommandResult {
    let (_, document) = active(editor)?;
    let path = document.path().map(ToOwned::to_owned);
    let head = document.selections().primary().head;
    let starts: Vec<(usize, String)> = path
        .as_deref()
        .map(|p| editor.diagnostics.for_path(p))
        .unwrap_or_default()
        .iter()
        .filter_map(|d| {
            let document = editor.active_document()?;
            Some((d.byte_range(document.buffer())?.start, d.label()))
        })
        .collect();
    if starts.is_empty() {
        return Ok(CommandOutput::message("aucun diagnostic dans le document"));
    }
    let target = if forward {
        starts.iter().find(|(at, _)| *at > head).or(starts.first())
    } else {
        starts
            .iter()
            .rev()
            .find(|(at, _)| *at < head)
            .or(starts.last())
    };
    let Some((at, label)) = target.cloned() else {
        return Ok(CommandOutput::None);
    };
    let (_, document) = active(editor)?;
    document.set_selections(Selections::cursor(at));
    Ok(CommandOutput::message(label))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::command::CommandOutput;
    use crate::editor::Editor;
    use crate::lsp::testing::{Received, launcher, wait_until};

    #[test]
    fn diagnostics_publies_et_navigation() {
        let received = Received::default();
        let (launch, _) = launcher(received, "utf-16", Vec::new());
        let mut editor = Editor::new();
        editor.lsp_mut().set_launcher(launch);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.c");
        std::fs::write(&path, "int 😀 = 1;\nint b;\nint c;\n").unwrap();
        editor.open(&path).unwrap();
        wait_until(&mut editor, |e| !e.lsp.documents.is_empty());
        // Le serveur publie (simulé : la notification arrive comme d'un serveur).
        let key = editor.lsp.servers.keys().next().unwrap().clone();
        let uri = crate::lsp::uri::path_to_uri(editor.active_document().unwrap().path().unwrap());
        let range = |line: u64, start: u64, end: u64| json!({"start": {"line": line, "character": start}, "end": {"line": line, "character": end}});
        editor.lsp_notification(
            &key,
            "textDocument/publishDiagnostics",
            json!({"uri": uri, "diagnostics": [
                {"range": range(2, 4, 5), "severity": 2, "message": "c inutilisé"},
                {"range": range(0, 4, 6), "severity": 1, "message": "nom invalide", "source": "clang"},
            ]}),
        );
        let path = editor.active_document().unwrap().path().unwrap().to_owned();
        assert_eq!(editor.diagnostics().for_path(&path).len(), 2);
        let output = editor.execute("diagnostic next").unwrap();
        assert_eq!(
            output,
            CommandOutput::message("erreur : nom invalide (clang)")
        );
        assert_eq!(
            editor
                .active_document()
                .unwrap()
                .selections()
                .primary()
                .head,
            4
        );
        let output = editor.execute("diagnostic next").unwrap();
        assert_eq!(
            output,
            CommandOutput::message("avertissement : c inutilisé")
        );
        let output = editor.execute("diagnostic next").unwrap();
        assert_eq!(
            output,
            CommandOutput::message("erreur : nom invalide (clang)"),
            "retour au début"
        );
        editor.execute("diagnostic previous").unwrap();
        let CommandOutput::Message(list) = editor.execute("diagnostic list").unwrap() else {
            panic!("message attendu");
        };
        assert!(
            list.starts_with("1 erreur, 1 avertissement, 0 autre\n"),
            "{list}"
        );
        assert!(
            list.contains("a.c:1:5 erreur : nom invalide (clang)"),
            "{list}"
        );
        assert!(list.contains("a.c:3:5 avertissement"), "{list}");
        // Le panneau s'ouvre.
        editor.execute("ui diagnostics").unwrap();
        assert!(
            editor
                .workspace()
                .panels()
                .any(|p| p.kind().as_str() == "diagnostics")
        );
        // Liste vide : plus de diagnostic.
        editor.lsp_notification(
            &key,
            "textDocument/publishDiagnostics",
            json!({"uri": uri, "diagnostics": []}),
        );
        assert_eq!(
            editor.execute("diagnostic next").unwrap(),
            CommandOutput::message("aucun diagnostic dans le document")
        );
    }
}
