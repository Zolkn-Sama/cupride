# Débogage

CuprIDE débogue n'importe quel langage qui a un **adaptateur DAP** (Debug Adapter Protocol) :
l'IDE lance l'adaptateur, dialogue avec lui sur son entrée et sa sortie standard (ou en TCP), et
l'adaptateur pilote le programme.

## Adaptateurs

L'adaptateur d'une session est, dans l'ordre :

1. `adapter` (et `adapter_args`) de la configuration ;
2. celui du langage de la configuration (`language`), sinon du fichier actif : celui de son
   paquet de langage (`dap` de `[language]`), sinon l'intégré.

| Langages | Adaptateur intégré | Installation |
|---|---|---|
| C, C++, Rust, Swift, Zig | `lldb-dap` | LLVM ; macOS : `xcrun lldb-dap` ou Homebrew `llvm` |
| Python | `python3 -m debugpy.adapter` | `python3 -m pip install debugpy` |
| Go | `dlv dap --listen 127.0.0.1:${port}` | `go install github.com/go-delve/delve/cmd/dlv@latest` |
| C# | `netcoredbg --interpreter=vscode` | <https://github.com/Samsung/netcoredbg> |

Un adaptateur introuvable est signalé, avec la façon de l'installer. Un argument qui contient
`${port}` fait écouter l'adaptateur en TCP : un port libre est choisi, et l'IDE s'y connecte dès
qu'il écoute.

## Configurations : `.cupride/debug.toml`

`debug init` crée ce fichier, commenté. Chaque `[[configuration]]` décrit une session :

```toml
[[configuration]]
name = "Lancer"
language = "Rust"                       # ou adapter = "lldb-dap"
program = "${project}/target/debug/demo"
args = ["--verbose"]
cwd = "${project}"                      # par défaut : le projet
env = { RUST_LOG = "debug" }
stop_on_entry = false

[[configuration]]
name = "Se rattacher"
request = "attach"
adapter = "lldb-dap"
pid = 4242

[configuration.arguments]               # propres à l'adaptateur, transmis tels quels
waitFor = true
```

| Clé | Rôle |
|---|---|
| `name` | Nom, pour `debug start <nom>` (unique). |
| `request` | `launch` (par défaut) : lancer `program` ; `attach` : se rattacher à un processus (`pid`). |
| `language` | Langage dont l'adaptateur est utilisé (sinon : celui du fichier actif). |
| `adapter`, `adapter_args` | Programme de l'adaptateur et ses arguments, à la place de celui du langage. |
| `program`, `args`, `cwd`, `env` | Programme à lancer, ses arguments, son dossier, ses variables d'environnement. |
| `stop_on_entry` | S'arrêter dès l'entrée du programme. |
| `pid` | Processus auquel se rattacher. |
| `[configuration.arguments]` | Arguments propres à l'adaptateur (`console`, `justMyCode` de debugpy…), ajoutés tels quels ; ils l'emportent. |

Variables remplacées dans les textes : `${project}`, `${file}` (fichier actif), `${fileDirname}`,
`${fileBasenameNoExtension}`, `${home}`, `${env:NOM}`.

Sans fichier, `debug attach <pid>` se rattache à un processus avec l'adaptateur du fichier actif.

## Session

Une session à la fois. Déroulé : l'adaptateur est initialisé, le programme lancé (ou le
rattachement fait), les points d'arrêt posés, puis le programme démarre. La sortie du programme
et de l'adaptateur va à la console de débogage ; une erreur de lancement (programme introuvable…)
est notifiée, et la session terminée. `debug stop` arrête le programme lancé ; un programme
auquel on s'est rattaché continue sans le débogueur.

## Points d'arrêt

Un point d'arrêt se pose par `F9`, par un clic dans la colonne des marqueurs de la gouttière
(à gauche des numéros ; sur une ligne repliable, ce clic replie : `F9` reste disponible), ou par
les commandes `breakpoint …`. Il peut avoir :

