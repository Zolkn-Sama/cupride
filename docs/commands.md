# Référence des commandes

Toute action de CuprIDE est une commande. Une même commande est accessible depuis :

- la **ligne de commande interne** (`:`) ;
- la **palette** de commandes, avec recherche floue ;
- un **raccourci**, qui n'est qu'une ligne de commande pré-remplie ;
- la **CLI externe**, depuis un terminal système : `cupride <groupe> <commande> [arguments]` ;
- les **plugins**.

## Lancement

```
cupride [options] [chemin…]
cupride [--window N] <groupe> <commande> [arguments]
```

| Appel | Effet |
|---|---|
| `cupride` | Session restaurée, sinon document vide. |
| `cupride src/main.rs` | Ouvre le fichier. Un fichier inexistant ouvre un nouveau document avec ce chemin, créé au premier enregistrement. |
| `cupride .` | Ouvre le dossier comme projet (son nom s'affiche dans le titre). |
| `cupride . a.rs b.rs` | Dossier du projet et fichiers ; le premier fichier est actif. |
| `cupride --no-restore` | Démarre sans restaurer l'espace de travail du projet. |
| `cupride --window 2 a.rs` | Ouvre dans la fenêtre 2 de l'instance en marche. |
| `cupride --wait COMMIT_EDITMSG` | Ouvre le fichier et attend qu'il soit fermé avant de rendre la main : CuprIDE peut servir d'éditeur à Git (`git config --global core.editor "cupride --wait"`). Sans instance en marche, CuprIDE s'arrête à la fermeture du fichier, comme un éditeur de terminal. |
| `cupride panel focus left` | Exécute une commande dans l'instance en marche, avec la même syntaxe que la ligne de commande interne. |
| `cupride --new-instance [--config-dir dossier]` | Lance une instance indépendante, pour essayer une configuration sans toucher à sa session : elle ne passe pas par l'instance en marche et ne lui répond pas. Son dossier : `config.toml`, `themes/`, et ses données (session, layouts, historique) dans `data/`. Sans `--config-dir`, un dossier temporaire vierge, supprimé à la sortie. |
| `cupride --help`, `cupride --version` | Aide, version. |

**Instance unique** : un seul CuprIDE tourne par utilisateur ; toutes ses fenêtres partagent les
documents. Lancer `cupride` quand il tourne déjà lui transmet la ligne de commande (les chemins
relatifs partent du dossier du terminal) : les fichiers s'ouvrent dans sa fenêtre active, qui
passe au premier plan, et le nouveau processus se termine aussitôt, avec le code de sortie que
l'instance renvoie. La communication passe par un socket local privé (Unix : dans un dossier
`0700` de l'utilisateur, sous `$XDG_RUNTIME_DIR` ou le dossier temporaire ; Windows : un tube
nommé propre à l'utilisateur, fermé aux autres utilisateurs en écriture et aux clients distants).
Après un plantage, le socket orphelin est détecté et remplacé au lancement suivant.

**Commandes depuis le terminal** : un premier argument qui est un groupe de commandes (`file`,
`panel`, `window`…) fait de la suite une commande interne, exécutée dans l'instance (dans la
fenêtre `--window N` si elle est donnée). Son message s'affiche dans le terminal ; une erreur
s'affiche sur la sortie d'erreur, et `cupride` sort avec le code 1 (2 pour une ligne de commande
mal formée). Les chemins relatifs partent du dossier du terminal. Un fichier qui porterait le nom
d'un groupe s'ouvre avec `./nom`.

```
cupride window list
cupride file open src/main.rs
cupride --window 2 panel move --window 1
```

