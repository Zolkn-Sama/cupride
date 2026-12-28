//! Tâches du projet : commandes nommées (compiler, tester, lancer…) décrites dans
//! `.cupride/tasks.toml`, et erreurs reconnues dans leur sortie.
//!
//! ```toml
//! [[task]]
//! name = "build"
//! command = "cargo build"
//!
//! [[task]]
//! name = "test"
//! command = "cargo test"
//! cwd = "crates/core"        # relatif au projet
//! matchers = ["rust"]        # formats d'erreurs ; par défaut tous les formats intégrés
//! env = { RUST_BACKTRACE = "1" }
//!
//! [[matcher]]
//! name = "lint"
//! pattern = '^(?P<file>[^:]+):(?P<line>\d+): (?P<message>.*)$'
//! ```
//!
//! Formats intégrés : `rust` (rustc, cargo : `--> fichier:ligne:colonne` sous le message),
//! `gcc` (gcc, clang, go, tsc… : `fichier:ligne:colonne: error: message`) et `python`
//! (`File "fichier", line N`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::Deserialize;

use crate::diagnostics::{Location, LocationFile, LocationList, Severity};

/// Fichier des tâches, relatif à la racine du projet.
pub const TASKS_FILE: &str = ".cupride/tasks.toml";

/// Une tâche du projet.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// Nom, pour `task run <nom>`.
    pub name: String,
    /// Ligne de commande, lancée par le shell (`sh -c` ; `cmd /C` sous Windows).
    pub command: String,
    /// Dossier où la lancer, relatif au projet.
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// Formats d'erreurs reconnus dans la sortie ; vide : tous les formats intégrés.
    #[serde(default)]
    pub matchers: Vec<String>,
    /// Variables d'environnement ajoutées.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Format d'erreurs défini par l'utilisateur : une expression régulière avec les groupes
/// nommés `file`, `line`, et facultativement `column`, `message` et `severity`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatcherDef {
    /// Nom, cité par `matchers` d'une tâche.
    pub name: String,
    /// Expression régulière appliquée à chaque ligne de la sortie.
    pub pattern: String,
}

/// Contenu de `.cupride/tasks.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskFile {
    /// Tâches, dans l'ordre du fichier.
    #[serde(default, rename = "task")]
    pub tasks: Vec<Task>,
    /// Formats d'erreurs de l'utilisateur.
    #[serde(default, rename = "matcher")]
    pub matchers: Vec<MatcherDef>,
}

/// Formats d'erreurs intégrés.
pub const BUILTIN_MATCHERS: [&str; 3] = ["rust", "gcc", "python"];

impl TaskFile {
    /// Lit le fichier des tâches du projet `root`. Fichier absent : aucune tâche.
    pub fn load(root: &Path) -> Result<Self, String> {
        let path = root.join(TASKS_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{} : {e}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{} : {error}", path.display())),
        }
    }

    /// Analyse le contenu d'un fichier des tâches, et vérifie les formats d'erreurs cités.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: Self = toml::from_str(text).map_err(|e| e.message().trim().to_owned())?;
        for matcher in &file.matchers {
            Matcher::custom(matcher)?;
        }
        for task in &file.tasks {
            for name in &task.matchers {
                let known = BUILTIN_MATCHERS.contains(&name.as_str())
                    || file.matchers.iter().any(|m| &m.name == name);
                if !known {
                    return Err(format!(
                        "tâche « {} » : format d'erreurs inconnu « {name} » (intégrés : {})",
                        task.name,
                        BUILTIN_MATCHERS.join(", ")
                    ));
                }
            }
        }
        Ok(file)
    }

    /// Tâche nommée `name`.
    pub fn get(&self, name: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.name == name)
    }

    /// Formats d'erreurs de la tâche `task`.
    pub fn matchers_for(&self, task: &Task) -> Vec<Matcher> {
        let names: Vec<&str> = if task.matchers.is_empty() {
            BUILTIN_MATCHERS.to_vec()
        } else {
            task.matchers.iter().map(String::as_str).collect()
        };
        names
            .into_iter()
            .filter_map(|name| match name {
                "rust" => Some(Matcher::Rust),
                "gcc" => Some(Matcher::gcc()),
                "python" => Some(Matcher::Python),
                custom => self
                    .matchers
                    .iter()
                    .find(|m| m.name == custom)
                    .and_then(|m| Matcher::custom(m).ok()),
            })
            .collect()
    }
}

