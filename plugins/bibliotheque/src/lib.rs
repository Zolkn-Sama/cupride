//! Bibliothèque de paquets de CuprIDE, écrite comme un plugin (et distribuée comme un paquet).
//!
//! Le panneau `bibliotheque.parcourir` montre les nouveautés, les paquets populaires et les
//! catégories ; une catégorie, une recherche (`bibliotheque chercher <texte>`), puis la fiche
//! d'un paquet : description, permissions, versions, dépendances. « Installer » lance
//! `pkg install` ; ← ou Retour arrière revient à la vue précédente.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use cupride_plugin_sdk::{
    Color, Line, Package, PanelId, Plugin, execute, packages, select_line, set_panel,
    set_panel_title,
};

/// Paquets montrés dans les sections de l'accueil.
const SECTION: usize = 5;

/// Ce que montre le panneau.
#[derive(Debug, Clone, PartialEq, Eq)]
enum View {
    Home,
    Category(String),
    Search(String),
    Details(String),
}

#[derive(Debug, Default)]
struct State {
    panels: BTreeSet<PanelId>,
    /// Vues précédentes, pour revenir.
    history: Vec<View>,
    view: Option<View>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn kind_label(kind: &str) -> &str {
    match kind {
        "plugin" => "plugin",
        "language" => "langage",
        "theme" => "thème",
        "keymap" => "raccourcis",
        other => other,
    }
}

/// Ligne d'un paquet dans une liste.
fn package_line(package: &Package) -> Line {
    let mut line = Line::new()
        .bold(&package.name)
        .colored(&format!(" {}", package.version), Color::Muted)
        .text(&format!("  {}", package.description));
    if package.installed.is_some() {
        line = line.colored("  ✓ installé", Color::Accent);
    }
    line.value(&format!("paquet:{}", package.name)).indent(1)
}

/// Paquets qui correspondent à `query` (nom, description, catégorie, mots-clés).
fn matches(package: &Package, query: &str) -> bool {
    let query = query.to_lowercase();
    package.name.contains(&query)
        || package.description.to_lowercase().contains(&query)
        || package.category.to_lowercase().contains(&query)
        || package
            .keywords
            .iter()
            .any(|k| k.to_lowercase().contains(&query))
}

/// Lignes de la vue `view` pour les paquets `all`.
fn render(view: &View, all: &[Package]) -> (String, Vec<Line>) {
    let back = || {
        Line::new()
            .colored("← Retour", Color::Muted)
            .value("retour")
    };
    if all.is_empty() {
        return (
            "Bibliothèque".to_owned(),
            vec![
                Line::new().bold("Aucun paquet dans l'index"),
                Line::new().colored(
                    "pkg update pour lire le registre ([packages] registry)",
                    Color::Muted,
                ),
            ],
        );
    }
    match view {
        View::Home => {
            let mut lines = vec![Line::new().bold("Nouveautés")];
            let mut recent: Vec<&Package> = all.iter().collect();
            recent.sort_by(|a, b| b.published.cmp(&a.published).then(a.name.cmp(&b.name)));
            lines.extend(recent.iter().take(SECTION).map(|p| package_line(p)));
            lines.push(Line::new());
            lines.push(Line::new().bold("Populaires"));
            let mut popular: Vec<&Package> = all.iter().collect();
            popular.sort_by(|a, b| b.downloads.cmp(&a.downloads).then(a.name.cmp(&b.name)));
            lines.extend(popular.iter().take(SECTION).map(|p| package_line(p)));
            lines.push(Line::new());
            lines.push(Line::new().bold("Catégories"));
            let mut categories: BTreeMap<&str, usize> = BTreeMap::new();
            for package in all {
                *categories.entry(package.category.as_str()).or_default() += 1;
            }
            for (category, count) in categories {
                lines.push(
                    Line::new()
                        .text(category)
                        .colored(&format!(" ({count})"), Color::Muted)
                        .value(&format!("categorie:{category}"))
                        .indent(1),
                );
            }
            ("Bibliothèque".to_owned(), lines)
        }
        View::Category(category) => {
            let mut lines = vec![back(), Line::new().bold(category)];
            lines.extend(
                all.iter()
                    .filter(|p| &p.category == category)
                    .map(package_line),
            );
            (format!("Bibliothèque — {category}"), lines)
        }
        View::Search(query) => {
            let found: Vec<&Package> = all.iter().filter(|p| matches(p, query)).collect();
            let mut lines = vec![
                back(),
                Line::new().bold(&format!("« {query} » : {} paquet(s)", found.len())),
            ];
            lines.extend(found.into_iter().map(package_line));
            (format!("Bibliothèque — {query}"), lines)
        }
        View::Details(name) => {
            let Some(package) = all.iter().find(|p| &p.name == name) else {
                return (
                    "Bibliothèque".to_owned(),
                    vec![back(), Line::new().text("Paquet introuvable")],
                );
            };
            let field = |label: &str, value: &str| {
                Line::new()
                    .colored(&format!("{label} : "), Color::Muted)
                    .text(value)
                    .indent(1)
            };
            let mut lines = vec![
                back(),
                Line::new()
                    .bold(&package.name)
                    .colored(&format!(" {}", package.version), Color::Muted),
                Line::new().text(&package.description).indent(1),
                Line::new(),
                field("Type", kind_label(&package.kind)),
                field("Catégorie", &package.category),
                field("Licence", &package.license),
            ];
            if !package.authors.is_empty() {
                lines.push(field("Auteurs", &package.authors.join(", ")));
            }
            lines.push(field("Téléchargements", &package.downloads.to_string()));
            lines.push(field("Publié le", &package.published));
            lines.push(field("Versions", &package.versions.join(", ")));
            lines.push(field(
                "Dépendances",
                &if package.dependencies.is_empty() {
                    "aucune".to_owned()
                } else {
                    package.dependencies.join(", ")
                },
            ));
            if package.permissions.is_empty() {
                lines.push(field("Permissions", "aucune"));
            } else {
                lines.push(
                    Line::new()
                        .colored("Permissions :", Color::Warning)
                        .indent(1),
                );
                for permission in &package.permissions {
                    lines.push(Line::new().text(permission).indent(2));
                }
            }
            lines.push(Line::new());
            match &package.installed {
                Some(version) if *version == package.version => {
                    lines.push(
                        Line::new().colored(&format!("✓ Installé ({version})"), Color::Accent),
                    );
                    lines.push(
                        Line::new()
                            .text("Désinstaller")
                            .value(&format!("supprimer:{name}")),
                    );
                }
                Some(version) => {
                    lines
                        .push(Line::new().colored(&format!("Installé : {version}"), Color::Accent));
                    lines.push(
                        Line::new()
                            .bold(&format!("Mettre à jour vers {}", package.version))
                            .value(&format!("maj:{name}")),
                    );
                }
                None => {
                    let label = if package.permissions.is_empty() {
                        "Installer".to_owned()
                    } else {
                        "Installer (en accordant les permissions ci-dessus)".to_owned()
                    };
                    lines.push(Line::new().bold(&label).value(&format!("installer:{name}")));
                }
            }
            (format!("Bibliothèque — {name}"), lines)
        }
    }
}

impl State {
    fn show(&mut self, view: View) {
        if let Some(current) = self.view.take()
            && current != view
        {
            self.history.push(current);
        }
        self.view = Some(view);
        self.render();
    }