- une **condition** (`breakpoint condition x > 3`) : le programme ne s'arrête que si elle est
  vraie ;
- un **compteur** (`breakpoint hit 3`) : il ne s'arrête qu'à ce passage ;
- un **message** (`breakpoint log x vaut {x}`) : point de journalisation, qui écrit dans la
  console sans arrêter.

Dans la gouttière, une pastille rouge marque un point d'arrêt, orange s'il a une condition ou un
compteur, bleue pour un point de journalisation ; réduite et grisée, il est désactivé ou
l'adaptateur n'a pas pu le poser (pas de code à cette ligne : `breakpoint list` en donne la
raison). Les points d'arrêt suivent leurs lignes quand le fichier est modifié, sont donnés à
l'adaptateur à chaque changement (aussi pendant une session), et sont **gardés dans la session**
du projet : ils sont là au prochain lancement. Les layouts nommés ne les touchent pas.

## Contrôle de l'exécution

| Touche | Commande | Effet |
|---|---|---|
| `F5` | `debug continue` | Continue jusqu'au prochain arrêt ; sans session, lance la première configuration. |
| `F6` | `debug pause` | Met le programme en pause. |
| `F10` | `debug next` | Ligne suivante, sans entrer dans les appels. |
| `F11` | `debug step-in` | Entre dans l'appel. |
| `Maj+F11` | `debug step-out` | Sort de la fonction. |
| `Maj+F5` | `debug stop` | Termine la session. |
| `Mod+Maj+F5` | `debug restart` | Relance (par l'adaptateur s'il le sait, sinon arrêt puis relance). |

À chaque arrêt (point d'arrêt, pas, pause, exception), le fichier du cadre en haut de la pile
est **ouvert automatiquement**, le curseur placé sur la ligne, et la ligne **surlignée** sur toute
la largeur ; la console note la raison et l'endroit (`⏸ arrêt (breakpoint) — main.c:10 (main)`),
et une exception est aussi notifiée. Le surlignage disparaît quand le programme repart. Un cadre
appelant choisi dans la pile est surligné plus discrètement.

Les chemins sont comparés une fois les liens symboliques résolus. L'adaptateur, lui, compare les
points d'arrêt au chemin noté par le compilateur : un projet ouvert par un lien symbolique peut
avoir des points d'arrêt que l'adaptateur ne pose pas (`breakpoint list` le montre).

## Inspection

À la première session, les panneaux du débogueur s'ouvrent (`debug panels` les rouvre) :

- **Pile d'appels** : la raison de l'arrêt et le thread, puis les cadres (fonction, fichier,
  ligne) ; choisir un cadre (Entrée, double clic, ou `debug frame <n>`) montre ses variables et
  sa ligne.
- **Variables** : les portées du cadre choisi (locales, arguments…), dépliées sauf celles que
  l'adaptateur dit coûteuses (registres) ; une variable composée (structure, tableau, objet) se
  déplie d'un choix, et ses enfants sont demandés à l'adaptateur. Ce qui est déplié le reste
  d'un arrêt à l'autre.
- **Surveillance** : les expressions surveillées (`debug watch <expression>`, ou la dernière
  ligne du panneau), réévaluées à chaque arrêt et à chaque choix de cadre ; Suppr retire celle
  choisie. Elles sont gardées dans la session du projet.
- **Console de débogage** : sortie du programme (`stdout`, `stderr` en rouge) et de
  l'adaptateur, arrêts et fins de session, et **évaluation** : `debug eval <expression>` (ou la
  dernière ligne du panneau) écrit l'expression puis son résultat. La syntaxe est celle de
  l'adaptateur (`lldb` accepte aussi ses commandes).

**Au survol**, pendant une pause, la souris arrêtée sur une variable (ou un accès à un membre :
`self.items`, `p->x`) montre sa valeur dans l'infobulle, avec son type.
