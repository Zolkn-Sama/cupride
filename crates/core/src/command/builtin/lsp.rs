//! Groupe `lsp` : serveurs de langage.

use clap::Arg;
use clap::builder::PossibleValuesParser;

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "lsp",
        "status",
        "État des serveurs de langage : langage, racine, état, programme, documents",
        |editor, _| {
            let lines = editor.lsp().status();
            Ok(CommandOutput::message(if lines.is_empty() {
                "aucun serveur de langage lancé".to_owned()
            } else {
                lines.join("\n")
            }))
        },
    ))?;
    registry.register(
        CommandDef::new(
            "lsp",
            "restart",
            "Relance les serveurs du langage du document actif (ou du langage donné)",
            |editor, args| {
                let language = match args.get_one::<String>("langage") {
                    Some(language) => language.clone(),
                    None => editor
                        .active_document()
                        .and_then(|d| d.language())
                        .ok_or_else(|| {
                            CommandError::Failed("langage du document actif inconnu".to_owned())
                        })?
                        .to_owned(),
                };
                let keys: Vec<_> = editor
                    .lsp
                    .servers
                    .keys()
                    .filter(|k| k.language.eq_ignore_ascii_case(&language))
                    .cloned()
                    .collect();
                for key in &keys {
                    editor.lsp.restart(key);
                }
                // Les documents sont réannoncés ; un serveur jamais lancé l'est maintenant.
                editor.sync_lsp();
                Ok(CommandOutput::message(match keys.len() {
                    0 => format!("serveur de langage {language} lancé"),
                    1 => format!("serveur de langage {language} relancé"),
                    n => format!("{n} serveurs de langage {language} relancés"),
                }))
            },
        )
        .arg(Arg::new("langage").help("Langage (nom affiché : Rust, C…)")),
    )?;
    registry.register(
        CommandDef::new(
            "lsp",
            "trace",
            "Journal du trafic avec les serveurs (cible cupride_lsp::trafic) : on, off ou toggle",
            |editor, args| {
                let trace = match args.get_one::<String>("etat").map(String::as_str) {
                    Some("on") => true,
                    Some("off") => false,
                    _ => !editor.lsp().trace(),
                };
                editor.lsp_mut().set_trace(trace);
                Ok(CommandOutput::message(if trace {
                    "journal du trafic LSP : activé"
                } else {
                    "journal du trafic LSP : désactivé"
                }))
            },
        )
        .arg(
            Arg::new("etat")
                .value_parser(PossibleValuesParser::new(["on", "off", "toggle"]))
                .help("on, off ou toggle"),
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::command::CommandOutput;
    use crate::editor::Editor;
    use crate::lsp::testing::{Received, launcher, methods, wait_until};
    use crate::lsp::{MAX_RESTARTS, ServerState};

    fn editor_with_server() -> (
        Editor,
        Received,
        std::sync::Arc<std::sync::Mutex<usize>>,
        tempfile::TempDir,
    ) {
        let received = Received::default();
        let (launch, launches) = launcher(received.clone(), "utf-16", Vec::new());
        let mut editor = Editor::new();
        editor.lsp_mut().set_launcher(launch);
        let dir = tempfile::tempdir().unwrap();
        (editor, received, launches, dir)
    }

    fn running(editor: &Editor) -> bool {
        editor
            .lsp
            .servers
            .values()
            .all(|s| s.state == ServerState::Running)
    }

    fn message(output: CommandOutput) -> String {
        match output {
            CommandOutput::Message(m) => m,
            CommandOutput::None => String::new(),
        }
    }

    #[test]
    fn cycle_de_vie_et_documents() {
        let (mut editor, received, launches, dir) = editor_with_server();
        std::fs::write(dir.path().join("a.c"), "int a;\n").unwrap();
        std::fs::write(dir.path().join("b.c"), "int b;\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "texte\n").unwrap();
        editor.open(dir.path().join("a.c")).unwrap();
        editor.open(dir.path().join("b.c")).unwrap();
        editor.open(dir.path().join("notes.txt")).unwrap();
        wait_until(&mut editor, |e| running(e) && methods(&received).len() >= 4);
        assert_eq!(
            *launches.lock().unwrap(),
            1,
            "un serveur pour les deux fichiers C"
        );
        assert_eq!(
            methods(&received),
            [
                "initialize",
                "initialized",
                "textDocument/didOpen",
                "textDocument/didOpen"
            ]
        );
        let init = received.lock().unwrap()[0].1.clone();
        assert_eq!(
            init["capabilities"]["general"]["positionEncodings"][0],
            "utf-8"
        );
        assert!(init["rootUri"].as_str().unwrap().starts_with("file://"));
        // Modification, enregistrement, fermeture.
        editor.open(dir.path().join("a.c")).unwrap();
        editor.execute("edit insert 'x'").unwrap();
        editor.execute("file save").unwrap();
        editor.execute("file close").unwrap();
        wait_until(&mut editor, |_| methods(&received).len() >= 7);
        assert_eq!(
            methods(&received)[4..],
            [
                "textDocument/didChange",
                "textDocument/didSave",
                "textDocument/didClose"
            ]
        );
        let status = message(editor.execute("lsp status").unwrap());
        assert!(status.starts_with("C — "), "{status}");
        assert!(status.contains("actif (clangd"), "{status}");
        assert!(status.contains("UTF-16, 1 document)"), "{status}");
        // Arrêt propre.
        editor.shutdown_lsp();
        let methods = methods(&received);
        assert_eq!(methods[methods.len() - 2..], ["shutdown", "exit"]);
    }

    #[test]
    fn plantages_relances_puis_abandon() {
        let (mut editor, received, launches, dir) = editor_with_server();
        std::fs::write(dir.path().join("a.c"), "int a;\n").unwrap();
        editor.open(dir.path().join("a.c")).unwrap();
        for attempt in 1..=MAX_RESTARTS {
            wait_until(&mut editor, |e| running(e) && editor_has_open(e));
            let server = editor.lsp.servers.values_mut().next().unwrap();
            server.notify("test/crash", serde_json::Value::Null);
            wait_until(&mut editor, |_| *launches.lock().unwrap() == attempt + 1);
        }
        // Le document est réannoncé au serveur relancé.
        let opens = |received: &Received| {
            methods(received)
                .iter()
                .filter(|m| *m == "textDocument/didOpen")
                .count()
        };
        wait_until(&mut editor, |e| {
            running(e) && opens(&received) == MAX_RESTARTS + 1
        });
        let warnings = editor
            .notifications()
            .history()
            .filter(|n| n.message.contains("planté"))
            .count();
        assert_eq!(warnings, MAX_RESTARTS);
        // Un plantage de trop : abandon.
        let server = editor.lsp.servers.values_mut().next().unwrap();
        server.notify("test/crash", serde_json::Value::Null);
        wait_until(&mut editor, |e| {
            e.lsp
                .servers
                .values()
                .all(|s| matches!(s.state, ServerState::Stopped(_)))
        });
        assert!(
            editor
                .notifications()
                .history()
                .any(|n| n.message.contains("lsp restart pour le relancer"))
        );
        // lsp restart le relance.
        editor.execute("lsp restart").unwrap();
        wait_until(&mut editor, |e| running(e) && editor_has_open(e));
        assert_eq!(*launches.lock().unwrap(), MAX_RESTARTS + 2);
    }

    fn editor_has_open(editor: &Editor) -> bool {
        !editor.lsp.documents.is_empty()
    }

    /// `contentChanges` des `didChange` reçus.
    fn changes(received: &Received) -> Vec<serde_json::Value> {
        received
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == "textDocument/didChange")
            .map(|(_, p)| p["contentChanges"].clone())
            .collect()
    }

    fn incremental(encoding: &'static str) -> Vec<serde_json::Value> {
        let received = Received::default();
        let (launch, _) = launcher(received.clone(), encoding, Vec::new());
        let mut editor = Editor::new();
        editor.lsp_mut().set_launcher(launch);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.c"), "int 😀;\n").unwrap();
        editor.open(dir.path().join("a.c")).unwrap();
        wait_until(&mut editor, |e| running(e));
        // Après l'emoji, sur deux curseurs (une transaction de deux modifications).
        editor.execute("edit goto 1:7").unwrap();
        editor.execute("edit insert 'x'").unwrap();
        editor.execute("edit goto 2:1").unwrap();
        editor.execute("edit add-cursor up").unwrap();
        editor.execute("edit insert '𝄞'").unwrap();
        wait_until(&mut editor, |_| changes(&received).len() == 2);
        // Rechargé depuis le disque : texte complet.
        editor.execute("file reload --force").unwrap();
        wait_until(&mut editor, |_| changes(&received).len() == 3);
        changes(&received)
    }

    #[test]
    fn modifications_incrementales_en_utf16_et_utf8() {
        use serde_json::json;
        let pos = |line: u64, character: u64| json!({"line": line, "character": character});
        let utf16 = incremental("utf-16");
        // Après « int 😀; » : l'emoji compte 2 unités UTF-16, 4 octets.
        assert_eq!(
            utf16[0],
            json!([{ "range": {"start": pos(0, 7), "end": pos(0, 7)}, "text": "x" }])
        );
        assert_eq!(
            utf16[1],
            json!([
                { "range": {"start": pos(0, 0), "end": pos(0, 0)}, "text": "𝄞" },
                { "range": {"start": pos(1, 0), "end": pos(1, 0)}, "text": "𝄞" },
            ]),
            "seconde modification exprimée après la première (même ligne, rien ne bouge avant elle)"
        );
        assert_eq!(
            utf16[2],
            json!([{ "text": "int 😀;\n" }]),
            "rechargement : texte complet"
        );
        let utf8 = incremental("utf-8");
        assert_eq!(
            utf8[0],
            json!([{ "range": {"start": pos(0, 9), "end": pos(0, 9)}, "text": "x" }])
        );
    }

    #[test]
    fn serveur_introuvable() {
        let mut editor = Editor::new();
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(
            &config,
            "[languages.C]\nlsp_command = \"cupride-serveur-absent\"\n",
        )
        .unwrap();
        editor.apply_config(crate::config::load(&config).config);
        std::fs::write(dir.path().join("a.c"), "int a;\n").unwrap();
        editor.open(dir.path().join("a.c")).unwrap();
        let notice = editor
            .notifications()
            .history()
            .find(|n| n.message.contains("introuvable"))
            .expect("notification")
            .message
            .clone();
        assert!(
            notice.contains("« cupride-serveur-absent » introuvable pour C"),
            "{notice}"
        );
        assert!(
            notice.contains("brew install llvm"),
            "comment l'installer : {notice}"
        );
        let status = message(editor.execute("lsp status").unwrap());
        assert!(status.contains("arrêté (introuvable)"), "{status}");
        // Pas de nouvelle tentative à chaque commande.
        editor.execute("edit insert 'x'").unwrap();
        let count = editor
            .notifications()
            .history()
            .filter(|n| n.message.contains("introuvable"))
            .count();
        assert_eq!(count, 1);
    }

    #[test]
    fn langage_sans_serveur_et_desactive() {
        let (mut editor, received, launches, dir) = editor_with_server();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "[lsp]\nenabled = false\n").unwrap();
        editor.apply_config(crate::config::load(&config).config);
        std::fs::write(dir.path().join("a.c"), "int a;\n").unwrap();
        editor.open(dir.path().join("a.c")).unwrap();
        assert_eq!(*launches.lock().unwrap(), 0);
        assert!(methods(&received).is_empty());
        assert_eq!(
            message(editor.execute("lsp status").unwrap()),
            "aucun serveur de langage lancé"
        );
        assert_eq!(
            message(editor.execute("lsp trace on").unwrap()),
            "journal du trafic LSP : activé"
        );
    }
}
