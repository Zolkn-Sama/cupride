//! `lsp format` : mise en forme par le serveur de langage.

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "lsp",
        "format",
        "Met en forme le document, ou la sélection, par le serveur de langage (Maj+Alt+F)",
        |editor, _| {
            let id = editor.active_id().ok_or(CommandError::NoActiveDocument)?;
            if editor.lsp_target(id).is_none() {
                return Err(editor.no_server_error());
            }
            if !editor.request_format(id, true, false)? {
                let language = editor
                    .active_document()
                    .and_then(|d| d.language())
                    .unwrap_or_default();
                return Err(CommandError::Failed(format!(
                    "le serveur de langage {language} ne met pas en forme"
                )));
            }
            Ok(CommandOutput::None)
        },
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::editor::Editor;
    use crate::lsp::ServerState;
    use crate::lsp::testing::{Received, launcher, methods, wait_until};

    fn editor(format: serde_json::Value) -> (Editor, Received, tempfile::TempDir) {
        let received = Received::default();
        let (launch, _) = launcher(
            received.clone(),
            "utf-16",
            vec![
                (
                    "initialize",
                    json!({"documentFormattingProvider": true, "documentRangeFormattingProvider": true}),
                ),
                ("textDocument/formatting", format.clone()),
                ("textDocument/rangeFormatting", format),
            ],
        );
        let mut editor = Editor::new();
        editor.lsp_mut().set_launcher(launch);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.c"), "int  x ;\n").unwrap();
        editor.open(dir.path().join("a.c")).unwrap();
        wait_until(&mut editor, |e| {
            e.lsp
                .servers
                .values()
                .all(|s| s.state == ServerState::Running)
        });
        (editor, received, dir)
    }

    fn edits() -> serde_json::Value {
        let range = |a: u64, b: u64| json!({"start": {"line": 0, "character": a}, "end": {"line": 0, "character": b}});
        json!([{"range": range(3, 5), "newText": " "}, {"range": range(6, 7), "newText": ""}])
    }

    #[test]
    fn mise_en_forme_du_document_et_de_la_selection() {
        let (mut e, received, _dir) = editor(edits());
        e.execute("lsp format").unwrap();
        wait_until(&mut e, |e| {
            e.active_document().unwrap().buffer().to_string() == "int x;\n"
        });
        assert!(methods(&received).contains(&"textDocument/formatting".to_owned()));
        let options = received
            .lock()
            .unwrap()
            .iter()
            .find(|(m, _)| m == "textDocument/formatting")
            .unwrap()
            .1["options"]
            .clone();
        assert_eq!(options["tabSize"], 4);
        // Sélection : mise en forme de la plage.
        e.execute("edit select-all").unwrap();
        e.execute("lsp format").unwrap();
        wait_until(&mut e, |_| {
            methods(&received).contains(&"textDocument/rangeFormatting".to_owned())
        });
    }

    #[test]
    fn mise_en_forme_a_l_enregistrement() {
        let (mut e, _received, dir) = editor(edits());
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "[languages.C]\nformat_on_save = true\n").unwrap();
        e.apply_config(crate::config::load(&config).config);
        // Après les plages modifiées par le serveur (réponse fixe du faux serveur).
        e.execute("edit move line-end").unwrap();
        e.execute("edit insert '//'").unwrap();
        e.execute("file save").unwrap();
        // Enregistré à l'arrivée de la mise en forme seulement.
        let path = dir.path().join("a.c");
        wait_until(&mut e, |_| {
            std::fs::read_to_string(&path).unwrap().contains("//")
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "int x;//\n");
    }

    #[test]
    fn enregistre_sans_attendre_un_serveur_muet() {
        let (mut e, _received, dir) = editor(serde_json::Value::Null);
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "[editor]\nformat_on_save = true\n").unwrap();
        e.apply_config(crate::config::load(&config).config);
        e.execute("edit insert 'y'").unwrap();
        e.execute("file save").unwrap();
        let deadline = e.lsp_deadline().expect("attente");
        // Attente dépassée : enregistré tel quel.
        e.lsp_timeouts(deadline);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.c")).unwrap(),
            "yint  x ;\n"
        );
        assert!(e.lsp_deadline().is_none());
    }
}
