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
}
