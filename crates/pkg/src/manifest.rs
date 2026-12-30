//! Manifeste d'un paquet : `package.toml`, à la racine de l'archive.
//!
//! Un même format pour tous les types de paquets (plugin, langage, thème, jeu de raccourcis) :
//! une section `[package]` commune, les dépendances, puis la section propre au type. Voir
//! `docs/packages.md`.

use std::collections::BTreeMap;
use std::fmt;

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

/// Nom du fichier du manifeste.
pub const MANIFEST_FILE: &str = "package.toml";

/// Type de paquet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Plugin WebAssembly.
    Plugin,
    /// Support d'un langage : grammaire, requêtes, serveur de langage, réglages.
    Language,
    /// Thème de couleurs.
    Theme,
    /// Jeu de raccourcis.
    Keymap,
}

impl Kind {
    /// Nom du type, tel qu'écrit dans le manifeste.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plugin => "plugin",
            Self::Language => "language",
            Self::Theme => "theme",
            Self::Keymap => "keymap",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Section `[language]` d'un paquet de langage.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageSection {
    /// Nom affiché du langage (`Java`), celui de la barre d'état et de `[languages.<Nom>]`.
    pub name: String,
    /// Extensions des fichiers (`java`), sans point.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Noms de fichiers exacts (`Makefile`).
    #[serde(default)]
    pub filenames: Vec<String>,
    /// Grammaire Tree-sitter compilée en WebAssembly, relative au paquet.
    #[serde(default)]
    pub grammar: Option<String>,
    /// Dossier des requêtes Tree-sitter (`highlights.scm`, `folds.scm`…), relatif au paquet.
    #[serde(default)]
    pub queries: Option<String>,
    /// Début d'un commentaire de ligne (`//`).
    #[serde(default)]
    pub comment: Option<String>,
    /// Indentation : `spaces` ou `tabs`.
    #[serde(default)]
    pub indent_style: Option<String>,
    /// Largeur d'un niveau d'indentation.
    #[serde(default)]
    pub indent_width: Option<usize>,
    /// Serveur de langage.
    #[serde(default)]
    pub lsp: Option<ServerSection>,
    /// Adaptateur de débogage.
    #[serde(default)]
    pub dap: Option<ServerSection>,
}

/// Programme lancé par l'IDE (serveur de langage, adaptateur de débogage).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSection {
    /// Commande.
    pub command: String,
    /// Arguments.
    #[serde(default)]
    pub args: Vec<String>,
    /// Indication d'installation affichée si le programme est introuvable.
    #[serde(default)]
    pub install: Option<String>,
}

/// Section `[theme]` ou `[keymap]` : le fichier fourni, relatif au paquet.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileSection {
    /// Fichier TOML (thème, ou raccourcis au format de `[keys]`).
    pub file: String,
}

/// Manifeste lu et vérifié.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageManifest {
    /// Nom : minuscules, chiffres et tirets.
    pub name: String,
    /// Version.
    pub version: Version,
    /// Type.
    pub kind: Kind,
    /// Description, en une phrase.
    pub description: String,
    /// Auteurs.
    pub authors: Vec<String>,
    /// Licence (identifiant SPDX : `MIT OR Apache-2.0`).
    pub license: String,
    /// Catégorie de la bibliothèque (`langages`, `thèmes`, `outils`…).
    pub category: String,
    /// Mots-clés, pour la recherche.
    pub keywords: Vec<String>,
    /// Version de l'API des plugins (paquets de plugin).
    pub api: Option<Version>,
    /// Dépendances : nom → versions acceptées.
    pub dependencies: BTreeMap<String, VersionReq>,
    /// Section `[plugin]` : contenu du `plugin.toml` du plugin, sans nom, version ni API.
    pub plugin: Option<toml::Table>,
    /// Section `[language]`.
    pub language: Option<LanguageSection>,
    /// Section `[theme]`.
    pub theme: Option<FileSection>,
    /// Section `[keymap]`.
    pub keymap: Option<FileSection>,
}

