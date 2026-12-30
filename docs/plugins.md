# API des plugins

Un plugin de CuprIDE est un **composant WebAssembly** qui réalise le monde `plugin` du paquet WIT
`cupride:plugin`. Il est isolé : il n'accède à l'IDE, aux fichiers ou au presse-papiers qu'à
travers les interfaces de l'hôte, qui vérifie ses permissions à chaque appel. Un appel refusé
renvoie l'erreur `denied`, jamais un plantage ; un plugin qui plante est désactivé, l'IDE
continue.

La description complète, avec la documentation de chaque type et de chaque fonction, est le
fichier [`crates/plugin-api/wit/cupride.wit`](../crates/plugin-api/wit/cupride.wit). Les outils
des auteurs de plugins (`wit-bindgen`, `cargo component`) en génèrent les liaisons.

## Créer un plugin en Rust, pas à pas

Le SDK [`cupride-plugin-sdk`](../crates/plugin-sdk) masque le WIT : on réalise le trait `Plugin`
et on appelle des fonctions simples (`notify`, `active_document`, `set_panel`…). Le plugin
d'exemple complet est [`examples/plugins/bonjour`](../examples/plugins/bonjour).

1. **Créer le projet** : `cargo new --lib mon-plugin`, puis dans son `Cargo.toml` :

   ```toml
   [lib]
   crate-type = ["cdylib"]

   [dependencies]
   cupride-plugin-sdk = { git = "https://github.com/Zolkn-Sama/cupride" }
   ```

2. **Écrire le plugin** (`src/lib.rs`) :

   ```rust
   use cupride_plugin_sdk::{Plugin, notify};

   struct MonPlugin;

   impl Plugin for MonPlugin {
       fn command(name: &str, arguments: Vec<String>) -> Result<Option<String>, String> {
           match name {
               "saluer" => {
                   notify(&format!("Bonjour, {} !", arguments.join(" ")));
                   Ok(None)
               }
               _ => Err(format!("commande inconnue : {name}")),
           }
       }
   }

   cupride_plugin_sdk::plugin!(MonPlugin);
   ```

3. **Décrire le plugin** dans `plugin.toml`, à la racine du projet :

   ```toml
   name = "mon-plugin"
   version = "0.1.0"
   api = "0.2.0"

   [[command]]
   name = "saluer"
   description = "Dit bonjour"
   arguments = [{ name = "qui", help = "Qui saluer" }]
   ```

4. **Compiler et empaqueter** :

   ```sh
   rustup target add wasm32-unknown-unknown
   cargo build --release --target wasm32-unknown-unknown
   cargo run -p cupride-plugin-pack -- \
       target/wasm32-unknown-unknown/release/mon_plugin.wasm -o plugin.wasm
   ```

5. **Charger le plugin en développement** : ajouter le dossier qui contient le projet à la
   configuration, puis `config reload` (ou relancer) :

   ```toml
   [plugins]
   paths = ["/chemin/vers/mes-plugins"]
   ```

   `mon-plugin saluer Ada` fonctionne alors depuis la palette. **Rechargement à chaud** : à chaque
   nouveau `plugin.wasm` ou `plugin.toml`, le plugin est rechargé (commandes et raccourcis
   compris), sans relancer l'IDE. `plugin permissions mon-plugin` et `plugin grant mon-plugin`
   accordent ses permissions.

## Manifeste

Chaque plugin est un dossier avec un manifeste `plugin.toml` et son composant :

```toml
name = "bonjour"            # minuscules, chiffres et tirets : préfixe de ses commandes
version = "1.0.0"
api = "0.2.0"               # version de l'API pour laquelle il est construit
description = "Dit bonjour"
component = "plugin.wasm"   # relatif au dossier (valeur par défaut)
activation = ["language:Markdown"]  # déclencheurs : "startup", "language:<Nom>"
events = ["saved"]          # événements reçus : opened, saved, closed, changed, focus-changed

[[command]]                 # commandes visibles avant le chargement
name = "apercu"
description = "Aperçu du document"
keys = "mod+k v"            # raccourci par défaut, remplaçable dans [keys]
arguments = [{ name = "theme", help = "Thème", required = false }]

[[panel]]                   # types de panneaux
name = "apercu"
title = "Aperçu"
```