L'espace de travail du projet (zones, onglets, fichiers, curseurs, défilement) est restauré tel
qu'il était à la fermeture, sauf avec `--no-restore` ou l'option `[session] restore = false` (voir
la [configuration](configuration.md#session)) ; les fichiers demandés s'y ajoutent, dans la zone
active. Un fichier supprimé entre-temps : son panneau est fermé, et une notification le signale.

Un fichier illisible (binaire, non UTF-8) n'empêche pas de démarrer : il est signalé dans le
titre de la fenêtre et dans le journal. Une option inconnue arrête le lancement avec le code 2.

## Syntaxe

```
<groupe> <commande> [arguments] [--options]
```

- Les arguments sont séparés par des espaces ; les guillemets regroupent un argument qui en contient
  (`file open "mon fichier.rs"`).
- Chaque commande dispose d'une aide intégrée : `<groupe> <commande> --help`.
- Une commande renvoie un succès, ou une erreur affichée dans la barre d'état.

> Les commandes ci-dessous sont **prévues** : chacune est documentée ici au moment de son
> implémentation, avec ses arguments et ses options. La colonne « Issue » renvoie à la story
> correspondante.

## `file` — fichiers

Les commandes agissent sur le **document actif**. L'enregistrement est atomique : un plantage
pendant l'écriture laisse toujours l'ancien fichier intact.

| Commande | Description |
|---|---|
| `file open <chemin> [--preview] [--line N [--column N]]` | Ouvre un fichier et en fait le document actif, dans un onglet de la zone active (`--preview` : dans l'onglet d'aperçu, voir [`tab`](#tab--onglets)) ; `--line` et `--column` (à partir de 1, colonne en caractères) y placent le curseur. Un fichier déjà ouvert n'est pas dupliqué : son document redevient actif. Un fichier inexistant est créé au premier enregistrement. Fichier binaire ou non UTF-8 : refusé, jamais modifié. |
| `file save [--force]` | Enregistre le document actif, en conservant ses fins de ligne. Un document sans fichier demande `file save-as`. Si le fichier a été modifié par un autre programme depuis l'ouverture, la commande refuse de l'écraser, sauf avec `--force`. |
| `file keep` | Garde la version de l'éditeur d'un fichier modifié ailleurs : le prochain enregistrement l'écrasera. |
| `file compare [--side-by-side]` | Ouvre, dans un nouveau document, les différences entre le fichier sur le disque (lignes `-`) et le document actif (lignes `+`) : vue unifiée, ou les deux versions côte à côte (`-s`). Même vue que [`git diff`](#git--git). |
| `file save-as <chemin>` | Enregistre le document actif sous `<chemin>`, qui devient son fichier. |
| `file close [--force]` | Ferme le document actif, et tous les panneaux qui l'affichent. S'il a des modifications non enregistrées, la commande échoue, sauf avec `--force`. |
| `file reload [--force]` | Relit le document actif depuis le disque ; l'historique est vidé. Mêmes règles que `file close` pour les modifications non enregistrées. |
| `file list` | Liste les documents ouverts : `>` marque le document actif, `*` un document modifié. |

**Fichier modifié hors de l'IDE** : les dossiers des documents ouverts sont surveillés (`notify`),
et tout est revérifié quand l'IDE reprend le focus. Un document sans modification est rechargé.
Un document modifié n'est jamais écrasé : une notification propose `file compare`, `file keep`
(garder la sienne) ou `file reload --force` (prendre celle du disque). Un fichier supprimé ou
déplacé est signalé ; le document reste ouvert, et `file save` le recrée. Réécrire le même contenu
(ou seulement changer la date du fichier) ne déclenche rien.

Exemples :

```
file open src/main.rs
file open "notes de réunion.md"
file save-as '/tmp/copie.rs'
file close --force
```

## `git` — Git

Intégration Git en Rust pur (`gix`) : aucun programme `git` n'est lancé. Le dépôt est celui qui
contient le projet ouvert (ou, sans projet, le document actif).

- **Explorateur** : fichiers modifiés (`M`), ajoutés à l'index (`A`), non suivis (`U`),
  supprimés (`D`) ou en conflit (`C`) colorés et suivis de leur lettre ; un dossier prend
  l'état le plus important de son contenu. Les fichiers ignorés restent en gris.
- **Barre d'état** : élément `branch`, la branche courante (`⎇ main`), ou le commit entre
  parenthèses si HEAD est détachée.
- **Gouttière** : au bord gauche, une barre le long des lignes ajoutées (`git_added`) ou
  modifiées (`git_modified`) depuis le dernier commit, un trait entre deux lignes là où des lignes
  ont été supprimées (`git_deleted`). Les marques suivent la frappe, sans attendre
  l'enregistrement.

Le statut est calculé en arrière-plan, jamais pendant la frappe : à l'ouverture du projet ou d'un
document, à chaque enregistrement, quand un fichier surveillé ou le dossier `.git` change (commit,
changement de branche, `git add` dans un terminal), au retour du focus, et avec `git refresh`.

| Commande | Description |
|---|---|
| `git status` | Affiche la branche et le nombre de fichiers changés, par état. |
| `git refresh` | Recalcule le statut (fichiers changés par un autre programme sans que l'IDE l'ait vu). |
| `git next-change` | Place le curseur sur le bloc de changements suivant du document ; repart du début après le dernier. |
| `git prev-change` | Bloc de changements précédent ; repart de la fin avant le premier. |
| `git revert-change` | Annule le bloc de changements sous le curseur : ses lignes reprennent leur texte du dernier commit (lignes ajoutées retirées, supprimées rétablies). Annulable avec `edit undo`. |
| `git stage [chemin]` | Indexe un fichier tel qu'il est sur le disque (par défaut, celui du document actif ; enregistrez-le d'abord). Un fichier supprimé est retiré de l'index. |
| `git unstage [chemin]` | Retire un fichier de l'index : l'index reprend son contenu du dernier commit. Le fichier ne change pas. |
| `git stage-change` | Indexe seulement le bloc de changements sous le curseur, tel qu'il est dans le document (même non enregistré) ; le reste du fichier n'est pas indexé. |
| `git unstage-change` | Retire de l'index le bloc indexé sous le curseur. |
| `git commit [-m message]` | Valide l'index. Sans `-m`, ouvre un document pour le message, avec la branche et les changements indexés en commentaire (lignes `#`, ignorées) ; relancée depuis ce document, crée le commit et le ferme. Fermer le document abandonne. L'auteur est celui de la configuration de Git (`user.name`, `user.email`). |
| `git log [chemin] [--max N]` | Ouvre l'historique d'un fichier (par défaut, celui du document actif) : les commits qui l'ont changé, du plus récent au plus ancien (identifiant, date, auteur, résumé ; 200 au plus par défaut). |
| `git blame [chemin]` | Ouvre l'annotation du fichier dans sa version du dernier commit : devant chaque ligne, le commit, l'auteur et la date qui l'ont introduite. |
| `git diff [--side-by-side]` | Ouvre, dans un nouveau document, les différences entre le dernier commit (`-`) et le document actif (`+`), enregistré ou non : vue unifiée, ou côte à côte (`-s`, le commit à gauche). |

## `edit` — édition

Toute action clavier de l'éditeur correspond à l'une de ces commandes. Elles agissent sur
**toutes les sélections** du document actif (multi-curseur) ; une sélection vide est un curseur.
Les frappes et effacements consécutifs sont annulés par blocs (voir `edit undo`).

| Commande | Description |
|---|---|
| `edit insert <texte>` | Insère `<texte>` à chaque curseur ; une sélection non vide est remplacée. |
| `edit newline` | Insère un saut de ligne, avec la fin de ligne du document (`\n` ou `\r\n`). |
| `edit delete-backward` | Supprime chaque sélection, ou le caractère (graphème) avant chaque curseur. |
| `edit delete-forward` | Supprime chaque sélection, ou le caractère (graphème) après chaque curseur. |
| `edit undo` | Annule la dernière modification et restaure les sélections. |
| `edit redo` | Rétablit la dernière modification annulée. |
| `edit move <direction> [--extend]` | Déplace les curseurs ; avec `--extend`, étend les sélections. |
| `edit select-all` | Sélectionne tout le texte. |
| `edit collapse` | Réduit chaque sélection à un curseur sur sa tête. |
| `edit keep-primary` | Ne garde que la sélection principale. |
| `edit add-cursor <up\|down>` | Ajoute un curseur sur la ligne au-dessus ou en dessous du curseur principal. |
| `edit copy` | Copie les sélections dans le presse-papiers : un fragment par sélection, séparés par des fins de ligne. |
| `edit cut` | Copie les sélections, puis les supprime. |
| `edit paste [--primary]` | Colle le presse-papiers à chaque curseur, avec les fins de ligne du document. Avec plusieurs curseurs, chacun reçoit son fragment si les nombres correspondent (fragments de la dernière copie faite dans l'IDE, ou sinon lignes du texte collé). `--primary` : sélection primaire de X11 et Wayland. |

Directions de `edit move` :

| Direction | Déplacement |
|---|---|
| `left`, `right` | Caractère (graphème) précédent ou suivant ; sans `--extend`, une sélection est d'abord réduite à son bord. |
| `up`, `down` | Ligne précédente ou suivante, à la même colonne si possible, sinon en fin de ligne. |
| `word-left`, `word-right` | Début du mot précédent, fin du mot suivant. |
| `line-start`, `line-end` | Début ou fin de la ligne (avant la fin de ligne). |
| `doc-start`, `doc-end` | Début ou fin du texte. |
| `page-up`, `page-down` | Une page plus haut ou plus bas (le nombre de lignes visibles), à la même colonne si possible. |

Saisie au clavier : le texte imprimable tapé sans Ctrl ni Cmd (y compris les accents composés
par une touche morte, AltGr sous Windows et le texte validé par une méthode de saisie chinoise,
japonaise ou coréenne) est inséré avec `edit insert`. Toutes les autres touches passent par le
keymap ([`configuration.md`](configuration.md), section `[keys]`).

Souris : clic pour placer le curseur, glisser pour sélectionner, double clic pour un mot (glisser
ensuite étend mot par mot), triple clic pour une ligne (puis ligne par ligne), Maj+clic pour
étendre la sélection, Alt+clic pour ajouter un curseur.

Exemples :

```
edit insert "fn main() {}"
edit move word-right --extend
edit add-cursor down
```

## `search` — rechercher

| Commande | Description |
|---|---|
| `search find <motif> [--case] [--word] [--regex]` | Cherche le motif dans le document actif et sélectionne l'occurrence suivante, à partir du début de la sélection ; affiche sa position (`3/12`). Par défaut, la casse est ignorée ; `--case` la respecte, `--word` ne garde que les mots entiers, `--regex` lit le motif comme une expression régulière (syntaxe de la crate `regex`). |
| `search next` | Occurrence suivante ; après la dernière, la première (`F3` ; `Cmd+G` sous macOS). |
| `search previous` | Occurrence précédente (`Maj+F3` ; `Cmd+Maj+G` sous macOS). |
| `search replace <texte>` | Remplace l'occurrence sélectionnée par le texte, puis sélectionne la suivante. Avec `--regex` dans la recherche, `$1`, `${nom}` et `$0` reprennent les groupes de capture (`$$` pour un `$`) ; sinon le texte est pris tel quel. |
| `search replace-all <texte>` | Remplace toutes les occurrences, en une seule modification : un seul `edit undo` les rétablit toutes. |
| `search clear` | Arrête la recherche en cours. |
| `search project <motif> [--case] [--word] [--regex]` | Cherche dans tous les fichiers du projet (le dossier ouvert, sinon le dossier courant), en arrière-plan. Les résultats s'affichent au fil de l'eau dans le panneau de recherche, qui s'ouvre à gauche (en onglet à côté de l'explorateur s'il est ouvert). Les fichiers ignorés par `.gitignore` et `.ignore`, les fichiers cachés et les fichiers binaires sont sautés ; au-delà de 10 000 occurrences, la recherche s'arrête. |
| `search project-replace <texte>` | Aperçu : chaque ligne des résultats s'affiche dans le panneau telle qu'elle deviendrait. Rien n'est modifié. |
| `search project-apply` | Confirme le remplacement en aperçu. Un fichier ouvert est modifié dans son document (une seule modification, annulable, à enregistrer) ; les autres sont réécrits sur le disque. |
| `ui search-project` | Prépare `search project` dans la ligne de commande, avec la sélection (`mod+shift+f`). |
| `ui find` | Ouvre la barre de recherche (`mod+f`), préremplie avec la sélection (sur une ligne) ou le motif en cours. |
| `ui replace` | Ouvre la barre avec la ligne de remplacement (`Ctrl+H`, `Option+Cmd+F` sous macOS). |

**Panneau de recherche** : en tête, le bilan (« 12 résultats dans 3 fichiers ») ; puis chaque
fichier et ses lignes, les occurrences en couleur. Flèches, pages, Début et Fin pour se déplacer ;
Entrée ou double clic ouvre le fichier à la ligne et à la colonne de l'occurrence ; Espace ou clic
l'ouvre dans l'onglet d'aperçu.

**Barre de recherche** : en haut à droite de la zone active. La recherche est incrémentale :
chaque frappe sélectionne la première occurrence à partir du point de départ, et toutes les
occurrences sont surlignées. Entrée (ou ↓) : suivante ; Maj+Entrée (ou ↑) : précédente ; Échap :
fermer (le motif reste, `F3` continue). Options : `Alt+C` casse, `Alt+W` mot entier, `Alt+R`
expression régulière, ou un clic sur `Aa`, `mot`, `.*`. Une expression invalide est signalée dans
la barre. La recherche se fait dans un thread à part, sur une copie du document : l'interface ne
bloque jamais, même sur un fichier de 100 Mo. Ligne de remplacement : Tab passe d'un champ à
l'autre ; dans le champ de remplacement, Entrée remplace l'occurrence sélectionnée et passe à la
suivante, `mod+Entrée` remplace tout. Au-delà de 100 000 occurrences, seules les
100 000 premières sont gardées (« limite »).

## Lignes

Ces commandes agissent sur toutes les lignes touchées par les sélections (une sélection qui
finit au tout début d'une ligne ne la compte pas), en une seule modification annulable.

| Commande | Description |
|---|---|
| `edit goto <ligne[:colonne]>` | Place le curseur à la ligne et à la colonne (à partir de 1, colonne en caractères), bornées au texte. |
| `ui goto` | Prépare `edit goto` dans la ligne de commande (`Ctrl+G`). |
| `edit duplicate-lines` | Duplique les lignes ; les curseurs passent sur la copie du dessous (`Alt+Maj+↓`). |
| `edit move-lines <up\|down>` | Déplace les lignes d'une ligne vers le haut ou le bas ; les sélections les suivent (`Alt+↑`, `Alt+↓`). |
| `edit delete-lines` | Supprime les lignes (`mod+shift+k`). |
| `edit join-lines` | Joint chaque ligne à la suivante, avec une espace, sans l'indentation de la suivante ; sur une seule ligne, avec la suivante (`mod+j`). |
| `edit toggle-comment` | Commente les lignes non vides (au niveau d'indentation le plus faible du bloc), ou les décommente si elles le sont toutes (`mod+/`). La syntaxe vient du langage du fichier (`//`, `#`, `--`…), ou de l'option `[languages.<Nom>] comment` ; les paquets de langage la fourniront. |

## Indentation

| Commande | Description |
|---|---|
| `edit indent` | Sans sélection sur plusieurs lignes : insère jusqu'au prochain niveau, à chaque curseur (une tabulation, ou les espaces jusqu'à la prochaine colonne multiple de la largeur). Avec une sélection sur plusieurs lignes : un niveau au début de chaque ligne (`Tab`). |
| `edit outdent` | Retire un niveau (une tabulation, ou jusqu'à la largeur en espaces) au début de chaque ligne des sélections (`Maj+Tab`). |
| `edit indentation <tabs\|spaces> [--width N]` | Change l'indentation du document actif, pour la session : la configuration ne la change plus. |

L'indentation de chaque document vient de la configuration (`[editor] indent_style`,
`indent_width`, et `[languages.<Nom>]`) ; avec `auto`, elle est détectée à l'ouverture. La barre
d'état l'affiche (`Espaces : 4`). Entrée (`edit newline`) garde l'indentation de la ligne : la
nouvelle ligne commence par les mêmes espaces et tabulations, jusqu'au curseur.

## Multi-curseurs

| Commande | Description |
|---|---|
| `edit add-cursor up`, `down` | Ajoute un curseur sur la ligne au-dessus ou en dessous (aussi : Alt+clic). |
| `edit add-next-occurrence` | Sur un curseur, sélectionne le mot ; puis ajoute une sélection à l'occurrence suivante de son texte, en revenant au début (`mod+d`). |
| `edit select-all-occurrences` | Une sélection sur chaque occurrence du texte sélectionné ou du mot sous le curseur (`mod+shift+l`). |
| `edit keep-primary` | Revient à un seul curseur (`Échap`). |

Toutes les commandes d'édition (frappe, effacement, déplacements, couper, copier, coller)
agissent à chaque curseur.

## Sélection structurelle

D'après l'arbre syntaxique du document (langages qui ont une grammaire : Rust, C, Markdown).

| Commande | Description |
|---|---|
| `edit expand-selection` | Étend chaque sélection au nœud qui la contient : identifiant, expression, instruction, bloc, fonction… (`Alt+Maj+→` ; `Ctrl+Maj+Cmd+→` sous macOS). |
| `edit shrink-selection` | Réduit chaque sélection : défait les extensions précédentes dans l'ordre, sinon sélectionne le nœud enfant qui contient le curseur (`Alt+Maj+←` ; `Ctrl+Maj+Cmd+←`). |
| `edit next-function` | Chaque curseur va au début de la fonction suivante ; en Markdown, au titre suivant (`Ctrl+Maj+↓`). |
| `edit previous-function` | Au début de la fonction (ou du titre) précédente (`Ctrl+Maj+↑`). |

## Parenthèses et paires

La parenthèse (crochet, accolade) à côté du curseur principal et sa correspondante sont
surlignées. La correspondance vient de l'arbre syntaxique quand il y en a un (les parenthèses des
chaînes et des commentaires ne comptent pas), sinon du texte (64 Ko au plus de part et d'autre).

| Commande | Description |
|---|---|
| `edit goto-bracket` | Chaque curseur va à la parenthèse qui correspond à celle à côté de lui (`Ctrl+Maj+\` ; `Cmd+Maj+\`). |
| `edit type <texte>` | Tape du texte comme au clavier (c'est ce que fait la frappe) : avec `[editor] auto_close`, `(` insère `()`, une fermante devant la même fermante passe par-dessus, une sélection est entourée. `edit insert` insère le texte tel quel. |

Retour arrière entre deux caractères d'une paire vide (`(|)`) efface les deux.

## `recovery` — récupération après plantage

Les documents qui ont des modifications non enregistrées sont copiés toutes les 15 secondes (s'ils
ont changé) dans le dossier `recovery/` des données de l'OS — jamais dans les fichiers du projet.
À la fermeture normale, ces copies sont effacées. Si CuprIDE s'est arrêté brutalement, une
notification le signale au lancement suivant.

| Commande | Description |
|---|---|
| `recovery list` | Liste les documents retrouvés. |
| `recovery restore` | Restaure chaque document : le texte retrouvé remplace celui du fichier, en une modification annulable, non enregistrée (à vérifier, puis à enregistrer). Un document sans fichier devient un nouveau document. |
| `recovery discard` | Oublie les modifications retrouvées. |

## `fold` — repliage

Les blocs repliables viennent de l'arbre syntaxique : blocs, listes d'arguments ou de champs,
commentaires sur plusieurs lignes, directives `#if` en C, sections, blocs de code, listes et
citations en Markdown. La ligne d'en-tête reste visible, suivie de « … » ; la ligne d'une
accolade fermante seule aussi. Un carré dans la gouttière marque un bloc replié ; un clic dessus,
sur le « … » ou dans la gouttière d'un bloc repliable le bascule.

Les curseurs sautent les lignes masquées (↑, ↓, ←, →) ; un curseur placé dans un bloc replié
(recherche, aller à la ligne…) le déplie. Les plis suivent les modifications du texte.

| Commande | Description |
|---|---|
| `fold close [--line N]` | Replie le plus petit bloc qui contient la ligne du curseur (ou la ligne `N`) et n'est pas encore replié : répétée, elle replie les blocs englobants (`Ctrl+Maj+[` ; `Option+Cmd+[`). |
| `fold open [--line N]` | Déplie le bloc replié sur cette ligne, ou qui la contient (`Ctrl+Maj+]` ; `Option+Cmd+]`). |
| `fold toggle [--line N]` | Déplie le bloc replié sur cette ligne, sinon replie le bloc qui la contient (`mod+k mod+l`). |
| `fold close-all` | Replie tous les blocs du document (`mod+k mod+0`). |
| `fold open-all` | Déplie tout (`mod+k mod+j`). |
| `fold list` | Blocs repliés : ligne d'en-tête et lignes masquées. |

## `lsp` — serveurs de langage

Un serveur de langage (LSP) est lancé à l'ouverture du premier fichier d'un langage, un par
langage et par racine de projet, partagé par toutes les fenêtres. La racine est le projet ouvert
s'il contient le fichier, sinon le plus proche dossier parent qui contient un marqueur du langage
(`Cargo.toml`, `compile_commands.json`, `package.json`…) ou `.git`. Serveurs connus : Rust
(`rust-analyzer`), C et C++ (`clangd`), Python (`pyright-langserver`), JavaScript et TypeScript
(`typescript-language-server`), Go (`gopls`), Markdown (`marksman`), TOML (`taplo`), JSON,
Shell, Lua, Zig ; un autre se règle avec `[languages.<Nom>] lsp_command`.

Les documents sont annoncés au serveur à l'ouverture, puis chaque modification lui est envoyée
seule (plage et texte), dans l'encodage négocié : UTF-8 si le serveur le propose, sinon UTF-16
(celui du protocole par défaut). Le texte complet n'est renvoyé qu'après un rechargement depuis le
disque, une transaction de plus de 512 modifications, ou à un serveur qui le demande.

Un serveur introuvable est signalé avec la façon de l'installer. Un serveur qui plante est
relancé, trois fois au plus en trois minutes ; ensuite il reste arrêté jusqu'à `lsp restart`. À
la fermeture de CuprIDE, les serveurs sont arrêtés proprement (`shutdown`, `exit`).

| Commande | Description |
|---|---|
| `lsp status` | État de chaque serveur : langage, racine, état, programme, pid, encodage des positions, documents. |
| `lsp restart [langage]` | Relance les serveurs du langage du document actif (ou du langage donné) ; ses documents lui sont réannoncés. |
| `lsp hover` | Type et documentation du symbole sous le curseur, dans une infobulle (`mod+k mod+i`). Avec la souris : arrêtée une demi-seconde sur un symbole. Le Markdown est rendu (titres, listes, code en ligne, liens), et les blocs de code sont colorés par leur grammaire. Une touche ferme l'infobulle. |
| `lsp signature` | Signature de l'appel sous le curseur, paramètre actif en couleur, et sa documentation (`mod+shift+espace`). Elle s'ouvre aussi seule après un caractère qui la déclenche (`(`, `,`…), suit la saisie des arguments, et se ferme quand le curseur quitte la ligne ou avec `Échap`. |
| `lsp trace [on\|off\|toggle]` | Journal du trafic avec les serveurs, dans le journal de CuprIDE (cible `cupride_lsp::trafic`). Aussi : `[lsp] trace`. |

## `completion` — complétion

Les propositions du serveur de langage s'ouvrent sous le mot : à la frappe d'un mot (option
`[editor] completion_auto`), après un caractère qui les déclenche (`.`, `->`, `::`… selon le
serveur), ou avec `Ctrl+Espace`. La requête part sans attendre : la frappe n'est jamais
ralentie, et les propositions s'affichent quand elles arrivent. Pendant la frappe, elles sont
filtrées sur place (recherche floue, la casse exacte d'abord), sans redemander au serveur. La
documentation de la proposition choisie s'affiche à côté.

Tant qu'elles sont ouvertes : `↑` et `↓` (pages : `Page préc.` et `Page suiv.`) changent de
proposition, `Entrée` ou `Tab` l'insère (avec ses imports éventuels), `Échap` les ferme ; un clic
insère une proposition. Un snippet inséré place le curseur dans sa première zone à remplir
(plusieurs curseurs pour une zone répétée) ; `Tab` passe à la suivante, `Maj+Tab` revient à la
précédente, et le snippet finit à sa dernière zone ou quand le curseur en sort.

| Commande | Description |
|---|---|
| `completion trigger` | Demande des propositions au curseur (`Ctrl+Espace`). |
| `completion accept [--index N]` | Insère la proposition choisie, ou celle de rang `N`. |
| `completion next`, `completion previous` | Choisit la proposition suivante ou précédente. |
| `completion cancel` | Ferme les propositions. |
| `completion list` | Propositions affichées, la choisie marquée d'un `>`. |
| `snippet next`, `snippet previous` | Zone suivante ou précédente du snippet inséré. |

## Navigation dans le code

D'après le serveur de langage. Un seul résultat : on y va ; plusieurs : ils s'affichent dans le
panneau des références (par fichier, avec le texte de chaque ligne ; Entrée ou un double clic
ouvre, Espace ou un clic en aperçu).

| Commande | Description |
|---|---|
| `lsp definition` | Va à la définition du symbole sous le curseur (`F12`). |
| `lsp declaration` | Va à sa déclaration. |
| `lsp implementation` | Va à son implémentation (`mod+F12`). |
| `lsp type-definition` | Va à la définition de son type. |
| `lsp references` | Ses références, dans le panneau des références (`Maj+F12`). |
| `ui workspace-symbols` | Symboles du projet dans un sélecteur : les serveurs sont interrogés à chaque frappe, Entrée va au symbole (`mod+t`). |
| `lsp workspace-symbols [requête]` | Demande les symboles du projet aux serveurs. |
| `nav back` | Revient à l'endroit d'avant le dernier saut (`Alt+←` ; `Ctrl+-` sous macOS). |
| `nav forward` | Repart vers l'endroit quitté (`Alt+→` ; `Ctrl+Maj+-`). |

## Renommage et actions de code

| Commande | Description |
|---|---|
| `ui rename` | Ouvre la ligne de commande préremplie avec `lsp rename` et le symbole sous le curseur (`F2`). |
| `lsp rename <nom> [--apply]` | Renomme le symbole sous le curseur dans tout le projet. Les modifications s'affichent d'abord dans le panneau des références (chaque ligne telle qu'elle deviendra) ; `--apply` les fait tout de suite. |
| `lsp format` | Met en forme le document, ou la sélection, par le serveur de langage (`Maj+Alt+F`). Avec `format_on_save` (`[editor]` ou `[languages.<Nom>]`), `file save` met en forme puis enregistre ; sans réponse du serveur en 2 s, le document est enregistré tel quel. |
| `lsp apply` | Fait les modifications en aperçu. |
| `lsp discard` | Les abandonne. |
| `lsp code-actions` | Actions de code au curseur (corrections proposées par les diagnostics, réécritures) dans un sélecteur (`mod+.`). |
| `lsp code-action [rang]` | Fait l'action de rang donné (à partir de 0) ; sans rang, les liste. |

Les modifications d'un serveur (renommage, action de code, ou demandées par le serveur lui-même
après une commande) changent un fichier ouvert dans son document, en une modification annulable
à enregistrer ; un fichier fermé est réécrit sur le disque. Les créations et renommages de
fichiers sont faits aussi.

Un saut est retenu dans l'historique de navigation quand le document change, quand le curseur
part à dix lignes ou plus sans que le texte change (aller à la ligne, recherche, plan…), et à
chaque définition ou symbole atteint par le serveur de langage. Cent sauts au plus sont gardés.

## `diagnostic` — erreurs et avertissements

Les diagnostics des serveurs de langage s'affichent pendant la frappe : plage soulignée de la
couleur de sa gravité (erreur, avertissement, information, suggestion), marqueur dans la
gouttière (la plus grave de la ligne), message au survol de la souris et, dans la barre d'état,
celui du diagnostic sous le curseur (élément `diagnostic`) et le nombre d'erreurs et
d'avertissements du projet (élément `diagnostics`).

| Commande | Description |
|---|---|
| `diagnostic next` | Va au diagnostic suivant du document, en revenant au début, et affiche son message (`F8`). |
| `diagnostic previous` | Va au diagnostic précédent (`Maj+F8`). |
| `diagnostic list` | Diagnostics du projet en texte : `fichier:ligne:colonne gravité : message`. |
| `ui diagnostics` | Panneau des diagnostics du projet, par fichier ; Entrée ou un double clic ouvre à la bonne ligne, Espace ou un clic en aperçu (`mod+shift+m`). |

## `outline` — plan du document

Fonctions, méthodes, types, traits, modules et macros du document (titres en Markdown), d'après
son arbre syntaxique.

| Commande | Description |
|---|---|
| `ui outline` | Plan dans un sélecteur, dans l'ordre du texte : taper une partie d'un nom (recherche floue), Entrée pour aller au symbole (`mod+shift+o`). |
| `outline list` | Plan en texte : `ligne:colonne genre nom`, une ligne par symbole. |

## `syntax` — arbre syntaxique

Le langage d'un document est détecté d'après l'extension ou le nom de son fichier, sinon d'après
sa ligne `#!` (`#!/usr/bin/env python3`). Les grammaires Tree-sitter de Rust, C et Markdown sont
intégrées en attendant les paquets de langage. Le code de ces langages est coloré selon les
couleurs `[syntax]` du thème, blocs de code Markdown compris (`` ```rust ``, `` ```c ``).

| Commande | Description |
|---|---|
| `syntax tree [--full]` | Nœuds de l'arbre syntaxique sous le curseur, du plus large au plus précis, avec leur position (`source_file (1:1) › function_item (1:1) › …`) ; `--full` : tout l'arbre, en S-expression. Pour écrire des requêtes ou comprendre une coloration. |

## `config` — configuration

Voir [`configuration.md`](configuration.md) pour les options.

| Commande | Description |
|---|---|
| `config open` | Ouvre le fichier de configuration dans l'IDE ; s'il n'existe pas, il est prérempli avec les options par défaut. |
| `config reload` | Relit les fichiers de configuration (utilisateur, puis projet) et les applique ; affiche les erreurs (avec ligne et colonne) et les avertissements. Un fichier invalide ne remplace rien : la configuration en place reste. Inutile en temps normal : les fichiers sont rechargés à chaud. |
| `config trust` | Accepte les options du projet (`.cupride/config.toml`) qui lancent des programmes (serveurs de langage, shell, plugins, registre), ignorées jusque-là ; à refaire si elles changent. |

## `view` — affichage

| Commande | Description |
|---|---|
| `view zoom-in` | Agrandit l'interface d'un cran (raccourcis `mod+=`, `mod+plus`). |
| `view zoom-out` | Réduit l'interface d'un cran (`mod+-`). |
| `view zoom-reset` | Revient à 100 % (`mod+0`). |
| `view inlay-hints [on\|off\|toggle]` | Indices du serveur de langage dans le texte (types déduits, noms des paramètres), en gris, pour la session, à la place de `[view] inlay_hints`. Ils ne font pas partie du texte : le curseur les saute, un clic dessus place le curseur à leur position. |
| `view wrap [on\|off\|toggle]` | Retour à la ligne visuel pour la session, à la place de l'option `[view] wrap` (`Alt+Z` sous Windows et Linux). |

Crans : 50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250 et 300 %. Le zoom multiplie
l'échelle de l'écran : le texte est remis en forme à la nouvelle taille, net, sans redémarrage ;
le haut de la vue reste sur le même texte. Un changement d'écran (densité différente) est appliqué
de la même façon, à chaud.

## `ui` — interface

| Commande | Description |
|---|---|
| `ui command-line [texte]` | Ouvre la ligne de commande (raccourci `mod+;`), éventuellement préremplie. |
| `ui palette` | Ouvre la palette de commandes (`mod+shift+p`, `F1`). |
| `ui quick-open` | Ouvre un fichier du projet en tapant une partie de son chemin (`mod+p`). |

Ligne de commande : Entrée exécute la commande. Sans résultat, la ligne se ferme ; en cas
d'erreur, le message s'affiche au-dessus et le texte reste, pour être corrigé ; une sortie
(`file list`) s'affiche au-dessus d'une ligne vidée. Échap ferme la ligne. Édition : flèches,
mot par mot (Alt sous macOS, Ctrl ailleurs), Début et Fin, retour arrière et suppression (par
mot avec le même modificateur), sélection avec Maj, `mod+a`, `mod+c`, `mod+x`, `mod+v`. Les
autres raccourcis restent actifs pendant la saisie.

- **Historique** : flèches haut et bas ; la saisie en cours est retrouvée en redescendant. Les 500
  dernières commandes sont gardées entre les sessions, dans le dossier de données de l'OS
  (`command-history`).
- **Complétion** : Tab complète le mot sous le curseur : groupes, commandes, options, valeurs
  possibles d'un argument, chemins (relatifs au dossier courant). Plusieurs propositions : leur
  début commun est complété et elles sont listées sous la ligne ; Tab de nouveau les parcourt.
- **Aide** : dès que la commande est reconnue, son utilisation et sa description s'affichent sous
  la ligne.

Palette : recherche floue (`nucleo`) parmi toutes les commandes, avec leur description et leur
raccourci ; les commandes récemment utilisées (ligne de commande ou palette) passent en tête.
Flèches haut et bas pour choisir, Entrée ou clic pour exécuter, Échap pour fermer. Une commande
qui attend des arguments (`file open <chemin>`) ouvre la ligne de commande, préremplie.

Ouverture rapide : recherche floue sur les chemins des fichiers du projet (le dossier ouvert avec
`cupride <dossier>`, sinon le dossier courant), les documents déjà ouverts en tête. Les fichiers
ignorés par `.gitignore` et `.ignore`, et les fichiers cachés, sont exclus. L'indexation se fait
en arrière-plan dès l'ouverture de la fenêtre, puis à chaque ouverture rapide (au plus toutes les
10 secondes) : la liste s'allonge au fil de l'indexation, l'interface n'attend jamais.

## `notifications` — notifications

| Commande | Description |
|---|---|
| `notifications list` | Affiche l'historique (les 200 dernières), de la plus récente à la plus ancienne, avec leur gravité et leur âge. |
| `notifications clear` | Vide l'historique. |

Le résultat d'une commande lancée par un raccourci s'affiche en notification (information), une
erreur aussi (erreur), comme les avertissements de configuration et de fermeture.

## `keys` — raccourcis

| Commande | Description |
|---|---|
| `keys list [filtre]` | Affiche les raccourcis actifs, triés par commande ; `*` marque ceux de la configuration. Avec un filtre, seulement ceux dont la commande ou les touches le contiennent. |
| `keys describe <touches>` | Indique la commande exécutée par une combinaison (`mod+s`) ou une séquence (`"ctrl+k ctrl+w"`). |

## `update` — nouvelles versions

| Commande | Description |
|---|---|
| `update check` | Vérifie tout de suite si une nouvelle version de CuprIDE est publiée, et dit comment mettre à jour (voir [`[updates]`](configuration.md#updates)). |

## `profile` — profils

Voir [Profils](configuration.md#profils).

| Commande | Description |
|---|---|
| `profile list` | Liste les profils ; `>` marque le profil actif (`aucun` : configuration de l'utilisateur seule). |
| `profile create <nom>` | Crée le profil (`profiles/<nom>/config.toml`) et ouvre son fichier de configuration. |
| `profile switch <nom>` | Active le profil, aussitôt et pour les sessions suivantes : sa configuration, ses paquets actifs et ses layouts nommés ; `aucun` désactive le profil. |

## `theme` — thèmes

| Commande | Description |
|---|---|
| `theme set <nom>` | Change de thème pour la session (`[view] theme` dans la configuration pour le garder). Un nom inconnu est refusé, avec le nom le plus proche. |
| `theme preview <nom>` | Essaie un thème sans le choisir : `theme set` le garde, `theme cancel` revient au thème d'avant le premier aperçu. |
| `theme cancel` | Termine l'aperçu : rétablit le thème d'avant. |
| `theme list` | Liste les thèmes disponibles ; `>` marque le thème en cours. |

## `window` — fenêtres

Toutes les fenêtres partagent les mêmes documents ; chacune a son propre layout (zones, onglets).
Les fenêtres sont numérotées à partir de 1, dans l'ordre de leur ouverture ; un numéro ne sert
qu'une fois par session. La ligne de commande, la palette et les notifications s'affichent dans
la fenêtre qui a le focus.

Un document n'existe qu'une fois en mémoire : une modification apparaît aussitôt dans toutes les
fenêtres qui l'affichent, et annuler ou rétablir agit sur ce document où qu'il soit affiché.
Chaque fenêtre garde ses propres curseurs et son défilement, et sa barre d'état décrit son propre
panneau actif. Seules les fenêtres qui affichent ce qui a changé sont redessinées.

| Commande | Description |
|---|---|
| `window new [--monitor N]` | Ouvre une nouvelle fenêtre, avec un document vide (`mod+shift+n`) ; avec `--monitor`, centrée sur l'écran `N`. |
| `window move --monitor N [fenêtre]` | Déplace la fenêtre active (ou la fenêtre donnée) sur l'écran `N` : centrée, réduite à 90 % de l'écran au plus pour y tenir, sortie du plein écran. |
| `window list-monitors` | Liste les écrans : numéro, nom, résolution (pixels physiques), échelle ; l'écran principal est signalé. |
| `window close [N] [--force]` | Ferme la fenêtre active, ou la fenêtre `N` (`mod+shift+w`). Ses documents qui ne sont affichés dans aucune autre fenêtre sont fermés : s'ils ont des modifications non enregistrées, la commande échoue, sauf avec `--force`. Fermer la dernière fenêtre quitte CuprIDE (option `[window] quit_on_last_close`). |
| `window focus <N>` | Donne le focus à la fenêtre `N`. |
| `window list` | Liste les fenêtres : numéro, document actif, nombre de panneaux ; `>` marque la fenêtre active. |

**Numérotation des écrans** : à partir de 1, de gauche à droite, puis de haut en bas, d'après la
position du coin haut gauche de chaque écran sur le bureau. Un même agencement d'écrans donne
toujours les mêmes numéros, quel que soit l'ordre dans lequel l'OS les énumère ; brancher un
écran à gauche décale les numéros des écrans à sa droite. La liste est relue au plus une fois par
seconde.

Le bouton de fermeture d'une fenêtre fait comme `window close` ; avec des modifications non
enregistrées, il faut fermer une seconde fois pour confirmer.

## `split` — diviser l'espace

Chaque commande divise la zone active en deux : le document actif s'ouvre aussi dans la nouvelle
zone, qui prend le focus. C'est le même document en mémoire, avec ses propres curseurs et son
propre défilement dans chaque zone. Sans document, la nouvelle zone reçoit un document vide.

| Commande | Description |
|---|---|
| `split right` | Nouvelle zone à droite de la zone active (`mod+\`). |
| `split down` | Nouvelle zone sous la zone active (`mod+k mod+\`). |
| `split left` | Nouvelle zone à gauche de la zone active. |
| `split up` | Nouvelle zone au-dessus de la zone active. |

Une zone est divisée dans le sens de son split quand elle en a déjà un : trois `split right` de
suite donnent quatre colonnes, pas des splits imbriqués.

## `tab` — onglets

Chaque zone est un groupe d'onglets ; ces commandes agissent sur la zone active. Le titre d'un
onglet est le nom de son document, suivi de ● s'il a des modifications non enregistrées. Un clic
affiche l'onglet, un clic du milieu le ferme (comme `panel close`).

| Commande | Description |
|---|---|
| `tab next` | Affiche l'onglet suivant ; après le dernier, le premier (`ctrl+tab`, `ctrl+pagedown`). |
| `tab previous` | Affiche l'onglet précédent (`ctrl+shift+tab`, `ctrl+pageup`). |
| `tab move-left` | Déplace l'onglet actif d'un rang vers la gauche (`ctrl+shift+pageup`). |
| `tab move-right` | Déplace l'onglet actif d'un rang vers la droite (`ctrl+shift+pagedown`). |
| `tab keep` | Garde l'onglet d'aperçu actif (aussi : double clic sur l'onglet, ou modifier le document). |

**Onglet d'aperçu** (option `[tabs] preview`, désactivée par défaut) : un fichier ouvert depuis
l'ouverture rapide (ou `file open --preview`) remplace l'onglet d'aperçu de la zone au lieu d'en
ajouter un. Son titre est en italique et en gris. Le document qu'il affichait est fermé s'il
n'est affiché nulle part ailleurs.

## `panel` — panneaux

Un panneau a un type : `editor` (un document), `explorer` (fichiers du projet), ou un type fourni
par un plugin.

| Commande | Description |
|---|---|
| `panel open <type> [--split <direction>]` | Ouvre un panneau du type indiqué : en onglet dans la zone active, ou dans une nouvelle zone du côté `left`, `right`, `up` ou `down`. `editor` ouvre le document actif. Un type inconnu est refusé, avec le nom le plus proche. |
| `panel close [--force]` | Ferme le panneau actif (`mod+w`) ; sa zone disparaît si elle est vide, et sa place revient aux zones voisines. Son document est fermé s'il n'est plus affiché ailleurs : s'il a des modifications non enregistrées, la commande échoue, sauf avec `--force`. |
| `panel focus <direction>` | Donne le focus à la zone voisine : `left`, `right`, `up` ou `down` (`mod+k` puis `mod+←`, `mod+→`, `mod+↑`, `mod+↓`). Parmi les zones de ce côté, celle qui touche et recouvre le plus la zone active. |
| `panel move <direction> [--split]` | Déplace le panneau actif (avec son document, ses curseurs et son défilement) dans la zone voisine de ce côté, en onglet ; s'il n'y en a pas, ou avec `--split`, dans une nouvelle zone de ce côté de la zone active. Une zone vidée disparaît. Raccourcis : `mod+k` puis `alt+←`, `→`, `↑`, `↓`. |
| `panel detach` | Détache le panneau actif dans une nouvelle fenêtre, qui reçoit le focus (comme en glissant son onglet hors de la fenêtre). Refusé pour le seul panneau d'une fenêtre. |
| `panel move --window N` | Envoie le panneau actif dans la fenêtre `N` (voir `window list`), en onglet à côté de son panneau actif, par exemple pour le mettre sur un autre écran. Il garde son document, ses curseurs et son défilement, et le focus le suit. |
| `panel resize <sens>` | Agrandit ou réduit la zone active de 5 % de la fenêtre : `wider`, `narrower` (largeur), `taller`, `shorter` (hauteur). La place est prise à la zone voisine (la suivante, ou la précédente pour la dernière) ; chaque zone garde une taille minimale (sa barre d'onglets et trois lignes). Raccourcis : `mod+k` puis `mod+shift+→`, `←`, `↓`, `↑`. |
| `panel list` | Liste les panneaux, zone par zone : `>` marque le panneau actif. |

Le panneau actif se reconnaît à son onglet, souligné en haut de la couleur d'accent ; les titres
des autres zones sont en gris. Un clic dans une zone lui donne le focus. Les séparations entre
les zones se glissent à la souris (le pointeur change au-dessus), dans la limite de la taille
minimale des zones.

Un onglet se déplace aussi par **glisser-déposer** : lâché sur une barre d'onglets ou au centre
d'une zone, il y devient un onglet ; lâché près d'un bord d'une zone (le quart le plus proche), il
crée une nouvelle zone de ce côté. Pendant le glisser, la place qu'il prendrait est surlignée.
Lâché **hors de la fenêtre**, il devient une nouvelle fenêtre sous le pointeur (à envoyer sur un
autre écran), ou, lâché sur une autre fenêtre de CuprIDE, il rejoint son layout à l'endroit visé.
Sous Wayland, toujours une nouvelle fenêtre, placée par le compositeur (voir
[configuration](configuration.md#wayland)).

Exemples :

```
panel open explorer --split left
panel open editor --split down
```

## `explorer` — explorateur de fichiers

L'explorateur affiche l'arborescence du projet (le dossier ouvert avec `cupride <dossier>`, sinon
le dossier courant). Chaque dossier n'est lu qu'au moment où on le déplie, et l'arborescence se met
à jour d'elle-même quand le disque change (dossiers affichés surveillés avec `notify`). Les fichiers
ignorés par `.gitignore` et `.ignore` sont en gris, ou masqués (option `[explorer] ignored`) ; le
dossier `.git` n'est jamais affiché.

| Commande | Description |
|---|---|
| `explorer show` | Affiche l'explorateur et lui donne le focus ; s'il n'est pas ouvert, il s'ouvre à gauche, sur une colonne étroite (`mod+shift+e`). |
| `explorer reveal` | Montre le document actif dans l'explorateur : dossiers parents dépliés, fichier sélectionné. |
| `explorer new-file <chemin>` | Crée un fichier vide (jamais par-dessus un fichier existant) et l'ouvre. |
| `explorer new-folder <chemin>` | Crée un dossier. |
| `explorer rename <source> <cible>` | Renomme un fichier ou un dossier, jamais par-dessus un fichier existant ; les documents ouverts suivent leur fichier. |
| `explorer move <source> <cible>` | Déplace un fichier ou un dossier ; une cible qui est un dossier existant le reçoit. Les documents ouverts suivent. |
| `explorer delete <chemin>` | Met un fichier ou un dossier à la corbeille de l'OS. Les documents de ces fichiers sont fermés, sauf ceux qui ont des modifications non enregistrées. |

Un chemin relatif part du dossier du projet. Dans l'explorateur, tout se fait au clavier :

| Touche | Effet |
|---|---|
| `↑`, `↓`, `Page préc.`, `Page suiv.`, `Début`, `Fin` | Déplace la sélection. |
| `→` | Déplie le dossier, ou descend sur son premier enfant. |
| `←` | Replie le dossier, ou remonte sur le dossier parent. |
| `Entrée` | Ouvre le fichier, ou plie et déplie le dossier. |
| `Espace` | Ouvre le fichier dans l'onglet d'aperçu (option `[tabs] preview`). |
| `F2` | `explorer rename`, prérempli dans la ligne de commande. |
| `Suppr` (`Cmd+Retour arrière` sous macOS) | `explorer delete`, prérempli : Entrée confirme. |
| `n`, `Maj+N` | `explorer new-file` ou `new-folder`, dans le dossier sélectionné. |
| `m` | `explorer move`, prérempli. |

Les autres raccourcis (`mod+p`, `mod+shift+p`…) restent actifs. À la souris : un clic plie ou
déplie un dossier, et ouvre un fichier en aperçu ; un double clic l'ouvre dans un onglet gardé.

## `terminal` — terminal intégré

Un terminal est un panneau : `terminal new` (ou `panel open terminal`) l'ouvre dans une zone en
bas de la fenêtre, puis les suivants en onglets à côté. Le shell est celui de l'utilisateur (option
`[terminal] shell`), lancé dans le dossier du projet. Son titre (donné par le programme, sinon le
nom du shell) s'affiche dans l'onglet ; fermer l'onglet arrête le processus. Un processus terminé
le signale dans le terminal, et Entrée le relance.

Le terminal reçoit toutes les touches (Ctrl+C, Échap, flèches, touches de fonction…), sauf les
raccourcis de l'IDE : ceux avec Cmd sous macOS, avec Ctrl+Maj sous Windows et Linux, et le
changement d'onglet (Ctrl+Tab, Ctrl+Page précédente/suivante). Maj+Page précédente/suivante et
Maj+Début/Fin parcourent l'historique, comme la molette. La souris sélectionne (double clic : un
mot, triple clic : une ligne, Alt : un rectangle), sauf pour les programmes qui la demandent (vim,
htop…), qui la reçoivent ; Maj force alors la sélection.

Cmd+clic (macOS) ou Ctrl+clic (Windows, Linux) suit un lien de la sortie : une adresse `http`,
`https` ou `file` s'ouvre dans le navigateur par défaut, un chemin suivi d'une ligne
(`src/main.rs:3:18`, `main.c:4`, `a.cpp(12,5)`) s'ouvre dans l'éditeur à cette ligne et cette
colonne. Un chemin relatif part du dossier du terminal ; un fichier qui n'existe pas n'est pas
ouvert.

| Commande | Description |
|---|---|
| `terminal new [--split <direction>]` | Ouvre un terminal : en onglet à côté des autres, sinon dans une zone en bas ; avec `--split`, dans une nouvelle zone de ce côté (`Ctrl+\``). |
| `terminal copy` | Copie la sélection (`Cmd+C` sous macOS, `Ctrl+Maj+C` ailleurs). |
| `terminal paste` | Colle le presse-papiers, entouré de marqueurs si le programme le demande (`Cmd+V`, `Ctrl+Maj+V`). |
| `terminal find [texte]` | Cherche dans la sortie et l'historique, en remontant depuis le curseur ; sans texte, ouvre la ligne de commande pour le saisir (`Cmd+F`, `Ctrl+Maj+F`). Casse ignorée pour un texte en minuscules. |
| `terminal find-previous` | Occurrence précédente, plus haut. |
| `terminal find-next` | Occurrence suivante, plus bas. |
| `terminal clear` | Efface l'écran et l'historique (`Cmd+K` sous macOS). |
| `ui open-url <adresse>` | Ouvre une adresse `http`, `https` ou `file` dans le navigateur par défaut ; les autres sont refusées. |
| `terminal restart` | Arrête le processus et relance le shell, en gardant l'historique. |

## `task` — tâches du projet

Les tâches sont décrites dans `.cupride/tasks.toml`, à la racine du projet :

```toml
[[task]]
name = "build"
command = "cargo build"

[[task]]
name = "test"
command = "cargo test"
cwd = "crates/core"          # relatif au projet
matchers = ["rust"]          # formats d'erreurs ; par défaut, tous les formats intégrés
env = { RUST_BACKTRACE = "1" }

[[matcher]]                  # format de l'utilisateur
name = "lint"
pattern = '^(?P<file>[^:]+):(?P<line>\d+): (?P<message>.*)$'
```

La commande est lancée par le shell du système (`sh -c`, `cmd /C` sous Windows) dans un terminal
au nom de la tâche ; relancer la tâche réutilise ce terminal. À la fin, les erreurs de la sortie
sont reconnues et listées dans le panneau des problèmes (Entrée ou double clic : ouvrir à la
bonne ligne). Formats intégrés : `rust` (rustc, cargo), `gcc` (gcc, clang, go, tsc… :
`fichier:ligne:colonne: error: message`) et `python` (traces). Un format de l'utilisateur est une
expression régulière avec les groupes `file` et `line`, et facultativement `column`, `message` et
`severity`.

| Commande | Description |
|---|---|
| `task list` | Tâches du projet et leur commande. |
| `task run <nom>` | Lance la tâche dans un terminal. |
| `task rerun` | Relance la dernière tâche lancée (`Ctrl+Maj+B`, `Cmd+Maj+B` sous macOS). |
| `ui problems` | Panneau des erreurs reconnues dans la sortie de la dernière tâche terminée. |

## `plugin` — plugins

Les plugins installés (dossier `plugins/` des données, et `[plugins] paths`) sont chargés à leur
premier déclencheur ; leurs commandes, préfixées par leur nom (`bonjour dire`), sont dans la
palette dès le lancement. Voir [l'API des plugins](plugins.md).

| Commande | Description |
|---|---|
| `plugin list` | Plugins installés : version, état (pas encore chargé, actif, désactivé et pourquoi), temps de chargement, mémoire. |
| `plugin permissions <nom>` | Permissions déclarées par le plugin, et celles accordées. |
| `plugin grant <nom>` | Accorde au plugin toutes les permissions de son manifeste. |
| `plugin revoke <nom> <permission>` | Retire une permission (`clipboard`, `commands`, `documents.write`, `files:<portée>`…) ; effet immédiat. |
| `plugin disable <nom>` | Désactive le plugin : il est déchargé, et le reste aux lancements suivants (`plugins/state.toml` des données). |
| `plugin enable <nom>` | Le réactive : il sera chargé à son prochain déclencheur, y compris aux lancements suivants. |
| `plugin reload <nom>` | Relit le manifeste et le composant du plugin (développement). |

## `pkg` — paquets

Plugins, langages, thèmes et jeux de raccourcis s'installent par paquets, depuis le registre
(`[packages] registry`) ; voir [le format et le registre](packages.md). Les opérations se font en
arrière-plan : l'IDE reste utilisable, et le résultat s'affiche en notification. Les paquets
installés sont branchés aussitôt (commandes d'un plugin, thème, raccourcis).

| Commande | Description |
|---|---|
| `pkg install <paquet…> [--yes]` | Installe des paquets (`java`, `java@^0.3`, `java@1.2.0`) et leurs dépendances. Les permissions demandées par un plugin sont affichées ; `--yes` les accepte et installe. |
| `pkg update [paquet…] [--yes]` | Met à jour l'index, puis les paquets indiqués (tous sans nom) vers leurs versions compatibles les plus récentes. |
| `pkg remove <paquet>` | Désinstalle un paquet, s'il n'est nécessaire à aucun autre, et les dépendances installées pour lui seul. |
| `pkg rollback <paquet>` | Revient à la version précédente, gardée sur le disque. |
| `pkg search [texte]` | Cherche dans le registre (nom, description, catégorie, mots-clés). |
| `pkg list` | Paquets installés, et les mises à jour disponibles. |
| `pkg info <paquet>` | Fiche : description, type, catégorie, licence, auteurs, dépendances, permissions, versions, version installée. |
| `pkg suggest` | Paquets de langage suggérés pour les fichiers du projet ouvert (rien n'est installé). |
| `pkg publish [dossier] [--key-id <id>] [--archives <adresse>]` | Prépare la publication d'un paquet (le projet ouvert par défaut) : vérification, empaquetage, signature, entrée d'index. Voir [packages.md](packages.md#publier-un-paquet). |

## `layout` — layouts nommés

Un layout nommé garde une disposition complète — zones et proportions, onglets, fichiers,
curseurs, défilement — pour basculer en une commande entre écriture, débogage et revue. Les
layouts sont enregistrés en JSON dans le dossier de données de l'OS, par projet
(`layouts/<projet>/<nom>.json`).

| Commande | Description |
|---|---|
| `layout save <nom>` | Enregistre la disposition actuelle sous ce nom (remplace un layout du même nom). Nom : lettres, chiffres, espaces, `-` et `_`. Les documents sans fichier n'y sont pas gardés. |
| `layout load <nom> [--force]` | Remplace la disposition actuelle par le layout. Les documents qu'il n'affiche pas sont fermés ; un document modifié ne l'est **jamais** sans confirmation : la commande échoue en le nommant, sauf avec `--force`, qui abandonne ses modifications. Un fichier supprimé depuis : son panneau est fermé, avec une notification. |
| `layout list` | Liste les layouts enregistrés pour ce projet. |
| `layout delete <nom>` | Supprime un layout enregistré. |

Exemples :

```
layout save "revue de code"
layout load écriture
```

## `debug` — débogage

Le débogage passe par un adaptateur DAP (Debug Adapter Protocol), qui sait déboguer un langage :
`lldb-dap` (C, C++, Rust), `debugpy` (Python), `dlv` (Go), `netcoredbg` (C#)… Les configurations
du projet sont dans `.cupride/debug.toml` ; voir [le débogage](debug.md).

| Commande | Description |
|---|---|
| `debug start [nom]` | Lance la configuration `nom` du projet (la première sans nom). |
| `debug attach <pid> [--adapter <programme>]` | Se rattache au processus `pid`, avec l'adaptateur du langage du fichier actif ou celui indiqué. |
| `debug stop` (`Maj+F5`) | Termine la session : le programme lancé est arrêté ; celui auquel on s'est rattaché continue. |
| `debug continue` (`F5`) | Continue jusqu'au prochain arrêt ; sans session, lance la première configuration. |
| `debug pause` (`F6`) | Met le programme en pause. |
| `debug next` (`F10`) | Ligne suivante, sans entrer dans les appels. |
| `debug step-in` (`F11`) | Entre dans l'appel de la ligne. |
| `debug step-out` (`Maj+F11`) | Sort de la fonction en cours. |
| `debug restart` (`Mod+Maj+F5`) | Relance la session : par l'adaptateur s'il sait le faire, sinon arrêt puis relance de la configuration ; sans session, relance la dernière. |
| `debug eval <expression…>` | Évalue l'expression dans le cadre choisi ; le résultat va à la console de débogage. |
| `debug watch <expression…>` | Surveille l'expression : réévaluée à chaque arrêt (panneau Surveillance). |
| `debug unwatch <n>` | Ne surveille plus l'expression n° `n` (à partir de 1). |
| `debug frame <n>` | Choisit le cadre `n` de la pile (0 : en haut) : ses variables, sa ligne. |
| `debug panels` | Affiche les panneaux : variables, surveillance, pile (à côté de l'explorateur), console (en bas). |
| `debug clear` | Vide la console de débogage. |
| `debug list` | Configurations du projet. |
| `debug init` | Crée `.cupride/debug.toml` (modèle commenté) s'il n'existe pas, et l'ouvre. |

## `breakpoint` — points d'arrêt

Les commandes visent la ligne du curseur du fichier actif, ou `--line N` (à partir de 1). Un clic
dans la colonne des marqueurs de la gouttière (hors marqueur de pli) ou `F9` pose ou retire un
point d'arrêt.

| Commande | Description |
|---|---|
| `breakpoint toggle [--line N]` | Pose un point d'arrêt, ou retire celui qui est là. |
| `breakpoint condition [--line N] [expression…]` | Ne s'arrête que si l'expression est vraie (`x > 3`) ; sans expression, la condition est retirée. |
| `breakpoint hit [--line N] [compte]` | Ne s'arrête qu'au passage indiqué (`3`, `>= 10`… selon l'adaptateur). |
| `breakpoint log [--line N] [message…]` | Point de journalisation : écrit le message dans la console, `{expression}` remplacée, sans arrêter. |
| `breakpoint disable [--line N]`, `breakpoint enable [--line N]` | Désactive le point d'arrêt sans le retirer, ou le réactive. |
| `breakpoint clear [--all]` | Retire les points d'arrêt du fichier actif, ou de tous. |
| `breakpoint list` | Tous les points d'arrêt, avec leur état pendant une session (✓ posé, ou la raison du refus). |
