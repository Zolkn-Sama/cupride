# Mesures de performance

Historique des mesures des opérations critiques. Chaque série indique la date, le commit, la
machine et la commande, pour pouvoir comparer d'une série à l'autre.

Les mesures en conteneur ou en CI servent à détecter des régressions relatives ; les objectifs se
vérifient en natif, en mode release.

## Objectifs

| Mesure | Objectif | Statut |
|---|---|---|
| Insertion au milieu d'un fichier de 100 Mo | < 1 ms | ✅ 0,72 µs (2026-11-19) |
| Démarrage du noyau (éditeur, fichier de 10 000 lignes ouvert et analysé) | < 100 ms | ✅ 19 ms (2026-12-28) |
| Démarrage de l'application, jusqu'à la première image | < 100 ms | ❌ 290 à 400 ms, caches chauds ; ~1 s au premier lancement (2026-12-28) |
| Mémoire au repos | < 50 Mo | ✅ noyau 22,6 Mo ; ❌ application 120 Mo, fenêtre et GPU compris (2026-12-28) |
| CPU au repos | 0 % | ✅ 0,01 % (noyau), 0,05 % (application) (2026-12-28) |
| Latence de frappe | imperceptible | ✅ 0,66 ms de la touche à l'image rendue, hors synchronisation de l'écran (2026-11-21) ; traitement dans le noyau 0,68 ms (99e centile 2,4 ms) (2026-12-28) |

## Buffer de texte (`cupride-text`)

Commande : `cargo bench -p cupride-text` (rapports HTML dans `target/criterion/`).

Texte mesuré : du code source réaliste, en lignes de ~60 octets mêlant ASCII et caractères
multi-octets (`é`, `😀`), répété jusqu'à 1 Mo ou 100 Mo. Valeurs : médiane de criterion.

### 2026-11-19 — TEXT-08, première série

- Machine : Apple M3 Pro, 18 Go, macOS ; Rust 1.95.0, profil `bench` (release)
- Rope : feuilles de 1 à 4 Ko, 8 à 16 enfants par nœud

| Opération | 1 Mo | 100 Mo |
|---|---|---|
| Insertion d'un caractère au milieu — rope | 0,65 µs | **0,72 µs** |
| Insertion d'un caractère au milieu — `String` (référence) | 8,6 µs | 938 µs |
| Suppression d'un caractère au milieu — rope | 0,44 µs | 0,52 µs |
| Conversion position → ligne | 0,27 µs | 0,53 µs |
| Conversion ligne → position | 0,38 µs | 0,74 µs |
| Lecture de 60 lignes visibles (une par une) | 48,8 µs | 45,6 µs |
| Chargement (`Rope::from_text`) | 0,18 ms | 21,6 ms |

Lecture :

- Les modifications et les conversions restent sous la microseconde à 100 Mo, et ne coûtent
  qu'environ 10 à 100 % de plus qu'à 1 Mo : le coût est bien logarithmique. La `String` de
  référence est 1 300 fois plus lente à 100 Mo, parce qu'elle décale toute la fin du texte.
- La lecture des lignes visibles (~0,8 µs par ligne) alloue une `String` par ligne et refait la
  descente dans l'arbre pour chacune. C'est largement suffisant pour l'affichage (60 lignes en
  moins de 0,05 ms) ; un itérateur de lignes à partir d'une position pourra l'améliorer si le rendu
  le demande.

## Application (`cupride`)

Mesures sur le binaire de release (`cargo build --release`), lancé sans interaction : temps CPU
cumulé (`ps -o time`) et mémoire résidente (`ps -o rss`), relevés après le démarrage.

### 2026-11-19 — RENDER-01, fenêtre vide

- Machine : Apple M3 Pro, 18 Go, macOS ; Rust 1.95.0
- Fenêtre `winit` vide, boucle en attente d'événements (`ControlFlow::Wait`), sans GPU

| Mesure | Valeur |
|---|---|
| Temps CPU consommé en 20 s au repos | 0,00 s (résolution 0,01 s) |
| Mémoire résidente | 85 Mo |

Lecture : la boucle dort réellement au repos. La mémoire dépasse déjà l'objectif de 50 Mo avant
tout rendu : l'essentiel vient des bibliothèques système chargées par une application macOS
fenêtrée (AppKit). L'objectif sera réévalué une fois le rendu en place, en distinguant la mémoire
propre à CuprIDE (`footprint`, `heaptrack`) de celle des bibliothèques partagées.

### 2026-11-21 — RENDER-04, clignotement du curseur

- Machine : Apple M3 Pro, 18 Go, macOS ; Rust 1.95.0, binaire de release
- Fichier de 450 lignes ouvert, fenêtre au premier plan (focus clavier), curseur clignotant
  toutes les 530 ms, sans aucune saisie

