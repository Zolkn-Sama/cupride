//! Plugins de test : modules WebAssembly écrits en WAT aux noms du Component Model, encodés en
//! composants depuis le WIT de l'API, puis chargés par l'hôte.

use std::path::Path;
use std::time::{Duration, Instant};

use cupride_plugin_api::WIT;
use cupride_plugin_host::{
    CallError, Effect, Limits, LoadError, Manifest, NoticeLevel, PluginHost, PluginState,
};

/// Préfixe des noms des fonctions de l'API dans un module (ABI `cm32p2`).
const GUEST: &str = "cm32p2|cupride:plugin/guest@0.1";

/// Corps des fonctions exportées d'un plugin de test (WAT), et ses imports.
#[derive(Default)]
struct Guest<'a> {
    imports: &'a str,
    /// `activate(ptr, len) -> retptr` ; par défaut : renvoie `ok`.
    activate: &'a str,
    /// `run-command(nom ptr, nom len, args ptr, args len) -> retptr`.
    run_command: &'a str,
    /// Données (`(data …)`).
    data: &'a str,
}

/// Zone de retour : le résultat est écrit à l'adresse 16, initialisée à zéro (`ok`).
const RETURN_OK: &str = "i32.const 16";

fn component(guest: &Guest<'_>) -> Vec<u8> {
    let activate = if guest.activate.is_empty() {
        RETURN_OK
    } else {
        guest.activate
    };
    let run_command = if guest.run_command.is_empty() {
        RETURN_OK
    } else {
        guest.run_command
    };
    let wat = format!(
        r#"(module
  {imports}
  (memory (export "cm32p2_memory") 1)
  (global $heap (mut i32) (i32.const 8192))
  (func (export "cm32p2_realloc") (param i32 i32 i32 i32) (result i32)
    (local $p i32)
    global.get $heap
    local.set $p
    global.get $heap
    local.get 3
    i32.add
    i32.const 7
    i32.add
    i32.const -8
    i32.and
    global.set $heap
    local.get $p)
  (func (export "cm32p2_initialize"))
  (func (export "{GUEST}|activate") (param i32 i32) (result i32) {activate})
  (func (export "{GUEST}|activate_post") (param i32))
  (func (export "{GUEST}|run-command") (param i32 i32 i32 i32) (result i32) {run_command})
  (func (export "{GUEST}|run-command_post") (param i32))
  (func (export "{GUEST}|on-event") (param i32 i64 i64))
  (func (export "{GUEST}|on-event_post"))
  (func (export "{GUEST}|panel-opened") (param i64 i32 i32))
  (func (export "{GUEST}|panel-opened_post"))
  (func (export "{GUEST}|panel-activated") (param i64 i32 i32))
  (func (export "{GUEST}|panel-activated_post"))
  (func (export "{GUEST}|deactivate"))
  (func (export "{GUEST}|deactivate_post"))
  {data}
)"#,
        imports = guest.imports,
        data = guest.data,
    );
    let mut module = wat::parse_str(&wat).expect("WAT valide");
    let mut resolve = wit_parser::Resolve::default();
    let package = resolve.push_str("cupride.wit", WIT).expect("WIT valide");
    let world = resolve
        .select_world(&[package], Some("plugin"))
        .expect("monde plugin");
    wit_component::embed_component_metadata(
        &mut module,
        &resolve,
        world,
        wit_component::StringEncoding::UTF8,
        false,
    )
    .expect("métadonnées");
    wit_component::ComponentEncoder::default()
        .validate(true)
        .module(&module)
        .expect("module")
        .encode()
        .expect("composant")
}

fn manifest(name: &str, api: &str) -> Manifest {
    Manifest::parse(
        &format!("name = \"{name}\"\nversion = \"1.0.0\"\napi = \"{api}\"\n"),
        Path::new("/plugins"),
    )
    .expect("manifeste")
}

fn host() -> PluginHost {
    PluginHost::new(Limits {
        memory: 8 << 20,
        call: Duration::from_millis(300),
        activation: Duration::from_millis(500),
    })
    .expect("hôte")
}

/// Import de `ui.notify(level, message)`.
const NOTIFY: &str =
    r#"(import "cm32p2|cupride:plugin/ui@0.1" "notify" (func $notify (param i32 i32 i32)))"#;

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
