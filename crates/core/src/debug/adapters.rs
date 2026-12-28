//! Adaptateurs de débogage : celui d'une configuration (`adapter`), sinon celui du langage,
//! donné par son paquet ou intégré.

use serde_json::{Value, json};

/// Comment lancer un adaptateur.
#[derive(Debug, Clone, PartialEq)]
pub struct AdapterSpec {
    /// Identifiant annoncé à l'adaptateur (`adapterID`).
    pub id: String,
    /// Programme.
    pub command: String,
    /// Arguments ; `${port}` : l'adaptateur écoute en TCP sur ce port, choisi libre.
    pub args: Vec<String>,
    /// Comment l'installer, s'il est introuvable.
    pub install: Option<String>,
    /// Arguments de lancement par défaut, propres à l'adaptateur.
    pub defaults: Value,
}

impl AdapterSpec {
    /// Adaptateur donné par son programme ; l'identifiant est son nom.
    pub fn program(command: &str, args: Vec<String>) -> Self {
        let stem = std::path::Path::new(command)
            .file_stem()
            .map_or_else(|| command.to_owned(), |s| s.to_string_lossy().into_owned());
        // Identifiants attendus par les adaptateurs connus.
        let id = if args.iter().any(|a| a == "debugpy.adapter") {
            "debugpy".to_owned()
        } else if stem == "dlv" {
            "go".to_owned()
        } else {
            stem
        };
        let defaults = defaults_for(&id);
        Self {
            id,
            command: command.to_owned(),
            args,
            install: None,
            defaults,
        }
    }

    /// L'adaptateur écoute en TCP (un argument contient `${port}`).
    pub fn uses_port(&self) -> bool {
        self.args.iter().any(|a| a.contains("${port}"))
    }
}

/// Arguments de lancement par défaut d'adaptateurs connus.
fn defaults_for(id: &str) -> Value {
    if id == "debugpy" {
        // La sortie du programme dans la console de débogage, pas dans un terminal.
        json!({ "console": "internalConsole", "justMyCode": true })
    } else {
        Value::Null
    }
}

/// Adaptateurs intégrés : (langages, programme, arguments, installation).
const BUILTIN: [(&[&str], &str, &[&str], &str); 4] = [
    (
        &["C", "C++", "Rust", "Swift", "Zig"],
        "lldb-dap",
        &[],
        "LLVM (lldb-dap) : https://lldb.llvm.org ; macOS : xcrun lldb-dap",
    ),
    (
        &["Python"],
        "python3",
        &["-m", "debugpy.adapter"],
        "python3 -m pip install debugpy",
    ),
    (
        &["Go"],
        "dlv",
        &["dap", "--listen", "127.0.0.1:${port}"],
        "go install github.com/go-delve/delve/cmd/dlv@latest",
    ),
    (
        &["C#"],
        "netcoredbg",
        &["--interpreter=vscode"],
        "https://github.com/Samsung/netcoredbg",
    ),
];

/// Adaptateur du langage `language` : celui de son paquet, sinon l'intégré.
pub fn adapter_for(language: &str) -> Option<AdapterSpec> {
    if let Some((command, args, install)) =
        crate::language::package_language(language).and_then(|l| l.debugger)
    {
        let mut spec = AdapterSpec::program(&command, args);
        spec.install = install;
        return Some(spec);
    }
    let (_, command, args, install) = BUILTIN.iter().find(|(l, ..)| l.contains(&language))?;
    let mut spec = AdapterSpec::program(command, args.iter().map(|a| (*a).to_owned()).collect());
    spec.install = Some((*install).to_owned());
    Some(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptateurs() {
        let rust = adapter_for("Rust").unwrap();
        assert_eq!(
            (rust.id.as_str(), rust.command.as_str()),
            ("lldb-dap", "lldb-dap")
        );
        let python = adapter_for("Python").unwrap();
        assert_eq!(python.id, "debugpy");
        assert_eq!(python.defaults["console"], "internalConsole");
        let go = adapter_for("Go").unwrap();
        assert!(go.uses_port() && !rust.uses_port());
        assert!(adapter_for("Markdown").is_none());
        assert_eq!(
            AdapterSpec::program("/usr/bin/lldb-dap", vec![]).id,
            "lldb-dap"
        );
    }
}
