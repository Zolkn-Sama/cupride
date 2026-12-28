//! Le plugin d'exemple (`examples/plugins/bonjour`), écrit avec le SDK, compilé en WebAssembly
//! et empaqueté par `cupride-plugin-pack`, se charge et fonctionne de bout en bout.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use cupride_plugin_host::{
    DocumentSnapshot, Documents, Effect, Limits, NoticeLevel, PluginHost, PluginState, Trigger,
};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("dossier du dépôt")
}

/// Compile le plugin d'exemple et l'installe dans un dossier de plugins neuf.
fn build_example() -> PathBuf {
    let root = workspace();
    let target = root.join("target/plugin-sdk-test");
    let output = Command::new(env!("CARGO"))
        .current_dir(&root)
        .args([
            "build",
            "--quiet",
            "--release",
            "-p",
            "cupride-plugin-bonjour",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
        ])
        .arg(&target)
        .output()
        .expect("cargo lancé");
    assert!(
        output.status.success(),
        "compilation du plugin d'exemple : {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let module =
        std::fs::read(target.join("wasm32-unknown-unknown/release/cupride_plugin_bonjour.wasm"))
            .expect("module compilé");
    let component = cupride_plugin_pack::pack(&module).expect("composant");
    let plugins = std::env::temp_dir().join("cupride-plugin-sdk");
    let dir = plugins.join("bonjour");
    let _ = std::fs::remove_dir_all(&plugins);
    std::fs::create_dir_all(&dir).expect("dossier du plugin");
    std::fs::copy(
        root.join("examples/plugins/bonjour/plugin.toml"),
        dir.join("plugin.toml"),
    )
    .expect("manifeste");
    std::fs::write(dir.join("plugin.wasm"), component).expect("composant écrit");
    plugins
}

fn notifications(effects: &[Effect]) -> Vec<(NoticeLevel, String)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Notify { level, message, .. } => Some((*level, message.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn plugin_d_exemple_de_bout_en_bout() {
    let plugins = build_example();
    let mut host = PluginHost::new(Limits::default());
    let (installed, errors) = host.discover(&plugins);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(installed, ["bonjour"]);
    host.set_documents(Documents {
        documents: vec![DocumentSnapshot {
            id: 1,
            path: Some("/notes/README.md".to_owned()),
            name: "README.md".to_owned(),
            language: Some("Markdown".to_owned()),
            modified: false,
            revision: 1,
            text: Arc::from("# Titre\nun texte de cinq mots\n## Partie\n"),
            selections: vec![((0, 0), (0, 0))],
        }],
        active: Some(1),
    });

    // Chargé à l'ouverture d'un document Markdown ; l'activation place le nombre de mots.
    assert!(
        host.trigger(&Trigger::Language("Rust".to_owned()))
            .is_empty()
    );
    assert_eq!(
        host.trigger(&Trigger::Language("Markdown".to_owned())),
        ["bonjour"]
    );
    assert_eq!(host.state("bonjour"), Some(&PluginState::Active));
    let effects = host.take_effects();
    assert!(effects.contains(&Effect::Status {
        plugin: "bonjour".to_owned(),
        id: "mots".to_owned(),
        text: "9 mots".to_owned(),
    }));

    // Commandes.
    assert_eq!(
        host.run_command("bonjour", "dire", &["Ada".to_owned()]),
        Ok(None)
    );
    assert_eq!(
        notifications(&host.take_effects()),
        [(NoticeLevel::Info, "Bonjour, Ada !".to_owned())]
    );
    assert_eq!(
        host.run_command("bonjour", "mots", &[]),
        Ok(Some("README.md : 9 mots".to_owned()))
    );

    // Panneau : les titres, sélectionnables.
    host.panel_opened("bonjour", 7, "plan").unwrap();
    let effects = host.take_effects();
    let Some(Effect::PanelContent {
        panel: 7, lines, ..
    }) = effects.first()
    else {
        panic!("{effects:?}");
    };
    let values: Vec<Option<&str>> = lines.iter().map(|l| l.value.as_deref()).collect();
    assert_eq!(values, [None, Some("1"), Some("3")]);

    // Aller au titre demande la permission `commands`, déclarée mais pas encore accordée.
    host.panel_activated("bonjour", 7, "3").unwrap();
    assert!(matches!(
        &notifications(&host.take_effects())[..],
        [(NoticeLevel::Warning, message)] if message.contains("Denied")
    ));
    host.grant_all("bonjour").unwrap();
    host.panel_activated("bonjour", 7, "3").unwrap();
    assert!(host.take_effects().contains(&Effect::Execute {
        plugin: "bonjour".to_owned(),
        line: "edit goto 3".to_owned(),
    }));
}