/// Problème dans un manifeste : le champ concerné, et l'explication.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{field} : {message}")]
pub struct ManifestError {
    /// Champ (`package.version`, `dependencies.json`…), ou `package.toml` pour le fichier.
    pub field: String,
    /// Explication.
    pub message: String,
}

fn error(field: impl Into<String>, message: impl Into<String>) -> ManifestError {
    ManifestError {
        field: field.into(),
        message: message.into(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPackage {
    name: String,
    version: String,
    kind: Kind,
    description: String,
    #[serde(default)]
    authors: Vec<String>,
    license: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    api: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    package: RawPackage,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
    #[serde(default)]
    plugin: Option<toml::Table>,
    #[serde(default)]
    language: Option<LanguageSection>,
    #[serde(default)]
    theme: Option<FileSection>,
    #[serde(default)]
    keymap: Option<FileSection>,
}

/// Nom de paquet valide : minuscules, chiffres et tirets, une lettre d'abord, 64 caractères au
/// plus.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name.len() <= 64
}

/// Catégorie par défaut d'un type de paquet.
fn default_category(kind: Kind) -> &'static str {
    match kind {
        Kind::Plugin => "outils",
        Kind::Language => "langages",
        Kind::Theme => "thèmes",
        Kind::Keymap => "raccourcis",
    }
}

/// Chemin relatif sûr dans un paquet : pas de chemin absolu, pas de `..`.
pub(crate) fn safe_relative(path: &str) -> bool {
    let path = std::path::Path::new(path);
    !path.as_os_str().is_empty()
        && !path.is_absolute()
        && path.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
        && !path.to_string_lossy().contains(':')
}

impl PackageManifest {
    /// Analyse et vérifie le contenu d'un `package.toml`.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let raw: Raw = toml::from_str(text).map_err(|e| {
            let field = e
                .span()
                .map(|span| {
                    let line = text[..span.start.min(text.len())].matches('\n').count() + 1;
                    format!("{MANIFEST_FILE}:{line}")
                })
                .unwrap_or_else(|| MANIFEST_FILE.to_owned());
            error(field, e.message().trim())
        })?;
        let p = raw.package;
        if !valid_name(&p.name) {
            return Err(error(
                "package.name",
                format!(
                    "« {} » invalide : minuscules, chiffres et tirets, une lettre d'abord",
                    p.name
                ),
            ));
        }
        let version = Version::parse(&p.version).map_err(|e| {
            error(
                "package.version",
                format!(
                    "« {} » n'est pas une version semver (1.2.3) : {e}",
                    p.version
                ),
            )
        })?;
        if p.description.trim().is_empty() {
            return Err(error("package.description", "obligatoire"));
        }
        if p.license.trim().is_empty() {
            return Err(error(
                "package.license",
                "obligatoire (identifiant SPDX, par exemple MIT)",
            ));
        }
        if !valid_license(&p.license) {
            return Err(error(
                "package.license",
                format!(
                    "« {} » n'est pas une expression SPDX (MIT, Apache-2.0, MIT OR Apache-2.0…)",
                    p.license
                ),
            ));
        }
        let api = match (&p.api, p.kind) {
            (Some(api), _) => Some(Version::parse(api).map_err(|e| {
                error(
                    "package.api",
                    format!("« {api} » n'est pas une version : {e}"),
                )
            })?),
            (None, Kind::Plugin) => {
                return Err(error(
                    "package.api",
                    "obligatoire pour un plugin (version de l'API des plugins, par exemple 0.2.0)",
                ));
            }
            (None, _) => None,
        };
        let mut dependencies = BTreeMap::new();
        for (name, requirement) in raw.dependencies {
            if !valid_name(&name) {
                return Err(error(
                    format!("dependencies.{name}"),
                    "nom de paquet invalide",
                ));
            }
            if name == p.name {
                return Err(error(
                    format!("dependencies.{name}"),
                    "un paquet ne dépend pas de lui-même",
                ));
            }
            let parsed = VersionReq::parse(&requirement).map_err(|e| {
                error(
                    format!("dependencies.{name}"),
                    format!("« {requirement} » : versions acceptées invalides ({e})"),
                )
            })?;
            dependencies.insert(name, parsed);
        }
        let manifest = Self {
            category: p
                .category
                .unwrap_or_else(|| default_category(p.kind).to_owned()),
            name: p.name,
            version,
            kind: p.kind,
            description: p.description.trim().to_owned(),
            authors: p.authors,
            license: p.license,
            keywords: p.keywords,
            api,
            dependencies,
            plugin: raw.plugin,
            language: raw.language,
            theme: raw.theme,
            keymap: raw.keymap,
        };
        manifest.check_sections()?;
        Ok(manifest)
    }

    /// La section du type est présente, et seulement elle ; ses chemins restent dans le paquet.
    fn check_sections(&self) -> Result<(), ManifestError> {
        let present = [
            (Kind::Plugin, self.plugin.is_some()),
            (Kind::Language, self.language.is_some()),
            (Kind::Theme, self.theme.is_some()),
            (Kind::Keymap, self.keymap.is_some()),
        ];
        for (kind, here) in present {
            if kind == self.kind && !here {
                return Err(error(
                    format!("[{kind}]"),
                    format!("section obligatoire pour un paquet de type {kind}"),
                ));
            }
            if kind != self.kind && here {
                return Err(error(
                    format!("[{kind}]"),
                    format!(
                        "section d'un autre type que celui du paquet ({})",
                        self.kind
                    ),
                ));
            }
        }
        if let Some(plugin) = &self.plugin {
            for reserved in ["name", "version", "api"] {
                if plugin.contains_key(reserved) {
                    return Err(error(
                        format!("plugin.{reserved}"),
                        format!("déjà donné par package.{reserved}"),
                    ));
                }
            }
            if let Some(component) = plugin.get("component") {
                let ok = component.as_str().is_some_and(safe_relative);
                if !ok {
                    return Err(error(
                        "plugin.component",
                        "chemin relatif dans le paquet attendu",
                    ));
                }
            }
        }
        if let Some(language) = &self.language {
            if language.name.trim().is_empty() {
                return Err(error("language.name", "obligatoire"));
            }
            if language.extensions.is_empty() && language.filenames.is_empty() {
                return Err(error(
                    "language.extensions",
                    "au moins une extension ou un nom de fichier",
                ));
            }
            for (field, path) in [
                ("language.grammar", &language.grammar),
                ("language.queries", &language.queries),
            ] {
                if let Some(path) = path
                    && !safe_relative(path)
                {
                    return Err(error(field, "chemin relatif dans le paquet attendu"));
                }
            }
            if let Some(style) = &language.indent_style
                && style != "spaces"
                && style != "tabs"
            {
                return Err(error("language.indent_style", "« spaces » ou « tabs »"));
            }
        }
        for (field, section) in [("theme.file", &self.theme), ("keymap.file", &self.keymap)] {
            if let Some(section) = section
                && !safe_relative(&section.file)
            {
                return Err(error(field, "chemin relatif dans le paquet attendu"));
            }
        }
        Ok(())
    }

    /// Permissions déclarées par un plugin, en clair, à montrer avant l'installation (mêmes
    /// noms que `plugin permissions`).
    pub fn permissions(&self) -> Vec<String> {
        let Some(table) = self
            .plugin
            .as_ref()
            .and_then(|p| p.get("permissions"))
            .and_then(toml::Value::as_table)
        else {
            return Vec::new();
        };
        let mut list = Vec::new();
        if table.get("documents").and_then(toml::Value::as_str) == Some("write") {
            list.push("documents.write".to_owned());
        }
        for name in ["commands", "clipboard", "network", "process"] {
            if table.get(name).and_then(toml::Value::as_bool) == Some(true) {
                list.push(name.to_owned());
            }
        }
        for scope in table
            .get("files")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
        {
            let path = scope
                .get("path")
                .and_then(toml::Value::as_str)
                .unwrap_or("?");
            let write = scope.get("write").and_then(toml::Value::as_bool) == Some(true);
            list.push(if write {
                format!("files+write:{path}")
            } else {
                format!("files:{path}")
            });
        }
        list
    }

    /// Contenu du `plugin.toml` d'un paquet de plugin : la section `[plugin]`, avec le nom,
    /// la version et l'API du paquet.
    pub fn plugin_toml(&self) -> Option<String> {
        let mut table = self.plugin.clone()?;
        table.insert("name".to_owned(), self.name.clone().into());
        table.insert("version".to_owned(), self.version.to_string().into());
        if let Some(api) = &self.api {
            table.insert("api".to_owned(), api.to_string().into());
        }
        if !self.description.is_empty() {
            table
                .entry("description")
                .or_insert_with(|| self.description.clone().into());
        }
        toml::to_string(&table).ok()
    }
}

