//! Débogage avec un vrai adaptateur, `lldb-dap`, d'un programme C compilé pour l'occasion.
//! `cargo test -p cupride-core --test debug_lldb -- --ignored` (lldb-dap et cc requis).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cupride_core::Editor;
use cupride_core::debug::{ConsoleKind, DebugConfig};

const PROGRAM: &str = "#include <stdio.h>\n\nint carre(int n) {\n    int r = n * n;\n    return r;\n}\n\nint main(void) {\n    int x = carre(7);\n    printf(\"bonjour %d\\n\", x);\n    return 3;\n}\n";

/// Compile le programme dans `dir` ; renvoie (source, exécutable).
pub fn compile(dir: &Path) -> (PathBuf, PathBuf) {
    let source = dir.join("main.c");
    std::fs::write(&source, PROGRAM).expect("source");
    let binary = dir.join("demo");
    let status = std::process::Command::new("cc")
        .args(["-g", "-O0", "-o"])
        .arg(&binary)
        .arg(&source)
        .status()
        .expect("cc");
    assert!(status.success());
    (source, binary)
}

/// Programme de l'adaptateur : `LLDB_DAP`, sinon `lldb-dap`.
pub fn adapter() -> String {
    std::env::var("LLDB_DAP").unwrap_or_else(|_| "lldb-dap".to_owned())
}

