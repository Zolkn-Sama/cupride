//! Le WIT de l'API est analysé par `wit-parser`, comme le feront les outils des auteurs de
//! plugins (`wit-bindgen`, `cargo component`) : il doit être valide et complet.

use cupride_plugin_api::{API_VERSION, PACKAGE, WIT};
use wit_parser::{Resolve, UnresolvedPackageGroup, WorldItem};

fn resolve() -> (Resolve, wit_parser::PackageId) {
    let group = UnresolvedPackageGroup::parse("cupride.wit", WIT).expect("WIT valide");
    let mut resolve = Resolve::default();
    let package = resolve.push_group(group).expect("WIT résolu");
    (resolve, package)
}

#[test]
fn paquet_et_version() {
    let (resolve, package) = resolve();
    let name = &resolve.packages[package].name;
    assert_eq!(format!("{}:{}", name.namespace, name.name), PACKAGE);
    assert_eq!(
        name.version.as_ref().map(ToString::to_string),
        Some(API_VERSION.to_string())
    );
}

#[test]
fn interfaces_de_l_api() {
    let (resolve, package) = resolve();
    let interfaces = &resolve.packages[package].interfaces;
    for name in [
        "types",
        "log",
        "commands",
        "documents",
        "panels",
        "ui",
        "files",
        "config",
        "packages",
        "clipboard",
        "guest",
    ] {
        assert!(interfaces.contains_key(name), "interface {name} absente");
    }
    let guest = &resolve.interfaces[interfaces["guest"]];
    for function in [
        "activate",
        "run-command",
        "on-event",
        "panel-opened",
        "panel-activated",
        "panel-key",
        "deactivate",
    ] {
        assert!(
            guest.functions.contains_key(function),
            "guest.{function} absente"
        );
    }
}

#[test]
fn monde_des_plugins() {
    let (resolve, package) = resolve();
    let world = &resolve.worlds[resolve.packages[package].worlds["plugin"]];
    let name = |item: &WorldItem| match item {
        WorldItem::Interface { id, .. } => resolve.interfaces[*id].name.clone(),
        _ => None,
    };
    let imports: Vec<String> = world.imports.values().filter_map(name).collect();
    let exports: Vec<String> = world.exports.values().filter_map(name).collect();
    for import in [
        "log",
        "commands",
        "documents",
        "panels",
        "ui",
        "files",
        "clipboard",
    ] {
        assert!(
            imports.iter().any(|i| i == import),
            "import {import} absent"
        );
    }
    assert_eq!(exports, ["guest"]);
}
