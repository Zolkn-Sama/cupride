# Paquets

Plugins, langages, thèmes et jeux de raccourcis s'installent tous de la même façon : un **paquet**
est une archive dont la racine contient un manifeste `package.toml` et les fichiers qu'il cite.

## Manifeste

```toml
[package]
name = "java"                    # minuscules, chiffres et tirets ; une lettre d'abord
version = "0.3.0"                # semver
kind = "language"                # plugin, language, theme ou keymap
description = "Java : coloration, structure, serveur jdtls"
authors = ["Ada <ada@exemple.org>"]
license = "MIT OR Apache-2.0"    # identifiant SPDX
category = "langages"            # par défaut : outils, langages, thèmes ou raccourcis
keywords = ["jvm"]
api = "0.1.0"                    # plugins seulement : version de l'API des plugins

[dependencies]                   # nom = versions acceptées (semver)
jvm-commun = "^1.2"
```

| Champ | Obligatoire | Rôle |
|---|---|---|
| `package.name` | oui | Nom unique dans le registre ; préfixe des commandes d'un plugin. |
| `package.version` | oui | Version semver (`1.2.3`, `0.4.0-beta.1`). |
| `package.kind` | oui | Type du paquet : sa section (`[plugin]`, `[language]`, `[theme]`, `[keymap]`) est alors obligatoire, et seulement elle. |
| `package.description` | oui | Une phrase, affichée dans la bibliothèque et par `pkg info`. |
| `package.license` | oui | Licence du paquet : expression SPDX (`MIT`, `Apache-2.0`, `MIT OR Apache-2.0`, `GPL-3.0-or-later`, `LicenseRef-…`). Refusée si absente ou mal formée, à la lecture du manifeste comme à la revue de l'index. |
| `package.authors`, `category`, `keywords` | non | Recherche et bibliothèque. |
| `package.api` | plugins | Version de l'API des plugins pour laquelle le plugin est construit ([règles](plugins.md#version-et-compatibilité)). |
| `dependencies` | non | Autres paquets nécessaires, avec les versions acceptées (`^1.2`, `>=0.3, <0.5`, `=1.0.4`). |

Les chemins cités dans les sections sont relatifs à la racine du paquet ; un chemin absolu ou qui
remonte (`..`) est refusé.

### `[plugin]`

Le contenu du `plugin.toml` du plugin ([API des plugins](plugins.md#manifeste)), sans `name`,
`version` ni `api`, repris de `[package]` : composant, déclencheurs, événements, permissions,
commandes, panneaux.

```toml
[plugin]
component = "plugin.wasm"
activation = ["language:Markdown"]

[plugin.permissions]
commands = true

[[plugin.command]]
name = "apercu"
description = "Aperçu du document"
```

Les permissions sont affichées à l'installation, et l'utilisateur les valide.

### `[language]`

```toml
[language]
name = "Java"                    # nom affiché, celui de [languages.<Nom>]
extensions = ["java"]
filenames = []                   # noms exacts (Makefile)
grammar = "grammar.wasm"         # grammaire Tree-sitter compilée en WebAssembly
queries = "queries"              # highlights.scm, folds.scm, indents.scm…
comment = "//"
indent_style = "spaces"          # spaces ou tabs
indent_width = 4
lsp = { command = "jdtls", args = [], install = "https://…" }
dap = { command = "java-debug", install = "https://…" }
```

Les grammaires sont distribuées en WebAssembly : un même paquet fonctionne sur les trois OS.

### `[theme]` et `[keymap]`

```toml
[theme]
file = "theme.toml"              # au format des thèmes (voir configuration.md)
```

```toml
[keymap]
file = "keys.toml"               # au format de la section [keys] de la configuration
```

## Erreurs

Un manifeste invalide est refusé avec le champ en cause et l'explication, par exemple :

```
package.version : « 1.0 » n'est pas une version semver (1.2.3)
[language] : section obligatoire pour un paquet de type language
dependencies.json : « tout » : versions acceptées invalides
theme.file : chemin relatif dans le paquet attendu
```

## Registre

Le registre est un **dépôt Git** qui sert d'index, lu en fichiers bruts (HTTPS, par exemple
`https://raw.githubusercontent.com/<compte>/<registre>/main`, ou un dossier local) ; les archives
des paquets sont hébergées à côté, par exemple dans les releases GitHub.

```text
index/
├── config.toml         name = "…", archives = "https://…/releases/download"
├── keys.toml           [keys] ada = "<clé publique ed25519, en hexadécimal>"
├── snapshot.toml       [packages] java = "<SHA-256 de packages/java.toml>"
└── packages/
    └── java.toml       une entrée par paquet, une [[release]] par version
```

Chaque `[[release]]` donne la version, le type, la description, la catégorie, les mots-clés, la
licence, les dépendances, les permissions (plugins), l'archive (adresse absolue, ou relative à
`archives`), son empreinte SHA-256, la signature ed25519 de cette empreinte par l'auteur, la clé
qui l'a signée, la date, et `yanked = true` pour une version retirée.

