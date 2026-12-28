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
