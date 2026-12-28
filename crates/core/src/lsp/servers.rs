//! Serveurs de langage connus : commande, identifiant de langage, fichiers qui marquent la
//! racine d'un projet, et comment installer le serveur.

use std::path::{Path, PathBuf};

use crate::config::Config;

/// De quoi lancer le serveur d'un langage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSpec {
    /// Langage (nom affiché : « Rust »).
    pub language: String,
    /// Identifiant LSP du langage (`rust`, `typescriptreact`…).
    pub language_id: String,
    /// Programme.
    pub command: String,
    /// Arguments.
    pub args: Vec<String>,
    /// Fichiers ou dossiers qui marquent la racine d'un projet du langage.
    pub root_markers: Vec<String>,
    /// Comment installer le serveur, pour le message quand il est introuvable.
    pub install: Option<String>,
}

/// (langage, identifiant LSP, commande et arguments, marqueurs de racine, installation)
type Known = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    &'static str,
);

const KNOWN: &[Known] = &[
    (
        "Rust",
        "rust",
        &["rust-analyzer"],
        &["Cargo.toml"],
        "rustup component add rust-analyzer",
    ),
    (
        "C",
        "c",
        &["clangd"],
        &["compile_commands.json", "compile_flags.txt", ".clangd"],
        "installez clangd (LLVM) : apt install clangd, brew install llvm, ou winget install LLVM.LLVM",
    ),
    (
        "C++",
        "cpp",
        &["clangd"],
        &["compile_commands.json", "compile_flags.txt", ".clangd"],
        "installez clangd (LLVM) : apt install clangd, brew install llvm, ou winget install LLVM.LLVM",
    ),
    (
        "Python",
        "python",
        &["pyright-langserver", "--stdio"],
        &["pyproject.toml", "setup.py", "requirements.txt"],
        "npm install -g pyright",
    ),
    (
        "JavaScript",
        "javascript",
        &["typescript-language-server", "--stdio"],
        &["package.json", "jsconfig.json"],
        "npm install -g typescript-language-server typescript",
    ),
    (
        "TypeScript",
        "typescript",
        &["typescript-language-server", "--stdio"],
        &["package.json", "tsconfig.json"],
        "npm install -g typescript-language-server typescript",
    ),
    (
        "TSX",
        "typescriptreact",
        &["typescript-language-server", "--stdio"],
        &["package.json", "tsconfig.json"],
        "npm install -g typescript-language-server typescript",
    ),
    (
        "JSX",
        "javascriptreact",
        &["typescript-language-server", "--stdio"],
        &["package.json", "jsconfig.json"],
        "npm install -g typescript-language-server typescript",
    ),
    (
        "Go",
        "go",
        &["gopls"],
        &["go.mod", "go.work"],
        "go install golang.org/x/tools/gopls@latest",
    ),
    (
        "Markdown",
        "markdown",
        &["marksman", "server"],
        &[".marksman.toml"],
        "téléchargez marksman (github.com/artempyanykh/marksman) ou brew install marksman",
    ),
    (
        "TOML",
        "toml",
        &["taplo", "lsp", "stdio"],
        &[],
        "cargo install taplo-cli --features lsp",
    ),
    (
        "JSON",
        "json",
        &["vscode-json-language-server", "--stdio"],
        &["package.json"],
        "npm install -g vscode-langservers-extracted",
    ),
    (
        "Shell",
        "shellscript",
        &["bash-language-server", "start"],
        &[],
        "npm install -g bash-language-server",
    ),
    (
        "Lua",
        "lua",
        &["lua-language-server"],
        &[".luarc.json"],
        "installez lua-language-server (github.com/LuaLS/lua-language-server)",
    ),
    (
        "Zig",
        "zig",
        &["zls"],
        &["build.zig"],
        "installez zls (github.com/zigtools/zls)",
    ),
];