| Phase | Temps CPU | Soit |
|---|---|---|
| Clignotement (de 1 s à 10 s, ~17 redessins) | 0,06 s en 9 s | ~0,7 % d'un cœur, ~3,5 ms par redessin |
| Après l'arrêt automatique (de 10 s à 30 s) | 0,01 s en 20 s | le dernier redessin, puis 0 |
| Mémoire résidente | 100 Mo | |

Lecture : le clignotement coûte un redessin complet de la fenêtre par changement d'état ; c'est
peu, mais pas nul. C'est pourquoi il s'arrête, curseur visible, 10 s après la dernière saisie :
l'objectif de 0 % de CPU au repos est tenu. Désactivé (`cursor_blink = false`), aucun réveil
n'est programmé. Le coût d'un redessin (préparation des glyphes, envoi au GPU, présentation)
pourra être réduit en ne redessinant que la zone du curseur si le besoin s'en fait sentir.

## Interface (`cupride-ui`)

Commande : `cargo bench -p cupride-ui`. Vue de la taille de la fenêtre par défaut sur un écran
Retina (2 200 × 1 440 pixels physiques, police 14 pt, ~37 lignes visibles), dans un fichier de
code de 100 000 lignes (ASCII, accents et emojis). Budget d'une image à 60 Hz : 16,7 ms.

### 2026-11-21 — RENDER-05, défilement

- Machine : Apple M3 Pro, 18 Go, macOS ; Rust 1.95.0, profil `bench` (release)

| Image | Temps (médiane) | Part du budget à 60 Hz |
|---|---|---|
| Défilement de 3 lignes : mise en forme des lignes nouvelles et liste de dessin | 0,34 ms | 2 % |
| Saut d'une page : les ~37 lignes visibles mises en forme | 3,4 ms | 20 % |
| Défilement de 3 lignes, image complète avec rendu GPU (attente de la fin du rendu) | 0,76 ms | 5 % |

Lecture : seules les lignes visibles sont lues et mises en forme ; une ligne déjà mise en forme
est réutilisée. Le coût d'une image ne dépend donc pas de la taille du fichier, mais du nombre
de lignes nouvelles à l'écran (~90 µs par ligne mise en forme). Même le pire cas, une page
entièrement nouvelle, laisse 80 % du budget d'une image.

### 2026-11-21 — RENDER-06, latence de frappe

- Machine : Apple M3 Pro, 18 Go, macOS ; Rust 1.95.0, profil `bench` (release)
- Commande : `cargo bench -p cupride-ui --bench typing`
- Fichier de 10 000 lignes de code, vue Retina 2 200 × 1 440 ; chaque mesure est une frappe,
  alternativement un caractère (`edit insert`) et un retour arrière (`edit delete-backward`)

| De la touche à… | Temps (médiane) |
|---|---|
| …la liste de dessin : commande, modification du document, mise en forme de la ligne | 0,21 ms |
| …l'image rendue par le GPU (attente de la fin du rendu) | 0,66 ms |

Lecture : le traitement d'une frappe tient en moins d'un millième de seconde. La latence perçue
est dominée par la synchronisation verticale (jusqu'à 16,7 ms à 60 Hz, la présentation attend le
prochain rafraîchissement) et par l'écran lui-même. L'application mesure la latence réelle, de
l'événement clavier à la présentation de l'image : chaque frappe au niveau `debug`, et un résumé
(nombre, médiane, 99e centile, maximum) à la fermeture, au niveau `info` :
`CUPRIDE_LOG=cupride=debug cupride fichier.rs`.

### 2026-11-21 — UI-04, recherche dans la palette

- Machine : Apple M3 Pro, 18 Go, macOS ; Rust 1.95.0, profil `bench` (release)
- Commande : `cargo bench -p cupride-ui --bench palette`
- 5 000 commandes (libellé et description), recherche floue `nucleo` refaite entièrement à chaque
  frappe, résultats triés

| Recherche | Temps (médiane, une recherche) |
|---|---|
| `t` (presque tout correspond) | 65 µs |
| `tog` | 62 µs |
| `g42 tog` (deux mots) | 67 µs |
| `grp4sel` | 91 µs |

Lecture : moins d'un dixième de milliseconde pour 5 000 commandes : la liste suit la frappe sans
délai perceptible, sans index ni recherche en arrière-plan.

### 2026-12-28 — PLUG-04, plugins installés au démarrage

- Machine : Apple M3 Pro, 18 Go, macOS ; Rust 1.95.0
- Commande : `cargo test --release -p cupride-plugin-host --test lazy demarrage -- --nocapture`
- 500 plugins installés, chacun avec un déclencheur qui ne se produit pas (`language:Cobol`)

| Étape | Temps |
|---|---|
| Découverte des 500 plugins (lecture et vérification des manifestes) | 7,8 ms (debug : 15 ms) |
| Compilation de composants, moteur WebAssembly, thread du chien de garde | aucun |

