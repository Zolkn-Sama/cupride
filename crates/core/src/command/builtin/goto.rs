//! Navigation par le serveur de langage : définitions, références, symboles du projet.

use clap::Arg;

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};
use crate::lsp::features::LocationKind;

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    let kinds = [
        (
            "definition",
            "Va à la définition du symbole sous le curseur",
            LocationKind::Definition,
        ),
        (
            "declaration",
            "Va à la déclaration du symbole sous le curseur",
            LocationKind::Declaration,
        ),
        (
            "implementation",
            "Va à l'implémentation du symbole sous le curseur (plusieurs : dans le panneau des références)",
            LocationKind::Implementation,
        ),
        (
            "type-definition",
            "Va à la définition du type du symbole sous le curseur",
            LocationKind::TypeDefinition,
        ),
        (
            "references",
            "Références au symbole sous le curseur, dans le panneau des références",
            LocationKind::References,
        ),
    ];
    for (name, help, kind) in kinds {
        registry.register(CommandDef::new("lsp", name, help, move |editor, _| {
            editor.request_locations(kind)?;
            Ok(CommandOutput::None)
        }))?;
    }
    registry.register(
        CommandDef::new(
            "lsp",
            "workspace-symbols",
            "Demande aux serveurs les symboles du projet qui correspondent à la requête (ui workspace-symbols les montre dans un sélecteur)",
            |editor, args| {
                let query = args.get_one::<String>("requete").cloned().unwrap_or_default();
                if editor.request_workspace_symbols(&query) {
                    Ok(CommandOutput::None)
                } else {
                    Err(CommandError::Failed(
                        "aucun serveur de langage ne cherche les symboles du projet".to_owned(),
                    ))
                }
            },
        )
        .arg(Arg::new("requete").help("Partie du nom")),
    )?;
    registry.register(CommandDef::new(
        "ui",
        "workspace-symbols",
        "Symboles du projet dans un sélecteur : taper une partie d'un nom, Entrée pour y aller",
        |editor, _| {
            editor.request_ui(crate::UiRequest::WorkspaceSymbols);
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
    fn rien_trouve() {
        let (launch, _) = launcher(
            Received::default(),
            "utf-16",
            vec![("initialize", json!({"definitionProvider": true}))],
        );
        let mut e = Editor::new();
        e.lsp_mut().set_launcher(launch);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.c"), "int x;\n").unwrap();
        e.open(dir.path().join("a.c")).unwrap();
        wait_until(&mut e, |e| {
            e.lsp
                .servers
                .values()
                .all(|s| s.state == ServerState::Running)
        });
        e.execute("edit goto 1:5").unwrap();
        e.execute("lsp definition").unwrap();
        wait_until(&mut e, |e| {
            e.notifications()
                .history()
                .any(|n| n.message == "aucune définition trouvée pour « x »")
        });
        let error = e.execute("lsp references").unwrap_err();
        assert_eq!(
            error.to_string(),
            "le serveur de langage C ne cherche pas les références"
        );
    }

    #[test]
    fn definitions_references_et_symboles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(
            root.join("a.c"),
            "int f(void);\nint main(void) { return f(); }\n",
        )
        .unwrap();
        std::fs::write(root.join("b.c"), "int f(void) {\n    return 1;\n}\n").unwrap();
        let uri = |name: &str| crate::lsp::uri::path_to_uri(&root.join(name));
        let loc = |name: &str, line: u64, character: u64| {
            json!({"uri": uri(name), "range": {
                "start": {"line": line, "character": character},
                "end": {"line": line, "character": character + 1}}})
        };
        let (launch, _) = launcher(
            Received::default(),
            "utf-16",
            vec![
                (
                    "initialize",
                    json!({"definitionProvider": true, "referencesProvider": true, "workspaceSymbolProvider": true}),
                ),
                (
                    "textDocument/definition",
                    json!([{"targetUri": uri("b.c"),
                    "targetRange": {"start": {"line": 0, "character": 0}, "end": {"line": 2, "character": 1}},
                    "targetSelectionRange": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 5}}}]),
                ),
                (
                    "textDocument/references",
                    json!([loc("a.c", 0, 4), loc("a.c", 1, 24), loc("b.c", 0, 4)]),
                ),
                (
                    "workspace/symbol",
                    json!([{"name": "f", "kind": 12, "containerName": "", "location": loc("b.c", 0, 4)}]),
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
        // Définition unique : on y va.
        e.execute("edit goto 2:25").unwrap();
        e.execute("lsp definition").unwrap();
        wait_until(&mut e, |e| {
            e.active_document().unwrap().display_name() == "b.c"
        });
        assert_eq!(e.active_document().unwrap().selections().primary().head, 4);
        // Retour arrière : au curseur d'avant.
        e.execute("nav back").unwrap();
        assert_eq!(e.active_document().unwrap().display_name(), "a.c");
        let head = e.active_document().unwrap().selections().primary().head;
        assert_eq!(head, "int f(void);\nint main(void) { return ".len());
        // Références : panneau.
        e.execute("lsp references").unwrap();
        wait_until(&mut e, |e| !e.references.files.is_empty());
        let list = e.location_list("references").unwrap();
        assert_eq!(list.title, "3 références de « f »");
        assert_eq!(list.files.len(), 2);
        assert_eq!(
            list.files[0].items[1].text,
            "int main(void) { return f(); }"
        );
        assert_eq!(
            (list.files[0].items[1].line, list.files[0].items[1].column),
            (2, 25)
        );
        assert!(
            e.workspace()
                .panels()
                .any(|p| p.kind().as_str() == "references")
        );
        // Symboles du projet.
        e.execute("lsp workspace-symbols f").unwrap();
        wait_until(&mut e, |e| !e.workspace_symbols().is_empty());
        let symbol = &e.workspace_symbols()[0];
        assert_eq!(
            (
                symbol.name.as_str(),
                symbol.kind,
                symbol.container.as_deref()
            ),
            ("f", "fonction", None)
        );
        assert!(e.open_workspace_symbol(0));
        assert_eq!(e.active_document().unwrap().display_name(), "b.c");
    }
}