La mise à jour de l'index local est **incrémentale** : `snapshot.toml` est relu, puis seules les
entrées dont l'empreinte a changé sont téléchargées, et chacune est vérifiée contre son empreinte
(une entrée altérée est refusée). L'index est gardé en cache dans le dossier de données : **hors
ligne**, la recherche, les fiches et la réinstallation depuis le cache fonctionnent, avec un
avertissement.

## Installation

Avant toute installation, l'archive téléchargée est vérifiée :

1. son **empreinte SHA-256** doit être celle de l'index ;
2. la **signature ed25519** de cette empreinte doit être celle de la clé de l'auteur publiée dans
   `keys.toml` (clé inconnue, autre clé ou signature invalide : refusé) ;
3. une version **retirée** du registre n'est jamais installée.

L'archive est ensuite extraite dans un dossier temporaire, en refusant tout ce qui sortirait du
paquet (chemin absolu ou avec `..`, lien, fichier spécial, plus de 20 000 fichiers ou de 512 Mio) ;
son `package.toml` doit être celui de l'index (nom, version, type). Les **permissions** d'un
plugin sont alors montrées, et l'utilisateur les valide. Enfin le paquet est mis en place par
deux renommages atomiques (le dossier de la version, puis la version active) : une installation
interrompue ne laisse jamais de paquet à moitié installé.

```text
<données>/packages/
└── java/
    ├── 0.2.0/          version précédente, gardée pour pkg rollback
    ├── 0.3.0/          package.toml et ses fichiers
    └── current         « 0.3.0 »
```

## Dépendances

Les dépendances sont résolues avec l'algorithme PubGrub (`pubgrub`) : pour les paquets demandés
et tout ce dont ils dépendent, les versions **les plus récentes compatibles entre elles**, parmi
celles de l'index (jamais une version retirée). Les paquets déjà installés et qui ne sont pas mis
à jour gardent leur version. Un conflit est expliqué fait par fait :

```
dépendances incompatibles :
- « java » 2.0.0 dépend de « jvm » ^2
- « kotlin » 1.0.0 dépend de « jvm » ^1
- la demande demande « java » *
- la demande demande « kotlin » *
Aucun ensemble de versions ne satisfait tout cela à la fois.
```

Les versions installées sont écrites dans `packages.lock` (dossier des paquets) : version,
empreinte de l'archive, et si le paquet a été demandé par l'utilisateur ou installé comme
dépendance.

## Paquets de langage

Un paquet de langage regroupe la **grammaire Tree-sitter compilée en WebAssembly** (la même sur
les trois OS), ses requêtes (`highlights.scm`, `injections.scm`, `folds.scm`, `tags.scm`), le
serveur de langage et l'adaptateur de débogage à lancer, la syntaxe des commentaires et
l'indentation. Installé, il colore et structure aussitôt les documents ouverts de son langage, et
son serveur de langage est lancé ; les réglages de `[languages.<Nom>]` de l'utilisateur restent
prioritaires.

