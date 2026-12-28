//! Plugins de test : modules WebAssembly écrits en WAT aux noms du Component Model, encodés en
//! composants depuis le WIT de l'API, puis chargés par l'hôte.

mod common;

use std::time::{Duration, Instant};

use common::{Guest, NOTIFY, component, host, manifest};
use cupride_plugin_host::{CallError, Effect, LoadError, NoticeLevel, PluginState};

#[test]
fn plugin_actif_notification_et_commande() {
    let mut host = host();
    // Activation : notification « bonjour ». Commande : renvoie ok(some("fait")).
    let bytes = component(&Guest {
        imports: NOTIFY,
        activate: "i32.const 0 i32.const 1024 i32.const 7 call $notify i32.const 16",
        run_command: "i32.const 32 i32.const 0 i32.store8
                      i32.const 36 i32.const 1 i32.store8
                      i32.const 40 i32.const 1040 i32.store
                      i32.const 44 i32.const 4 i32.store
                      i32.const 32",
        data: r#"(data (i32.const 1024) "bonjour") (data (i32.const 1040) "fait")"#,
        ..Guest::default()
    });
    let name = host
        .load_bytes(manifest("bonjour", "0.1.0"), &bytes)
        .unwrap();
    assert_eq!(host.state(&name), Some(&PluginState::Active));
    assert_eq!(
        host.take_effects(),
        [Effect::Notify {
            plugin: "bonjour".to_owned(),
            level: NoticeLevel::Info,
            message: "bonjour".to_owned(),
        }]
    );
    assert_eq!(
        host.run_command("bonjour", "dire", &["a".to_owned()]),
        Ok(Some("fait".to_owned()))
    );
    let (_, version, state, load_time) = host.plugins().next().unwrap();
    assert_eq!((version, state), ("1.0.0", &PluginState::Active));
    assert!(load_time > Duration::ZERO);
    assert!(host.unload("bonjour"));
    assert!(matches!(
        host.run_command("bonjour", "dire", &[]),
        Err(CallError::Unknown(_))
    ));
}

#[test]
fn version_d_api_incompatible_refusee() {
    let mut host = host();
    let bytes = component(&Guest::default());
    let error = host
        .load_bytes(manifest("ancien", "0.0.3"), &bytes)
        .unwrap_err();
    assert!(matches!(error, LoadError::Incompatible { .. }), "{error}");
    assert!(error.to_string().contains("plugin à mettre à jour"));
    let error = host
        .load_bytes(manifest("futur", "1.0.0"), &bytes)
        .unwrap_err();
    assert!(matches!(error, LoadError::Incompatible { .. }));
    assert_eq!(host.plugins().count(), 0);
}

#[test]
fn composant_invalide_refuse() {
    let mut host = host();
    let error = host
        .load_bytes(manifest("casse", "0.1.0"), b"pas un composant")
        .unwrap_err();
    assert!(matches!(error, LoadError::Component { .. }), "{error}");
    // Un plugin de même nom ne peut pas être chargé deux fois.
    let bytes = component(&Guest::default());
    host.load_bytes(manifest("double", "0.1.0"), &bytes)
        .unwrap();
    assert!(matches!(
        host.load_bytes(manifest("double", "0.1.0"), &bytes),
        Err(LoadError::Duplicate(_))
    ));
}

#[test]
fn plugin_plante_desactive() {
    let mut host = host();
    let bytes = component(&Guest {
        run_command: "unreachable",
        ..Guest::default()
    });
    host.load_bytes(manifest("fragile", "0.1.0"), &bytes)
        .unwrap();
    let error = host.run_command("fragile", "x", &[]).unwrap_err();
    assert!(
        matches!(&error, CallError::Disabled { reason, .. } if reason.contains("planté")),
        "{error}"
    );
    assert!(matches!(
        host.state("fragile"),
        Some(PluginState::Disabled(_))
    ));
    assert!(matches!(
        &host.take_effects()[..],
        [Effect::Disabled { plugin, .. }] if plugin == "fragile"
    ));
    // Désactivé : les appels suivants sont refusés sans l'exécuter.
    assert!(matches!(
        host.run_command("fragile", "x", &[]),
        Err(CallError::Disabled { .. })
    ));
}

#[test]
fn plugin_bloque_interrompu() {
    let mut host = host();
    let bytes = component(&Guest {
        run_command: "(loop $sans-fin (br $sans-fin)) i32.const 16",
        ..Guest::default()
    });
    host.load_bytes(manifest("bloque", "0.1.0"), &bytes)
        .unwrap();
    let start = Instant::now();
    let error = host.run_command("bloque", "x", &[]).unwrap_err();
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "interrompu à temps"
    );
    assert!(
        matches!(&error, CallError::Disabled { reason, .. } if reason.contains("bloqué")),
        "{error}"
    );
    // L'hôte continue : un autre plugin fonctionne.
    host.load_bytes(manifest("sain", "0.1.0"), &component(&Guest::default()))
        .unwrap();
    assert_eq!(host.run_command("sain", "x", &[]), Ok(None));
}

