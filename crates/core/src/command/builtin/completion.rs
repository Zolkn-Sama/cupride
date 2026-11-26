//! Groupes `completion` et `snippet` : propositions des serveurs de langage, zones des
//! snippets.

use clap::Arg;

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "completion",
        "trigger",
        "Demande des propositions de complétion au curseur (Ctrl+Espace)",
        |editor, _| {
            editor.request_completion(None, true)?;
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(
        CommandDef::new(
            "completion",
            "accept",
            "Insère la proposition choisie (ou celle de rang --index, à partir de 0)",
            |editor, args| {
                let index = args.get_one::<usize>("index").copied();
                Ok(if editor.accept_completion(index)? {
                    CommandOutput::None
                } else {
                    CommandOutput::message("aucune proposition de complétion")
                })
            },
        )
        .arg(
            Arg::new("index")
                .long("index")
                .value_parser(clap::value_parser!(usize))
                .help("Rang parmi les propositions affichées"),
        ),
    )?;
    registry.register(CommandDef::new(
        "completion",
        "next",
        "Choisit la proposition suivante",
        |editor, _| {
            editor.move_completion(1);
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(CommandDef::new(
        "completion",
        "previous",
        "Choisit la proposition précédente",
        |editor, _| {
            editor.move_completion(-1);
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(CommandDef::new(
        "completion",
        "cancel",
        "Ferme les propositions de complétion",
        |editor, _| {
            editor.completion = None;
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(CommandDef::new(
        "completion",
        "list",
        "Propositions affichées, la choisie marquée d'un « > »",
        |editor, _| {
            let Some(completion) = editor.completion() else {
                return Ok(CommandOutput::message("aucune proposition de complétion"));
            };
            let lines: Vec<String> = completion
                .shown()
                .enumerate()
                .map(|(index, item)| {
                    let mark = if index == completion.selected() {
                        ">"
                    } else {
                        " "
                    };
                    let kind = item.kind.map(|k| format!(" ({k})")).unwrap_or_default();
                    format!("{mark} {}{kind}", item.label)
                })
                .collect();
            Ok(CommandOutput::message(lines.join("\n")))
        },
    ))?;
    registry.register(CommandDef::new(
        "snippet",
        "next",
        "Zone suivante du snippet inséré (Tab)",
        |editor, _| {
            Ok(if editor.snippet_step(true) {
                CommandOutput::None
            } else {
                CommandOutput::message("aucun snippet en cours")
            })
        },
    ))?;
    registry.register(CommandDef::new(
        "snippet",
        "previous",
        "Zone précédente du snippet inséré (Maj+Tab)",
        |editor, _| {
            Ok(if editor.snippet_step(false) {
                CommandOutput::None
            } else {
                CommandOutput::message("aucun snippet en cours")
            })
        },
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::command::CommandOutput;
    use crate::editor::Editor;
    use crate::lsp::ServerState;
    use crate::lsp::testing::{Received, launcher, methods, wait_until};

    fn editor(
        text: &str,
        answers: Vec<(&'static str, serde_json::Value)>,
    ) -> (Editor, Received, tempfile::TempDir) {
        let received = Received::default();
        let mut answers = answers;
        answers.push((
            "initialize",
            json!({"completionProvider": {"triggerCharacters": ["."], "resolveProvider": true}}),
        ));
        let (launch, _) = launcher(received.clone(), "utf-16", answers);
        let mut editor = Editor::new();
        editor.lsp_mut().set_launcher(launch);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.c"), text).unwrap();
        editor.open(dir.path().join("a.c")).unwrap();
        wait_until(&mut editor, |e| {
            e.lsp
                .servers
                .values()
                .all(|s| s.state == ServerState::Running)
        });
        (editor, received, dir)
    }

    fn text(editor: &Editor) -> String {
        editor.active_document().unwrap().buffer().to_string()
    }

    fn list(editor: &mut Editor) -> String {
        match editor.execute("completion list").unwrap() {
            CommandOutput::Message(m) => m,
            CommandOutput::None => String::new(),
        }
    }

    fn items() -> serde_json::Value {
        json!({"isIncomplete": false, "items": [
            {"label": "printf", "kind": 3, "sortText": "1", "insertTextFormat": 2, "insertText": "printf(${1:format}, ${2:args})$0"},
            {"label": "puts", "kind": 3, "sortText": "2"},
            {"label": "point", "kind": 22, "sortText": "3", "additionalTextEdits": [
                {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "#include \"point.h\"\n"}
            ]},
        ]})
    }

    #[test]
    fn propositions_filtrees_pendant_la_frappe_puis_inserees() {
        let (mut e, received, _dir) = editor("", vec![("textDocument/completion", items())]);
        // La frappe d'un mot demande des propositions, sans attendre.
        e.run("edit type", &["p".to_owned()]).unwrap();
        assert!(e.completion().is_none(), "pas encore de réponse");
        wait_until(&mut e, |e| e.completion().is_some());
        assert_eq!(
            list(&mut e),
            "> printf (fonction)\n  puts (fonction)\n  point (structure)"
        );
        // Les frappes suivantes filtrent sur place, sans nouvelle requête.
        e.run("edit type", &["u".to_owned()]).unwrap();
        assert_eq!(list(&mut e), "> puts (fonction)");
        e.execute("edit delete-backward").unwrap();
        e.run("edit type", &["o".to_owned()]).unwrap();
        assert_eq!(list(&mut e), "> point (structure)");
        let requests = methods(&received)
            .iter()
            .filter(|m| *m == "textDocument/completion")
            .count();
        assert_eq!(requests, 1);
        // Entrée insère la proposition, et son import.
        e.execute("edit newline").unwrap();
        assert_eq!(text(&e), "#include \"point.h\"\npoint");
        assert!(e.completion().is_none());
        assert_eq!(
            e.active_document().unwrap().selections().primary().head,
            text(&e).len()
        );
    }

    #[test]
    fn snippet_et_ses_zones() {
        let (mut e, _received, _dir) =
            editor("int x;\n", vec![("textDocument/completion", items())]);
        e.execute("edit move doc-end").unwrap();
        e.execute("completion trigger").unwrap();
        wait_until(&mut e, |e| e.completion().is_some());
        // Tab insère le snippet ; ses zones se remplissent puis se parcourent avec Tab.
        e.execute("edit indent").unwrap();
        assert_eq!(text(&e), "int x;\nprintf(format, args)");
        let selected = |e: &Editor| {
            let d = e.active_document().unwrap();
            let s = d.selections().primary();
            d.buffer().to_string()[s.range()].to_owned()
        };
        assert_eq!(selected(&e), "format");
        e.run("edit type", &["\"%d\"".to_owned()]).unwrap();
        e.execute("completion cancel").unwrap();
        e.execute("edit indent").unwrap();
        assert_eq!(selected(&e), "args");
        e.execute("edit outdent").unwrap();
        assert_eq!(
            selected(&e),
            "\"%d\"",
            "zone précédente, agrandie par la frappe"
        );
        e.execute("edit indent").unwrap();
        e.run("edit insert", &["x".to_owned()]).unwrap();
        e.execute("edit indent").unwrap();
        assert_eq!(text(&e), "int x;\nprintf(\"%d\", x)");
        let head = e.active_document().unwrap().selections().primary().head;
        assert_eq!(head, text(&e).len(), "fin du snippet");
        assert!(e.active_document().unwrap().snippet.is_none());
        // Tab indente de nouveau.
        e.execute("edit indent").unwrap();
        assert!(
            text(&e).ends_with("x)    ") || text(&e).ends_with("x)\t") || text(&e).ends_with(" ")
        );
    }

    #[test]
    fn caractere_declencheur_navigation_echap_et_documentation() {
        let (mut e, received, _dir) = editor(
            "",
            vec![
                ("textDocument/completion", items()),
                (
                    "completionItem/resolve",
                    json!({"label": "puts", "documentation": "Écrit une ligne."}),
                ),
            ],
        );
        e.run("edit type", &["s".to_owned()]).unwrap();
        wait_until(&mut e, |e| e.completion().is_some());
        e.execute("edit keep-primary").unwrap();
        assert!(e.completion().is_none(), "Échap ferme");
        // Après « . » : demande avec le caractère déclencheur.
        e.run("edit type", &[".".to_owned()]).unwrap();
        wait_until(&mut e, |e| e.completion().is_some());
        let context = received
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(m, _)| m == "textDocument/completion")
            .map(|(_, p)| p["context"].clone())
            .unwrap();
        assert_eq!(context, json!({"triggerKind": 2, "triggerCharacter": "."}));
        e.execute("edit move down").unwrap();
        assert!(list(&mut e).contains("> puts"));
        wait_until(&mut e, |e| {
            e.completion()
                .and_then(|c| c.selected_item())
                .and_then(|i| i.documentation.clone())
                .is_some()
        });
        assert_eq!(
            e.completion()
                .unwrap()
                .selected_item()
                .unwrap()
                .documentation
                .as_deref(),
            Some("Écrit une ligne.")
        );
        // Le curseur quitte le mot : fermé.
        e.execute("edit move left").unwrap();
        e.execute("edit move left").unwrap();
        assert!(e.completion().is_none());
    }

    #[test]
    fn sans_serveur() {
        let mut e = Editor::new();
        e.insert_document(crate::Document::from_text("x"));
        let error = e.execute("completion trigger").unwrap_err();
        assert_eq!(
            error.to_string(),
            "langage du document inconnu : pas de serveur de langage"
        );
        e.run("edit type", &["a".to_owned()]).unwrap();
        assert!(e.completion().is_none());
    }
}
