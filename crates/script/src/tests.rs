use std::fs;

use cupride_core::Editor;
use cupride_core::keymap::{KeyMatch, KeySequence, Platform};

use super::Script;

fn run(source: &str) -> (Editor, Option<Script>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("init.lua");
    fs::write(&path, source).unwrap();
    let mut editor = Editor::new();
    editor.new_document();
    let script = Script::load(&mut editor, &path);
    (editor, script, dir)
}

fn last_notification(editor: &Editor) -> String {
    editor
        .notifications()
        .history()
        .last()
        .map(|n| n.message.clone())
        .unwrap_or_default()
}

#[test]
fn sans_script() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = Editor::new();
    assert!(Script::load(&mut editor, &dir.path().join("init.lua")).is_none());
}

#[test]
fn commandes_et_notifications() {
    let (editor, script, _dir) = run(r#"
        cupride.execute("edit insert 'bonjour'")
        local message = cupride.execute("file list")
        cupride.notify("liste : " .. message, "warning")
        "#);
    assert!(script.is_some());
    assert_eq!(
        editor.active_document().unwrap().buffer().to_string(),
        "bonjour"
    );
    assert!(
        last_notification(&editor).starts_with("liste : "),
        "{}",
        last_notification(&editor)
    );
}

#[test]
fn raccourcis() {
    let (editor, script, _dir) = run(r#"cupride.bind("ctrl+alt+j", "edit undo")"#);
    assert_eq!(script.unwrap().bindings().len(), 1);
    let keys = KeySequence::parse("ctrl+alt+j", Platform::current()).unwrap();
    assert_eq!(
        editor.keymap().lookup(&keys.0),
        KeyMatch::Command("edit undo")
    );
}

#[test]
fn evenements() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.md");
    fs::write(&file, "texte").unwrap();
    let source = r#"
        enregistres = 0
        cupride.on("opened", function(doc)
            cupride.notify("ouvert : " .. doc.name .. " (" .. (doc.language or "?") .. ")")
        end)
        cupride.on("saved", function(doc)
            enregistres = enregistres + 1
            cupride.notify("enregistré " .. enregistres)
        end)
    "#;
    let path = dir.path().join("init.lua");
    fs::write(&path, source).unwrap();
    let mut editor = Editor::new();
    let script = Script::load(&mut editor, &path).unwrap();
    editor.open(&file).unwrap();
    assert!(script.pump(&mut editor));
    assert_eq!(last_notification(&editor), "ouvert : notes.md (Markdown)");
    editor.execute("file save").unwrap();
    editor.execute("file save").unwrap();
    script.pump(&mut editor);
    assert_eq!(last_notification(&editor), "enregistré 2");
    assert!(!script.pump(&mut editor), "rien de neuf");
}

#[test]
fn une_erreur_n_empeche_rien() {
    // Erreur de syntaxe : signalée, l'éditeur fonctionne.
    let (mut editor, script, _dir) = run("cupride.bind(");
    assert!(script.is_some());
    assert!(
        last_notification(&editor).contains("init.lua"),
        "{}",
        last_notification(&editor)
    );
    editor.execute("edit insert 'ok'").unwrap();

    // Ce qui précède l'erreur reste déclaré.
    let (editor, script, _dir) = run(r#"
        cupride.bind("ctrl+alt+k", "edit redo")
        cupride.execute("commande inconnue")
        "#);
    assert_eq!(script.unwrap().bindings().len(), 1);
    assert!(last_notification(&editor).contains("commande inconnue"));

    // Événement inconnu.
    let (editor, _script, _dir) = run(r#"cupride.on("rien", function() end)"#);
    assert!(last_notification(&editor).contains("événement inconnu"));
}

#[test]
fn boucle_sans_fin_arretee() {
    let start = std::time::Instant::now();
    let (editor, script, _dir) = run("while true do end");
    assert!(script.is_some());
    assert!(start.elapsed() < super::TIME_LIMIT * 3);
    assert!(
        last_notification(&editor).contains("arrêté"),
        "{}",
        last_notification(&editor)
    );
}

#[test]
fn erreur_dans_un_evenement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("init.lua");
    fs::write(
        &path,
        r#"cupride.on("modified", function() error("oups") end)"#,
    )
    .unwrap();
    let mut editor = Editor::new();
    editor.new_document();
    let script = Script::load(&mut editor, &path).unwrap();
    editor.execute("edit insert 'x'").unwrap();
    script.pump(&mut editor);
    assert!(last_notification(&editor).contains("oups"));
    // La fonction reste abonnée.
    editor.execute("edit insert 'y'").unwrap();
    assert!(script.pump(&mut editor));
}
