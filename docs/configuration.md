# Configuration

CuprIDE se configure avec un fichier texte TOML, versionnable avec ses dotfiles. La commande
`config open` l'ouvre dans l'IDE ; s'il n'existe pas encore, il est prérempli avec toutes les
options, commentées, avec leur valeur par défaut.

**Rechargement à chaud** : le fichier est surveillé ; dès qu'il change (enregistré dans CuprIDE
ou dans un autre éditeur), il est relu et appliqué, sans redémarrer — thème, police, barre d'état,
raccourcis, réglages des langages. Une notification le confirme. S'il est invalide (erreur de
syntaxe TOML, valeur d'un mauvais type), **rien ne change** : la configuration en place reste
appliquée, et une notification d'erreur donne le fichier, la ligne, la colonne et la raison. Au
démarrage, un fichier invalide fait utiliser les valeurs par défaut. `config reload` force la
relecture.

## Emplacement

| OS | Fichier |
|---|---|
| Linux | `~/.config/cupride/config.toml` |
| macOS | `~/Library/Application Support/cupride/config.toml` |
| Windows | `%APPDATA%\cupride\config\config.toml` |

- Fichier absent : valeurs par défaut.
- Erreur de syntaxe ou de type : message avec la ligne et la colonne
  (`config.toml:3:23 : ...`), et démarrage avec les valeurs par défaut.
- Option ou section inconnue (faute de frappe) : ignorée, avec un avertissement.

### Configuration du projet

Un projet peut avoir sa propre configuration, versionnée avec lui : `.cupride/config.toml` à la
racine du dossier ouvert. Même format, mêmes options ; elle est facultative et rechargée à chaud,
comme celle de l'utilisateur.

**Ordre de priorité**, du plus faible au plus fort — chaque niveau ne remplace que les options
qu'il donne :

1. valeurs par défaut de CuprIDE ;
2. configuration de l'utilisateur (`config.toml`, tableau ci-dessus) ;
3. configuration du projet (`.cupride/config.toml`) ;
4. pour un document, la section de son langage (`[languages.<Nom>]`) l'emporte sur les options
   générales (`[editor]`, `[view]`), en tenant compte des deux fichiers : un
   `[languages.Rust] indent_width` de l'utilisateur l'emporte sur un `[editor] indent_width` du
   projet.

Les tables sont fusionnées option par option ; une liste (`rulers`, `lsp_args`) remplace celle du
niveau inférieur.

**Programmes lancés par un projet** : un dépôt cloné pourrait faire exécuter n'importe quoi. Les
options d'un projet qui lancent ou chargent des programmes — `[languages.*] lsp_command` et
`lsp_args`, `[terminal] shell` et `shell_args`, `[plugins] paths`, `[packages] registry` — sont
**ignorées** tant que l'utilisateur ne les a pas acceptées : une notification les liste, et
`config trust` les accepte telles qu'elles sont. L'acceptation est gardée dans le dossier des
données (`trusted-projects.toml`) ; si ces options changent dans le projet, il faut les accepter de
nouveau. La configuration de l'utilisateur, elle, n'est jamais soumise à confirmation.

```toml
# .cupride/config.toml d'un dépôt
[editor]
indent_width = 2

[languages.Rust]
format_on_save = true
```

## Options

### `[editor]`

| Option | Valeurs | Défaut | Effet |
|---|---|---|---|
| `line_ending` | `"auto"`, `"lf"`, `"crlf"` | `"auto"` | Fin de ligne des **nouveaux** documents (`auto` : LF). Un fichier existant garde toujours ses fins de ligne. |
| `undo_group_delay_ms` | entier ≥ 0 | `1000` | Pause, en millisecondes, au-delà de laquelle une nouvelle frappe commence un nouveau bloc d'annulation. `0` : chaque frappe s'annule séparément. |
| `primary_selection` | `true`, `false` | `false` | Sélection primaire (Linux, X11 et Wayland) : le texte sélectionné y est copié, et le clic du milieu le colle. Sans effet sous Windows et macOS. |
| `indent_style` | `"auto"`, `"spaces"`, `"tabs"` | `"auto"` | Indentation. `auto` : détectée dans chaque fichier existant (tabulations si la plupart des lignes indentées en commencent par une ; sinon espaces, de la largeur la plus fréquente entre deux niveaux) ; espaces pour un fichier sans indentation. |
| `indent_width` | entier, de 1 à 16 | `4` | Largeur d'un niveau d'indentation, et largeur affichée d'une tabulation. |
| `format_on_save` | `true`, `false` | `false` | Mise en forme par le serveur de langage avant chaque enregistrement (aussi par langage). |
| `completion_auto` | `true`, `false` | `true` | Propositions de complétion dès la frappe d'un mot ; sinon seulement après un caractère qui les déclenche (`.`, `::`…) et avec `Ctrl+Espace`. |
| `auto_close` | `true`, `false` | `true` | Paires fermées automatiquement : taper `(` insère `()` (devant une espace, une fin de ligne, une fermante ou une ponctuation), taper `)` devant un `)` passe par-dessus, retour arrière entre les deux les efface, et une sélection tapée `(` est entourée. Paires : `()`, `[]`, `{}`, `""`, plus `''` dans les langages de code sauf Rust (durées de vie), et ` `` ` en Markdown. Un guillemet ne se ferme pas juste après une lettre. |

