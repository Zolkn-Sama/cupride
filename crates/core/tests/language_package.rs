//! Un paquet de langage installé : sa grammaire WebAssembly colore les documents de ses
//! fichiers, ouverts avant ou après l'installation, et ses réglages s'appliquent.

use std::path::PathBuf;

use cupride_core::Editor;
use cupride_core::indent::IndentStyle;
use cupride_core::language::{LanguageFiles, PackageLanguage, install_language, language_of};

fn package() -> PathBuf {
    let dir = std::env::temp_dir().join("cupride-paquet-langage-json");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("queries")).expect("paquet de test");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../syntax/tests/fixtures/tree-sitter-json.wasm");
    std::fs::copy(fixture, dir.join("tree-sitter-json.wasm")).expect("paquet de test");
    std::fs::write(
        dir.join("queries/highlights.scm"),
        "(string) @string\n(number) @number\n",
    )
    .expect("paquet de test");
    std::fs::write(dir.join("queries/folds.scm"), "(object) @fold\n").expect("paquet de test");
    dir
}

#[test]
fn langage_installe_colore_les_documents() {
    let dir = package();
    let project = std::env::temp_dir().join("cupride-projet-jsonl");
    std::fs::create_dir_all(&project).unwrap();
    let file = project.join("donnees.jsonl5");
    std::fs::write(&file, "{\"n\": 1}\n").unwrap();
    let mut editor = Editor::new();
    // Ouvert avant l'installation : texte brut.
    let id = editor.open(&file).unwrap();
    assert!(editor.document(id).unwrap().syntax().is_none());
    install_language(&LanguageFiles {
        language: PackageLanguage {
            name: "JSONL5".to_owned(),
            extensions: vec!["jsonl5".to_owned()],
            comment: Some("#".to_owned()),
            indent: Some((IndentStyle::Tabs, 8)),
            ..PackageLanguage::default()
        },
        grammar: Some(dir.join("tree-sitter-json.wasm")),
        queries: Some(dir.join("queries")),
    })
    .unwrap();
    editor.language_installed("JSONL5");
    let document = editor.document(id).unwrap();
    assert_eq!(document.language(), Some("JSONL5"));
    let syntax = document.syntax().expect("analysé après l'installation");
    assert!(!syntax.tree().unwrap().root_node().has_error());
    let highlights = syntax.highlights(document.buffer(), 0..9);
    assert!(
        highlights
            .iter()
            .any(|(_, h)| *h == cupride_core::syntax::Highlight::Number)
    );
    // Réglages du paquet, sous ceux de l'utilisateur.
    assert_eq!(
        editor.config().indent_for(Some("JSONL5")),
        (IndentStyle::Tabs, 8)
    );
    assert_eq!(cupride_core::language::line_comment("JSONL5"), Some("#"));
    assert_eq!(language_of(&file), Some("JSONL5"));
}

#[test]
fn grammaire_absente() {
    let error = install_language(&LanguageFiles {
        language: PackageLanguage {
            name: "Absent".to_owned(),
            ..PackageLanguage::default()
        },
        grammar: Some(PathBuf::from("/nulle/part/grammar.wasm")),
        queries: None,
    })
    .unwrap_err();
    assert!(error.contains("grammar.wasm"), "{error}");
}