    fn back(&mut self) {
        self.view = Some(self.history.pop().unwrap_or(View::Home));
        self.render();
    }

    fn render(&self) {
        let view = self.view.clone().unwrap_or(View::Home);
        let (title, lines) = render(&view, &packages());
        for panel in &self.panels {
            let _ = set_panel(*panel, lines.clone());
            let _ = set_panel_title(*panel, &title);
        }
    }

    fn activate(&mut self, panel: PanelId, value: &str) {
        let (action, name) = value.split_once(':').unwrap_or((value, ""));
        match action {
            "retour" => self.back(),
            "categorie" => self.show(View::Category(name.to_owned())),
            "paquet" => {
                self.show(View::Details(name.to_owned()));
                let _ = select_line(panel, &format!("installer:{name}"));
            }
            // Les permissions sont montrées dans la fiche : le clic les accorde.
            "installer" => run(&format!("pkg install {name} --yes")),
            "maj" => run(&format!("pkg update {name} --yes")),
            "supprimer" => run(&format!("pkg remove {name}")),
            _ => {}
        }
    }
}

fn run(line: &str) {
    if let Err(error) = execute(line) {
        cupride_plugin_sdk::warn(&format!("{line} : {error:?}"));
    }
}

struct Bibliotheque;

impl Plugin for Bibliotheque {
    fn command(name: &str, arguments: Vec<String>) -> Result<Option<String>, String> {
        match name {
            "ouvrir" => {
                run("panel open bibliotheque.parcourir");
                Ok(None)
            }
            "chercher" => {
                let query = arguments.join(" ");
                STATE.with_borrow_mut(|state| {
                    if state.panels.is_empty() {
                        run("panel open bibliotheque.parcourir");
                    }
                    state.show(if query.is_empty() {
                        View::Home
                    } else {
                        View::Search(query)
                    });
                });
                Ok(None)
            }
            other => Err(format!("commande inconnue : {other}")),
        }
    }

