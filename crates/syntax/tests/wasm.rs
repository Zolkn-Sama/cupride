//! Grammaires des paquets de langage : un module WebAssembly chargé à l'exécution donne un
//! langage analysable et coloré, comme les grammaires intégrées.

use cupride_syntax::{Highlight, Syntax, WasmGrammar, config_for, register_wasm, supported};
use cupride_text::{Rope, TextBuffer};

const JSON: &[u8] = include_bytes!("fixtures/tree-sitter-json.wasm");

const HIGHLIGHTS: &str = r#"
(pair key: (_) @property)
(string) @string
(number) @number
[(true) (false) (null)] @constant.builtin
"#;

#[test]
fn grammaire_webassembly_analysee_et_coloree() {
    let config = register_wasm(WasmGrammar {
        name: "JSON".to_owned(),
        aliases: vec!["json".to_owned()],
        grammar: JSON.to_vec(),
        symbol: "json".to_owned(),
        highlights: HIGHLIGHTS.to_owned(),
        folds: Some("(object) @fold (array) @fold".to_owned()),
        ..WasmGrammar::default()
    })
    .expect("grammaire chargée");
    assert!(config.language().is_wasm());
    assert!(std::ptr::eq(config_for("json").unwrap(), config));
    assert!(supported().contains(&"JSON"));

    let text = Rope::from_text("{\n  \"nom\": \"Ada\",\n  \"age\": 36,\n  \"actif\": true\n}\n");
    let syntax = Syntax::new(config, &text, None);
    let tree = syntax.tree().expect("arbre");
    assert_eq!(tree.root_node().kind(), "document");
    assert!(!tree.root_node().has_error());
    let paints = syntax.highlights(&text, 0..text.len_bytes());
    let at = |needle: &str| {
        let offset = text.to_string().find(needle).unwrap();
        paints
            .iter()
            .find(|(range, _)| range.contains(&offset))
            .map(|(_, h)| *h)
    };
    assert_eq!(at("\"Ada\""), Some(Highlight::String));
    assert_eq!(at("36"), Some(Highlight::Number));
}

#[test]
fn grammaire_invalide_refusee() {
    let error = register_wasm(WasmGrammar {
        name: "Cassé".to_owned(),
        grammar: b"pas du webassembly".to_vec(),
        symbol: "casse".to_owned(),
        ..WasmGrammar::default()
    })
    .unwrap_err();
    assert!(error.contains("Cassé"), "{error}");
    assert!(config_for("Cassé").is_none());
}