Paquets initiaux (`registry/languages/`) : `c`, `cpp`, `rust`, `java`, `csharp`, `python`,
`go`. Leurs grammaires et requêtes sont reprises des projets Tree-sitter (licence MIT), épinglées
par leur adresse et leur empreinte dans `source.toml` ; les requêtes de repliage sont écrites pour
CuprIDE.

| Paquet | Serveur de langage | Débogage |
|---|---|---|
| `c`, `cpp` | `clangd` | `lldb-dap` |
| `rust` | `rust-analyzer` | `lldb-dap` |
| `java` | `jdtls` | — |
| `csharp` | `csharp-ls` | `netcoredbg` |
| `python` | `pyright-langserver --stdio` | `debugpy` |
| `go` | `gopls` | `dlv dap` |

La coloration et la structure viennent du paquet seul ; l'autocomplétion, la navigation et les
diagnostics viennent du serveur de langage, à installer à part (son absence est signalée avec la
façon de l'installer).

## Suggestions

À l'ouverture d'un projet, CuprIDE parcourt ses fichiers (au plus 20 000 ; dossiers cachés,
`target`, `node_modules`, `build`, `dist`, `.venv`, `__pycache__` exclus) et suggère, par une
notification, les paquets de langage du registre qui couvrent leurs extensions ou leurs noms
(`Makefile`…) : seulement pour des langages que l'IDE ne prend pas encore en charge, et des
paquets non installés, les plus utiles d'abord. **Rien n'est installé automatiquement** : la
notification donne la commande `pkg install …` à lancer. `pkg suggest` refait la suggestion à la
demande ; `[packages] suggestions = false` désactive la suggestion à l'ouverture.

Les extensions et noms de fichiers d'un paquet de langage sont repris de son manifeste dans
l'index (`language`, `extensions`, `filenames` de chaque `[[release]]`).

## Construire le registre

L'outil `cupride-registry` construit l'index et les archives à partir des dossiers sources :

```sh
cargo run -p cupride-registry -- key > auteur.cle        # clé d'auteur, à garder secrète
cargo run -p cupride-registry -- build --key-file auteur.cle --key-id cupride \
    --archives https://github.com/<compte>/<registre>/releases/download/paquets \
    --out dist registry/languages/*
```

Pour chaque paquet : les fichiers de `source.toml` sont téléchargés et vérifiés par leur
empreinte, le paquet est validé (manifeste ; pour un langage, la grammaire se charge et ses
requêtes se préparent), empaqueté, signé. Les versions déjà publiées sont gardées.
`dist/index/` est le contenu du dépôt Git de l'index, `dist/archives/` les fichiers à publier à
l'adresse `--archives`.

## Bibliothèque

La bibliothèque des paquets est elle-même un paquet, le plugin `bibliotheque`
([`plugins/bibliotheque`](../plugins/bibliotheque), source du paquet dans
`registry/plugins/bibliotheque`) :

```
pkg install bibliotheque --yes      # permission : exécuter des commandes de l'IDE
bibliotheque ouvrir                 # ou panel open bibliotheque.parcourir
bibliotheque chercher thème sombre
```

Son panneau montre les nouveautés, les paquets populaires (téléchargements) et les catégories ;
une catégorie ou une recherche donnent la liste des paquets, Entrée ou un double clic leur fiche
(description, type, licence, auteurs, versions, dépendances, permissions, version installée).
« Installer » installe le paquet en accordant les permissions affichées ; un paquet installé se
met à jour ou se désinstalle de la même façon. ← ou Retour arrière revient à la vue précédente.
Elle lit l'index en cache par l'interface `packages` de l'API des plugins, et installe par la
commande `pkg install`.

## Publier un paquet

1. **Écrire `package.toml`** à la racine du paquet (voir plus haut), avec une version nouvelle à
   chaque publication. Pour un plugin, le composant (`plugin.wasm`, produit par
   `cupride-plugin-pack`) est dans le dossier.
2. **Préparer** : dans CuprIDE, le dossier ouvert en projet,

   ```
   pkg publish --key-id ada --archives https://github.com/ada/nuit/releases/download/v1.0.0
   ```

   ou un autre dossier : `pkg publish ~/src/nuit …`. Le paquet est vérifié (manifeste ;
   plugin chargé et activé ; langage : grammaire chargée et requêtes préparées), empaqueté et
   signé par la clé `ada` (créée au premier usage dans `keys/ada.key` du dossier des données,
   à garder secrète). Le résultat, dans `publications/<nom>/` du même dossier :
   - `<nom>-<version>.tar.gz`, l'archive ;
   - `packages/<nom>.toml`, l'entrée d'index : les versions déjà publiées (lues dans l'index en
     cache) et la nouvelle.

   Une version déjà publiée est refusée. Sans `--archives`, l'adresse de l'archive est son seul
   nom, relatif à l'index.
3. **Déposer l'archive** à l'adresse donnée (release GitHub, serveur de fichiers…).
4. **Proposer l'entrée** par une pull request sur le dépôt de l'index : `packages/<nom>.toml`
   remplacé par l'entrée préparée ; pour une première publication, la clé publique (affichée
   par `pkg publish`) ajoutée à `keys.toml`.