    fn panel_opened(panel: PanelId, _kind: &str) {
        STATE.with_borrow_mut(|state| {
            state.panels.insert(panel);
            state.render();
        });
    }

    fn panel_activated(panel: PanelId, value: &str) {
        STATE.with_borrow_mut(|state| state.activate(panel, value));
    }

    fn panel_key(_panel: PanelId, key: &str, _value: Option<&str>) {
        if key == "left" || key == "backspace" {
            STATE.with_borrow_mut(State::back);
        }
    }
}

cupride_plugin_sdk::plugin!(Bibliotheque);

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, category: &str, downloads: u64, published: &str) -> Package {
        Package {
            name: name.to_owned(),
            version: "1.0.0".to_owned(),
            kind: "language".to_owned(),
            description: format!("Le paquet {name}"),
            category: category.to_owned(),
            keywords: vec!["tree-sitter".to_owned()],
            license: "MIT".to_owned(),
            authors: vec![],
            downloads,
            published: published.to_owned(),
            versions: vec!["1.0.0".to_owned()],
            dependencies: vec![],
            permissions: vec![],
            installed: None,
        }
    }

    fn values(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .filter_map(|l| {
                format!("{l:?}")
                    .split("value: Some(\"")
                    .nth(1)
                    .map(|v| v.split('"').next().unwrap_or_default().to_owned())
            })
            .collect()
    }

    #[test]
    fn vues() {
        let all = vec![
            package("java", "langages", 10, "2026-12-01"),
            package("go", "langages", 50, "2026-11-01"),
            package("nuit", "thèmes", 5, "2026-12-20"),
        ];
        let (_, home) = render(&View::Home, &all);
        let home = values(&home);
        // Nouveautés d'abord (nuit, la plus récente), puis populaires (go en tête), puis
        // catégories.
        assert_eq!(home[0], "paquet:nuit");
        assert_eq!(home[3], "paquet:go");
        assert!(home.contains(&"categorie:thèmes".to_owned()));
        let (_, category) = render(&View::Category("langages".to_owned()), &all);
        assert_eq!(values(&category), ["retour", "paquet:java", "paquet:go"]);
        let (_, search) = render(&View::Search("jav".to_owned()), &all);
        assert_eq!(values(&search), ["retour", "paquet:java"]);
        let (title, details) = render(&View::Details("java".to_owned()), &all);
        assert_eq!(title, "Bibliothèque — java");
        assert_eq!(
            values(&details).last().map(String::as_str),
            Some("installer:java")
        );
        assert!(render(&View::Home, &[]).1.len() == 2);
    }
}
