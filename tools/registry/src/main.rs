//! `cupride-registry` : construit le registre de paquets de CuprIDE.
//!
//! ```sh
//! cupride-registry key > auteur.cle                     # nouvelle clé (à garder secrète)
//! cupride-registry build --key-file auteur.cle --key-id ada \
//!     --archives https://github.com/<compte>/<registre>/releases/download/paquets \
//!     --out dist registry/languages/*
//! ```
//!
//! `dist/index/` est le contenu du dépôt Git de l'index ; `dist/archives/` les fichiers à
//! publier à l'adresse `--archives`.

use std::path::PathBuf;

use anyhow::{Context, bail, ensure};
use cupride_pkg::AuthorKey;
use cupride_registry::{Build, build, new_key};

const USAGE: &str = "cupride-registry key
cupride-registry snapshot <index>
cupride-registry check <index> [--base <index fusionné>] [--archives]
cupride-registry yank <index> <paquet> <version> <raison…>
cupride-registry build --key-file <fichier> [--key-id <id>] [--name <nom>] [--archives <adresse>] [--date AAAA-MM-JJ] --out <dossier> <sources…>";

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("key") => {
            let (key, secret) = new_key()?;
            println!("{secret}");
            eprintln!("clé publique : {}", key.public_hex());
            Ok(())
        }
        Some("check") => {
            let mut dir = None;
            let mut base = None;
            let mut archives = false;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--base" => base = Some(PathBuf::from(args.next().context(USAGE)?)),
                    "--archives" => archives = true,
                    _ if arg.starts_with("--") => bail!("option inconnue : {arg}\n{USAGE}"),
                    _ => dir = Some(PathBuf::from(arg)),
                }
            }
            let review = cupride_registry::check(&dir.context(USAGE)?, base.as_deref(), archives)?;
            println!(
                "{} paquet(s), {} version(s)",
                review.packages, review.releases
            );
            for added in &review.added {
                println!("ajouté : {added}");
            }
            for yanked in &review.yanked {
                println!("retiré : {yanked}");
            }
            for problem in &review.problems {
                eprintln!("problème : {problem}");
            }
            ensure!(review.problems.is_empty(), "index refusé");
            Ok(())
        }
        Some("yank") => {
            let index = PathBuf::from(args.next().context(USAGE)?);
            let name = args.next().context(USAGE)?;
            let version = semver::Version::parse(&args.next().context(USAGE)?)
                .context("version (x.y.z) attendue")?;
            let reason = args.collect::<Vec<_>>().join(" ");
            let file = cupride_registry::yank(&index, &name, &version, &reason)?;
            println!("{name} {version} retiré ({})", file.display());
            Ok(())
        }
        Some("snapshot") => {
            let index = PathBuf::from(args.next().context(USAGE)?);
            let count = cupride_registry::snapshot(&index)?;
            println!("snapshot.toml : {count} paquet(s)");
            Ok(())
        }
        Some("build") => {
            let mut key_file = None;
            let mut key_id = "cupride".to_owned();
            let mut name = "cupride".to_owned();
            let mut archives = None;
            let mut out = None;
            let mut date = "1970-01-01".to_owned();
            let mut sources = Vec::new();
            while let Some(arg) = args.next() {
                let mut value = || {
                    args.next()
                        .with_context(|| format!("{arg} : valeur attendue"))
                };
                match arg.as_str() {
                    "--key-file" => key_file = Some(PathBuf::from(value()?)),
                    "--key-id" => key_id = value()?,
                    "--name" => name = value()?,
                    "--archives" => archives = Some(value()?),
                    "--out" => out = Some(PathBuf::from(value()?)),
                    "--date" => date = value()?,
                    _ if arg.starts_with("--") => bail!("option inconnue : {arg}\n{USAGE}"),
                    _ => sources.push(PathBuf::from(arg)),
                }
            }
            let key_file = key_file.context(USAGE)?;
            let secret = std::fs::read_to_string(&key_file)
                .with_context(|| format!("lecture de {}", key_file.display()))?;
            let key = AuthorKey::from_secret_hex(&secret)
                .context("clé secrète invalide (64 chiffres hexadécimaux)")?;
            let (published, warnings) = build(&Build {
                sources,
                out: out.context(USAGE)?,
                key: &key,
                key_id,
                name,
                archives,
                date,
            })?;
            for warning in warnings {
                eprintln!("attention : {warning}");
            }
            for package in published {
                println!("publié : {package}");
            }
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            Ok(())
        }
    }
}
