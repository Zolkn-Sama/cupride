//! Langage d'un document, d'après l'extension ou le nom de son fichier, ou sa ligne `#!`.
//!
//! Le nom du langage sert à l'affichage (barre d'état), à la configuration propre au langage
//! (`[languages.<Nom>]`) et à choisir sa grammaire (`cupride-syntax`).

use std::path::Path;
use std::sync::{PoisonError, RwLock};

/// Langage fourni par un paquet de langage : reconnaissance des fichiers, et réglages par
/// défaut (ceux de `[languages.<Nom>]` de l'utilisateur l'emportent).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageLanguage {
    /// Nom affiché (`Java`).
    pub name: String,
    /// Extensions (`java`), sans point.
    pub extensions: Vec<String>,
    /// Noms de fichiers exacts.
    pub filenames: Vec<String>,
    /// Début d'un commentaire de ligne.
    pub comment: Option<String>,
    /// Indentation par défaut.
    pub indent: Option<(crate::indent::IndentStyle, usize)>,
    /// Serveur de langage : commande, arguments, indication d'installation.
    pub server: Option<(String, Vec<String>, Option<String>)>,
    /// Adaptateur de débogage : commande, arguments, indication d'installation.
    pub debugger: Option<(String, Vec<String>, Option<String>)>,
}

/// Langages des paquets installés : le nom, gardé pour toute la durée du programme, et la
/// description.
static PACKAGES: RwLock<Vec<(&'static str, PackageLanguage)>> = RwLock::new(Vec::new());

/// Installe (ou remplace) le langage d'un paquet.
pub fn register_package_language(language: PackageLanguage) {
    let mut packages = PACKAGES.write().unwrap_or_else(PoisonError::into_inner);
    let name: &'static str = match packages.iter().find(|(n, _)| *n == language.name) {
        Some((name, _)) => name,
        None => Box::leak(language.name.clone().into_boxed_str()),
    };
    packages.retain(|(n, _)| *n != name);
    packages.push((name, language));
}

/// Fichiers et réglages d'un paquet de langage installé.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanguageFiles {
    /// Description du langage (reconnaissance, réglages, serveur).
    pub language: PackageLanguage,
    /// Grammaire Tree-sitter en WebAssembly (`tree-sitter-java.wasm`).
    pub grammar: Option<std::path::PathBuf>,
    /// Dossier des requêtes (`highlights.scm`, `injections.scm`, `folds.scm`, `tags.scm`,
    /// `functions.scm`).
    pub queries: Option<std::path::PathBuf>,
}

/// Installe un langage depuis les fichiers de son paquet : sa grammaire est chargée, et le
/// langage reconnu. Appeler ensuite [`crate::Editor::language_installed`].
pub fn install_language(files: &LanguageFiles) -> Result<(), String> {
    if let Some(path) = &files.grammar {
        let bytes = std::fs::read(path).map_err(|e| format!("{} : {e}", path.display()))?;
        let query = |name: &str| {
            files
                .queries
                .as_ref()
                .and_then(|dir| std::fs::read_to_string(dir.join(name)).ok())
        };
        // Nom de la grammaire dans le module : celui du fichier (tree-sitter-c_sharp.wasm).
        let symbol = path
            .file_stem()
            .map(|s| {
                s.to_string_lossy()
                    .trim_start_matches("tree-sitter-")
                    .to_owned()
            })
            .unwrap_or_default();
        cupride_syntax::register_wasm(cupride_syntax::WasmGrammar {
            name: files.language.name.clone(),
            aliases: files.language.extensions.clone(),
            grammar: bytes,
            symbol,
            highlights: query("highlights.scm").unwrap_or_default(),
            injections: query("injections.scm"),
            folds: query("folds.scm"),
            symbols: query("tags.scm"),
            functions: query("functions.scm"),
        })?;
    }
    register_package_language(files.language.clone());
    Ok(())
}

/// Langage d'un paquet, s'il y en a un de ce nom.
pub fn package_language(name: &str) -> Option<PackageLanguage> {
    PACKAGES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, l)| l.clone())
}

/// Extensions et noms de fichiers connus, et leur langage.
const LANGUAGES: &[(&[&str], &str)] = &[
    (&["rs"], "Rust"),
    (&["toml", "Cargo.lock"], "TOML"),
    (&["md", "markdown"], "Markdown"),
    (&["py", "pyi"], "Python"),
    (&["js", "mjs", "cjs"], "JavaScript"),
    (&["ts", "mts", "cts"], "TypeScript"),
    (&["tsx"], "TSX"),
    (&["jsx"], "JSX"),
    (&["json", "jsonc"], "JSON"),
    (&["yaml", "yml"], "YAML"),
    (&["c", "h"], "C"),
    (&["cpp", "cc", "cxx", "hpp", "hh", "hxx"], "C++"),
    (&["cs"], "C#"),
    (&["go"], "Go"),
    (&["java"], "Java"),
    (&["kt", "kts"], "Kotlin"),
    (&["swift"], "Swift"),
    (&["rb"], "Ruby"),
    (&["php"], "PHP"),
    (&["lua"], "Lua"),
    (&["zig"], "Zig"),
    (&["sh", "bash", "zsh"], "Shell"),
    (&["html", "htm"], "HTML"),
    (&["css"], "CSS"),
    (&["scss"], "SCSS"),
    (&["sql"], "SQL"),
    (&["xml", "svg"], "XML"),
    (&["wgsl"], "WGSL"),
    (&["txt"], "Texte"),
    (&["Dockerfile"], "Dockerfile"),
    (&["Makefile", "makefile", "mk"], "Makefile"),
];

