//! Points d'arrêt : par fichier et par ligne, avec condition, compteur ou message de
//! journalisation. Ils suivent les lignes quand le fichier ouvert est modifié, sont donnés à
//! l'adaptateur à chaque changement, et sont gardés dans la session.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cupride_dap::SourceBreakpoint;
use serde::{Deserialize, Serialize};

/// Un point d'arrêt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Breakpoint {
    /// Ligne, à partir de 0.
    pub line: usize,
    /// Condition : le programme ne s'arrête que si elle est vraie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// Compteur : le programme ne s'arrête qu'au passage indiqué.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_condition: Option<String>,
    /// Point de journalisation : le message est écrit (`{expression}` remplacée), sans arrêt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_message: Option<String>,
    /// Désactivé : gardé, mais pas donné à l'adaptateur.
    #[serde(default = "enabled", skip_serializing_if = "is_enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

#[allow(clippy::trivially_copy_pass_by_ref)] // Signature imposée par serde.
fn is_enabled(enabled: &bool) -> bool {
    *enabled
}

impl Breakpoint {
    /// Point d'arrêt simple à la ligne `line`.
    pub fn at(line: usize) -> Self {
        Self {
            line,
            enabled: true,
            ..Self::default()
        }
    }

    /// Description courte (`condition x > 3`, `journal « … »`…).
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(condition) = &self.condition {
            parts.push(format!("si {condition}"));
        }
        if let Some(hit) = &self.hit_condition {
            parts.push(format!("au passage {hit}"));
        }
        if let Some(message) = &self.log_message {
            parts.push(format!("journal « {message} »"));
        }
        if !self.enabled {
            parts.push("désactivé".to_owned());
        }
        parts.join(", ")
    }
}

/// Points d'arrêt de tous les fichiers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Breakpoints {
    files: BTreeMap<PathBuf, Vec<Breakpoint>>,
    /// Change à chaque modification.
    generation: u64,
}

/// Point d'arrêt enregistré dans la session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBreakpoint {
    /// Fichier.
    pub path: PathBuf,
    /// Point d'arrêt.
    #[serde(flatten)]
    pub breakpoint: Breakpoint,
}

impl Breakpoints {
    /// Génération : change à chaque modification.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Points d'arrêt du fichier `path`, triés par ligne.
    pub fn for_path(&self, path: &Path) -> &[Breakpoint] {
        self.files.get(path).map_or(&[], Vec::as_slice)
    }

    /// Point d'arrêt du fichier `path` à la ligne `line`.
    pub fn get(&self, path: &Path, line: usize) -> Option<&Breakpoint> {
        self.for_path(path).iter().find(|b| b.line == line)
    }

