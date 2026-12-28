//! Configurations de débogage du projet (`.cupride/debug.toml`) : quoi lancer, ou à quoi se
//! rattacher, avec quel adaptateur.
//!
//! ```toml
//! [[configuration]]
//! name = "Lancer"
//! language = "Rust"                  # adaptateur du langage (sinon celui du fichier actif)
//! program = "${project}/target/debug/demo"
//! args = ["--verbose"]
//! cwd = "${project}"
//! env = { RUST_LOG = "debug" }
//! stop_on_entry = false
//!
//! [[configuration]]
//! name = "Se rattacher"
//! request = "attach"
//! adapter = "lldb-dap"               # programme de l'adaptateur, à la place du langage
//! pid = 4242
//!
//! [configuration.arguments]          # arguments propres à l'adaptateur, tels quels
//! waitFor = true
//! ```
//!
//! Variables remplacées dans les textes : `${project}`, `${file}`, `${fileDirname}`,
//! `${fileBasenameNoExtension}`, `${home}`, `${env:NOM}`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cupride_dap::StartKind;
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Fichier des configurations de débogage, dans le projet.
pub const DEBUG_FILE: &str = ".cupride/debug.toml";

/// Modèle écrit par `debug init`.
pub const TEMPLATE: &str = r#"# Configurations de débogage de CuprIDE (debug start [nom]).
# Variables : ${project}, ${file}, ${fileDirname}, ${fileBasenameNoExtension}, ${home},
# ${env:NOM}.

[[configuration]]
name = "Lancer"
# Adaptateur du langage (paquet de langage installé, ou intégré : C, C++, Rust, Python, Go,
# C#) ; sans `language`, celui du fichier actif. Ou `adapter = "lldb-dap"`.
# language = "Rust"
program = "${project}/target/debug/programme"
args = []
cwd = "${project}"
# env = { RUST_LOG = "debug" }
# stop_on_entry = true

# [[configuration]]
# name = "Se rattacher"
# request = "attach"
# pid = 4242
#
# [configuration.arguments]   # propres à l'adaptateur, transmis tels quels
"#;

/// Lancer ou se rattacher.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Request {
    /// Lancer le programme.
    #[default]
    Launch,
    /// Se rattacher à un processus.
    Attach,
}

impl From<Request> for StartKind {
    fn from(request: Request) -> Self {
        match request {
            Request::Launch => Self::Launch,
            Request::Attach => Self::Attach,
        }
    }
}

/// Une configuration de débogage.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebugConfig {
    /// Nom (`debug start <nom>`).
    pub name: String,
    /// Lancer ou se rattacher.
    #[serde(default)]
    pub request: Request,
    /// Langage dont l'adaptateur est utilisé.
    #[serde(default)]
    pub language: Option<String>,
    /// Programme de l'adaptateur, à la place de celui du langage.
    #[serde(default)]
    pub adapter: Option<String>,
    /// Arguments du programme de l'adaptateur.
    #[serde(default)]
    pub adapter_args: Vec<String>,
    /// Programme à lancer.
    #[serde(default)]
    pub program: Option<String>,
    /// Ses arguments.
    #[serde(default)]
    pub args: Vec<String>,
    /// Son dossier de travail.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Ses variables d'environnement.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// S'arrêter dès l'entrée du programme.
    #[serde(default)]
    pub stop_on_entry: bool,
    /// Processus auquel se rattacher.
    #[serde(default)]
    pub pid: Option<u32>,
    /// Arguments propres à l'adaptateur, ajoutés tels quels.
    #[serde(default)]
    pub arguments: toml::Table,
}

/// Contenu de `.cupride/debug.toml`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebugFile {
    /// Configurations, dans l'ordre du fichier.
    #[serde(default, rename = "configuration")]
    pub configurations: Vec<DebugConfig>,
}

impl DebugFile {
    /// Lit le fichier du projet `root` ; sans fichier, aucune configuration.
    pub fn load(root: &Path) -> Result<Self, String> {
        let path = root.join(DEBUG_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{DEBUG_FILE} : {e}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{DEBUG_FILE} : {error}")),
        }
    }

    /// Lit le contenu d'un fichier de configurations.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: Self = toml::from_str(text).map_err(|e| e.message().to_owned())?;
        for (i, config) in file.configurations.iter().enumerate() {
            if config.name.trim().is_empty() {
                return Err(format!("configuration n° {} sans nom", i + 1));
            }
            if file.configurations[..i]
                .iter()
                .any(|c| c.name == config.name)
            {
                return Err(format!("deux configurations « {} »", config.name));
            }
            if config.request == Request::Launch
                && config.program.is_none()
                && !config.arguments.contains_key("program")
            {
                return Err(format!(
                    "{} : programme à lancer attendu (program)",
                    config.name
                ));
            }
        }
        Ok(file)
    }

    /// La configuration `name`, sinon la première.
    pub fn get(&self, name: Option<&str>) -> Option<&DebugConfig> {
        match name {
            Some(name) => self.configurations.iter().find(|c| c.name == name),
            None => self.configurations.first(),
        }
    }
}

/// Valeurs des variables `${…}`.
#[derive(Debug, Clone, Default)]
pub struct Variables {
    /// Dossier du projet.
    pub project: Option<PathBuf>,
    /// Fichier actif.
    pub file: Option<PathBuf>,
}