## Chargement à la demande

Au lancement, l'IDE ne lit que les manifestes des plugins installés : aucun composant n'est
compilé, et le moteur WebAssembly n'est créé qu'au premier plugin chargé. Un plugin est chargé
(compilé, instancié, puis `activate`) au premier de ses déclencheurs :

- `startup` : au lancement ;
- `language:<Nom>` : à l'ouverture d'un document de ce langage (nom affiché dans la barre
  d'état : `Rust`, `Markdown`…) ;
- l'appel d'une de ses commandes déclarées, ou l'ouverture d'un de ses panneaux déclarés.

Un plugin sans déclencheur qui ne se produit jamais ne coûte ni mémoire ni CPU. Ses commandes et
ses raccourcis sont pourtant visibles dès le lancement (palette, `keys list`), puisqu'ils sont
déclarés dans son manifeste. Mesure : 500 plugins installés sont découverts en 8 ms
([`perf.md`](perf.md)).

## Permissions

Un plugin déclare dans son manifeste ce dont il a besoin ; l'utilisateur le valide à
l'installation, et peut retirer une permission ensuite (`plugins/grants.toml` du dossier de
données). Un plugin n'a que ce qui est **déclaré et accordé** ; une révocation prend effet
aussitôt, sans recharger le plugin.

```toml
[permissions]
documents = "write"        # "read" (défaut) : lire ; "write" : modifier et ouvrir
commands = true            # exécuter des commandes de l'IDE
clipboard = true           # lire et remplacer le presse-papiers
network = false            # réseau
process = false            # lancer des programmes
files = [
    { path = "${project}" },                        # lecture du projet
    { path = "${config}/snippets", write = true },  # lecture et écriture
]
```

| Permission | Nom (accord, révocation) | Sans elle |
|---|---|---|
| Lire les documents ouverts | — (toujours) | — |
| `documents = "write"` | `documents.write` | `documents.apply` et `documents.open` refusés |
| `commands` | `commands` | `commands.execute` refusé |
| `clipboard` | `clipboard` | `clipboard.*` refusé |
| `files` | `files:<portée>`, `files+write:<portée>` | lecture (ou écriture) hors des portées refusée |
| `network`, `process` | `network`, `process` | l'API 0.1 n'a aucune interface réseau ni processus : toujours impossible |

Les portées de fichiers commencent par `${project}` (projet ouvert), `${config}` (configuration
de CuprIDE), `${home}`, `${plugin}` (dossier du plugin, toujours lisible), ou sont absolues. Les
chemins demandés sont résolus (liens, `..`) avant d'être comparés : on ne sort pas d'une portée.
Un chemin relatif part du projet. Un fichier lu est limité à 16 Mio.

L'hôte ne fournit que les interfaces de l'API, sans WASI : un composant qui importe autre chose
(sockets, processus, horloge…) n'est pas chargé.

## Isolation et limites

Chaque plugin a sa propre mémoire et sa propre instance ; aucun ne voit les autres ni l'IDE
autrement que par l'API.

| Limite | Valeur | Dépassée |
|---|---|---|
| Mémoire | 64 Mio par plugin | plugin désactivé |
| Durée d'un appel (commande, événement…) | 1 s | appel interrompu, plugin désactivé |
| Durée de l'activation | 5 s | plugin désactivé |

Un plugin qui plante (instruction invalide, texte non UTF-8, pile épuisée…), se bloque ou dépasse
ses limites est désactivé : son instance est libérée, une notification en donne la raison, et
l'IDE continue normalement. Les interruptions sont faites par un thread qui ne se réveille que
pendant un appel : un plugin inactif ne coûte aucun CPU.

## Version et compatibilité

Historique : **0.2.0** ajoute l'état Git des entrées (`files.entry.git`) et l'événement
`git-changed` ; les plugins construits pour 0.1.0 sont à reconstruire avec `api = "0.2.0"`.

