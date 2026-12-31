//! Ligne de commande (palette, `:` de l'éditeur) : découpage, identification de la commande et
//! analyse de ses arguments ne paniquent jamais, quelle que soit la saisie.
#![no_main]

use std::sync::LazyLock;

use cupride_core::command::{CommandRegistry, builtin_registry, parser};
use libfuzzer_sys::fuzz_target;

static REGISTRY: LazyLock<CommandRegistry> = LazyLock::new(builtin_registry);

fuzz_target!(|line: &str| {
    if let Ok(Some(parsed)) = parser::parse(&REGISTRY, line) {
        let def = REGISTRY
            .get(&parsed.name)
            .expect("commande identifiée par parse");
        let _ = def.parse(&parsed.args);
    }
});