Lecture : au démarrage, seuls les manifestes sont lus ; aucun composant n'est compilé ni
instancié, et le moteur `wasmtime` n'existe pas tant qu'aucun plugin n'est déclenché. Le coût d'un
plugin installé est celui de la lecture d'un petit fichier TOML (environ 16 µs) : des centaines de
plugins ne changent pas le démarrage de façon perceptible.

## Suivi continu

L'outil `cupride-perf` mesure les objectifs ci-dessus, les compare à des seuils et les historise :

```sh
cargo run --release -p cupride-perf                              # noyau, sans interface
cargo build --release -p cupride-app
cargo run --release -p cupride-perf -- --app target/release/cupride   # et l'application
cargo run --release -p cupride-perf -- --check                   # seuils : code 1 si dépassés
cargo run --release -p cupride-perf -- --app target/release/cupride \
    --record docs/perf.md --machine "Apple M3 Pro, macOS"         # ajoute une ligne ci-dessous
```

- **Noyau, sans interface** : création de l'éditeur, ouverture d'un fichier de 10 000 lignes de
  Rust et fin de son analyse syntaxique (médiane de 7 démarrages, le premier à part) ; mémoire
  résidente au repos, fichier ouvert ; CPU pendant 2 s de repos ; traitement de 400 frappes au
  milieu du fichier (commande, document, analyse incrémentale), médiane et 99e centile. Ces
  mesures tournent partout.
- **Application** (`--app`) : le binaire, lancé en instance indépendante avec `CUPRIDE_PERF=1`,
  mesure lui-même le temps de son lancement à sa première image présentée et sa mémoire, puis son
  CPU pendant 3 s de repos une fois le curseur arrêté de clignoter, et écrit ses mesures sur sa
  sortie. Il faut un écran et un GPU : elles se font sur une machine de développement.

Les seuils sont dans [`tools/perf/thresholds.toml`](../tools/perf/thresholds.toml) : les
objectifs, multipliés par une tolérance (2 par défaut, `--tolerance` la remplace) qui absorbe le
bruit des machines partagées. Pour la frappe, c'est la médiane qui suit l'objectif ; le 99e
centile, que la moindre préemption d'une machine partagée fait monter, doit seulement rester sous
une image à 60 Hz. Les machines de CI, partagées, sont environ 3 fois plus lentes qu'un poste de développement
(série du 2026-12-28 : démarrage du noyau 27 à 87 ms, frappe 0,8 à 2,1 ms) : la CI vérifie les
seuils avec une tolérance de 4, pour ne signaler que les vraies régressions. La CI (workflow `Performances`) mesure le noyau sur les trois OS à
chaque push sur `dev` et `main`, chaque semaine et à la demande, vérifie les seuils et garde les mesures
en artefact (`perf-<os>.json`). Une régression fait échouer le workflow ; une série notable
s'ajoute ici avec `--record`.

Lecture de la série du 2026-12-28 : le noyau est bien sous ses objectifs. L'application démarre
en 290 à 400 ms (polices à +70 ms, fenêtre à +165 ms, GPU prêt aussitôt, première image vers
+290 ms) : le reste est la création de la fenêtre, la préparation du rendu et la première
image ; le premier lancement après une compilation paie en plus le chargement à froid (~1 s).
Sa mémoire (120 Mo) est surtout celle des bibliothèques du système et du GPU (voir RENDER-01).

| Date | Commit | Machine | Démarrage noyau | Mémoire noyau | CPU repos noyau | Frappe p50 / p99 | Démarrage appli | Mémoire appli | CPU repos appli |
|---|---|---|---|---|---|---|---|---|---|
| 2026-12-28 | `fc027f5` | Apple M3 Pro, macOS | 19,0 ms | 22,6 Mo | 0,01 % | 0,678 / 2,434 ms | 403 ms | 120 Mo | 0,05 % |

## Profilage

Procédure pour comprendre *où* part le temps ou la mémoire, une fois qu'une mesure ci-dessus (ou
une impression à l'usage) a montré un problème. Toujours profiler un binaire optimisé : le profil
`dev` déforme complètement la répartition du temps.

### Profil `profiling`

```sh
cargo build --profile profiling -p cupride-app      # → target/profiling/cupride
```

C'est le code de la release (LTO, une seule unité de génération de code), avec les symboles et
les numéros de ligne conservés (`debug = "line-tables-only"`, `strip = false`) : sans eux, les
outils ne nomment aucune fonction. Les benchmarks (profil `bench`, hérité de la release) sont
eux aussi sans symboles ; pour les profiler, les ajouter par l'environnement :
`CARGO_PROFILE_BENCH_DEBUG=line-tables-only CARGO_PROFILE_BENCH_STRIP=false`.