Version actuelle de l'API : **0.2.0**. Elle est déclarée dans le WIT
(`package cupride:plugin@0.2.0;`) et dans le manifeste de chaque plugin, qui indique la version
pour laquelle il a été construit. L'IDE refuse de charger un plugin incompatible, avec un message
qui dit lequel des deux mettre à jour.

| Changement de l'API | Version |
|---|---|
| Fonction, type ou interface **retiré**, signature **modifiée**, sens d'une fonction changé | majeure (`1.0.0` → `2.0.0`) |
| Fonction, type, interface ou cas de `variant` **ajouté** | mineure (`1.2.0` → `1.3.0`) |
| Documentation, comportement corrigé sans changer les interfaces | correctif (`1.2.0` → `1.2.1`) |

Un IDE de version d'API **H** charge un plugin construit pour **P** si :

- `P.majeure == H.majeure` ;
- avant 1.0 (`0.x`), `P.mineure == H.mineure` : tant que l'API se stabilise, chaque version
  mineure peut changer les interfaces ;
- à partir de 1.0, `P.mineure <= H.mineure` : un plugin plus ancien fonctionne avec un IDE plus
  récent, l'inverse non (il utiliserait des fonctions que l'IDE n'a pas) ;
- le correctif n'intervient jamais.

| IDE | Plugin | Résultat |
|---|---|---|
| 0.1.2 | 0.1.0 | chargé |
| 0.2.0 | 0.1.0 | refusé : plugin à mettre à jour |
| 1.4.0 | 1.2.3 | chargé |
| 1.4.0 | 1.5.0 | refusé : IDE à mettre à jour |
| 2.0.0 | 1.4.0 | refusé : plugin à mettre à jour |

Les anciennes versions du WIT restent dans l'historique du dépôt (étiquettes de version).

## Commandes et raccourcis

Une commande déclarée par le plugin `bonjour` sous le nom `dire` devient la commande `bonjour dire` :
dans la palette (avec sa description), dans la ligne de commande avec complétion, en raccourci, et
depuis un terminal avec la CLI (`cupride bonjour dire`) ; sa réponse s'affiche en notification dans
l'IDE. Un plugin ne peut pas porter le nom d'un groupe de commandes de l'IDE (`file`, `edit`…).

Le raccourci par défaut (`keys` dans `[[command]]`) s'ajoute à ceux de l'IDE ; l'utilisateur le
remplace ou le retire dans `[keys]` de sa configuration, comme les autres.

Gestion : `plugin list` (état, temps de chargement, mémoire), `plugin permissions <nom>`,
`plugin grant <nom>`, `plugin revoke <nom> <permission>`, `plugin enable <nom>`,
`plugin disable <nom>`, `plugin reload <nom>`.

## Panneaux et barre d'état

