//! Manifeste de paquet (`package.toml`) : un contenu arbitraire est accepté ou refusé avec une
//! erreur, jamais une panique.
#![no_main]

use cupride_pkg::PackageManifest;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    let _ = PackageManifest::parse(text);
});