5. **Revue et fusion** par les mainteneurs (voir *Modération*), qui recalculent les empreintes :
   `cargo run -p cupride-registry -- snapshot <index>`. Le paquet est installable au prochain
   `pkg update`.

Sans l'IDE, `cupride-registry build` fait la même préparation pour une série de paquets.

## Modération

Le registre est un dépôt Git : **toute publication passe par une pull request** sur l'index,
revue par ses mainteneurs. `registry/index-template/` contient ce qu'il faut copier à la racine
du dépôt de l'index : la vérification automatique des pull requests
(`.github/workflows/check.yml`), les mainteneurs à qui la revue est demandée (`CODEOWNERS`) et le
modèle de pull request (ce que l'auteur vérifie, ce que les mainteneurs revoient).

La vérification automatique, `cupride-registry check <index> --base <index fusionné>
[--archives]`, refuse :

- un `snapshot.toml` dont les empreintes ne correspondent pas aux entrées, ou une entrée
  invalide ;
- une version signée par une clé absente de `keys.toml`, ou dont la signature est fausse ;
- une version sans licence, ou dont la licence n'est pas une expression SPDX ;
- une version publiée deux fois, **modifiée** ou **supprimée** par rapport à l'index fusionné :
  une version publiée est immuable, seul son retrait est permis ;
- avec `--archives`, une version ajoutée dont l'archive est introuvable, ou dont l'empreinte ou
  la signature ne correspondent pas.

Elle liste les versions ajoutées et retirées. Les mainteneurs lisent ensuite les sources du
paquet et jugent ses permissions ; après la fusion, `cupride-registry snapshot <index>` si
l'entrée a été retouchée.

### Retirer une version compromise

```sh
cupride-registry yank <index> nuit 1.0.0 clé de l'autrice compromise
```

La version est marquée retirée (`yanked`, avec sa raison) et les empreintes recalculées ; le
retrait est proposé comme toute modification, par une pull request. Une version retirée n'est
plus jamais installée, ni choisie par la résolution. Les utilisateurs qui l'ont installée en sont
avertis à la lecture suivante de l'index (au lancement de CuprIDE, ou par `pkg update`), avec la
raison et ce qu'il faut faire (`pkg update <paquet>` vers la dernière version non retirée, sinon
`pkg remove <paquet>`) ; `pkg list` la marque « retiré du registre ». Rien n'est désinstallé sans
eux.