/// Erreur reconnue dans la sortie d'une tâche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Fichier (chemin absolu si la tâche a un dossier).
    pub path: PathBuf,
    /// Ligne, à partir de 1.
    pub line: usize,
    /// Colonne, à partir de 1.
    pub column: usize,
    /// Message.
    pub message: String,
    /// Gravité.
    pub severity: Severity,
}

/// Format d'erreurs.
#[derive(Debug, Clone)]
pub enum Matcher {
    /// rustc et cargo : message (`error[E0308]: …`), puis `--> fichier:ligne:colonne`.
    Rust,
    /// Une ligne par erreur, décrite par une expression régulière.
    Line(Regex),
    /// Traces de Python : `File "fichier", line N`, le message à la fin de la trace.
    Python,
}

impl Matcher {
    /// gcc, clang, go, tsc… : `fichier:ligne[:colonne]: [error|warning|note]: message`.
    fn gcc() -> Self {
        Self::Line(
            Regex::new(
                r"^(?P<file>[^\s:][^:]*?):(?P<line>\d+)(?::(?P<column>\d+))?:\s*(?:(?P<severity>fatal error|error|warning|note|info)\s*:\s*)?(?P<message>.+)$",
            )
            .expect("expression valide"),
        )
    }

    fn custom(def: &MatcherDef) -> Result<Self, String> {
        let regex = Regex::new(&def.pattern)
            .map_err(|e| format!("format d'erreurs « {} » invalide : {e}", def.name))?;
        let names: Vec<&str> = regex.capture_names().flatten().collect();
        for required in ["file", "line"] {
            if !names.contains(&required) {
                return Err(format!(
                    "format d'erreurs « {} » : groupe « (?P<{required}>…) » manquant",
                    def.name
                ));
            }
        }
        Ok(Self::Line(regex))
    }
}

/// Gravité d'après son nom dans la sortie.
fn severity(text: &str) -> Severity {
    let text = text.to_lowercase();
    if text.contains("warn") {
        Severity::Warning
    } else if text.contains("note") || text.contains("info") || text.contains("help") {
        Severity::Information
    } else {
        Severity::Error
    }
}