/// `license` est-elle une expression de licence SPDX bien formée : identifiants (`MIT`,
/// `Apache-2.0`, `GPL-3.0-or-later`, `LicenseRef-…`), `+`, opérateurs `AND`, `OR`, `WITH` et
/// parenthèses ? La liste des identifiants n'est pas vérifiée : la revue du registre le fait.
pub fn valid_license(license: &str) -> bool {
    let spaced = license.replace('(', " ( ").replace(')', " ) ");
    let tokens: Vec<&str> = spaced.split_whitespace().collect();
    let identifier = |t: &str| {
        let t = t.strip_suffix('+').unwrap_or(t);
        !t.is_empty()
            && !matches!(t, "AND" | "OR" | "WITH")
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
    };
    // expression := terme (("AND" | "OR") terme)* ; terme := "(" expression ")" | id ["WITH" id]
    fn expression(tokens: &[&str], at: &mut usize, identifier: &dyn Fn(&str) -> bool) -> bool {
        loop {
            match tokens.get(*at) {
                Some(&"(") => {
                    *at += 1;
                    if !expression(tokens, at, identifier) || tokens.get(*at) != Some(&")") {
                        return false;
                    }
                    *at += 1;
                }
                Some(t) if identifier(t) => {
                    *at += 1;
                    if tokens.get(*at) == Some(&"WITH") {
                        *at += 1;
                        match tokens.get(*at) {
                            Some(t) if identifier(t) => *at += 1,
                            _ => return false,
                        }
                    }
                }
                _ => return false,
            }
            match tokens.get(*at) {
                Some(&"AND" | &"OR") => *at += 1,
                _ => return true,
            }
        }
    }
    let mut at = 0;
    !tokens.is_empty() && expression(&tokens, &mut at, &identifier) && at == tokens.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn licences_spdx() {
        for ok in [
            "MIT",
            "MIT OR Apache-2.0",
            "(MIT OR Apache-2.0) AND BSD-3-Clause",
            "GPL-2.0+",
            "Apache-2.0 WITH LLVM-exception",
            "LicenseRef-Proprietaire",
        ] {
            assert!(valid_license(ok), "{ok}");
        }
        for bad in [
            "",
            "MIT OR",
            "(MIT",
            "MIT Apache-2.0",
            "Licence libre",
            "OR MIT",
            "MIT WITH",
            "MIT)",
        ] {
            assert!(!valid_license(bad), "{bad}");
        }
    }

    const PLUGIN: &str = r#"
[package]
name = "bonjour"
version = "1.2.0"
kind = "plugin"
description = "Dit bonjour"
authors = ["Ada <ada@exemple.org>"]
license = "MIT"
api = "0.2.0"
keywords = ["exemple"]

[dependencies]
markdown = "^1.0"

[plugin]
activation = ["language:Markdown"]

[plugin.permissions]
commands = true

[[plugin.command]]
name = "dire"
description = "Dit bonjour"
"#;

    #[test]
    fn manifeste_de_plugin() {
        let manifest = PackageManifest::parse(PLUGIN).unwrap();
        assert_eq!(manifest.kind, Kind::Plugin);
        assert_eq!(manifest.version, Version::new(1, 2, 0));
        assert_eq!(manifest.category, "outils", "catégorie par défaut");
        assert!(manifest.dependencies["markdown"].matches(&Version::new(1, 4, 0)));
        let plugin: toml::Table = toml::from_str(&manifest.plugin_toml().unwrap()).unwrap();
        assert_eq!(plugin["name"].as_str(), Some("bonjour"));
        assert_eq!(plugin["version"].as_str(), Some("1.2.0"));
        assert_eq!(plugin["api"].as_str(), Some("0.2.0"));
        assert!(plugin["permissions"]["commands"].as_bool().unwrap());
        assert_eq!(manifest.permissions(), ["commands"]);
    }

    #[test]
    fn manifeste_de_langage() {
        let manifest = PackageManifest::parse(
            r#"
[package]
name = "java"
version = "0.3.0"
kind = "language"
description = "Java : coloration, structure, jdtls"
license = "MIT"

[language]
name = "Java"
extensions = ["java"]
grammar = "grammar.wasm"
queries = "queries"
comment = "//"
indent_style = "spaces"
indent_width = 4
lsp = { command = "jdtls", install = "https://github.com/eclipse-jdtls/eclipse.jdt.ls" }
"#,
        )
        .unwrap();
        let language = manifest.language.unwrap();
        assert_eq!(language.name, "Java");
        assert_eq!(language.lsp.unwrap().command, "jdtls");
        assert_eq!(manifest.category, "langages");
    }

    fn error_of(text: &str) -> ManifestError {
        PackageManifest::parse(text).unwrap_err()
    }

    fn with(package: &str, rest: &str) -> String {
        format!("[package]\n{package}\n{rest}")
    }

    const BASE: &str = "name = \"t\"\nversion = \"1.0.0\"\nkind = \"theme\"\ndescription = \"d\"\nlicense = \"MIT\"";

    #[test]
    fn erreurs_claires() {
        let theme = "[theme]\nfile = \"t.toml\"\n";
        assert!(PackageManifest::parse(&with(BASE, theme)).is_ok());
        let cases = [
            (
                with(&BASE.replace("\"t\"", "\"Mon Thème\""), theme),
                "package.name",
            ),
            (
                with(&BASE.replace("1.0.0", "1.0"), theme),
                "package.version",
            ),
            (
                with(&BASE.replace("\"d\"", "\" \""), theme),
                "package.description",
            ),
            (with(BASE, ""), "[theme]"),
            (
                with(BASE, &format!("{theme}[keymap]\nfile = \"k.toml\"\n")),
                "[keymap]",
            ),
            (
                with(BASE, "[theme]\nfile = \"../../.bashrc\"\n"),
                "theme.file",
            ),
            (
                with(BASE, &format!("[dependencies]\nx = \"tout\"\n{theme}")),
                "dependencies.x",
            ),
            (
                with(BASE, &format!("[dependencies]\nt = \"1\"\n{theme}")),
                "dependencies.t",
            ),
            (
                with(&BASE.replace("theme", "plugin"), "[plugin]\n"),
                "package.api",
            ),
        ];
        for (text, field) in cases {
            let error = error_of(&text);
            assert_eq!(error.field, field, "{error}");
        }
        // Erreur de syntaxe : la ligne.
        let error = error_of("[package]\nname = \n");
        assert!(error.field.starts_with("package.toml:"), "{error}");
        assert!(
            error_of("[package]\nname = \"a\"\n")
                .to_string()
                .contains("missing")
        );
    }

    #[test]
    fn noms_et_chemins() {
        assert!(valid_name("rust-analyzer2"));
        for bad in ["", "-a", "a-", "a--b", "A", "a_b", "é"] {
            assert!(!valid_name(bad), "{bad}");
        }
        assert!(safe_relative("queries/highlights.scm"));
        for bad in ["", "/etc/passwd", "../x", "a/../../x", "C:\\x"] {
            assert!(!safe_relative(bad), "{bad}");
        }
    }
}
