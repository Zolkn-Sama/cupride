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
