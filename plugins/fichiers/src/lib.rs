//! Explorateur de fichiers de CuprIDE, écrit comme un plugin : il n'utilise que l'API publique
//! des plugins, sans passe-droit.
//!
//! - arborescence du projet, dossiers lus quand on les déplie ;
//! - fichiers ignorés (`.gitignore`) en gris, masqués ou affichés selon `[explorer] ignored` ;
//!   le dossier `.git` n'est jamais affiché ;
//! - état Git : fichiers modifiés, ajoutés, non suivis ou en conflit colorés et suivis de leur
//!   lettre (`M`, `A`, `U`, `C`) ; un dossier prend l'état le plus important de son contenu ;
//! - Entrée ou double clic : ouvre un fichier, déplie ou replie un dossier ; Espace : aperçu ;
//!   → déplie, ← replie ou remonte au dossier parent ; F2 : renommer ; Suppr : corbeille (les
//!   commandes `explorer …` de l'IDE, que les documents ouverts suivent) ;
//! - `explorer reveal` : déplie jusqu'au fichier et le choisit ;
//! - dossiers affichés surveillés : l'arborescence suit les changements du disque.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use cupride_plugin_sdk::files::{self, Entry, GitStatus};
use cupride_plugin_sdk::{Color, Event, Line, PanelId, Plugin, execute, select_line, set_panel};

/// Affichage des fichiers ignorés.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ignored {
    Dim,
    Hide,
    Show,
}

/// Couleur et lettre d'un état Git.
fn git_style(status: GitStatus) -> (Color, char) {
    match status {
        GitStatus::Untracked => (Color::Info, 'U'),
        GitStatus::Added => (Color::Info, 'A'),
        GitStatus::Modified => (Color::Warning, 'M'),
        GitStatus::Deleted => (Color::Error, 'D'),
        GitStatus::Conflicted => (Color::Error, 'C'),
    }
}

/// État de l'explorateur.
#[derive(Debug, Default)]
struct Tree {
    root: Option<String>,
    /// Dossiers dépliés.
    expanded: BTreeSet<String>,
    /// Entrées lues, par dossier.
    children: BTreeMap<String, Vec<Entry>>,
    /// Panneaux ouverts.
    panels: BTreeSet<PanelId>,
}

thread_local! {
    static TREE: RefCell<Tree> = RefCell::new(Tree::default());
}

/// Séparateur des chemins : celui du projet (`\` sous Windows).
fn separator(root: &str) -> char {
    if root.contains('\\') && !root.contains('/') {
        '\\'
    } else {
        '/'
    }
}

fn join(dir: &str, name: &str) -> String {
    let sep = separator(dir);
    if dir.ends_with(sep) {
        format!("{dir}{name}")
    } else {
        format!("{dir}{sep}{name}")
    }
}

fn parent(path: &str) -> Option<&str> {
    let sep = separator(path);
    path.trim_end_matches(sep).rsplit_once(sep).map(|(p, _)| p)
}

/// Argument de ligne de commande entre guillemets.
fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn ignored_setting() -> Ignored {
    match cupride_plugin_sdk::config("explorer", "ignored").as_deref() {
        Some("\"hide\"") => Ignored::Hide,
        Some("\"show\"") => Ignored::Show,
        _ => Ignored::Dim,
    }
}

impl Tree {
    /// Entrées du dossier `dir`, lues au besoin.
    fn entries(&mut self, dir: &str) -> &[Entry] {
        if !self.children.contains_key(dir) {
            let entries = files::list(dir).unwrap_or_default();
            self.children.insert(dir.to_owned(), entries);
        }
        self.children.get(dir).map_or(&[], Vec::as_slice)
    }

    fn is_dir(&self, path: &str) -> bool {
        let Some(dir) = parent(path) else {
            return true;
        };
        let name = path.rsplit(separator(path)).next().unwrap_or(path);
        self.children
            .get(dir)
            .and_then(|entries| entries.iter().find(|e| e.name == name))
            .is_some_and(|e| e.directory)
            || self.root.as_deref() == Some(path)
    }

    /// Lignes de l'arborescence, dossiers dépliés compris.
    fn lines(&mut self) -> Vec<Line> {
        let Some(root) = self.root.clone() else {
            return vec![Line::new().colored("Aucun projet ouvert", Color::Muted)];
        };
        let name = root
            .rsplit(separator(&root))
            .next()
            .unwrap_or(&root)
            .to_owned();
        let mut lines = vec![Line::new().bold(&name).value(&root)];
        let ignored = ignored_setting();
        self.push_dir(&root, 1, ignored, &mut lines);
        lines
    }

