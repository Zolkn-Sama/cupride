//! Plugins de test : modules WebAssembly écrits en WAT aux noms du Component Model, encodés en
//! composants depuis le WIT de l'API.

#![allow(dead_code, unreachable_pub)]

use std::path::Path;
use std::time::Duration;

use cupride_plugin_api::WIT;
use cupride_plugin_host::{Limits, Manifest, PluginHost};

/// Préfixe des noms des fonctions de l'API dans un module (ABI `cm32p2`).
pub const GUEST: &str = "cm32p2|cupride:plugin/guest@0.1";

/// Corps des fonctions exportées d'un plugin de test (WAT), et ses imports.
#[derive(Default)]
pub struct Guest<'a> {
    pub imports: &'a str,
    /// `activate(ptr, len) -> retptr` ; par défaut : renvoie `ok`.
    pub activate: &'a str,
    /// `run-command(nom ptr, nom len, args ptr, args len) -> retptr`.
    pub run_command: &'a str,
    /// `panel-opened(panel i64, kind ptr, kind len)` ; par défaut : rien.
    pub panel_opened: &'a str,
    /// Données (`(data …)`).
    pub data: &'a str,
}

/// Zone de retour : le résultat est écrit à l'adresse 16, initialisée à zéro (`ok`).
pub const RETURN_OK: &str = "i32.const 16";

pub fn component(guest: &Guest<'_>) -> Vec<u8> {
    component_in(guest, None)
}

/// Composant du monde `plugin`, ou du monde `world` du WIT `extra` (qui inclut `plugin`).
pub fn component_in(guest: &Guest<'_>, extra: Option<(&str, &str)>) -> Vec<u8> {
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
  (func (export "{GUEST}|panel-opened") (param i64 i32 i32) {panel_opened})
  (func (export "{GUEST}|panel-opened_post"))
  (func (export "{GUEST}|panel-activated") (param i64 i32 i32))
  (func (export "{GUEST}|panel-activated_post"))
  (func (export "{GUEST}|panel-key") (param i64 i32 i32 i32 i32 i32))
  (func (export "{GUEST}|panel-key_post"))
  (func (export "{GUEST}|deactivate"))
  (func (export "{GUEST}|deactivate_post"))
  {data}
)"#,
        imports = guest.imports,
        panel_opened = guest.panel_opened,
        data = guest.data,
    );
    let mut module = wat::parse_str(&wat).expect("WAT valide");
    let mut resolve = wit_parser::Resolve::default();
    let package = resolve.push_str("cupride.wit", WIT).expect("WIT valide");
    let world = match extra {
        None => resolve
            .select_world(&[package], Some("plugin"))
            .expect("monde plugin"),
        Some((wit, world)) => {
            let extra = resolve
                .push_str("extra.wit", wit)
                .expect("WIT de test valide");
            resolve
                .select_world(&[extra], Some(world))
                .expect("monde de test")
        }
    };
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

pub fn manifest(name: &str, api: &str) -> Manifest {
    manifest_with(name, api, "")
}

/// Manifeste avec des lignes en plus (`[permissions]`…).
pub fn manifest_with(name: &str, api: &str, extra: &str) -> Manifest {
    Manifest::parse(
        &format!("name = \"{name}\"\nversion = \"1.0.0\"\napi = \"{api}\"\n{extra}"),
        Path::new("/plugins"),
    )
    .expect("manifeste")
}

pub fn host() -> PluginHost {
    PluginHost::new(Limits {
        memory: 8 << 20,
        call: Duration::from_millis(300),
        activation: Duration::from_millis(500),
    })
}

/// Import de `ui.notify(level, message)`.
pub const NOTIFY: &str =
    r#"(import "cm32p2|cupride:plugin/ui@0.1" "notify" (func $notify (param i32 i32 i32)))"#;
