//! `cupride-plugin-pack` : fait d'un module WebAssembly compilé avec le SDK (cible
//! `wasm32-unknown-unknown`) le composant `plugin.wasm` que CuprIDE charge.
//!
//! ```sh
//! cargo build --release --target wasm32-unknown-unknown
//! cupride-plugin-pack target/wasm32-unknown-unknown/release/mon_plugin.wasm -o plugin.wasm
//! ```

use std::path::PathBuf;

use anyhow::{Context, bail};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut input: Option<PathBuf> = None;
    let mut output = PathBuf::from("plugin.wasm");
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-o" | "--output") => {
                output = args
                    .next()
                    .map(PathBuf::from)
                    .context("-o : chemin attendu")?;
            }
            Some("-h" | "--help") => {
                println!(
                    "cupride-plugin-pack <module.wasm> [-o plugin.wasm]\n\nFait du module compilé avec le SDK des plugins le composant que CuprIDE charge."
                );
                return Ok(());
            }
            _ if input.is_none() => input = Some(PathBuf::from(arg)),
            _ => bail!("argument en trop : {}", arg.to_string_lossy()),
        }
    }
    let input = input.context("module WebAssembly attendu (cupride-plugin-pack --help)")?;
    let module =
        std::fs::read(&input).with_context(|| format!("lecture de {}", input.display()))?;
    let component = cupride_plugin_pack::pack(&module)
        .with_context(|| format!("{} n'est pas un module de plugin", input.display()))?;
    std::fs::write(&output, &component)
        .with_context(|| format!("écriture de {}", output.display()))?;
    println!(
        "{} → {} ({} Kio)",
        input.display(),
        output.display(),
        component.len() / 1024
    );
    Ok(())
}