/// Serveur du langage `language`, d'après la configuration (`[lsp]`, `[languages.<Nom>]`) et
/// les serveurs connus. `None` si aucun serveur n'est prévu ou s'il est désactivé.
pub fn spec_for(config: &Config, language: &str) -> Option<ServerSpec> {
    if !config.lsp.enabled {
        return None;
    }
    let specific = config.languages.get(language);
    if specific.and_then(|l| l.lsp) == Some(false) {
        return None;
    }
    let known = KNOWN.iter().find(|k| k.0 == language);
    // Serveur du paquet de langage, sous la configuration de l'utilisateur.
    let packaged = crate::language::package_language(language).and_then(|l| l.server);
    let (command, mut args) = match specific.and_then(|l| l.lsp_command.clone()) {
        Some(command) => (command, Vec::new()),
        None if packaged.is_some() => {
            let (command, args, _) = packaged.clone()?;
            (command, args)
        }
        None => {
            let (_, _, command, _, _) = known?;
            let (first, rest) = command.split_first()?;
            (
                (*first).to_owned(),
                rest.iter().map(|a| (*a).to_owned()).collect(),
            )
        }
    };
    if let Some(custom) = specific.and_then(|l| l.lsp_args.clone()) {
        args = custom;
    }
    Some(ServerSpec {
        language: language.to_owned(),
        language_id: known.map_or_else(|| language.to_lowercase(), |k| k.1.to_owned()),
        command,
        args,
        root_markers: known
            .map(|k| k.3.iter().map(|m| (*m).to_owned()).collect())
            .unwrap_or_default(),
        install: packaged
            .and_then(|p| p.2)
            .or_else(|| known.map(|k| k.4.to_owned())),
    })
}

/// Racine du projet d'un fichier `path`, pour le serveur `spec` : le projet ouvert s'il
/// contient le fichier, sinon le plus proche dossier parent qui contient un marqueur du
/// langage (ou `.git`), sinon le dossier du fichier.
pub fn root_for(spec: &ServerSpec, path: &Path, project: Option<&Path>) -> PathBuf {
    if let Some(project) = project
        && path.starts_with(project)
    {
        return project.to_owned();
    }
    let dir = path.parent().unwrap_or(path);
    dir.ancestors()
        .find(|ancestor| {
            spec.root_markers
                .iter()
                .map(String::as_str)
                .chain([".git"])
                .any(|marker| ancestor.join(marker).exists())
        })
        .unwrap_or(dir)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serveurs_connus_et_configuration() {
        let mut config = Config::default();
        let rust = spec_for(&config, "Rust").unwrap();
        assert_eq!(rust.command, "rust-analyzer");
        assert_eq!(rust.language_id, "rust");
        let tsx = spec_for(&config, "TSX").unwrap();
        assert_eq!(tsx.args, ["--stdio"]);
        assert!(spec_for(&config, "Texte").is_none());
        let c = config.languages.entry("C".to_owned()).or_default();
        c.lsp_args = Some(vec!["--background-index".to_owned()]);
        assert_eq!(spec_for(&config, "C").unwrap().args, ["--background-index"]);
        config.languages.entry("C".to_owned()).or_default().lsp = Some(false);
        assert!(spec_for(&config, "C").is_none());
        // Un serveur pour un langage inconnu de CuprIDE.
        let ocaml = config.languages.entry("OCaml".to_owned()).or_default();
        ocaml.lsp_command = Some("ocamllsp".to_owned());
        let spec = spec_for(&config, "OCaml").unwrap();
        assert_eq!(
            (spec.command.as_str(), spec.language_id.as_str()),
            ("ocamllsp", "ocaml")
        );
        config.lsp.enabled = false;
        assert!(spec_for(&config, "Rust").is_none());
    }

    #[test]
    fn racine_du_projet() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("crate");
        std::fs::create_dir_all(root.join("src/bin")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        let file = root.join("src/bin/outil.rs");
        let spec = spec_for(&Config::default(), "Rust").unwrap();
        assert_eq!(root_for(&spec, &file, None), root);
        assert_eq!(root_for(&spec, &file, Some(dir.path())), dir.path());
        let loose = dir.path().join("seul.rs");
        assert_eq!(root_for(&spec, &loose, None), dir.path());
    }
}