### CPU, par échantillonnage : flamegraph

Pour une vue d'ensemble, sans rien modifier au code : quelles fonctions occupent le processeur.

```sh
cargo install flamegraph
cargo flamegraph --profile profiling -p cupride-app -o flamegraph.svg -- fichier.rs
```

L'application se lance ; reproduire le problème, puis la fermer : `flamegraph.svg` s'ouvre dans
un navigateur (largeur d'une case = part du temps, cliquer pour zoomer).

- **Linux** : utilise `perf` ; s'il refuse, `sudo sysctl kernel.perf_event_paranoid=1`.
- **macOS** : utilise `dtrace`, qui demande les droits administrateur (`--root`).
- **Windows** : depuis un terminal administrateur.

Sur un benchmark, pour isoler une opération (frappe, défilement, recherche) :

```sh
CARGO_PROFILE_BENCH_DEBUG=line-tables-only CARGO_PROFILE_BENCH_STRIP=false \
    cargo flamegraph -p cupride-ui --bench typing -o typing.svg -- --bench --profile-time 10
```

`--profile-time` fait tourner criterion en boucle sans analyse statistique, pour que le profil
ne contienne que l'opération. Alternative sur les trois OS, sans droits particuliers :
[`samply`](https://github.com/mstange/samply) (`cargo install samply`,
`samply record target/profiling/cupride fichier.rs`), qui ouvre le profil dans le Firefox Profiler.

### CPU, par instrumentation : Tracy

Pour suivre la chronologie image par image : pourquoi *cette* image ou *cette* frappe a été lente,
ce que font les threads, combien dure chaque étape. Les spans `tracing` du code y apparaissent
comme des zones nommées, et chaque présentation d'une image marque une image dans Tracy.

1. Installer le visualiseur [Tracy](https://github.com/wolfpld/tracy) en version **0.15.0** (le
   protocole doit correspondre à celui de `tracing-tracy` 0.12 ; à revoir quand la dépendance
   change) : release GitHub sous Windows, `brew install tracy` sous macOS, compilé ou paquet de
   la distribution sous Linux.
2. Lancer CuprIDE avec la feature `tracy` :

   ```sh
   cargo run --profile profiling -p cupride-app --features tracy -- fichier.rs
   ```

3. Dans Tracy, *Connect* sur `127.0.0.1` : la capture commence. Les données sont gardées en
   mémoire tant que le visualiseur n'est pas connecté : se connecter tôt.

Spans existants (niveau `trace`) : `touche` (traitement d'une touche), `commande` (exécution
d'une ligne de commande par le noyau, avec la ligne), `analyse syntaxique` (tree-sitter,
complète ou incrémentale), `image` (préparation d'une image), `rendu GPU`, `présentation`,
`fin du lot d'événements`. Pour suivre une autre étape, ajouter un span au niveau `trace` :

```rust
let _span = tracing::trace_span!("mise en forme", lignes = count).entered();
```

Ces spans coûtent presque rien sans la feature : le filtre des journaux (`warn` par défaut) les
désactive au premier passage. Avec la feature, Tracy les reçoit tous, quel que soit
`CUPRIDE_LOG`. La feature n'est **jamais** activée dans une release : le client Tracy écoute sur
le réseau (port 8086) et accumule les données en mémoire.

### Mémoire : heaptrack

Pour savoir qui alloue, combien, et ce qui n'est jamais libéré. La mémoire résidente mesurée par
`cupride-perf` mêle la mémoire de CuprIDE et celle des bibliothèques du système et du GPU :
seul un profileur d'allocations les distingue.

- **Linux** : [`heaptrack`](https://github.com/KDE/heaptrack) (paquet de la distribution).

  ```sh
  heaptrack target/profiling/cupride fichier.rs
  heaptrack_gui heaptrack.cupride.*.zst     # ou heaptrack_print pour un résumé texte
  ```

  À lire : *Peak* (pic de mémoire et qui l'a alloué), *Leaked* (jamais libéré à la sortie),
  *Allocations* (nombre d'appels : une boucle qui alloue à chaque image se voit ici, même quand
  la mémoire ne monte pas).
- **macOS** (heaptrack n'y existe pas) : Instruments, modèle *Allocations*, ou en ligne de
  commande `xcrun xctrace record --template Allocations --launch -- target/profiling/cupride
  fichier.rs`, puis ouvrir la trace dans Instruments. `footprint <pid>` donne la mémoire propre
  du processus, séparée des bibliothèques partagées ; `leaks <pid>` cherche les fuites.
- **Windows** : profileur d'utilisation de la mémoire de Visual Studio (*Débogage → Profileur de
  performances*), sur `target\profiling\cupride.exe`.

Une fois la cause trouvée et corrigée, refaire la mesure concernée (benchmark ou `cupride-perf`)
et l'ajouter à l'historique ci-dessus.
