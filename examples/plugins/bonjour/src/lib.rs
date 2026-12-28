//! Plugin d'exemple de CuprIDE : ce que montre `docs/plugins.md`, pas à pas.
//!
//! - commande `bonjour dire [qui]` : une notification ;
//! - commande `bonjour mots` : nombre de mots du document actif ;
//! - élément `bonjour.mots` de la barre d'état, tenu à jour quand le document change ;
//! - panneau `bonjour.plan` : titres du document Markdown actif ; Entrée sur un titre y va.

use cupride_plugin_sdk::{
    Color, Event, Line, PanelId, Plugin, active_document, execute, notify, set_panel, set_status,
    text,
};

struct Bonjour;

/// Nombre de mots d'un texte.
fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

/// Titres Markdown d'un texte : (ligne à partir de 1, niveau, titre).
fn headings(text: &str) -> Vec<(usize, usize, String)> {
    let mut fenced = false;
    text.lines()
        .enumerate()
        .filter_map(|(index, line)| {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
                return None;
            }
            if fenced {
                return None;
            }
            let level = line.chars().take_while(|c| *c == '#').count();
            let title = line.get(level..)?.strip_prefix(' ')?;
            (1..=6)
                .contains(&level)
                .then(|| (index + 1, level, title.trim().to_owned()))
        })
        .collect()
}

/// Met à jour le nombre de mots du document actif dans la barre d'état.
fn refresh_status() {
    let count = active_document()
        .and_then(|d| text(d.id).ok())
        .map(|t| words(&t));
    let label = count.map_or_else(String::new, |n| format!("{n} mots"));
    let _ = set_status("mots", &label);
}

impl Plugin for Bonjour {
    fn activate(_api_version: &str) -> Result<(), String> {
        refresh_status();
        Ok(())
    }

    fn command(name: &str, arguments: Vec<String>) -> Result<Option<String>, String> {
        match name {
            "dire" => {
                let who = if arguments.is_empty() {
                    "le monde".to_owned()
                } else {
                    arguments.join(" ")
                };
                notify(&format!("Bonjour, {who} !"));
                Ok(None)
            }
            "mots" => {
                let document = active_document().ok_or("aucun document actif")?;
                let text = text(document.id).map_err(|e| format!("{e:?}"))?;
                Ok(Some(format!("{} : {} mots", document.name, words(&text))))
            }
            other => Err(format!("commande inconnue : {other}")),
        }
    }

    fn event(event: Event) {
        if let Event::Changed(_) | Event::FocusChanged(_) = event {
            refresh_status();
        }
    }

    fn panel_opened(panel: PanelId, _kind: &str) {
        let Some(document) = active_document() else {
            let _ = set_panel(
                panel,
                vec![Line::new().colored("Aucun document", Color::Muted)],
            );
            return;
        };
        let content = text(document.id).unwrap_or_default();
        let mut lines = vec![Line::new().bold(&document.name)];
        for (line, level, title) in headings(&content) {
            lines.push(
                Line::new()
                    .colored("#".repeat(level).as_str(), Color::Accent)
                    .text(" ")
                    .text(&title)
                    .value(&line.to_string())
                    .indent(level as u32 - 1),
            );
        }
        if lines.len() == 1 {
            lines.push(Line::new().colored("Aucun titre", Color::Muted));
        }
        let _ = set_panel(panel, lines);
    }

    fn panel_activated(_panel: PanelId, value: &str) {
        // Permission `commands` : aller à la ligne du titre.
        if let Err(error) = execute(&format!("edit goto {value}")) {
            cupride_plugin_sdk::warn(&format!("aller au titre : {error:?}"));
        }
    }
}

cupride_plugin_sdk::plugin!(Bonjour);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mots_et_titres() {
        assert_eq!(words("un  deux\ntrois"), 3);
        let text = "# Titre\ntexte\n## Partie\n```\n# pas un titre\n```\n#pas non plus\n";
        assert_eq!(
            headings(text),
            [(1, 1, "Titre".to_owned()), (3, 2, "Partie".to_owned())]
        );
    }
}
