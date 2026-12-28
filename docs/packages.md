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
| `package.license` | oui | Licence du paquet. |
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
