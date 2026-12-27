# Consignes pour les agents

Ce fichier s'adresse aux agents IA (et aux humains) qui travaillent sur CuprIDE.
Il complète [`CONTRIBUTING.md`](CONTRIBUTING.md), qui reste la référence pour l'outillage,
l'organisation du code, la gestion des erreurs et la journalisation.

## 1. Choisir l'issue à traiter : priorité d'abord

Les issues GitHub portent un label de priorité. **Toujours traiter les plus importantes en premier.**

| Ordre | Label | Sens |
|---|---|---|
| 1 | `priority:P0` | Critique : à faire avant tout le reste |
| 2 | `priority:P1` | Important |
| 3 | `priority:P2` | Souhaitable : seulement quand il ne reste plus de P0/P1 disponibles |

Règles de sélection :

1. Prendre la priorité la plus haute qui a encore des issues ouvertes et non commencées
   (sans le label `status:in-progress`).
2. À priorité égale, finir l'épic déjà entamée avant d'en ouvrir une nouvelle.
3. Dans une épic, respecter l'ordre des identifiants (`PKG-01` avant `PKG-02`…) : les
   `type:enabler` (prérequis techniques) passent avant les `type:story` qui en dépendent.
4. Ne jamais commencer une issue P2 pour « avancer vite » s'il reste une P0 ou P1 réalisable.
5. Si une issue prioritaire est bloquée par une autre, traiter d'abord celle qui bloque,
   même si sa priorité est plus basse, et le signaler.

Commandes utiles :

```sh
gh issue list --label priority:P0 --state open
gh issue list --label priority:P1 --state open
gh issue edit <numéro> --add-label status:in-progress   # au démarrage
```

## 2. Branches

```
main                    toujours fonctionnel sur les 3 OS, protégé (PR + CI verte)
└── dev                 branche d'intégration
    └── cust            une branche par épic, créée depuis dev
        ├── cust-01     une branche par issue, créée depuis la branche d'épic
        ├── cust-02
        └── …
```

- **Branche d'épic** : nom en minuscules, issu du préfixe des issues de l'épic
  (`cust` pour les issues `CUST-xx`, `pkg` pour `PKG-xx`, `dap`, `plug`, `term`, `git`,
  `qa`, `dist`…). Les épics déjà terminées gardent leur nom historique (`syntax`,
  `languages`, `editing`…).
- **Branche d'issue** : `<préfixe>-<numéro sur 2 chiffres>`, en minuscules, identique à
  l'identifiant de l'issue (`CUST-01` → `cust-01`, `DAP-03` → `dap-03`).
- Ne jamais committer directement sur `main` ni sur `dev`.

Cycle de vie :

```sh
git switch dev && git pull
git switch -c cust                 # si la branche d'épic n'existe pas encore
git switch -c cust-01 cust         # branche de l'issue depuis l'épic
# … travail, commits …
git switch cust && git merge --no-ff cust-01 -m "Merge CUST-01 : <titre de l'issue>"
# épic terminée :
git switch dev && git merge --no-ff cust -m "Merge cust : épic <n>, <nom de l'épic>"
# dev → main uniquement par pull request avec CI verte
```

## 3. Commits : Conventional Commits

Format :

```
<type>(<id-issue>): <description courte, en français, à l'impératif>

<corps facultatif : le pourquoi, pas le comment>

Closes #<numéro>
```

Types autorisés :

| Type | Usage |
|---|---|
| `feat` | Nouvelle fonctionnalité |
| `fix` | Correction de bug |
| `docs` | Documentation uniquement |
| `refactor` | Restructuration sans changement de comportement |
| `perf` | Amélioration des performances |
| `test` | Ajout ou correction de tests |
| `style` | Formatage, sans effet sur le code (rustfmt…) |
| `build` | Cargo, dépendances, Dockerfile |
| `ci` | Workflows GitHub Actions |
| `chore` | Maintenance diverse |

Exemples :

```
feat(cust-01): recharger la configuration à chaud

Closes #124
```

```
fix(lsp-04): ignorer les diagnostics d'un document fermé
```

```
docs(dist-01): ajouter les licences MIT et Apache-2.0

Closes #136
```

Règles :

- La portée est l'identifiant de l'issue en minuscules (`cust-01`), ou le nom d'une crate
  (`core`, `text`…) pour un changement hors issue.
- Première ligne : 72 caractères maximum, sans point final.
- Le commit qui termine l'issue contient `Closes #<numéro>` pour la fermer à l'arrivée sur `main`.
- Un changement cassant est signalé par `!` (`feat(plug-01)!: …`) et un pied
  `BREAKING CHANGE: …`.

## 4. Avant de pousser

Ces commandes doivent passer (ou `docker compose run --rm ci`) :

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

Une correction demandée par clippy dans la même issue se fait dans un commit
`fix(<id>): …` ou `style(<id>): …` séparé, sur la branche de l'issue.