#[test]
fn activation_bloquee_desactive_le_plugin() {
    let mut host = host();
    let bytes = component(&Guest {
        activate: "(loop $l (br $l)) i32.const 16",
        ..Guest::default()
    });
    host.load_bytes(manifest("lent", "0.1.0"), &bytes).unwrap();
    assert!(matches!(host.state("lent"), Some(PluginState::Disabled(r)) if r.contains("bloqué")));
}

#[test]
fn memoire_limitee() {
    let mut host = host();
    // 256 pages de 64 Kio : 16 Mio, au-delà des 8 Mio permis.
    let bytes = component(&Guest {
        run_command: "i32.const 256 memory.grow drop i32.const 16",
        ..Guest::default()
    });
    host.load_bytes(manifest("gourmand", "0.1.0"), &bytes)
        .unwrap();
    let error = host.run_command("gourmand", "x", &[]).unwrap_err();
    assert!(matches!(error, CallError::Disabled { .. }), "{error}");
    assert!(matches!(
        host.state("gourmand"),
        Some(PluginState::Disabled(_))
    ));
}

#[test]
fn acces_sans_permission_refuse() {
    let mut host = host();
    // clipboard.write-text("x") ; si refusé (err), notification « refusé ».
    let bytes = component(&Guest {
        imports: &format!(
            "{NOTIFY} (import \"cm32p2|cupride:plugin/clipboard@0.1\" \"write-text\" (func $write (param i32 i32 i32)))"
        ),
        run_command: "i32.const 1024 i32.const 1 i32.const 64 call $write
                      (if (i32.load8_u (i32.const 64))
                        (then i32.const 1 i32.const 1032 i32.const 7 call $notify))
                      i32.const 16",
        data: r#"(data (i32.const 1024) "x") (data (i32.const 1032) "refusé")"#,
        ..Guest::default()
    });
    host.load_bytes(manifest("curieux", "0.1.0"), &bytes)
        .unwrap();
    host.take_effects();
    assert_eq!(host.run_command("curieux", "x", &[]), Ok(None));
    assert_eq!(
        host.take_effects(),
        [Effect::Notify {
            plugin: "curieux".to_owned(),
            level: NoticeLevel::Warning,
            message: "refusé".to_owned(),
        }]
    );
    assert_eq!(host.state("curieux"), Some(&PluginState::Active));
}

#[test]
fn panneaux_ouverts_seulement() {
    let mut host = host();
    // À l'ouverture : titre du panneau ouvert, puis tentative sur le panneau 9 (pas à lui).
    let bytes = component(&Guest {
        imports: &format!(
            "{NOTIFY} (import \"cm32p2|cupride:plugin/panels@0.1\" \"set-title\" (func $title (param i64 i32 i32 i32)))"
        ),
        panel_opened: "(call $title (local.get 0) (i32.const 1024) (i32.const 7) (i32.const 64))
                       (call $title (i64.const 9) (i32.const 1024) (i32.const 7) (i32.const 64))
                       (if (i32.load8_u (i32.const 64))
                         (then (call $notify (i32.const 1) (i32.const 1040) (i32.const 6))))",
        data: r#"(data (i32.const 1024) "Aperçu") (data (i32.const 1040) "refuse")"#,
        ..Guest::default()
    });
    host.load_bytes(manifest("vue", "0.1.0"), &bytes).unwrap();
    host.take_effects();
    host.panel_opened("vue", 5, "apercu").unwrap();
    assert_eq!(
        host.take_effects(),
        [
            Effect::PanelTitle {
                plugin: "vue".to_owned(),
                panel: 5,
                title: "Aperçu".to_owned(),
            },
            Effect::Notify {
                plugin: "vue".to_owned(),
                level: NoticeLevel::Warning,
                message: "refuse".to_owned(),
            },
        ]
    );
}

#[test]
fn desactiver_reactiver_et_mesures() {
    let mut host = host();
    // 2 pages de mémoire en plus à l'activation : la mémoire mesurée les compte.
    let bytes = component(&Guest {
        activate: "i32.const 2 memory.grow drop i32.const 16",
        ..Guest::default()
    });
    host.load_bytes(manifest("mesure", "0.1.0"), &bytes)
        .unwrap();
    assert!(
        host.memory("mesure") >= 3 << 16,
        "{}",
        host.memory("mesure")
    );
    let (_, _, state, load_time) = host.plugins().next().unwrap();
    assert_eq!(state, &PluginState::Active);
    assert!(load_time > Duration::ZERO);
    // Désactivé : déchargé, plus de mémoire, ses commandes refusées.
    assert!(host.disable_by_user("mesure"));
    assert_eq!(host.memory("mesure"), 0);
    assert!(matches!(
        host.run_command("mesure", "x", &[]),
        Err(CallError::Disabled { reason, .. }) if reason.contains("utilisateur")
    ));
    // Réactivé : rechargé à sa prochaine commande.
    assert!(host.enable("mesure"));
    assert_eq!(host.state("mesure"), Some(&PluginState::Installed));
    assert_eq!(host.run_command("mesure", "x", &[]), Ok(None));
    assert_eq!(host.state("mesure"), Some(&PluginState::Active));
    assert!(!host.enable("inconnu") && !host.disable_by_user("inconnu"));
}
