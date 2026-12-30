//! Chargement à la demande : un plugin installé ne coûte rien tant qu'aucun déclencheur ne le
//! charge, et le démarrage ne dépend pas du nombre de plugins.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{Guest, NOTIFY, component, host};
use cupride_plugin_host::{PluginState, Trigger};

/// Dossier de plugins neuf.
fn plugins_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cupride-plugins-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dossier des plugins");
    dir
}

/// Installe sur le disque le plugin `name` : manifeste (avec `extra`) et composant.
fn write_plugin(dir: &Path, name: &str, extra: &str, bytes: &[u8]) {
    let plugin = dir.join(name);
    std::fs::create_dir_all(&plugin).expect("dossier du plugin");
    std::fs::write(
        plugin.join("plugin.toml"),
        format!("name = \"{name}\"\nversion = \"1.0.0\"\napi = \"0.2.0\"\n{extra}"),
    )
    .expect("manifeste");
    std::fs::write(plugin.join("plugin.wasm"), bytes).expect("composant");
}

/// Composant qui notifie « actif » à son activation.
fn announcing() -> Vec<u8> {
    component(&Guest {
        imports: NOTIFY,
        activate: "i32.const 0 i32.const 1024 i32.const 5 call $notify i32.const 16",
        data: r#"(data (i32.const 1024) "actif")"#,
        ..Guest::default()
    })
}

#[test]
fn demarrage_independant_du_nombre_de_plugins() {
    let dir = plugins_dir("nombreux");
    // Des composants invalides : rien ne doit les lire avant un déclencheur.
    for i in 0..500 {
        write_plugin(
            &dir,
            &format!("plugin-{i}"),
            "activation = [\"language:Cobol\"]\n",
            b"pas encore lu",
        );
    }
    let mut host = host();
    let start = Instant::now();
    let (installed, errors) = host.discover(&dir);
    let elapsed = start.elapsed();
    assert_eq!((installed.len(), errors.len()), (500, 0));
    eprintln!("500 plugins découverts en {elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    // Aucun chargé, aucun moteur créé : ni mémoire ni CPU.
    assert!(
        host.plugins()
            .all(|(_, _, state, _)| *state == PluginState::Installed)
    );
    assert!(!host.runtime_started());
    assert!(host.trigger(&Trigger::Startup).is_empty());
    assert!(
        host.trigger(&Trigger::Language("Rust".to_owned()))
            .is_empty()
    );
    assert!(!host.runtime_started());
}

#[test]
fn declencheurs() {
    let dir = plugins_dir("declencheurs");
    let bytes = announcing();
    write_plugin(&dir, "md", "activation = [\"language:Markdown\"]\n", &bytes);
    write_plugin(&dir, "partout", "activation = [\"startup\"]\n", &bytes);
    write_plugin(
        &dir,
        "outil",
        "[[command]]\nname = \"lancer\"\ndescription = \"Lance\"\n",
        &bytes,
    );
    let mut host = host();
    host.discover(&dir);
    assert_eq!(host.trigger(&Trigger::Startup), ["partout"]);
    assert_eq!(host.state("md"), Some(&PluginState::Installed));
    assert!(
        host.trigger(&Trigger::Language("Rust".to_owned()))
            .is_empty()
    );
    assert_eq!(
        host.trigger(&Trigger::Language("Markdown".to_owned())),
        ["md"]
    );
    // Déjà chargé : pas rechargé.
    assert!(
        host.trigger(&Trigger::Language("Markdown".to_owned()))
            .is_empty()
    );
    assert_eq!(host.state("outil"), Some(&PluginState::Installed));
    // Appeler une commande déclarée charge son plugin.
    assert_eq!(host.run_command("outil", "lancer", &[]), Ok(None));
    assert_eq!(host.state("outil"), Some(&PluginState::Active));
    let announced = host
        .take_effects()
        .iter()
        .filter(|e| matches!(e, cupride_plugin_host::Effect::Notify { message, .. } if message == "actif"))
        .count();
    assert_eq!(announced, 3);
}

#[test]
fn composant_invalide_detecte_au_declenchement() {
    let dir = plugins_dir("invalide");
    write_plugin(
        &dir,
        "casse",
        "activation = [\"startup\"]\n",
        b"pas un composant",
    );
    let mut host = host();
    let (installed, errors) = host.discover(&dir);
    assert_eq!((installed.len(), errors.len()), (1, 0));
    assert!(host.trigger(&Trigger::Startup).is_empty());
    assert!(
        matches!(host.state("casse"), Some(PluginState::Disabled(r)) if r.contains("composant refusé"))
    );
    assert!(matches!(
        &host.take_effects()[..],
        [cupride_plugin_host::Effect::Disabled { plugin, .. }] if plugin == "casse"
    ));
}

#[test]
fn manifestes_invalides_signales() {
    let dir = plugins_dir("manifestes");
    write_plugin(&dir, "bon", "", b"x");
    std::fs::create_dir_all(dir.join("mauvais")).unwrap();
    std::fs::write(dir.join("mauvais/plugin.toml"), "name = \"Mauvais\"\n").unwrap();
    // Un dossier sans manifeste est ignoré.
    std::fs::create_dir_all(dir.join("rien")).unwrap();
    let mut host = host();
    let (installed, errors) = host.discover(&dir);
    assert_eq!(installed, ["bon"]);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].to_string().contains("mauvais"), "{}", errors[0]);
}