/// Erreurs reconnues dans `output` par `matchers` ; chemins relatifs résolus depuis `dir`.
/// Une erreur trouvée par plusieurs formats n'est gardée qu'une fois.
pub fn find_problems(output: &str, matchers: &[Matcher], dir: &Path) -> Vec<Problem> {
    let lines: Vec<&str> = output.lines().map(str::trim_end).collect();
    let mut problems: Vec<Problem> = Vec::new();
    let resolve = |file: &str| {
        let path = Path::new(file.trim());
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            dir.join(path)
        }
    };
    let mut push = |problem: Problem| {
        let duplicate = problems.iter().any(|p| {
            p.path == problem.path && p.line == problem.line && p.column == problem.column
        });
        if !duplicate {
            problems.push(problem);
        }
    };
    for matcher in matchers {
        match matcher {
            Matcher::Rust => {
                let mut message: Option<(Severity, String)> = None;
                for line in &lines {
                    let trimmed = line.trim_start();
                    if let Some(rest) = ["error", "warning"]
                        .iter()
                        .find(|k| trimmed.starts_with(*k))
                        .and_then(|_| trimmed.split_once(": "))
                        && !trimmed.starts_with("error: could not compile")
                        && !trimmed.starts_with("warning: build failed")
                    {
                        message = Some((severity(rest.0), rest.1.to_owned()));
                        continue;
                    }
                    let Some(location) = trimmed.strip_prefix("--> ") else {
                        continue;
                    };
                    let mut parts = location.rsplitn(3, ':');
                    let (Some(column), Some(line_number), Some(file)) =
                        (parts.next(), parts.next(), parts.next())
                    else {
                        continue;
                    };
                    let (Ok(line_number), Ok(column)) = (line_number.parse(), column.parse())
                    else {
                        continue;
                    };
                    let (severity, text) =
                        message.take().unwrap_or((Severity::Error, String::new()));
                    push(Problem {
                        path: resolve(file),
                        line: line_number,
                        column,
                        message: text,
                        severity,
                    });
                }
            }
            Matcher::Line(regex) => {
                for line in &lines {
                    let Some(captures) = regex.captures(line) else {
                        continue;
                    };
                    let (Some(file), Some(line_number)) = (
                        captures.name("file"),
                        captures
                            .name("line")
                            .and_then(|l| l.as_str().parse::<usize>().ok()),
                    ) else {
                        continue;
                    };
                    // Pas un fichier : une heure (12:30:45) ou une adresse (http://…).
                    if file.as_str().contains("://")
                        || file.as_str().chars().all(|c| c.is_ascii_digit())
                    {
                        continue;
                    }
                    let column = captures
                        .name("column")
                        .and_then(|c| c.as_str().parse().ok())
                        .unwrap_or(1);
                    push(Problem {
                        path: resolve(file.as_str()),
                        line: line_number,
                        column,
                        message: captures
                            .name("message")
                            .map(|m| m.as_str().trim().to_owned())
                            .unwrap_or_default(),
                        severity: captures
                            .name("severity")
                            .map_or(Severity::Error, |s| severity(s.as_str())),
                    });
                }
            }
            Matcher::Python => {
                let mut pending: Vec<(String, usize)> = Vec::new();
                for line in &lines {
                    let trimmed = line.trim_start();
                    if let Some(rest) = trimmed.strip_prefix("File \"")
                        && let Some((file, rest)) = rest.split_once('"')
                        && let Some(number) = rest.strip_prefix(", line ")
                    {
                        let number: String =
                            number.chars().take_while(char::is_ascii_digit).collect();
                        if let Ok(number) = number.parse() {
                            pending.push((file.to_owned(), number));
                        }
                        continue;
                    }
                    // Fin de la trace : « TypeError: … », sans indentation.
                    if !pending.is_empty()
                        && !line.starts_with(' ')
                        && !trimmed.starts_with("Traceback")
                        && trimmed.contains(':')
                    {
                        if let Some((file, number)) = pending.pop() {
                            push(Problem {
                                path: resolve(&file),
                                line: number,
                                column: 1,
                                message: trimmed.to_owned(),
                                severity: Severity::Error,
                            });
                        }
                        pending.clear();
                    }
                }
            }
        }
    }
    problems
}

