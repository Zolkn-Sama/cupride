//! L'explorateur de fichiers écrit comme un plugin (`plugins/fichiers`) fonctionne entièrement
//! par l'API publique : arborescence, fichiers ignorés, ouverture, aperçu, renommage,
//! corbeille, dossier parent, montrer un fichier, suivi du disque.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use cupride_git::{FileStatus, Head, Snapshot};

use cupride_plugin_host::{
    Effect, Limits, PanelLine, PathVars, PluginEvent, PluginHost, Role, Trigger,
};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("dossier du dépôt")
}

/// Compile le plugin et l'installe dans un dossier de plugins neuf.
fn build() -> PathBuf {
    let root = workspace();
    let target = root.join("target/plugin-sdk-test");
    let output = Command::new(env!("CARGO"))
        .current_dir(&root)
        .args([
            "build",
            "--quiet",
            "--release",
            "-p",
            "cupride-plugin-fichiers",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
        ])
        .arg(&target)
        .output()
        .expect("cargo lancé");
    assert!(
        output.status.success(),
        "compilation de l'explorateur : {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let module =
        std::fs::read(target.join("wasm32-unknown-unknown/release/cupride_plugin_fichiers.wasm"))
            .expect("module compilé");
    let plugins = std::env::temp_dir().join("cupride-plugin-fichiers");
    let dir = plugins.join("fichiers");
    let _ = std::fs::remove_dir_all(&plugins);
    std::fs::create_dir_all(&dir).expect("dossier du plugin");
    std::fs::copy(
        root.join("plugins/fichiers/plugin.toml"),
        dir.join("plugin.toml"),
    )
    .expect("manifeste");
    std::fs::write(
        dir.join("plugin.wasm"),
        cupride_plugin_pack::pack(&module).expect("composant"),
    )
    .expect("composant écrit");
    plugins
}

/// Projet de test : sources, fichiers ignorés, dossier `.git`.
fn project() -> PathBuf {
    let dir = std::env::temp_dir().join("cupride-projet-fichiers");
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["src", "target/debug", ".git"] {
        std::fs::create_dir_all(dir.join(sub)).expect("dossier");
    }
    for (file, text) in [
        ("src/main.rs", "fn main() {}"),
        ("src/lib.rs", ""),
        ("README.md", "# Projet"),
        (".gitignore", "target/\n"),
    ] {
        std::fs::write(dir.join(file), text).expect("fichier");
    }
    dir.canonicalize().expect("chemin réel")
}

fn text(line: &PanelLine) -> String {
    line.spans.iter().map(|s| s.text.as_str()).collect()
}

/// Dernier contenu du panneau dans les effets.
fn content(effects: &[Effect]) -> Vec<PanelLine> {
    effects
        .iter()
        .rev()
        .find_map(|e| match e {
            Effect::PanelContent { lines, .. } => Some(lines.clone()),
            _ => None,
        })
        .expect("contenu du panneau")
}

fn executed(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Execute { line, .. } => Some(line.clone()),
            _ => None,
        })
        .collect()
}

fn config(ignored: &str) -> BTreeMap<String, String> {
    [("explorer.ignored".to_owned(), format!("\"{ignored}\""))].into()
}