impl Variables {
    /// Remplace les variables de `text`.
    pub fn expand(&self, text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let Some(end) = after.find('}') else {
                out.push_str(&rest[start..]);
                return out;
            };
            let name = &after[..end];
            let path = |p: Option<&Path>| p.map(|p| p.to_string_lossy().into_owned());
            let value = match name {
                "project" | "workspaceFolder" => path(self.project.as_deref()),
                "file" => path(self.file.as_deref()),
                "fileDirname" => path(self.file.as_deref().and_then(Path::parent)),
                "fileBasenameNoExtension" => self
                    .file
                    .as_deref()
                    .and_then(Path::file_stem)
                    .map(|s| s.to_string_lossy().into_owned()),
                "home" => std::env::home_dir().map(|h| h.to_string_lossy().into_owned()),
                _ => name
                    .strip_prefix("env:")
                    .map(|var| std::env::var(var).unwrap_or_default()),
            };
            match value {
                Some(value) => out.push_str(&value),
                // Variable inconnue : laissée telle quelle (l'adaptateur peut la connaître).
                None => out.push_str(&rest[start..start + 3 + end]),
            }
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        out
    }
}

fn toml_to_json(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(s) => json!(s),
        toml::Value::Integer(i) => json!(i),
        toml::Value::Float(f) => json!(f),
        toml::Value::Boolean(b) => json!(b),
        toml::Value::Datetime(d) => json!(d.to_string()),
        toml::Value::Array(a) => Value::Array(a.iter().map(toml_to_json).collect()),
        toml::Value::Table(t) => Value::Object(
            t.iter()
                .map(|(k, v)| (k.clone(), toml_to_json(v)))
                .collect(),
        ),
    }
}

/// Remplace les variables dans les textes d'une valeur JSON.
fn expand_json(value: Value, vars: &Variables) -> Value {
    match value {
        Value::String(s) => Value::String(vars.expand(&s)),
        Value::Array(a) => Value::Array(a.into_iter().map(|v| expand_json(v, vars)).collect()),
        Value::Object(o) => Value::Object(
            o.into_iter()
                .map(|(k, v)| (k, expand_json(v, vars)))
                .collect(),
        ),
        other => other,
    }
}

impl DebugConfig {
    /// Arguments de `launch` ou `attach` : les champs communs, puis `defaults` (propres à
    /// l'adaptateur), puis `[arguments]`, qui l'emportent ; variables remplacées.
    pub fn start_arguments(&self, vars: &Variables, defaults: &Value) -> Value {
        let mut map = Map::new();
        map.insert("name".to_owned(), json!(self.name));
        if let Some(program) = &self.program {
            map.insert("program".to_owned(), json!(program));
        }
        if self.request == Request::Launch {
            map.insert("args".to_owned(), json!(self.args));
            if let Some(cwd) = self
                .cwd
                .as_deref()
                .or(vars.project.as_ref().map(|_| "${project}"))
            {
                map.insert("cwd".to_owned(), json!(cwd));
            }
            if !self.env.is_empty() {
                map.insert("env".to_owned(), json!(self.env));
            }
            map.insert("stopOnEntry".to_owned(), json!(self.stop_on_entry));
        }
        if let Some(pid) = self.pid {
            map.insert("pid".to_owned(), json!(pid));
            map.insert("processId".to_owned(), json!(pid));
        }
        if let Some(defaults) = defaults.as_object() {
            for (k, v) in defaults {
                map.insert(k.clone(), v.clone());
            }
        }
        for (k, v) in &self.arguments {
            map.insert(k.clone(), toml_to_json(v));
        }
        expand_json(Value::Object(map), vars)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lecture_et_arguments() {
        let file = DebugFile::parse(
            r#"
[[configuration]]
name = "Lancer"
language = "Rust"
program = "${project}/target/debug/demo"
args = ["${fileBasenameNoExtension}", "${inconnue}"]
env = { CLE = "${env:CUPRIDE_TEST_DEBUG}" }

[[configuration]]
name = "Rattacher"
request = "attach"
adapter = "lldb-dap"
pid = 42

[configuration.arguments]
waitFor = true
"#,
        )
        .unwrap();
        assert_eq!(file.configurations.len(), 2);
        assert_eq!(file.get(None).unwrap().name, "Lancer");
        assert_eq!(
            file.get(Some("Rattacher")).unwrap().request,
            Request::Attach
        );
        assert!(file.get(Some("autre")).is_none());
        let vars = Variables {
            project: Some(PathBuf::from("/p")),
            file: Some(PathBuf::from("/p/src/main.rs")),
        };
        // SAFETY : variable propre à ce test.
        unsafe { std::env::set_var("CUPRIDE_TEST_DEBUG", "valeur") };
        let launch =
            file.configurations[0].start_arguments(&vars, &json!({ "console": "interne" }));
        assert_eq!(launch["program"], "/p/target/debug/demo");
        assert_eq!(launch["args"], json!(["main", "${inconnue}"]));
        assert_eq!(launch["cwd"], "/p");
        assert_eq!(launch["env"]["CLE"], "valeur");
        assert_eq!(launch["console"], "interne");
        let attach = file.configurations[1].start_arguments(&vars, &Value::Null);
        assert_eq!(attach["pid"], 42);
        assert_eq!(attach["waitFor"], true);
        assert!(attach.get("args").is_none());

        assert!(
            DebugFile::parse("[[configuration]]\nname = \"a\"\n")
                .unwrap_err()
                .contains("program")
        );
        assert!(DebugFile::parse("[[configuration]]\nname = \"a\"\nprogram = \"x\"\n[[configuration]]\nname = \"a\"\nprogram = \"y\"\n").unwrap_err().contains("deux"));
        assert!(DebugFile::parse("[[configuration]]\nnom = \"a\"\n").is_err());
        assert!(DebugFile::parse(TEMPLATE).is_ok(), "le modèle est valide");
    }
}
