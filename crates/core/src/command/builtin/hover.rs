//! `lsp hover` : informations du serveur de langage sur le symbole sous le curseur.

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "lsp",
        "hover",
        "Type et documentation du symbole sous le curseur, dans une infobulle (mod+k mod+i)",
        |editor, _| {
            let id = editor.active_id().ok_or(CommandError::NoActiveDocument)?;
            let head = editor
                .active_document()
                .map(|d| d.selections().primary().head)
                .unwrap_or_default();
            if !editor.request_hover(id, head, false) {
                return Err(editor.no_server_error());
            }
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(CommandDef::new(
        "lsp",
        "signature",
        "Signature de l'appel sous le curseur, paramètre actif en valeur (mod+shift+espace)",
        |editor, _| {
            editor.request_signature(true)?;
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
    use crate::lsp::testing::{Received, launcher, wait_until};

    #[test]
    fn survol_au_curseur() {
        let received = Received::default();
        let (launch, _) = launcher(
            received.clone(),
            "utf-16",
            vec![
                ("initialize", json!({"hoverProvider": true})),
                (
                    "textDocument/hover",
                    json!({
                        "contents": [{"language": "c", "value": "int x"}, "Une variable."],
                        "range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 5}},
                    }),
                ),
            ],
        );
        let mut editor = Editor::new();
        editor.lsp_mut().set_launcher(launch);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.c"), "int x;\n").unwrap();
        editor.open(dir.path().join("a.c")).unwrap();
        wait_until(&mut editor, |e| {
            e.lsp
                .servers
                .values()
                .all(|s| s.state == ServerState::Running)
        });
        editor.execute("edit goto 1:6").unwrap();
        editor.execute("lsp hover").unwrap();
        wait_until(&mut editor, |e| e.hover().is_some());
        let hover = editor.hover().unwrap();
        assert_eq!(hover.markdown, "```c\nint x\n```\n\n---\n\nUne variable.");
        assert_eq!(hover.offset, 4, "début du mot donné par le serveur");
        assert!(!hover.from_mouse);
        let params = received
            .lock()
            .unwrap()
            .iter()
            .find(|(m, _)| m == "textDocument/hover")
            .map(|(_, p)| p["position"].clone())
            .unwrap();
        assert_eq!(params, json!({"line": 0, "character": 5}));
        editor.clear_hover();
        assert!(editor.hover().is_none());
    }

    #[test]
    fn signature_et_indices() {
        let received = Received::default();
        let (launch, _) = launcher(
            received.clone(),
            "utf-16",
            vec![
                (
                    "initialize",
                    json!({"signatureHelpProvider": {"triggerCharacters": ["(", ","]}, "inlayHintProvider": true}),
                ),
                (
                    "textDocument/signatureHelp",
                    json!({"signatures": [{
                        "label": "int f(int a, char *b)",
                        "documentation": "Fait f.",
                        "parameters": [{"label": [6, 11]}, {"label": "char *b", "documentation": "Le texte."}],
                    }], "activeSignature": 0, "activeParameter": 1}),
                ),
                (
                    "textDocument/inlayHint",
                    json!([{"position": {"line": 0, "character": 5}, "label": [{"value": "a:"}], "paddingRight": true}]),
                ),
            ],
        );
        let mut editor = Editor::new();
        editor.lsp_mut().set_launcher(launch);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.c"), "int y = f\nint z;\n").unwrap();
        editor.open(dir.path().join("a.c")).unwrap();
        wait_until(&mut editor, |e| {
            e.lsp
                .servers
                .values()
                .all(|s| s.state == ServerState::Running)
        });
        // Indices : demandés dès que le serveur est prêt.
        wait_until(&mut editor, |e| {
            !e.active_document().unwrap().inlay_hints().is_empty()
        });
        assert_eq!(
            editor.active_document().unwrap().inlay_hints(),
            [(5, "a: ".to_owned())]
        );
        // Signature : déclenchée par « ( ».
        editor.execute("edit move line-end").unwrap();
        editor.run("edit type", &["(".to_owned()]).unwrap();
        wait_until(&mut editor, |e| e.signature().is_some());
        let signature = editor.signature().unwrap();
        assert_eq!(
            &signature.label[signature.active.clone().unwrap()],
            "char *b"
        );
        assert_eq!(
            signature.documentation.as_deref(),
            Some("Le texte.\n\nFait f.")
        );
        // Les indices suivent la frappe (décalés), puis sont redemandés.
        editor.execute("edit move doc-end").unwrap();
        assert!(editor.signature().is_none(), "autre ligne : fermée");
        editor.execute("edit move doc-start").unwrap();
        editor.execute("edit insert '//'").unwrap();
        assert_eq!(editor.active_document().unwrap().inlay_hints()[0].0, 7);
        assert!(editor.execute("view inlay-hints off").is_ok());
        assert!(editor.active_document().unwrap().inlay_hints().is_empty());
    }
}