    /// Fichiers qui ont des points d'arrêt.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.keys().map(PathBuf::as_path)
    }

    /// Tous les points d'arrêt, par fichier.
    pub fn iter(&self) -> impl Iterator<Item = (&Path, &Breakpoint)> {
        self.files
            .iter()
            .flat_map(|(p, list)| list.iter().map(move |b| (p.as_path(), b)))
    }

    /// Nombre de points d'arrêt.
    pub fn len(&self) -> usize {
        self.files.values().map(Vec::len).sum()
    }

    /// Aucun point d'arrêt.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Pose ou remplace le point d'arrêt `breakpoint` du fichier `path`.
    pub fn set(&mut self, path: &Path, breakpoint: Breakpoint) {
        let list = self.files.entry(path.to_path_buf()).or_default();
        list.retain(|b| b.line != breakpoint.line);
        list.push(breakpoint);
        list.sort_by_key(|b| b.line);
        self.generation += 1;
    }

    /// Retire le point d'arrêt du fichier `path` à la ligne `line` ; renvoie s'il y en avait un.
    pub fn remove(&mut self, path: &Path, line: usize) -> bool {
        let Some(list) = self.files.get_mut(path) else {
            return false;
        };
        let before = list.len();
        list.retain(|b| b.line != line);
        let removed = list.len() != before;
        if list.is_empty() {
            self.files.remove(path);
        }
        if removed {
            self.generation += 1;
        }
        removed
    }

    /// Pose un point d'arrêt simple, ou retire celui qui est là ; renvoie vrai s'il est posé.
    pub fn toggle(&mut self, path: &Path, line: usize) -> bool {
        if self.remove(path, line) {
            return false;
        }
        self.set(path, Breakpoint::at(line));
        true
    }

    /// Retire les points d'arrêt du fichier `path` (tous sans fichier) ; renvoie les fichiers
    /// touchés.
    pub fn clear(&mut self, path: Option<&Path>) -> Vec<PathBuf> {
        let cleared: Vec<PathBuf> = match path {
            Some(path) => self
                .files
                .remove(path)
                .map(|_| path.to_path_buf())
                .into_iter()
                .collect(),
            None => std::mem::take(&mut self.files).into_keys().collect(),
        };
        if !cleared.is_empty() {
            self.generation += 1;
        }
        cleared
    }

    /// Remplace les lignes des points d'arrêt du fichier `path` (le fichier a été modifié) :
    /// `lines[i]` est la nouvelle ligne du i-ième. Deux points d'arrêt sur la même ligne n'en
    /// font plus qu'un. Renvoie vrai si quelque chose a changé.
    pub(crate) fn move_lines(&mut self, path: &Path, lines: &[usize]) -> bool {
        let Some(list) = self.files.get_mut(path) else {
            return false;
        };
        if list.len() != lines.len() || list.iter().zip(lines).all(|(b, l)| b.line == *l) {
            return false;
        }
        for (breakpoint, line) in list.iter_mut().zip(lines) {
            breakpoint.line = *line;
        }
        list.sort_by_key(|b| b.line);
        list.dedup_by_key(|b| b.line);
        self.generation += 1;
        true
    }

    /// Points d'arrêt actifs du fichier `path`, pour l'adaptateur (lignes à partir de 1).
    pub fn source(&self, path: &Path) -> Vec<SourceBreakpoint> {
        self.for_path(path)
            .iter()
            .filter(|b| b.enabled)
            .map(|b| SourceBreakpoint {
                line: b.line + 1,
                condition: b.condition.clone(),
                hit_condition: b.hit_condition.clone(),
                log_message: b.log_message.clone(),
            })
            .collect()
    }

    /// Points d'arrêt actifs de tous les fichiers, pour l'adaptateur.
    pub fn all_sources(&self) -> BTreeMap<PathBuf, Vec<SourceBreakpoint>> {
        self.files
            .keys()
            .map(|p| (p.clone(), self.source(p)))
            .filter(|(_, list)| !list.is_empty())
            .collect()
    }

    /// Pour la session.
    pub fn save(&self) -> Vec<SavedBreakpoint> {
        self.iter()
            .map(|(path, b)| SavedBreakpoint {
                path: path.to_path_buf(),
                breakpoint: b.clone(),
            })
            .collect()
    }

    /// Depuis la session : remplace tous les points d'arrêt.
    pub fn restore(&mut self, saved: Vec<SavedBreakpoint>) {
        self.files.clear();
        for saved in saved {
            self.set(&saved.path, saved.breakpoint);
        }
        self.generation += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poser_retirer_deplacer() {
        let path = Path::new("/p/main.c");
        let mut bps = Breakpoints::default();
        assert!(bps.toggle(path, 4));
        assert!(bps.toggle(path, 1));
        let generation = bps.generation();
        assert_eq!(
            bps.for_path(path)
                .iter()
                .map(|b| b.line)
                .collect::<Vec<_>>(),
            [1, 4]
        );
        bps.set(
            path,
            Breakpoint {
                condition: Some("x > 3".to_owned()),
                ..Breakpoint::at(4)
            },
        );
        assert!(bps.generation() > generation);
        assert_eq!(bps.len(), 2);
        assert_eq!(bps.get(path, 4).unwrap().describe(), "si x > 3");
        let source = bps.source(path);
        assert_eq!(
            (source[0].line, source[1].condition.as_deref()),
            (2, Some("x > 3"))
        );

        // Lignes insérées avant : les deux descendent ; deux sur la même ligne fusionnent.
        assert!(bps.move_lines(path, &[3, 6]));
        assert!(!bps.move_lines(path, &[3, 6]));
        assert!(bps.move_lines(path, &[5, 5]));
        assert_eq!(bps.len(), 1);

        let mut disabled = Breakpoint::at(9);
        disabled.enabled = false;
        bps.set(path, disabled);
        assert_eq!(
            bps.source(path).len(),
            1,
            "désactivé : pas donné à l'adaptateur"
        );

        // Session : aller-retour.
        let saved = bps.save();
        let json = serde_json::to_string(&saved).unwrap();
        let mut restored = Breakpoints::default();
        restored.restore(serde_json::from_str(&json).unwrap());
        assert_eq!(restored.save(), saved);
        assert!(!bps.toggle(path, 9));
        assert_eq!(bps.clear(None), [path.to_path_buf()]);
        assert!(bps.is_empty() && bps.all_sources().is_empty());
    }
}