    fn push_dir(&mut self, dir: &str, depth: u32, ignored: Ignored, lines: &mut Vec<Line>) {
        let entries: Vec<Entry> = self.entries(dir).to_vec();
        for entry in entries {
            if entry.name == ".git" || (entry.ignored && ignored == Ignored::Hide) {
                continue;
            }
            let path = join(dir, &entry.name);
            let open = entry.directory && self.expanded.contains(&path);
            let marker = match (entry.directory, open) {
                (true, true) => "▾ ",
                (true, false) => "▸ ",
                (false, _) => "  ",
            };
            let label = if entry.directory {
                format!("{}{}", entry.name, separator(dir))
            } else {
                entry.name.clone()
            };
            let mut line = Line::new().colored(marker, Color::Muted);
            line = match entry.git.map(git_style) {
                Some((color, letter)) => line
                    .colored(&label, color)
                    .colored(&format!(" {letter}"), color),
                None if entry.ignored && ignored == Ignored::Dim => {
                    line.colored(&label, Color::Muted)
                }
                None => line.text(&label),
            };
            lines.push(line.value(&path).indent(depth));
            if open {
                self.push_dir(&path, depth + 1, ignored, lines);
            }
        }
    }

    /// Redessine les panneaux et surveille les dossiers affichés.
    fn render(&mut self) {
        let lines = self.lines();
        for panel in self.panels.clone() {
            let _ = set_panel(panel, lines.clone());
        }
        let mut watched: Vec<String> = self.expanded.iter().cloned().collect();
        watched.extend(self.root.clone());
        let _ = files::watch(&watched);
    }

    fn toggle(&mut self, dir: &str) {
        if !self.expanded.remove(dir) {
            self.expanded.insert(dir.to_owned());
        }
    }
}

struct Fichiers;

impl Plugin for Fichiers {
    fn command(name: &str, _arguments: Vec<String>) -> Result<Option<String>, String> {
        Err(format!("commande inconnue : {name}"))
    }

    fn panel_opened(panel: PanelId, _kind: &str) {
        TREE.with_borrow_mut(|tree| {
            if tree.root.is_none() {
                tree.root = files::project();
            }
            tree.panels.insert(panel);
            tree.render();
        });
    }

    fn panel_activated(_panel: PanelId, value: &str) {
        TREE.with_borrow_mut(|tree| {
            if tree.is_dir(value) {
                if tree.root.as_deref() != Some(value) {
                    tree.toggle(value);
                    tree.render();
                }
            } else {
                let _ = execute(&format!("file open {}", quote(value)));
            }
        });
    }

    fn panel_key(panel: PanelId, key: &str, value: Option<&str>) {
        let Some(path) = value else {
            return;
        };
        TREE.with_borrow_mut(|tree| match key {
            "right" if tree.is_dir(path) && !tree.expanded.contains(path) => {
                tree.toggle(path);
                tree.render();
            }
            "left" if tree.expanded.contains(path) => {
                tree.toggle(path);
                tree.render();
            }
            "left" => {
                if let Some(up) = parent(path).filter(|_| tree.root.as_deref() != Some(path)) {
                    let _ = select_line(panel, up);
                }
            }
            "space" if !tree.is_dir(path) => {
                let _ = execute(&format!("file open --preview {}", quote(path)));
            }
            "f2" if tree.root.as_deref() != Some(path) => {
                let line = format!("explorer rename {} {}", quote(path), quote(path));
                let _ = execute(&format!("ui command-line {}", quote(&line)));
            }
            "delete" if tree.root.as_deref() != Some(path) => {
                let _ = execute(&format!("explorer delete {}", quote(path)));
            }
            _ => {}
        });
    }

    fn event(event: Event) {
        TREE.with_borrow_mut(|tree| match event {
            Event::FilesChanged(paths) => {
                // Dossiers à relire : ceux qui ont changé, et ceux des fichiers changés.
                for path in &paths {
                    tree.children.remove(path);
                    if let Some(dir) = parent(path) {
                        tree.children.remove(dir);
                    }
                }
                tree.render();
            }
            Event::GitChanged => {
                // L'état Git est donné avec les entrées : tous les dossiers lus sont relus.
                tree.children.clear();
                tree.render();
            }
            Event::Reveal(path) => {
                let Some(root) = tree.root.clone() else {
                    return;
                };
                let mut dir = parent(&path).map(ToOwned::to_owned);
                while let Some(d) = dir {
                    if !d.starts_with(&root) {
                        break;
                    }
                    tree.expanded.insert(d.clone());
                    dir = parent(&d).map(ToOwned::to_owned);
                }
                tree.render();
                for panel in tree.panels.clone() {
                    let _ = select_line(panel, &path);
                }
            }
            _ => {}
        });
    }
}

cupride_plugin_sdk::plugin!(Fichiers);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chemins() {
        assert_eq!(join("/p", "a"), "/p/a");
        assert_eq!(join("/p/", "a"), "/p/a");
        assert_eq!(join(r"C:\p", "a"), r"C:\p\a");
        assert_eq!(parent("/p/a/b"), Some("/p/a"));
        assert_eq!(parent(r"C:\p\a"), Some(r"C:\p"));
        assert_eq!(quote(r#"a "b"\c"#), r#""a \"b\"\\c""#);
    }
}
