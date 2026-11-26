//! Renommage et actions de code des serveurs de langage.

use clap::{Arg, ArgAction};

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(
        CommandDef::new(
            "lsp",
            "rename",
            "Renomme le symbole sous le curseur dans tout le projet ; les modifications sont d'abord montrées (lsp apply pour les faire)",
            |editor, args| {
                let name: &String = args.get_one("nom").expect("argument requis");
                editor.request_rename(name.trim(), args.get_flag("apply"))?;
                Ok(CommandOutput::None)
            },
        )
        .arg(Arg::new("nom").required(true).help("Nouveau nom"))
        .arg(
            Arg::new("apply")
                .long("apply")
                .action(ArgAction::SetTrue)
                .help("Sans aperçu : modifications faites tout de suite"),
        ),
    )?;
    registry.register(CommandDef::new(
        "ui",
        "rename",
        "Ouvre la ligne de commande préremplie avec « lsp rename » et le symbole sous le curseur (F2)",
        |editor, _| {
            let word = editor.word_at_cursor();
            editor.request_ui(crate::UiRequest::CommandLine(format!(
                "lsp rename {}",
                crate::command::quote(&word)
            )));
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(CommandDef::new(
        "lsp",
        "apply",
        "Applique les modifications en aperçu (renommage)",
        |editor, _| {
            let (count, files) = editor.apply_pending_change()?;
            Ok(CommandOutput::message(format!(
                "{count} modification(s) dans {files} fichier(s) : documents ouverts à enregistrer"
            )))
        },
    ))?;
    registry.register(CommandDef::new(
        "lsp",
        "discard",
        "Abandonne les modifications en aperçu",
        |editor, _| {
            editor.pending_change = None;
            editor.references = Default::default();
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(CommandDef::new(
        "lsp",
        "code-actions",
        "Actions de code proposées au curseur (corrections, réécritures), dans un sélecteur (mod+.)",
        |editor, _| {
            editor.request_code_actions()?;
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(
        CommandDef::new(
            "lsp",
            "code-action",
            "Applique l'action de code de rang N (à partir de 0) ; sans rang, les liste",
            |editor, args| match args.get_one::<usize>("rang") {
                Some(&index) => {
                    editor.apply_code_action(index)?;
                    Ok(CommandOutput::None)
                }
                None => {
                    let lines: Vec<String> = editor
                        .code_actions()
                        .iter()
                        .enumerate()
                        .map(|(i, (title, kind))| match kind {
                            Some(kind) => format!("{i} {title} ({kind})"),
                            None => format!("{i} {title}"),
                        })
                        .collect();
                    Ok(CommandOutput::message(if lines.is_empty() {
                        "aucune action de code".to_owned()
                    } else {
                        lines.join("\n")
                    }))
                }
            },
        )
        .arg(
            Arg::new("rang")
                .value_parser(clap::value_parser!(usize))
                .help("Rang de l'action"),
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::command::CommandOutput;
    use crate::editor::Editor;
    use crate::lsp::ServerState;
    use crate::lsp::testing::{Received, launcher, methods, wait_until};
    use crate::lsp::uri::path_to_uri;

    #[test]
    fn renommage_avec_apercu_et_actions_de_code() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("a.c"), "int ancien;\nint b = ancien;\n").unwrap();
        let uri = path_to_uri(&root.join("a.c"));
        let edit = |line: u64, start: u64, text: &str| json!({"range": {"start": {"line": line, "character": start}, "end": {"line": line, "character": start + 6}}, "newText": text});
        let received = Received::default();
        let (launch, _) = launcher(
            received.clone(),
            "utf-16",
            vec![
                (
                    "initialize",
                    json!({"renameProvider": true, "codeActionProvider": true}),
                ),
                (
                    "textDocument/rename",
                    json!({"changes": {uri.clone(): [edit(0, 4, "nouveau"), edit(1, 8, "nouveau")]}}),
                ),
                (
                    "textDocument/codeAction",
                    json!([
                        {"title": "Ajouter « static »", "kind": "quickfix", "edit": {"changes": {uri.clone(): [
                            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "static "}
                        ]}}},
                        {"title": "Organiser", "command": "organiser", "arguments": [1]},
                    ]),
                ),
            ],
        );
        let mut e = Editor::new();
        e.lsp_mut().set_launcher(launch);
        e.open(root.join("a.c")).unwrap();
        wait_until(&mut e, |e| {
            e.lsp
                .servers
                .values()
                .all(|s| s.state == ServerState::Running)
        });
        e.execute("edit goto 1:6").unwrap();
        e.execute("lsp rename nouveau").unwrap();
        wait_until(&mut e, |e| e.pending_change.is_some());
        // Aperçu : rien n'est encore modifié.
        let preview = e.location_list("references").unwrap();
        assert!(
            preview
                .title
                .starts_with("Renommer « ancien » en « nouveau » : 2 modification(s)"),
            "{}",
            preview.title
        );
        assert_eq!(preview.files[0].items[1].text, "int b = nouveau;");
        assert_eq!(
            e.active_document().unwrap().buffer().to_string(),
            "int ancien;\nint b = ancien;\n"
        );
        let output = e.execute("lsp apply").unwrap();
        assert!(matches!(output, CommandOutput::Message(m) if m.starts_with("2 modification(s)")));
        assert_eq!(
            e.active_document().unwrap().buffer().to_string(),
            "int nouveau;\nint b = nouveau;\n"
        );
        assert!(e.execute("lsp apply").is_err(), "plus rien en aperçu");
        // Actions de code.
        e.execute("lsp code-actions").unwrap();
        wait_until(&mut e, |e| !e.code_actions().is_empty());
        assert_eq!(e.take_ui_requests(), [crate::UiRequest::CodeActions]);
        let CommandOutput::Message(list) = e.execute("lsp code-action").unwrap() else {
            panic!("liste attendue");
        };
        assert_eq!(list, "0 Ajouter « static » (quickfix)\n1 Organiser");
        e.execute("lsp code-action 0").unwrap();
        assert!(
            e.active_document()
                .unwrap()
                .buffer()
                .to_string()
                .starts_with("static int nouveau;")
        );
        e.execute("lsp code-action 1").unwrap();
        wait_until(&mut e, |_| {
            methods(&received).contains(&"workspace/executeCommand".to_owned())
        });
        let executed = received
            .lock()
            .unwrap()
            .iter()
            .find(|(m, _)| m == "workspace/executeCommand")
            .map(|(_, p)| p.clone())
            .unwrap();
        assert_eq!(executed, json!({"command": "organiser", "arguments": [1]}));
    }
}