#[test]
fn explorateur_de_bout_en_bout() {
    let plugins = build();
    let project = project();
    let p = |rel: &str| {
        rel.split('/')
            .fold(project.clone(), |path, part| path.join(part))
            .to_string_lossy()
            .into_owned()
    };
    let quoted = |rel: &str| format!("\"{}\"", p(rel).replace('\\', "\\\\"));
    let mut host = PluginHost::new(Limits::default());
    host.set_path_vars(PathVars {
        project: Some(project.clone()),
        ..PathVars::default()
    });
    host.set_config(config("dim"));
    host.discover(&plugins);
    assert!(
        host.trigger(&Trigger::Startup).is_empty(),
        "chargé à l'ouverture du panneau"
    );
    host.grant_all("fichiers").unwrap();

    // Ouverture : la racine, puis dossiers d'abord ; ignoré en gris ; jamais .git.
    host.panel_opened("fichiers", 1, "arbre").unwrap();
    let lines = content(&host.take_effects());
    let shown: Vec<String> = lines.iter().map(text).collect();
    assert_eq!(
        shown[1..],
        ["▸ src/", "▸ target/", "  .gitignore", "  README.md"]
            .map(|s| s.replace('/', std::path::MAIN_SEPARATOR_STR))
    );
    let target = &lines[2];
    assert_eq!(target.spans[1].color, Some(Role::Muted), "ignoré en gris");
    assert!(lines[1].spans[1].color.is_none());

    // Déplier src.
    host.panel_activated("fichiers", 1, &p("src")).unwrap();
    let shown: Vec<String> = content(&host.take_effects()).iter().map(text).collect();
    assert!(
        shown.contains(&"  lib.rs".to_owned()) && shown.contains(&"  main.rs".to_owned()),
        "{shown:?}"
    );
    assert!(host.watched_dirs().contains(&PathBuf::from(p("src"))));

    // Ouvrir, aperçu, renommer, corbeille : par les commandes de l'IDE.
    host.panel_activated("fichiers", 1, &p("src/main.rs"))
        .unwrap();
    host.panel_key("fichiers", 1, "space", Some(&p("src/main.rs")))
        .unwrap();
    host.panel_key("fichiers", 1, "delete", Some(&p("README.md")))
        .unwrap();
    host.panel_key("fichiers", 1, "f2", Some(&p("src/lib.rs")))
        .unwrap();
    let lines = executed(&host.take_effects());
    assert_eq!(lines[0], format!("file open {}", quoted("src/main.rs")));
    assert_eq!(
        lines[1],
        format!("file open --preview {}", quoted("src/main.rs"))
    );
    assert_eq!(lines[2], format!("explorer delete {}", quoted("README.md")));
    assert!(
        lines[3].starts_with("ui command-line \"explorer rename"),
        "{}",
        lines[3]
    );

    // ← sur un fichier : le dossier parent est choisi.
    host.panel_key("fichiers", 1, "left", Some(&p("src/main.rs")))
        .unwrap();
    assert!(host.take_effects().contains(&Effect::PanelSelect {
        plugin: "fichiers".to_owned(),
        panel: 1,
        value: p("src"),
    }));

    // Le disque change : l'arborescence suit.
    std::fs::write(project.join("src/nouveau.rs"), "").unwrap();
    host.dispatch(&PluginEvent::FilesChanged(vec![
        project.join("src/nouveau.rs"),
    ]));
    let shown: Vec<String> = content(&host.take_effects()).iter().map(text).collect();
    assert!(shown.contains(&"  nouveau.rs".to_owned()), "{shown:?}");
    // Un changement hors des dossiers surveillés n'arrive pas au plugin.
    host.dispatch(&PluginEvent::FilesChanged(vec![PathBuf::from(
        "/ailleurs/x",
    )]));
    assert!(host.take_effects().is_empty());

    // Montrer un fichier : dossiers dépliés, fichier choisi.
    host.panel_activated("fichiers", 1, &p("src")).unwrap();
    host.take_effects();
    host.dispatch(&PluginEvent::Reveal(project.join("src/lib.rs")));
    let effects = host.take_effects();
    assert!(content(&effects).iter().any(|l| text(l) == "  lib.rs"));
    assert!(effects.contains(&Effect::PanelSelect {
        plugin: "fichiers".to_owned(),
        panel: 1,
        value: p("src/lib.rs"),
    }));

    // [explorer] ignored = "hide" : les fichiers ignorés disparaissent.
    host.set_config(config("hide"));
    host.dispatch(&PluginEvent::FilesChanged(vec![project.clone()]));
    let shown: Vec<String> = content(&host.take_effects()).iter().map(text).collect();
    assert!(!shown.iter().any(|l| l.contains("target")), "{shown:?}");

    // État Git : couleur et lettre, dossier marqué d'après son contenu.
    let files = [
        (PathBuf::from("src").join("main.rs"), FileStatus::Modified),
        (PathBuf::from("README.md"), FileStatus::Untracked),
    ];
    host.set_git(Some(Arc::new(Snapshot::new(
        project.clone(),
        Head::Branch("main".into()),
        files.into_iter().collect(),
    ))));
    host.dispatch(&PluginEvent::GitChanged);
    let lines = content(&host.take_effects());
    let line = |name: &str| {
        lines
            .iter()
            .find(|l| text(l).contains(name))
            .unwrap_or_else(|| panic!("{name} absent"))
            .clone()
    };
    let readme = line("README.md");
    assert!(text(&readme).ends_with("README.md U"), "{}", text(&readme));
    assert_eq!(readme.spans.last().unwrap().color, Some(Role::Info));
    assert!(text(&line("main.rs")).ends_with(" M"));
    assert!(text(&line("src")).ends_with(" M"), "{}", text(&line("src")));
    assert!(
        !text(&line("lib.rs")).ends_with(" M"),
        "inchangé : sans lettre"
    );
}