Un type de panneau déclaré (`[[panel]]`, ou `panels.register` à l'activation) devient le type
`<plugin>.<nom>` : `panel open <plugin>.<nom>` l'ouvre, en onglet ou dans une zone, dans n'importe
quelle fenêtre ; il est gardé dans la session et restauré au lancement. À son ouverture, le plugin
est chargé s'il ne l'est pas, puis reçoit `panel-opened` et remplit le panneau avec
`panels.set-content` : des lignes de morceaux de texte (couleur du thème, gras, italique), avec un
retrait, et une valeur pour les lignes sélectionnables. Flèches, Page précédente/suivante, Début,
Fin pour choisir ; Entrée, Espace ou double clic transmettent la valeur à `panel-activated`. Le
contenu est partagé par toutes les fenêtres : un panneau déplacé garde son contenu. Un plugin ne
peut remplir que ses propres panneaux ouverts.

`ui.set-status("etat", "…")` place l'élément `<plugin>.etat` de la barre d'état ; l'utilisateur
l'affiche en l'ajoutant à `[status_bar] left` ou `right` (`"bonjour.etat"`).

## L'explorateur, écrit en plugin

L'explorateur de fichiers existe aussi en plugin, [`plugins/fichiers`](../plugins/fichiers), pour
prouver que l'API suffit : il n'utilise que l'API publique, sans passe-droit (arborescence lue à
la demande avec `files.list-dir`, fichiers ignorés, `files.watch` pour suivre le disque, touches
du panneau, `panels.select`, événement `reveal`, et les commandes `file open` et `explorer …` de
l'IDE pour ouvrir, renommer et mettre à la corbeille, que les documents ouverts suivent). Pour
l'utiliser à la place de l'explorateur intégré :

```sh
cargo build --release -p cupride-plugin-fichiers --target wasm32-unknown-unknown
cargo run -p cupride-plugin-pack -- \
    target/wasm32-unknown-unknown/release/cupride_plugin_fichiers.wasm -o plugins/fichiers/plugin.wasm
```

```toml
[plugins]
paths = ["/chemin/vers/cupride/plugins"]

[explorer]
panel = "fichiers.arbre"
```

puis `plugin grant fichiers` (lecture du projet, commandes de l'IDE).

## Ce que l'hôte fournit

| Interface | Rôle | Permission |
|---|---|---|
| `log` | Écrire dans le journal de l'IDE (cible `cupride_plugins::<plugin>`). | — |
| `commands` | Enregistrer les commandes du plugin (nom, description, arguments, raccourci par défaut) ; exécuter une ligne de commande de l'IDE. | `commands` pour exécuter |
| `documents` | Lister les documents ouverts, lire leur texte, leurs lignes et leurs sélections ; appliquer des remplacements (une modification annulable) ; ouvrir un fichier. | `documents.write` pour modifier ou ouvrir |
| `panels` | Déclarer un type de panneau ; fournir son contenu (lignes de texte stylées, sélectionnables) et son titre ; choisir une ligne. | — |
| `ui` | Notifications ; éléments de la barre d'état. | — |
| `files` | Lire, écrire, lister des fichiers (avec les fichiers ignorés par `.gitignore` et l'état Git de chaque entrée), dossier du projet, surveiller des dossiers (`files-changed`). | `files`, avec une portée (dossiers) |
| `config` | Lire les options de la configuration de l'IDE, telles qu'elles s'appliquent. | — |
| `packages` | Lire les paquets du registre (index en cache) et leur version installée, pour une bibliothèque de paquets. | — |
| `clipboard` | Lire et remplacer le texte du presse-papiers. | `clipboard` |

Les noms donnés par un plugin sont toujours préfixés par l'hôte : la commande `format` du plugin
`prettier` devient `prettier format`, son panneau `apercu` devient `prettier.apercu`, son
élément de barre d'état `etat` devient `prettier.etat`. Deux plugins ne peuvent pas entrer en
conflit, ni masquer une commande de l'IDE.

Les positions sont en lignes et colonnes **à partir de 0**, la colonne en caractères (valeurs
scalaires Unicode), quelle que soit la représentation interne du texte. Les couleurs sont des
**rôles du thème** (`accent`, `muted`, `error`…), jamais des valeurs : un plugin suit le thème
choisi par l'utilisateur.

## Ce que le plugin exporte

L'interface `guest` est appelée par l'hôte :

| Fonction | Quand |
|---|---|
| `activate(api-version)` | Au chargement : enregistrer commandes et panneaux. Une erreur désactive le plugin. |
| `run-command(name, arguments)` | Une commande du plugin est exécutée (palette, raccourci, ligne de commande, CLI externe). |
| `on-event(event)` | Un événement auquel le plugin s'est abonné : document ouvert, enregistré, fermé, modifié ; document actif changé ; fichiers surveillés changés ; fichier à montrer (`reveal`) ; statut Git du projet changé (`git-changed`). |
| `panel-opened(panel, kind)` | Un panneau du plugin s'ouvre ou change de taille. |
| `panel-activated(panel, value)` | Entrée ou double clic sur une ligne sélectionnable d'un panneau du plugin. |
| `panel-key(panel, key, value)` | Une touche déclarée par le panneau (`keys = ["left", "f2", "delete"]` dans `[[panel]]`), avec la valeur de la ligne choisie. |
| `deactivate()` | Avant le déchargement. |

Chaque appel a une durée et une mémoire limitées : un plugin bloqué ou trop gourmand est arrêté
et désactivé, avec une notification.
