//! Suggestions de paquets selon le projet : les langages de ses fichiers que l'IDE ne prend pas
//! encore en charge, et les paquets du registre qui les apportent. Jamais installés
//! automatiquement : l'utilisateur décide.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::manifest::Kind;
use crate::registry::Index;

/// Dossiers jamais parcourus : dépendances, compilations, gestion de version.
const SKIPPED: [&str; 9] = [
    ".git",
    ".hg",
    ".svn",
    "target",
    "node_modules",
    "build",
    "dist",
    ".venv",
    "__pycache__",
];

/// Fichiers d'un projet : nombre de fichiers par extension (en minuscules) et par nom.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectFiles {
    /// Extension → nombre de fichiers.
    pub extensions: BTreeMap<String, usize>,
    /// Nom de fichier → nombre de fichiers.
    pub names: BTreeMap<String, usize>,
}

/// Parcourt le projet `root` (au plus `limit` fichiers, dossiers cachés et de compilation
/// exclus).
pub fn project_files(root: &Path, limit: usize) -> ProjectFiles {
    let mut files = ProjectFiles::default();
    let mut seen = 0;
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !name.starts_with('.') && !SKIPPED.contains(&name.as_str()) {
                    pending.push(entry.path());
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            seen += 1;
            if seen > limit {
                return files;
            }
            if let Some((_, extension)) = name.rsplit_once('.')
                && !extension.is_empty()
            {
                *files
                    .extensions
                    .entry(extension.to_lowercase())
                    .or_default() += 1;
            }
            *files.names.entry(name).or_default() += 1;
        }
    }
    files
}

/// Paquet suggéré pour un projet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// Paquet.
    pub package: String,
    /// Langage qu'il apporte.
    pub language: String,
    /// Fichiers du projet de ce langage.
    pub files: usize,
}

/// Paquets de langage du registre `index` qui couvrent des fichiers du projet, sauf ceux
/// installés (`installed`) et les langages déjà pris en charge (`supported`, sans tenir compte
/// de la casse) ; les plus utiles d'abord.
pub fn suggestions(
    index: &Index,
    files: &ProjectFiles,
    installed: &BTreeSet<String>,
    supported: &[&str],
) -> Vec<Suggestion> {
    let supported: BTreeSet<String> = supported.iter().map(|s| s.to_lowercase()).collect();
    let mut found = Vec::new();
    for (name, entry) in index.packages() {
        let Some(latest) = entry.latest() else {
            continue;
        };
        if latest.kind != Kind::Language
            || installed.contains(name)
            || supported.contains(&latest.language.to_lowercase())
        {
            continue;
        }
        let count: usize = latest
            .extensions
            .iter()
            .filter_map(|e| files.extensions.get(&e.to_lowercase()))
            .chain(latest.filenames.iter().filter_map(|n| files.names.get(n)))
            .sum();
        if count > 0 {
            found.push(Suggestion {
                package: name.to_owned(),
                language: if latest.language.is_empty() {
                    name.to_owned()
                } else {
                    latest.language.clone()
                },
                files: count,
            });
        }
    }
    found.sort_by(|a, b| b.files.cmp(&a.files).then(a.package.cmp(&b.package)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tests::release;
    use crate::registry::{Entry, LocalIndex, write_index};

    #[test]
    fn langages_du_projet() {
        let root = std::env::temp_dir().join("cupride-suggestions");
        let _ = std::fs::remove_dir_all(&root);
        for file in [
            "src/Main.java",
            "src/Outil.JAVA",
            "scripts/build.py",
            "Makefile",
            "target/genere.go",
            ".cache/x.go",
            "README.md",
        ] {
            let path = root.join("projet").join(file);
            std::fs::create_dir_all(path.parent().expect("dossier")).expect("dossier");
            std::fs::write(path, "").expect("fichier");
        }
        let files = project_files(&root.join("projet"), 1000);
        assert_eq!(files.extensions.get("java"), Some(&2));
        assert!(!files.extensions.contains_key("go"), "dossiers exclus");
        assert_eq!(project_files(&root.join("projet"), 2).extensions.len(), 1);

        let package = |language: &str, extensions: &[&str], filenames: &[&str]| {
            let mut r = release("1.0.0", language);
            r.language = language.to_owned();
            r.extensions = extensions.iter().map(|e| (*e).to_owned()).collect();
            r.filenames = filenames.iter().map(|e| (*e).to_owned()).collect();
            Entry { releases: vec![r] }
        };
        let entries: BTreeMap<String, Entry> = [
            ("java".to_owned(), package("Java", &["java"], &[])),
            ("python".to_owned(), package("Python", &["py"], &[])),
            ("make".to_owned(), package("Make", &["mk"], &["Makefile"])),
            ("go".to_owned(), package("Go", &["go"], &[])),
            ("markdown".to_owned(), package("Markdown", &["md"], &[])),
        ]
        .into();
        write_index(
            &root.join("index"),
            &Default::default(),
            &BTreeMap::new(),
            &entries,
        )
        .expect("index");
        let (index, _) =
            Index::update(&root.join("cache"), &LocalIndex(root.join("index"))).expect("index");
        let installed = ["python".to_owned()].into();
        let found = suggestions(&index, &files, &installed, &["markdown"]);
        assert_eq!(
            found,
            [
                Suggestion {
                    package: "java".to_owned(),
                    language: "Java".to_owned(),
                    files: 2
                },
                Suggestion {
                    package: "make".to_owned(),
                    language: "Make".to_owned(),
                    files: 1
                },
            ]
        );
    }
}
