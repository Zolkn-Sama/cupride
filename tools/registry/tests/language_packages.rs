//! Des sources aux documents colorés : un paquet de langage construit par `cupride-registry`,
//! publié dans un registre, installé par le gestionnaire sur une installation vierge, colore
//! les fichiers de son langage.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use cupride_core::Editor;
use cupride_core::language::{LanguageFiles, PackageLanguage, install_language};
use cupride_core::syntax::Highlight;
use cupride_pkg::{AuthorKey, Installed, Manager, parse_request};
use cupride_registry::{Build, build};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cupride-registre-test-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dossier");
    dir
}

/// Construit le registre des `sources` dans `root`, installe `package` sur une installation
/// vierge, et renvoie le paquet installé.
fn publish_and_install(root: &Path, sources: Vec<PathBuf>, package: &str) -> Installed {
    let key = AuthorKey::from_secret([3; 32]);
    let (published, warnings) = build(&Build {
        sources,
        out: root.join("dist"),
        key: &key,
        key_id: "essai".to_owned(),
        name: "essai".to_owned(),
        archives: None,
        date: "2026-12-28".to_owned(),
    })
    .expect("registre construit");
    assert!(!published.is_empty(), "{warnings:?}");
    let manager = Manager::new(
        root.join("donnees/packages"),
        root.join("donnees/registry"),
        &root.join("dist/index").to_string_lossy(),
    );
    let (index, _) = manager.update_index().expect("index");
    let plan = manager
        .plan(
            &index,
            &[parse_request(package).expect("demande")],
            &BTreeSet::new(),
        )
        .expect("installation préparée");
    let mut installed = manager.commit(plan).expect("installé");
    installed.pop().expect("paquet installé")
}

/// Branche le langage d'un paquet installé, comme l'application.
fn load(editor: &mut Editor, installed: &Installed) -> String {
    let section = installed
        .manifest
        .language
        .clone()
        .expect("paquet de langage");
    install_language(&LanguageFiles {
        language: PackageLanguage {
            name: section.name.clone(),
            extensions: section.extensions.clone(),
            filenames: section.filenames.clone(),
            comment: section.comment.clone(),
            server: section
                .lsp
                .as_ref()
                .map(|l| (l.command.clone(), l.args.clone(), l.install.clone())),
            ..PackageLanguage::default()
        },
        grammar: section.grammar.map(|g| installed.dir.join(g)),
        queries: Some(
            installed
                .dir
                .join(section.queries.as_deref().unwrap_or("queries")),
        ),
    })
    .expect("langage installé");
    editor.language_installed(&section.name);
    section.name
}

/// Couleurs du fichier `name` de contenu `text`, ouvert dans `editor`.
fn highlights(editor: &mut Editor, dir: &Path, name: &str, text: &str) -> Vec<Highlight> {
    let file = dir.join(name);
    std::fs::write(&file, text).expect("fichier");
    let id = editor.open(&file).expect("ouvert");
    let document = editor.document(id).expect("document");
    let syntax = document.syntax().expect("langage analysé");
    syntax
        .highlights(document.buffer(), 0..text.len())
        .into_iter()
        .map(|(_, h)| h)
        .collect()
}

#[test]
fn paquet_de_langage_hors_ligne() {
    let root = temp("hors-ligne");
    let source = root.join("sources/jsonx");
    std::fs::create_dir_all(source.join("queries")).expect("source");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/syntax/tests/fixtures/tree-sitter-json.wasm")
        .canonicalize()
        .expect("grammaire de test");
    let sha = cupride_pkg::sha256_hex(&std::fs::read(&fixture).expect("grammaire"));
    std::fs::write(
        source.join("source.toml"),
        format!(
            "[[fetch]]\nurl = \"{}\"\nsha256 = \"{sha}\"\nto = \"tree-sitter-json.wasm\"\n",
            fixture.display().to_string().replace('\\', "/")
        ),
    )
    .expect("source.toml");
    std::fs::write(
        source.join("queries/highlights.scm"),
        "(string) @string\n(number) @number\n",
    )
    .expect("requêtes");
    std::fs::write(
        source.join("package.toml"),
        "[package]\nname = \"jsonx\"\nversion = \"1.0.0\"\nkind = \"language\"\ndescription = \"JSON étendu\"\nlicense = \"MIT\"\n\n[language]\nname = \"JSONX\"\nextensions = [\"jsonx\"]\ngrammar = \"tree-sitter-json.wasm\"\ncomment = \"//\"\n",
    )
    .expect("manifeste");
    let installed = publish_and_install(&root, vec![source], "jsonx");
    let mut editor = Editor::new();
    assert_eq!(load(&mut editor, &installed), "JSONX");
    let colors = highlights(&mut editor, &root, "a.jsonx", "{\"n\": 42}");
    assert!(colors.contains(&Highlight::Number), "{colors:?}");
    assert!(colors.contains(&Highlight::String), "{colors:?}");
}

#[test]
fn empreinte_en_amont_changee() {
    let root = temp("empreinte");
    let source = root.join("sources/faux");
    std::fs::create_dir_all(&source).expect("source");
    let upstream = root.join("amont.wasm");
    std::fs::write(&upstream, b"contenu").expect("amont");
    std::fs::write(
        source.join("source.toml"),
        format!(
            "[[fetch]]\nurl = \"{}\"\nsha256 = \"00\"\nto = \"g.wasm\"\n",
            upstream.display().to_string().replace('\\', "/")
        ),
    )
    .expect("source.toml");
    let error = cupride_registry::assemble(&source, &root.join("travail")).unwrap_err();
    assert!(error.to_string().contains("empreinte"), "{error}");
}

/// Le scénario de l'issue : sur une installation vierge, le paquet Java (grammaire et requêtes
/// reprises en amont, par le réseau) donne la coloration Java. L'autocomplétion vient du
/// serveur jdtls, à installer à part. `cargo test -p cupride-registry -- --ignored`.
#[test]
#[ignore = "télécharge la grammaire Java en amont"]
fn paquet_java_sur_une_installation_vierge() {
    let root = temp("java");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../registry/languages/java");
    let installed = publish_and_install(&root, vec![source], "java");
    let mut editor = Editor::new();
    assert_eq!(load(&mut editor, &installed), "Java");
    let colors = highlights(
        &mut editor,
        &root,
        "Bonjour.java",
        "public class Bonjour {\n    // salut\n    public static void main(String[] args) {\n        System.out.println(\"Bonjour\" + 42);\n    }\n}\n",
    );
    for expected in [
        Highlight::Keyword,
        Highlight::String,
        Highlight::Comment,
        Highlight::Type,
    ] {
        assert!(
            colors.contains(&expected),
            "{expected:?} absent : {colors:?}"
        );
    }
    let server = cupride_core::lsp::servers::spec_for(editor.config(), "Java").expect("serveur");
    assert_eq!(server.command, "jdtls");
}
