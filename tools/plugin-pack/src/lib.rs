//! Empaquetage des plugins : module WebAssembly compilé avec le SDK → composant de l'API.
//!
//! Le module contient déjà, ajoutée par `wit-bindgen`, la description du monde `plugin` qu'il
//! réalise ; il est encodé en composant (Component Model) et validé.

/// Composant `plugin.wasm` à partir du module `module`.
pub fn pack(module: &[u8]) -> anyhow::Result<Vec<u8>> {
    wit_component::ComponentEncoder::default()
        .validate(true)
        .module(module)?
        .encode()
}