/// Relève les messages de l'adaptateur jusqu'à `done` (20 s au plus).
pub fn wait(editor: &mut Editor, mut done: impl FnMut(&Editor) -> bool) {
    let start = Instant::now();
    while !done(editor) {
        editor.poll_debug();
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "attente trop longue : {:?}",
            editor.debugger().console()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "lldb-dap et cc requis"]
fn lancer_un_programme_c() {
    let dir = tempfile::tempdir().expect("dossier");
    let (_, binary) = compile(dir.path());
    let mut editor = Editor::new();
    editor
        .debug_start(&DebugConfig {
            name: "démo".to_owned(),
            adapter: Some(adapter()),
            program: Some(binary.to_string_lossy().into_owned()),
            ..DebugConfig::default()
        })
        .expect("lancé");
    wait(&mut editor, |e| !e.debugger().is_active());
    let console = editor.debugger().console();
    assert!(
        console
            .iter()
            .any(|l| matches!(l.kind, ConsoleKind::Output(_)) && l.text.contains("bonjour 49")),
        "{console:?}"
    );
    assert!(
        console
            .iter()
            .any(|l| l.text == "■ programme terminé (code 3)"),
        "{console:?}"
    );
}

#[test]
#[ignore = "lldb-dap et cc requis"]
fn points_d_arret_conditionnel_et_de_journalisation() {
    use cupride_core::debug::Breakpoint;
    let dir = tempfile::tempdir().expect("dossier");
    let (source, binary) = compile(dir.path());
    let mut editor = Editor::new();
    // Ligne 4 (`int r = n * n;`) : journal ; ligne 10 (`printf`) : arrêt si x vaut 49 ;
    // ligne 30 : pas de code, refusé par l'adaptateur.
    editor.set_breakpoint(
        &source,
        Breakpoint {
            log_message: Some("n vaut {n}".to_owned()),
            ..Breakpoint::at(3)
        },
    );
    editor.set_breakpoint(
        &source,
        Breakpoint {
            condition: Some("x == 49".to_owned()),
            ..Breakpoint::at(9)
        },
    );
    editor.toggle_breakpoint(&source, 29);
    editor
        .debug_start(&DebugConfig {
            name: "démo".to_owned(),
            adapter: Some(adapter()),
            program: Some(binary.to_string_lossy().into_owned()),
            ..DebugConfig::default()
        })
        .expect("lancé");
    wait(&mut editor, |e| {
        e.debugger().session().and_then(|s| s.frame()).is_some()
    });
    let session = editor.debugger().session().expect("session");
    let frame = session.frame().expect("cadre");
    assert_eq!((frame.name.as_str(), frame.line), ("main", 10), "{frame:?}");
    assert_eq!(
        session.stop().map(|s| s.reason.as_str()),
        Some("breakpoint")
    );
    let debugger = editor.debugger();
    assert!(
        debugger
            .breakpoint_status(&source, 9)
            .is_some_and(|s| s.verified)
    );
    assert!(
        debugger
            .console()
            .iter()
            .any(|l| l.text.contains("n vaut 7")),
        "{:?}",
        debugger.console()
    );
    editor.debug_stop().expect("arrêt");
    wait(&mut editor, |e| !e.debugger().is_active());
}

#[test]
#[ignore = "lldb-dap et cc requis"]
fn pas_a_pas() {
    use cupride_core::debug::Control;
    let dir = tempfile::tempdir().expect("dossier");
    let (source, binary) = compile(dir.path());
    let mut editor = Editor::new();
    // Ligne 9 : `int x = carre(7);`. Sur le chemin tel que le compilateur l'a noté (lldb ne
    // résout pas les liens : /var et /private/var sous macOS).
    editor.toggle_breakpoint(&source, 8);
    let source = source.canonicalize().expect("chemin");
    editor
        .debug_start(&DebugConfig {
            name: "démo".to_owned(),
            adapter: Some(adapter()),
            program: Some(binary.to_string_lossy().into_owned()),
            ..DebugConfig::default()
        })
        .expect("lancé");
    let at = |editor: &mut Editor, function: &str, line: usize| {
        wait(editor, |e| {
            e.debugger()
                .session()
                .and_then(|s| s.frame())
                .is_some_and(|f| f.name.contains(function) && f.line == line)
        });
        let (path, current, top) = editor.debugger().execution_point().expect("point");
        assert_eq!((path, current + 1, top), (source.as_path(), line, true));
        assert_eq!(
            editor.active_document().and_then(|d| d.path()),
            Some(source.as_path())
        );
    };
    at(&mut editor, "main", 9);
    editor.debug_control(Control::StepIn).expect("entrer");
    at(&mut editor, "carre", 4);
    editor.debug_control(Control::StepOut).expect("sortir");
    wait(&mut editor, |e| {
        e.debugger()
            .session()
            .and_then(|s| s.frame())
            .is_some_and(|f| f.name.contains("main"))
    });
    editor.debug_control(Control::StepOver).expect("suivante");
    at(&mut editor, "main", 10);
    editor.debug_control(Control::Continue).expect("continuer");
    wait(&mut editor, |e| !e.debugger().is_active());
    assert!(
        editor
            .debugger()
            .console()
            .iter()
            .any(|l| l.text == "■ programme terminé (code 3)")
    );
}

#[test]
#[ignore = "lldb-dap et cc requis"]
fn inspecter_les_variables() {
    use cupride_core::debug::ConsoleKind as Kind;
    let dir = tempfile::tempdir().expect("dossier");
    let (source, binary) = compile(dir.path());
    let mut editor = Editor::new();
    // Ligne 5 (`return r;`) de carre : n et r connus.
    editor.toggle_breakpoint(&source, 4);
    editor.debug_watch("n + r");
    editor
        .debug_start(&DebugConfig {
            name: "démo".to_owned(),
            adapter: Some(adapter()),
            program: Some(binary.to_string_lossy().into_owned()),
            ..DebugConfig::default()
        })
        .expect("lancé");
    wait(&mut editor, |e| {
        e.debugger()
            .watches()
            .first()
            .is_some_and(|(_, r)| r.is_some())
    });
    assert_eq!(
        editor.debugger().watches()[0]
            .1
            .and_then(Result::ok)
            .map(|v| v.value.clone())
            .as_deref(),
        Some("56")
    );
    // Variables de la portée locale.
    let start = Instant::now();
    let rows = loop {
        editor.poll_debug();
        let rows = editor.debug_variable_tree();
        if rows.iter().any(|r| r.name == "r") {
            break rows;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "variables : {rows:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let n = rows.iter().find(|r| r.name == "n").expect("n");
    assert_eq!(n.value, "7");
    // Console.
    editor.debug_evaluate("n * 2").expect("évaluée");
    wait(&mut editor, |e| {
        e.debugger()
            .console()
            .last()
            .is_some_and(|l| l.kind == Kind::Result)
    });
    // lldb répond dans son format : `(int) $1 = 14`.
    let result = editor
        .debugger()
        .console()
        .last()
        .map(|l| l.text.clone())
        .unwrap_or_default();
    assert!(result.ends_with("14"), "{result}");
    // Pile : carre appelé par main.
    let session = editor.debugger().session().expect("session");
    let names: Vec<&str> = session
        .frames()
        .iter()
        .take(2)
        .map(|f| f.name.as_str())
        .collect();
    assert!(
        names[0].contains("carre") && names[1].contains("main"),
        "{names:?}"
    );
    editor.debug_stop().expect("arrêt");
    wait(&mut editor, |e| !e.debugger().is_active());
}