/// Liste d'emplacements des problèmes, pour leur panneau.
pub fn problems_list(task: &str, problems: &[Problem], generation: u64) -> LocationList {
    let mut files: Vec<LocationFile> = Vec::new();
    for problem in problems {
        let location = Location {
            line: problem.line,
            column: problem.column,
            text: problem.message.clone(),
            severity: Some(problem.severity),
        };
        match files.iter_mut().find(|f| f.path == problem.path) {
            Some(file) => file.items.push(location),
            None => files.push(LocationFile {
                path: problem.path.clone(),
                items: vec![location],
            }),
        }
    }
    let errors = problems
        .iter()
        .filter(|p| p.severity == Severity::Error)
        .count();
    let warnings = problems
        .iter()
        .filter(|p| p.severity == Severity::Warning)
        .count();
    LocationList {
        title: format!("{task} : {errors} erreur(s), {warnings} avertissement(s)"),
        files,
        generation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
[[task]]
name = "build"
command = "cargo build"

[[task]]
name = "lint"
command = "./lint.sh"
cwd = "outils"
matchers = ["mien"]
env = { NIVEAU = "2" }

[[matcher]]
name = "mien"
pattern = '^LINT (?P<file>\S+) (?P<line>\d+) (?P<message>.*)$'
"#;

    #[test]
    fn fichier_des_taches() {
        let file = TaskFile::parse(FILE).unwrap();
        assert_eq!(file.tasks.len(), 2);
        let lint = file.get("lint").unwrap();
        assert_eq!(lint.cwd.as_deref(), Some(Path::new("outils")));
        assert_eq!(lint.env["NIVEAU"], "2");
        assert_eq!(file.matchers_for(lint).len(), 1);
        assert_eq!(file.matchers_for(file.get("build").unwrap()).len(), 3);
        assert!(file.get("absente").is_none());
    }

    #[test]
    fn fichier_invalide() {
        let unknown = "[[task]]\nname = \"a\"\ncommand = \"b\"\nmatchers = [\"aucun\"]\n";
        assert!(TaskFile::parse(unknown).unwrap_err().contains("aucun"));
        let missing = "[[matcher]]\nname = \"m\"\npattern = '(?P<file>x)'\n";
        assert!(TaskFile::parse(missing).unwrap_err().contains("line"));
        assert!(TaskFile::parse("[[task]]\nname = \"a\"\n").is_err());
        assert_eq!(
            TaskFile::load(Path::new("/dossier/inexistant")),
            Ok(TaskFile::default())
        );
    }

    #[test]
    fn erreurs_de_rust() {
        let output = "   Compiling demo v0.1.0\n\
error[E0308]: mismatched types\n  --> src/main.rs:3:18\n   |\n\
warning: unused variable: `x`\n --> src/lib.rs:10:9\n\
error: could not compile `demo`\n";
        let problems = find_problems(output, &[Matcher::Rust], Path::new("/projet"));
        assert_eq!(problems.len(), 2);
        assert_eq!(problems[0].path, Path::new("/projet/src/main.rs"));
        assert_eq!((problems[0].line, problems[0].column), (3, 18));
        assert_eq!(problems[0].message, "mismatched types");
        assert_eq!(problems[0].severity, Severity::Error);
        assert_eq!(problems[1].severity, Severity::Warning);
    }

    #[test]
    fn erreurs_de_gcc_et_heures_ignorees() {
        let output = "main.c:4:5: error: expected ';' before '}' token\n\
/abs/x.h:12: warning: unused\n12:30:45 démarrage\nhttp://exemple.org:80: rien\n";
        let problems = find_problems(output, &[Matcher::gcc()], Path::new("/p"));
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert_eq!(problems[0].path, Path::new("/p/main.c"));
        assert_eq!(problems[0].message, "expected ';' before '}' token");
        assert_eq!(problems[1].path, Path::new("/abs/x.h"));
        assert_eq!((problems[1].line, problems[1].column), (12, 1));
        assert_eq!(problems[1].severity, Severity::Warning);
    }

    #[test]
    fn traces_de_python() {
        let output = "Traceback (most recent call last):\n  File \"app.py\", line 7, in <module>\n    main()\n  File \"lib/x.py\", line 3, in main\n    1/0\nZeroDivisionError: division by zero\n";
        let problems = find_problems(output, &[Matcher::Python], Path::new("/p"));
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].path, Path::new("/p/lib/x.py"));
        assert_eq!(problems[0].line, 3);
        assert_eq!(problems[0].message, "ZeroDivisionError: division by zero");
    }

    #[test]
    fn format_de_l_utilisateur_et_liste() {
        let file = TaskFile::parse(FILE).unwrap();
        let matchers = file.matchers_for(file.get("lint").unwrap());
        let problems = find_problems(
            "LINT a.txt 4 ligne trop longue\nautre\nLINT a.txt 9 espace en fin\n",
            &matchers,
            Path::new("/p"),
        );
        assert_eq!(problems.len(), 2);
        let list = problems_list("lint", &problems, 1);
        assert_eq!(list.files.len(), 1);
        assert_eq!(list.files[0].items.len(), 2);
        assert_eq!(list.title, "lint : 2 erreur(s), 0 avertissement(s)");
    }
}