/// Langage du fichier `path`, ou `None` s'il n'est pas reconnu.
pub fn language_of(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?;
    let extension = path.extension().and_then(|e| e.to_str());
    // Langages des paquets d'abord : ils peuvent préciser un langage intégré.
    let packaged = PACKAGES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .rev()
        .find(|(_, l)| {
            l.filenames.iter().any(|f| f == name)
                || extension.is_some_and(|ext| l.extensions.iter().any(|e| e == ext))
        })
        .map(|(n, _)| *n);
    if packaged.is_some() {
        return packaged;
    }
    LANGUAGES
        .iter()
        .find(|(keys, _)| keys.contains(&name) || extension.is_some_and(|ext| keys.contains(&ext)))
        .map(|(_, language)| *language)
}

/// Langage d'un document : d'après son fichier `path` (extension ou nom), sinon d'après sa
/// première ligne `first_line` (`#!/usr/bin/env python3`).
pub fn detect(path: Option<&Path>, first_line: &str) -> Option<&'static str> {
    path.and_then(language_of).or_else(|| shebang(first_line))
}

/// Programmes des lignes `#!` connus, et leur langage.
const INTERPRETERS: &[(&[&str], &str)] = &[
    (&["python", "pypy"], "Python"),
    (&["sh", "bash", "zsh", "dash", "ksh"], "Shell"),
    (&["node", "nodejs", "deno", "bun"], "JavaScript"),
    (&["ruby"], "Ruby"),
    (&["lua", "luajit"], "Lua"),
    (&["php"], "PHP"),
    (&["rust-script", "cargo"], "Rust"),
];

/// Langage désigné par la ligne `#!` `line` : `#!/bin/bash`, `#!/usr/bin/env python3`,
/// `#!/usr/bin/env -S cargo +nightly -Zscript`.
fn shebang(line: &str) -> Option<&'static str> {
    let mut words = line.strip_prefix("#!")?.split_whitespace();
    let mut program = words.next()?.rsplit('/').next()?;
    if program == "env" {
        program = words.find(|w| !w.starts_with('-') && !w.contains('='))?;
    }
    // python3.12 → python
    let program = program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    INTERPRETERS
        .iter()
        .find(|(names, _)| names.contains(&program))
        .map(|(_, language)| *language)
}

/// Début d'un commentaire de ligne dans le langage `language` (en attendant les paquets de
/// langage, qui le fourniront).
pub fn line_comment(language: &str) -> Option<&'static str> {
    let packaged = PACKAGES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(n, _)| *n == language)
        .and_then(|(_, l)| l.comment.clone());
    if let Some(comment) = packaged {
        return Some(Box::leak(comment.into_boxed_str()));
    }
    Some(match language {
        "Rust" | "JavaScript" | "TypeScript" | "TSX" | "JSX" | "JSON" | "C" | "C++" | "C#"
        | "Go" | "Java" | "Kotlin" | "Swift" | "PHP" | "Zig" | "SCSS" | "WGSL" => "//",
        "Python" | "TOML" | "YAML" | "Ruby" | "Shell" | "Dockerfile" | "Makefile" => "#",
        "Lua" | "SQL" => "--",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn langage_d_un_paquet() {
        register_package_language(PackageLanguage {
            name: "Pascal (paquet)".to_owned(),
            extensions: vec!["pasx".to_owned()],
            filenames: vec!["Pascalfile".to_owned()],
            comment: Some("{ ".to_owned()),
            ..PackageLanguage::default()
        });
        assert_eq!(language_of(Path::new("a.pasx")), Some("Pascal (paquet)"));
        assert_eq!(
            language_of(Path::new("x/Pascalfile")),
            Some("Pascal (paquet)")
        );
        assert_eq!(line_comment("Pascal (paquet)"), Some("{ "));
        assert!(package_language("Pascal (paquet)").is_some());
        // Remplacé, pas dupliqué.
        register_package_language(PackageLanguage {
            name: "Pascal (paquet)".to_owned(),
            extensions: vec!["pasy".to_owned()],
            ..PackageLanguage::default()
        });
        assert_eq!(language_of(Path::new("a.pasx")), None);
        assert_eq!(language_of(Path::new("a.pasy")), Some("Pascal (paquet)"));
    }

    #[test]
    fn langages() {
        assert_eq!(language_of(Path::new("src/main.rs")), Some("Rust"));
        assert_eq!(language_of(Path::new("Cargo.toml")), Some("TOML"));
        assert_eq!(language_of(Path::new("Cargo.lock")), Some("TOML"));
        assert_eq!(language_of(Path::new("app/Dockerfile")), Some("Dockerfile"));
        assert_eq!(language_of(Path::new("notes.inconnu")), None);
        assert_eq!(language_of(Path::new("")), None);
    }

    #[test]
    fn ligne_shebang() {
        let none = None;
        assert_eq!(detect(none, "#!/bin/bash"), Some("Shell"));
        assert_eq!(detect(none, "#!/usr/bin/env python3.12"), Some("Python"));
        assert_eq!(detect(none, "#! /usr/bin/env node"), Some("JavaScript"));
        assert_eq!(
            detect(none, "#!/usr/bin/env -S cargo +nightly -Zscript"),
            Some("Rust")
        );
        assert_eq!(detect(none, "#!/usr/bin/env -S FOO=1 ruby"), Some("Ruby"));
        assert_eq!(detect(none, "#!/opt/inconnu"), None);
        assert_eq!(detect(none, "fn main() {}"), None);
        // L'extension l'emporte sur la ligne `#!`.
        assert_eq!(
            detect(Some(Path::new("outil.rs")), "#!/bin/sh"),
            Some("Rust")
        );
        assert_eq!(detect(Some(Path::new("outil")), "#!/bin/sh"), Some("Shell"));
    }
}
