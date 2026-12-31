# Contribuer à CuprIDE

## Outillage

- La version de Rust est figée dans [`rust-toolchain.toml`](rust-toolchain.toml) : `rustup`
  l'installe automatiquement au premier `cargo`. Elle doit rester alignée avec `ARG RUST_VERSION`
  du [`Dockerfile`](Dockerfile) et `rust-version` du [`Cargo.toml`](Cargo.toml).
- Le formatage suit [`rustfmt.toml`](rustfmt.toml) (options stables uniquement).
- Les règles de lint communes sont définies dans `[workspace.lints]` du `Cargo.toml` racine ;
  chaque crate les active avec `[lints] workspace = true`.

Avant de pousser, ces commandes doivent passer (ou `docker compose run --rm ci`) :

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

## Tests

- **Tests unitaires**, à côté du code (`#[cfg(test)]`).
- **Scénarios de bout en bout**, sans interface, dans
  [`crates/core/tests/scenarios.rs`](crates/core/tests/scenarios.rs) : un utilisateur pilote le
  noyau par les commandes, comme depuis la palette — ouvrir, éditer, annuler, enregistrer,
  réorganiser l'espace de travail (zones, onglets, layouts nommés), plusieurs fenêtres simulées,
  reprise de la session. Chaque scénario a son projet dans un dossier temporaire et sa
  configuration à part ; les chemins passés aux commandes sont mis entre guillemets
  (`command::quote`) pour Windows. Ils tournent en CI sur les trois OS avec
  `cargo test --workspace`. Un nouveau parcours utilisateur y ajoute son scénario.
- **Tests qui demandent un outil externe** (adaptateur de débogage, réseau) : marqués
  `#[ignore = "raison"]`, lancés avec `cargo test -p <crate> -- --ignored`.
- **Fuzzing** (`cargo-fuzz`, demande nightly) : la crate [`fuzz/`](fuzz/), hors du workspace,
  soumet à des entrées aléatoires la rope (comparée à `StringBuffer`, invariants vérifiés), la
  ligne de commande, le transport LSP et le manifeste de paquet. Liste des cibles :
  `cargo +nightly fuzz list` ; lancement : `cargo +nightly fuzz run <cible> -- -max_total_time=60`.
  Le workflow `fuzz.yml` passe 10 minutes sur chaque cible tous les lundis. Un plantage laisse
  l'entrée fautive dans `fuzz/artifacts/<cible>/` (ou dans l'artefact du workflow) : la réduire
  avec `cargo +nightly fuzz tmin <cible> <fichier>`, corriger, puis **ajouter ce cas comme test
  unitaire** dans la crate concernée, pour qu'il tourne avec `cargo test --workspace`.
- **Performances** : `cupride-perf` (voir [`docs/perf.md`](docs/perf.md#suivi-continu)) et les
  benchmarks `cargo bench -p <crate>`. Pour analyser un problème : profil `profiling`, flamegraph,
  Tracy (feature `tracy` de `cupride-app`) et heaptrack, voir
  [`docs/perf.md`](docs/perf.md#profilage).

## Organisation du code

- Une crate par responsabilité, toutes préfixées `cupride-` (`cupride-text`, `cupride-core`…).
  Le binaire final s'appelle `cupride`.
- Les dépendances vont **uniquement vers le bas** : `text` et `layout` n'ont aucune dépendance
  interne, `core` ne dépend jamais de `render`, `ui` ou `app`.
- Les versions des dépendances sont déclarées une seule fois, dans `[workspace.dependencies]`,
  et utilisées dans les crates avec `<dep>.workspace = true`.

## Gestion des erreurs

| Où | Outil | Règle |
|---|---|---|
| Crates de bibliothèque (`crates/*`) | [`thiserror`](https://docs.rs/thiserror) | Erreurs **typées** : un `enum` d'erreur par domaine, que l'appelant peut inspecter. Jamais d'`anyhow` dans une API publique. |
| Binaires (`app`, `tools/*`) | [`anyhow`](https://docs.rs/anyhow) | Erreurs pratiques à propager avec `?`, enrichies par `.context(...)`, converties en messages lisibles pour l'utilisateur. |

- Pas de `unwrap()` hors des tests : le lint `clippy::unwrap_used` le signale. Utiliser `?`, ou
  `expect("raison")` quand l'invariant est garanti, avec la raison en clair.
- Aucune erreur d'un plugin, d'un serveur LSP ou d'un fichier illisible ne doit faire planter l'IDE.

## Journalisation

- Les logs passent par [`tracing`](https://docs.rs/tracing) ; jamais de `println!` pour diagnostiquer.
- Le niveau se règle avec la variable `CUPRIDE_LOG` (syntaxe des filtres `tracing-subscriber`,
  par exemple `CUPRIDE_LOG=debug` ou `CUPRIDE_LOG=cupride_core=trace`). Par défaut : `warn`.

## Branches et commits

- `main` : toujours fonctionnel sur les trois OS, protégé (PR et CI verte obligatoires).
- `dev` : branche d'intégration.
- Une branche par épic, créée depuis `dev` (par exemple `infra`), puis une branche par issue
  créée depuis la branche d'épic (par exemple `infra-01`).
- Un commit par issue terminée, avec `Closes #<numéro>` dans le message pour fermer l'issue
  à l'arrivée sur `main`.

## Publier une version

1. Sur `main`, la version de `[workspace.package]` du `Cargo.toml` est celle à publier
   (`X.Y.Z`), et la CI est verte.
2. Créer et pousser le tag : `git tag vX.Y.Z && git push origin vX.Y.Z`.
3. Le workflow `Release` vérifie que le tag correspond à la version du `Cargo.toml`, compile le
   binaire en profil release (LTO, une seule unité de génération de code, symboles retirés) pour
   Windows x86_64, macOS x86_64 et aarch64, Linux x86_64 et aarch64, en fait des archives
   (`.zip` sous Windows, `.tar.gz` ailleurs) avec les licences et le README, calcule leurs
   empreintes SHA-256, et publie le tout dans une release GitHub, avec `SHA256SUMS`.

Le workflow se lance aussi à la main (`workflow_dispatch`) ou quand il est modifié : il construit
alors les archives, gardées en artefacts, sans rien publier.