### `[languages.<Nom>]`

Réglages propres à un langage, prioritaires sur `[editor]`. Le nom est celui affiché dans la barre
d'état (`Rust`, `Python`, `Makefile`…).

| Option | Valeurs | Effet |
|---|---|---|
| `indent_style` | `"auto"`, `"spaces"`, `"tabs"` | Indentation pour ce langage. |
| `indent_width` | entier, de 1 à 16 | Largeur pour ce langage. |
| `comment` | texte | Début d'un commentaire de ligne, pour `edit toggle-comment` (`"//"`, `"#"`…). |
| `wrap` | `true`, `false` | Retour à la ligne pour ce langage (par exemple pour Markdown). |
| `rulers` | liste de colonnes | Règles verticales pour ce langage. |
| `auto_close` | `true`, `false` | Paires fermées automatiquement pour ce langage. |
| `lsp` | `true`, `false` | Lancer un serveur de langage pour ce langage. |
| `lsp_command` | texte | Programme du serveur de langage, à la place de celui connu de CuprIDE (ou pour un langage qu'il ne connaît pas). |
| `lsp_args` | liste de textes | Arguments du serveur (`["--background-index"]`). |
| `format_on_save` | `true`, `false` | Mise en forme avant l'enregistrement pour ce langage, à la place de `[editor] format_on_save`. |

```toml
[languages.Makefile]
indent_style = "tabs"

[languages.YAML]
indent_width = 2
```

### `[font]`

| Option | Valeurs | Défaut | Effet |
|---|---|---|---|
| `family` | `"monospace"` ou un nom de famille installée | `"monospace"` | Police de l'éditeur. `monospace` : police à chasse fixe du système. Une famille introuvable est signalée, et la police à chasse fixe du système est utilisée. Les ligatures de la police (Fira Code, JetBrains Mono…) sont appliquées. |
| `size` | nombre, de 4 à 200 | `14.0` | Taille en pixels logiques, multipliée par l'échelle de l'écran. |
| `line_height` | nombre, de 0,8 à 4 | `1.4` | Hauteur de ligne, en multiple de la taille. |

### `[view]`

| Option | Valeurs | Défaut | Effet |
|---|---|---|---|
| `cursor_blink` | `true`, `false` | `true` | Clignotement du curseur. Il s'arrête, curseur visible, 10 secondes après la dernière saisie : au repos, l'IDE ne consomme pas de CPU. |
| `cursor_blink_ms` | entier, de 50 à 5000 | `530` | Demi-période du clignotement, en millisecondes. |
| `highlight_current_line` | `true`, `false` | `true` | Surligne la ligne du curseur principal. |
| `line_numbers` | `"absolute"`, `"relative"`, `"off"` | `"absolute"` | Numéros de ligne dans la gouttière. `relative` : distance à la ligne du curseur, et numéro réel sur cette ligne. Avec `off`, la colonne des marqueurs (diagnostics, Git, points d'arrêt) reste réservée. |
| `theme` | identifiant de thème | `"padparadscha"` | Thème de couleurs : `padparadscha`, `rubis`, `saphir`, `leuco`, `clair`, `sombre`, un thème de l'utilisateur ou d'un paquet (voir [Thèmes](#thèmes)). |
| `wrap` | `true`, `false` | `false` | Retour à la ligne visuel : une ligne plus large que la zone continue sur les rangées suivantes, coupée de préférence après une espace ; le fichier n'est pas modifié. Désactivé pour les fichiers de plus de 4 Mo. `view wrap` le bascule pour la session. |
| `whitespace` | `true`, `false` | `false` | Espaces (points) et tabulations (traits) visibles. |
| `line_endings` | `true`, `false` | `false` | Fins de ligne visibles. |
| `inlay_hints` | `true`, `false` | `true` | Indices du serveur de langage dans le texte : types déduits, noms des paramètres. `view inlay-hints` les bascule pour la session. |
| `rulers` | liste de colonnes | `[]` | Règles verticales aux colonnes indiquées, par exemple `[80, 100]`. |

### `[notifications]`

| Option | Valeurs | Défaut | Effet |
|---|---|---|---|
| `timeout_ms` | entier ≥ 0 | `4000` | Durée d'affichage des informations et avertissements, en millisecondes. `0` : jusqu'à un clic. |
| `error_timeout_ms` | entier ≥ 0 | `8000` | Durée d'affichage des erreurs. `0` : jusqu'à un clic. |

Les notifications s'affichent en bas à droite (quatre au plus) ; un clic en retire une.
L'historique se consulte avec `notifications list`.

### `[status_bar]`

| Option | Valeurs | Défaut | Effet |
|---|---|---|---|
| `left` | liste d'éléments | `["branch", "file", "modified", "keys", "diagnostic"]` | Éléments à gauche de la barre d'état, dans l'ordre. |
| `right` | liste d'éléments | `["diagnostics", "selections", "position", "indent", "line_ending", "encoding", "language"]` | Éléments à droite. |

Éléments : `profile` (profil actif, voir [Profils](#profils) ; rien sans profil), `branch` (branche Git courante, ou identifiant du commit entre parenthèses si HEAD est
détachée ; rien hors d'un dépôt), `file` (nom du fichier), `modified` (● si modifié), `keys` (séquence de touches en
cours, `ctrl+k …`), `selections` (nombre de curseurs, s'il y en a plusieurs), `position` (ligne et
colonne, en caractères affichés, et taille de la sélection), `indent` (`Espaces : 4`,
`Tabulations : 4`), `line_ending` (`LF`, `CRLF`),
`encoding` (`UTF-8`, `UTF-8 BOM`), `language` (d'après l'extension), `diagnostic` (message du
diagnostic sous le curseur), `diagnostics` (erreurs et avertissements du projet : `✖ 2 ⚠ 1`). Un nom inconnu est signalé
et ignoré. Les plugins pourront ajouter leurs propres éléments.

### `[tabs]`

| Option | Valeurs | Défaut | Effet |
|---|---|---|---|
| `preview` | `true`, `false` | `false` | Onglet d'aperçu : un fichier ouvert depuis l'ouverture rapide ou l'explorateur remplace l'onglet d'aperçu de la zone au lieu d'en ajouter un. L'onglet d'aperçu (nom en gris) est gardé dès que le document est modifié, avec `tab keep` ou un double clic. |

### `[session]`

| Option | Valeurs | Défaut | Effet |
|---|---|---|---|
| `restore` | `true`, `false` | `true` | Au lancement, l'espace de travail du projet est restauré tel qu'il était à la fermeture : zones et proportions, onglets, fichiers, curseurs et défilement. `cupride --no-restore` démarre sans le restaurer. |

Avec plusieurs fenêtres, chacune revient avec son layout, sur son écran, à sa position et à sa
taille, agrandie ou en plein écran comme elle l'était. Une fenêtre dont l'écran a été débranché
(ou qui ne serait plus entièrement visible) est rapatriée : sur son écran s'il est toujours là,
sinon sur l'écran principal, réduite pour y tenir et entièrement visible.

La session est enregistrée à la fermeture, en JSON, dans le dossier de données de l'OS
(`sessions/`), une par projet (le dossier ouvert avec `cupride <dossier>`). Les documents sans
fichier n'y sont pas gardés. Un fichier supprimé entre-temps : son panneau est fermé, et une
notification le signale.

### `[explorer]`

| Option | Valeurs | Défaut | Effet |
|---|---|---|---|
| `ignored` | `"dim"`, `"hide"`, `"show"` | `"dim"` | Fichiers ignorés par `.gitignore` et `.ignore` dans l'explorateur : en gris, masqués, ou comme les autres. Le dossier `.git` n'est jamais affiché. |
| `panel` | type de panneau | `""` | Explorateur fourni par un plugin, par son type de panneau : `"fichiers.arbre"` pour l'explorateur écrit en plugin ([`plugins/fichiers`](../plugins/fichiers)). Vide, ou plugin absent : l'explorateur intégré. `explorer show` et `explorer reveal` utilisent celui choisi. |

### `[window]`

| Option | Valeurs | Défaut | Effet |
|---|---|---|---|
| `quit_on_last_close` | `true`, `false` | `true` | Fermer la dernière fenêtre quitte CuprIDE. Avec `false`, CuprIDE reste lancé sans fenêtre. |
| `wayland_placement` | `"fullscreen"`, `"compositor"` | `"fullscreen"` | Sous Wayland, quand un écran est demandé (`window new --monitor`, `window move`) : plein écran sur cet écran, ou placement laissé au compositeur. Voir [Wayland](#wayland). Sans effet sous X11, Windows et macOS. |

#### Wayland

Le protocole Wayland ne permet pas à une application de choisir la position de ses fenêtres :
c'est le compositeur qui les place. CuprIDE le détecte au lancement. Quand une commande demande un
écran précis, la fenêtre passe en plein écran sur cet écran (`fullscreen`, réglage par défaut :
seul moyen fiable de la mettre sur le bon écran), ou reste là où le compositeur la place
(`compositor`). Dans les deux cas, une notification indique ce qui a été fait : la demande n'est
jamais ignorée en silence. Sous X11 (y compris XWayland), Windows et macOS, la fenêtre est
simplement centrée sur l'écran demandé.

**Onglet détaché** : sous X11, Windows et macOS, un onglet glissé hors de sa fenêtre devient une
nouvelle fenêtre sous le pointeur, ou rejoint le layout d'une autre fenêtre de CuprIDE s'il est
lâché dessus. Sous Wayland, une application ne connaît ni la position de ses fenêtres ni celle
du pointeur hors d'elles : l'onglet lâché dehors devient toujours une nouvelle fenêtre, placée par
le compositeur (souvent au centre, ou à côté de la fenêtre d'origine) ; pour l'envoyer dans une
fenêtre existante, utiliser `panel move --window N`.

### `[keys]`

Raccourcis : `"touches" = "ligne de commande"`. Ils s'ajoutent aux raccourcis par défaut et les
remplacent pour les mêmes touches ; une chaîne vide retire un raccourci par défaut.

- Combinaison : `ctrl`, `alt`, `shift`, `meta` (alias `cmd`, `super`, `win`) et une touche,
  séparés par `+` : `"ctrl+alt+t"`.
- `mod` : Ctrl sous Windows et Linux, Cmd sous macOS : `"mod+s"`.
- Séquence : combinaisons séparées par des espaces : `"ctrl+k ctrl+c"`.
- Touches spéciales : `enter`, `tab`, `backspace`, `delete`, `escape`, `space`, `left`, `right`,
  `up`, `down`, `home`, `end`, `pageup`, `pagedown`, `insert`, `f1` à `f24`, `plus`.
- Une séquence qui en masque une autre (`ctrl+k` et `ctrl+k ctrl+c`) est signalée au chargement.

Les commandes disponibles sont décrites dans [`commands.md`](commands.md).

#### Raccourcis par défaut

Les mêmes commandes sur les trois OS : Cmd sous macOS là où Windows et Linux utilisent Ctrl, et
Option pour les déplacements par mot. `keys list` affiche les raccourcis actifs (`*` : ceux de la
configuration), `keys describe <touches>` la commande d'une combinaison.

<!-- raccourcis par défaut : début -->
| Commande | Windows et Linux | macOS |
|---|---|---|
| `edit move left` | `←` | `←` |
| `edit move right` | `→` | `→` |
| `edit move up` | `↑` | `↑` |
| `edit move down` | `↓` | `↓` |
| `edit move left --extend` | `Maj+←` | `Maj+←` |
| `edit move right --extend` | `Maj+→` | `Maj+→` |
| `edit move up --extend` | `Maj+↑` | `Maj+↑` |
| `edit move down --extend` | `Maj+↓` | `Maj+↓` |
| `edit move line-start` | `Début` | `Début`, `Cmd+←` |
| `edit move line-end` | `Fin` | `Fin`, `Cmd+→` |
| `edit move line-start --extend` | `Maj+Début` | `Maj+Début` |
| `edit move line-end --extend` | `Maj+Fin` | `Maj+Fin` |
| `edit move doc-start` | `Ctrl+Début` | `Cmd+Début`, `Cmd+↑` |
| `edit move doc-end` | `Ctrl+Fin` | `Cmd+Fin`, `Cmd+↓` |
| `edit move page-up` | `Page préc.` | `Page préc.` |
| `edit move page-down` | `Page suiv.` | `Page suiv.` |
| `edit move page-up --extend` | `Maj+Page préc.` | `Maj+Page préc.` |
| `edit move page-down --extend` | `Maj+Page suiv.` | `Maj+Page suiv.` |
| `edit newline` | `Entrée` | `Entrée` |
| `edit indent` | `Tab` | `Tab` |
| `edit outdent` | `Maj+Tab` | `Maj+Tab` |
| `edit delete-backward` | `Retour arrière` | `Retour arrière` |
| `edit delete-forward` | `Suppr` | `Suppr` |
| `edit keep-primary` | `Échap` | `Échap` |
| `edit select-all` | `Ctrl+A` | `Cmd+A` |
| `edit copy` | `Ctrl+C`, `Ctrl+Inser` | `Cmd+C` |
| `edit cut` | `Ctrl+X`, `Maj+Suppr` | `Cmd+X` |
| `edit paste` | `Ctrl+V`, `Maj+Inser` | `Cmd+V` |
| `edit undo` | `Ctrl+Z` | `Cmd+Z` |
| `edit redo` | `Ctrl+Maj+Z`, `Ctrl+Y` | `Cmd+Maj+Z` |
| `ui command-line` | `Ctrl+;` | `Cmd+;` |
| `file save` | `Ctrl+S` | `Cmd+S` |
| `ui command-line 'file save-as '` | `Ctrl+Maj+S` | `Cmd+Maj+S` |
| `ui command-line 'file open '` | `Ctrl+O` | `Cmd+O` |
| `panel close` | `Ctrl+W` | `Cmd+W` |
| `tab next` | `Ctrl+Tab`, `Ctrl+Page suiv.` | `Ctrl+Tab`, `Ctrl+Page suiv.` |
| `tab previous` | `Ctrl+Maj+Tab`, `Ctrl+Page préc.` | `Ctrl+Maj+Tab`, `Ctrl+Page préc.` |
| `tab move-right` | `Ctrl+Maj+Page suiv.` | `Ctrl+Maj+Page suiv.` |
| `tab move-left` | `Ctrl+Maj+Page préc.` | `Ctrl+Maj+Page préc.` |
| `split right` | `Ctrl+\` | `Cmd+\` |
| `split down` | `Ctrl+K Ctrl+\` | `Cmd+K Cmd+\` |
| `explorer show` | `Ctrl+Maj+E` | `Cmd+Maj+E` |
| `completion trigger` | `Ctrl+Espace` | `Ctrl+Espace` |
| `lsp signature` | `Ctrl+Maj+Espace` | `Cmd+Maj+Espace` |
| `lsp hover` | `Ctrl+K Ctrl+I` | `Cmd+K Cmd+I` |
| `lsp definition` | `F12` | `F12` |
| `ui rename` | `F2` | `F2` |
| `lsp code-actions` | `Ctrl+.` | `Cmd+.` |
| `lsp implementation` | `Ctrl+F12` | `Cmd+F12` |
| `lsp references` | `Maj+F12` | `Maj+F12` |
| `ui workspace-symbols` | `Ctrl+T` | `Cmd+T` |
| `nav back` | `Alt+←` | `Ctrl+-` |
| `nav forward` | `Alt+→` | `Ctrl+Maj+-` |
| `diagnostic next` | `F8` | `F8` |
| `diagnostic previous` | `Maj+F8` | `Maj+F8` |
| `ui diagnostics` | `Ctrl+Maj+M` | `Cmd+Maj+M` |
| `terminal new` | ``Ctrl+` `` | ``Ctrl+` `` |
| `task rerun` | `Ctrl+Maj+B` | `Cmd+Maj+B` |
| `ui outline` | `Ctrl+Maj+O` | `Cmd+Maj+O` |
| `ui find` | `Ctrl+F` | `Cmd+F` |
| `ui replace` | `Ctrl+H` | `Option+Cmd+F` |
| `ui search-project` | `Ctrl+Maj+F` | `Cmd+Maj+F` |
| `search next` | `F3` | `F3`, `Cmd+G` |
| `search previous` | `Maj+F3` | `Maj+F3`, `Cmd+Maj+G` |
| `ui goto` | `Ctrl+G` | `Ctrl+G` |
| `edit move-lines up` | `Alt+↑` | `Option+↑` |
| `edit move-lines down` | `Alt+↓` | `Option+↓` |
| `edit duplicate-lines` | `Alt+Maj+↓` | `Option+Maj+↓` |
| `edit delete-lines` | `Ctrl+Maj+K` | `Cmd+Maj+K` |
| `edit join-lines` | `Ctrl+J` | `Cmd+J` |
| `edit toggle-comment` | `Ctrl+/` | `Cmd+/` |
| `fold close` | `Ctrl+Maj+[` | `Option+Cmd+[` |
| `fold open` | `Ctrl+Maj+]` | `Option+Cmd+]` |
| `fold toggle` | `Ctrl+K Ctrl+L` | `Cmd+K Cmd+L` |
| `fold close-all` | `Ctrl+K Ctrl+0` | `Cmd+K Cmd+0` |
| `fold open-all` | `Ctrl+K Ctrl+J` | `Cmd+K Cmd+J` |
| `edit goto-bracket` | `Ctrl+Maj+\` | `Cmd+Maj+\` |
| `edit expand-selection` | `Alt+Maj+→` | `Ctrl+Maj+Cmd+→` |
| `edit shrink-selection` | `Alt+Maj+←` | `Ctrl+Maj+Cmd+←` |
| `edit next-function` | `Ctrl+Maj+↓` | `Ctrl+Maj+↓` |
| `edit previous-function` | `Ctrl+Maj+↑` | `Ctrl+Maj+↑` |
| `view wrap` | `Alt+Z` | — (Option+Z tape un caractère) |
| `window new` | `Ctrl+Maj+N` | `Cmd+Maj+N` |
| `window close` | `Ctrl+Maj+W` | `Cmd+Maj+W` |
| `panel focus left` | `Ctrl+K Ctrl+←` | `Cmd+K Cmd+←` |
| `panel focus right` | `Ctrl+K Ctrl+→` | `Cmd+K Cmd+→` |
| `panel focus up` | `Ctrl+K Ctrl+↑` | `Cmd+K Cmd+↑` |
| `panel focus down` | `Ctrl+K Ctrl+↓` | `Cmd+K Cmd+↓` |
| `panel move left` | `Ctrl+K Alt+←` | `Cmd+K Option+←` |
| `panel move right` | `Ctrl+K Alt+→` | `Cmd+K Option+→` |
| `panel move up` | `Ctrl+K Alt+↑` | `Cmd+K Option+↑` |
| `panel move down` | `Ctrl+K Alt+↓` | `Cmd+K Option+↓` |
| `panel resize wider` | `Ctrl+K Ctrl+Maj+→` | `Cmd+K Cmd+Maj+→` |
| `panel resize narrower` | `Ctrl+K Ctrl+Maj+←` | `Cmd+K Cmd+Maj+←` |
| `panel resize taller` | `Ctrl+K Ctrl+Maj+↓` | `Cmd+K Cmd+Maj+↓` |
| `panel resize shorter` | `Ctrl+K Ctrl+Maj+↑` | `Cmd+K Cmd+Maj+↑` |
| `file close` | `Ctrl+K Ctrl+W` | `Cmd+K Cmd+W` |
| `view zoom-in` | `Ctrl+=`, `Ctrl+Maj+=`, `Ctrl++` | `Cmd+=`, `Cmd+Maj+=`, `Cmd++` |
| `view zoom-out` | `Ctrl+-` | `Cmd+-` |
| `view zoom-reset` | `Ctrl+0` | `Cmd+0` |
| `edit move word-left` | `Ctrl+←` | `Option+←` |
| `edit move word-right` | `Ctrl+→` | `Option+→` |
| `edit move word-left --extend` | `Ctrl+Maj+←` | `Option+Maj+←` |
| `edit move word-right --extend` | `Ctrl+Maj+→` | `Option+Maj+→` |
| `edit add-cursor up` | `Ctrl+Alt+↑` | `Option+Cmd+↑` |
| `edit add-cursor down` | `Ctrl+Alt+↓` | `Option+Cmd+↓` |
<!-- raccourcis par défaut : fin -->

## Thèmes

Thèmes officiels, intégrés, nommés d'après les variétés de corindon :

| Thème | Style |
|---|---|
| **Padparadscha** (`padparadscha`, par défaut) | Saphir rose-orangé sur fond sombre |
| **Rubis** (`rubis`) | Rouge rubis sur fond sombre et chaud |
| **Saphir** (`saphir`) | Bleu saphir sur fond nuit |
| **Leuco** (`leuco`) | Leucosaphir, le corindon incolore : clair et neutre |

**Clair** et **Sombre** restent disponibles. `theme list` liste tous les thèmes, `theme set <nom>`
change de thème pour la session ; `[view] theme` le garde. `theme preview <nom>` l'essaie
seulement : `theme set` le garde, `theme cancel` revient au thème d'avant (même après plusieurs
aperçus).

**Thèmes en paquets** : un paquet de type `theme` (voir [paquets](packages.md)) s'installe avec
`pkg install <nom>` ou depuis la bibliothèque ; une notification propose alors
`theme preview <nom>` pour l'essayer avant de le choisir. Son identifiant est le nom du paquet.

**Rechargement à chaud** : un thème du dossier `themes/` modifié est relu aussitôt ; si c'est le
thème en cours, l'interface change sans redémarrer. Un fichier invalide est signalé et l'ancienne
version du thème reste.

Un thème de l'utilisateur est un fichier `.toml` du dossier `themes/`, à côté de `config.toml` ;
son identifiant est le nom du fichier sans l'extension (`themes/rubis.toml` → `rubis`). Chaque
couleur s'écrit `"#rrggbb"` ou `"#rrggbbaa"` ; une couleur absente est reprise du thème `base`
(Padparadscha par défaut). Une couleur invalide ou inconnue est signalée et ignorée.

```toml
name = "Rubis"
base = "sombre"          # facultatif

[ui]
accent = "#e0115f"
cursor = "#e0115f"
selection = "#e0115f44"

[syntax]
keyword = "#ff5c8a"
```

| Section | Couleurs |
|---|---|
| `[ui]` | `background`, `foreground`, `cursor`, `selection`, `current_line`, `line_number`, `line_number_active`, `panel`, `popup`, `border`, `accent`, `muted`, `list_selection`, `info`, `warning`, `error`, `git_added`, `git_modified`, `git_deleted` (marques Git de la gouttière) |
| `[syntax]` | `comment`, `keyword`, `string`, `number`, `constant`, `function`, `type`, `variable`, `operator`, `punctuation` |

Les couleurs `[syntax]` colorent le code d'après son arbre syntaxique (Tree-sitter) : les
captures des requêtes de coloration des grammaires sont ramenées à ces catégories
(`@keyword.return` → `keyword`, `@string.escape` → `constant`, `@function.macro` → `function`,
`@type.builtin` → `type`, titres Markdown → `keyword`…). Le texte sans catégorie garde la couleur
`foreground`.

Les fichiers des thèmes intégrés servent d'exemples complets :
[`crates/ui/themes/`](../crates/ui/themes/).

## `[lsp]`

| Option | Valeurs | Défaut | Rôle |
|---|---|---|---|
| `enabled` | `true`, `false` | `true` | Lancer des serveurs de langage. |
| `trace` | `true`, `false` | `false` | Journal du trafic avec les serveurs (cible `cupride_lsp::trafic`), pour le débogage. |

## `[terminal]`

| Option | Valeurs | Défaut | Rôle |
|---|---|---|---|
| `shell` | programme | `""` | Shell du terminal intégré. Vide : celui de l'utilisateur, `$SHELL` (sinon celui de la base des utilisateurs) lancé en shell de connexion sous Linux et macOS, `%ComSpec%` (`cmd.exe`) sous Windows. Sinon un programme cherché dans le `PATH` : `"pwsh"`, `"fish"`, `"/bin/bash"`… |
| `shell_args` | liste | `[]` | Arguments du shell, par exemple `["-l"]` pour lancer en shell de connexion un shell choisi. |
| `scrollback` | nombre | `10000` | Lignes d'historique gardées par terminal. |

Le shell reçoit `TERM=xterm-256color`, `COLORTERM=truecolor` et `TERM_PROGRAM=CuprIDE`, et
démarre dans le dossier du projet. La taille de la zone du terminal lui est transmise à chaque
redimensionnement.

## `[plugins]`

| Option | Valeurs | Défaut | Rôle |
|---|---|---|---|
| `enabled` | `true`, `false` | `true` | Charger les plugins (dossier `plugins/` des données de CuprIDE). |
| `paths` | liste de dossiers | `[]` | Dossiers de plugins en plus : chaque sous-dossier avec un `plugin.toml` est un plugin. Pour développer un plugin, qui y est rechargé à chaud. |

Voir [l'API des plugins](plugins.md).

## `[packages]`

| Option | Valeurs | Défaut | Rôle |
|---|---|---|---|
| `registry` | adresse ou dossier | registre officiel | Index des paquets : fichiers bruts d'un dépôt Git (`https://raw.githubusercontent.com/…/main`) ou dossier local. Voir [les paquets](packages.md). |
| `suggestions` | booléen | `true` | À l'ouverture d'un projet, suggérer les paquets de langage de ses fichiers que l'IDE ne prend pas encore en charge. Rien n'est installé sans vous. |
| `disabled` | liste de noms | `[]` | Paquets installés mais désactivés : ils ne sont pas chargés (un plugin est arrêté aussitôt, un jeu de raccourcis retiré). Sert surtout dans un [profil](#profils). |

## `[updates]`

| Option | Valeurs | Défaut | Rôle |
|---|---|---|---|
| `check` | booléen | `true` | Au lancement, au plus une fois par jour, vérifier si une nouvelle version de CuprIDE est publiée. |

La vérification est une seule requête HTTPS vers l'API publique des releases GitHub
(`api.github.com/repos/Zolkn-Sama/cupride/releases/latest`), faite en arrière-plan. **Aucune
télémétrie** : ni identifiant, ni statistique d'utilisation, ni information sur la machine ; l'en-tête
`User-Agent` dit seulement `CuprIDE/<version>`. Rien n'est téléchargé ni installé : si une version
plus récente existe, une notification dit comment mettre à jour, d'après la façon dont CuprIDE a
été installé :

| Installation | Mise à jour proposée |
|---|---|
| Homebrew | `brew upgrade --cask cupride` |
| Paquet du système (`/usr/bin`, AUR) | le gestionnaire de paquets (`paru -Syu cupride-bin`) |
| Installateur Windows, winget | `winget upgrade Zolkn-Sama.CuprIDE` |
| AppImage, image disque, archive | télécharger la nouvelle version depuis les releases |

Hors ligne, la vérification échoue sans rien signaler. `update check` vérifie tout de suite, même
avec `check = false`, et dit toujours le résultat.

## Profils

Un **profil** regroupe une configuration, des paquets actifs et des layouts nommés, pour passer
d'un contexte de travail à un autre (« travail », « présentation », « perso »…).

- `profile create <nom>` crée `profiles/<nom>/config.toml`, à côté de `config.toml`, et l'ouvre ;
- `profile switch <nom>` l'active, aussitôt et pour les sessions suivantes ; `profile switch aucun`
  revient à la configuration de l'utilisateur seule ; `profile list` les liste.

Contenu d'un profil :

| Élément | Où | Effet |
|---|---|---|
| Configuration | `profiles/<nom>/config.toml` | S'ajoute à `config.toml`, option par option, avant la configuration du projet (ordre : défaut, utilisateur, **profil**, projet). Rechargée à chaud. |
| Paquets actifs | `[packages] disabled` de ce fichier | Les paquets listés ne sont pas chargés tant que le profil est actif. |
| Layouts | dossier des données, `profiles/<nom>/layouts/` | `layout save` et `layout load` y rangent les layouts nommés du profil. |

L'élément `profile` de la barre d'état (`[status_bar]`) affiche le profil actif.

```toml
# profiles/presentation/config.toml
[font]
size = 20

[view]
theme = "leuco"

[packages]
disabled = ["bibliotheque"]
```

## Script d'initialisation (`init.lua`)

Pour automatiser ses habitudes sans écrire de plugin : un script **Lua 5.4** facultatif,
`init.lua`, dans le même dossier que `config.toml`. Il est exécuté au démarrage, puis de
nouveau dès qu'il change (rechargement à chaud : les raccourcis et les fonctions de l'ancienne
version disparaissent). Lua est compilé avec CuprIDE : rien à installer.

La table globale `cupride` donne accès à l'IDE :

| Fonction | Effet |
|---|---|
| `cupride.execute(ligne)` | Exécute une commande de l'IDE (voir [commandes](commands.md)) ; renvoie son message, ou `nil`. Une commande qui échoue lève une erreur Lua (`pcall` pour la rattraper). |
| `cupride.bind(touches, commande)` | Ajoute un raccourci. Il remplace celui par défaut et ceux des plugins ; ceux de `[keys]` restent prioritaires. |
| `cupride.on(événement, fonction)` | Appelle `fonction(document)` à chaque événement : `opened`, `modified`, `saved`, `closed`, `focus`. `document` est une table `{ id, path, name, language }` (`path` absent pour un document sans fichier ; `nil` pour `focus` sans document actif). |
| `cupride.notify(message [, niveau])` | Affiche une notification : `"info"` (par défaut), `"warning"`, `"error"`. |

`cupride.execute` et `cupride.notify` ne sont disponibles que pendant l'exécution du script ou
d'une fonction appelée sur un événement : toujours les appeler par `cupride.…`, sans les garder
dans une variable.

```lua
-- init.lua
cupride.bind("ctrl+alt+t", "terminal new")

-- Markdown : retour à la ligne à l'ouverture.
cupride.on("opened", function(doc)
  if doc.language == "Markdown" then
    cupride.execute("view wrap on")
  end
end)

cupride.on("saved", function(doc)
  cupride.notify("enregistré : " .. doc.name)
end)
```

**Une erreur ne bloque jamais l'IDE** : erreur de syntaxe, commande inconnue, fonction qui
échoue sur un événement ou boucle sans fin (arrêtée au bout de 2 secondes) sont signalées par une
notification qui donne le fichier et la ligne ; ce qui a été déclaré avant l'erreur reste
actif, et une fonction qui échoue reste abonnée.

## Fichier par défaut

```toml
# Configuration de CuprIDE.
# Les lignes commentées donnent les valeurs par défaut.

[editor]
# Fin de ligne des nouveaux documents : "auto" (LF), "lf" ou "crlf".
# Un fichier existant garde toujours ses fins de ligne.
# line_ending = "auto"

# Pause, en millisecondes, au-delà de laquelle une nouvelle frappe commence un nouveau bloc
# d'annulation. 0 : chaque frappe est annulée séparément.
# undo_group_delay_ms = 1000

# Sélection primaire (Linux, X11 et Wayland) : le texte sélectionné est copié dans la sélection
# primaire, et le clic du milieu le colle. Sans effet sous Windows et macOS.
# primary_selection = false

# Indentation : "auto" (détectée dans chaque fichier ; espaces pour un fichier sans
# indentation), "spaces" ou "tabs". Largeur d'un niveau, et d'une tabulation affichée.
# indent_style = "auto"
# indent_width = 4

[font]
# Famille de police : "monospace" (police à chasse fixe du système) ou un nom de famille
# installée, par exemple "JetBrains Mono" ou "Fira Code" (ligatures).
# family = "monospace"

# Taille en points (pixels logiques, multipliés par l'échelle de l'écran).
# size = 14.0

# Hauteur de ligne, en multiple de la taille.
# line_height = 1.4

[view]
# Clignotement du curseur. Il s'arrête de lui-même après quelques secondes sans saisie, pour que
# l'IDE ne consomme aucun CPU au repos.
# cursor_blink = true

# Demi-période du clignotement, en millisecondes.
# cursor_blink_ms = 530

# Surligne la ligne du curseur principal.
# highlight_current_line = true

# Numéros de ligne : "absolute", "relative" (distance au curseur, numéro réel sur sa ligne)
# ou "off".
# line_numbers = "absolute"

# Thème : "padparadscha", "clair", "sombre", ou un thème du dossier themes/ de la configuration
# (son nom de fichier, sans .toml).
# theme = "padparadscha"

# Retour à la ligne visuel des lignes plus larges que la zone (le fichier n'est pas modifié).
# wrap = false

# Espaces et tabulations visibles (points et flèches discrets), fins de ligne visibles.
# whitespace = false
# line_endings = false

# Règles verticales aux colonnes indiquées, par exemple [80, 100].
# rulers = []

[notifications]
# Durée d'affichage des informations et avertissements, en millisecondes. 0 : jusqu'à un clic.
# timeout_ms = 4000

# Durée d'affichage des erreurs, en millisecondes. 0 : jusqu'à un clic.
# error_timeout_ms = 8000

[status_bar]
# Éléments de la barre d'état, à gauche et à droite : "branch" (branche Git), "file" (nom du
# fichier), "modified"
# (modifications non enregistrées), "keys" (séquence de touches en cours), "selections" (nombre
# de curseurs), "position" (ligne et colonne), "indent" (tabulations ou espaces), "line_ending",
# "encoding", "language".
# left = ["branch", "file", "modified", "keys", "diagnostic"]
# right = ["diagnostics", "selections", "position", "indent", "line_ending", "encoding", "language"]

[tabs]
# Onglet d'aperçu : un fichier ouvert depuis l'ouverture rapide ou l'explorateur remplace l'onglet
# d'aperçu de la zone au lieu d'en ajouter un ; l'onglet est gardé dès qu'on modifie le document
# (ou avec « tab keep »).
# preview = false

[session]
# Au lancement, l'espace de travail du projet (zones, onglets, fichiers, curseurs, défilement)
# est restauré tel qu'il était à la fermeture. « cupride --no-restore » démarre sans le restaurer.
# restore = true

[explorer]
# Fichiers ignorés (.gitignore, .ignore) : "dim" (affichés en gris), "hide" (masqués) ou
# "show" (affichés comme les autres). Le dossier .git n'est jamais affiché.
# ignored = "dim"

[window]
# Fermer la dernière fenêtre quitte CuprIDE. Avec false, CuprIDE reste lancé sans fenêtre : la
# prochaine commande « cupride » en ouvre une, dans la même instance.
# quit_on_last_close = true

# Sous Wayland, une application ne peut pas placer ses fenêtres. Quand un écran est demandé
# (window new --monitor, window move) : "fullscreen" (plein écran sur cet écran) ou
# "compositor" (le compositeur choisit). Une notification le signale. Sans effet ailleurs.
# wayland_placement = "fullscreen"

[terminal]
# Shell du terminal intégré. Vide : celui de l'utilisateur ($SHELL, lancé en shell de connexion,
# sous Linux et macOS ; %ComSpec% sous Windows). Sinon un programme, cherché dans le PATH,
# par exemple "pwsh", "fish" ou "/bin/bash".
# shell = ""

# Arguments du shell, par exemple ["-l"] pour un shell de connexion choisi ci-dessus.
# shell_args = []

# Lignes d'historique gardées par terminal (remontées à la molette ou avec Maj+Page précédente).
# scrollback = 10000

# [languages.Makefile]
# Réglages par langage (nom affiché dans la barre d'état), prioritaires sur [editor].
# indent_style = "tabs"
# indent_width = 8

[keys]
# Raccourcis : touches = "ligne de commande". Ils s'ajoutent aux raccourcis par défaut et les
# remplacent pour les mêmes touches. Une chaîne vide retire un raccourci par défaut.
# "mod" vaut Ctrl sous Windows et Linux, Cmd sous macOS.
# "mod+shift+s" = "file save-as"
# "ctrl+k ctrl+c" = "edit insert '// '"
# "mod+k mod+w" = ""
```
