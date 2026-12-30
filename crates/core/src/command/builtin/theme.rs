//! Groupe `theme` : thèmes de couleurs.

use clap::Arg;

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(
        CommandDef::new(
            "theme",
            "set",
            "Change de thème (pour cette session ; [view] theme dans la configuration pour le garder)",
            |editor, args| {
                let name: &String = args.get_one("nom").expect("argument requis");
                editor.set_theme(name)?;
                // Un aperçu en cours est confirmé.
                editor.theme_preview = None;
                Ok(CommandOutput::None)
            },
        )
        .arg(
            Arg::new("nom")
                .required(true)
                .help("Identifiant du thème : padparadscha, rubis, saphir, leuco, clair, sombre, un thème de l'utilisateur ou d'un paquet"),
        ),
    )?;

    registry.register(
        CommandDef::new(
            "theme",
            "preview",
            "Essaie un thème sans le choisir : « theme set » le garde, « theme cancel » revient au précédent",
            |editor, args| {
                let name: &String = args.get_one("nom").expect("argument requis");
                let previous = editor.theme().to_owned();
                editor.set_theme(name)?;
                // Plusieurs aperçus de suite : on revient au thème d'avant le premier.
                editor.theme_preview.get_or_insert(previous);
                Ok(CommandOutput::message(format!(
                    "aperçu du thème « {} » : « theme set {} » pour le garder, « theme cancel » pour revenir",
                    editor.theme(),
                    editor.theme()
                )))
            },
        )
        .arg(Arg::new("nom").required(true).help("Identifiant du thème")),
    )?;

    registry.register(CommandDef::new(
        "theme",
        "cancel",
        "Termine l'aperçu d'un thème : revient au thème d'avant",
        |editor, _| {
            let previous = editor
                .theme_preview
                .take()
                .ok_or_else(|| CommandError::Failed("aucun aperçu de thème en cours".into()))?;
            editor.set_theme(&previous)?;
            Ok(CommandOutput::message(format!(
                "thème « {previous} » rétabli"
            )))
        },
    ))?;

    registry.register(CommandDef::new(
        "theme",
        "list",
        "Liste les thèmes disponibles ; « > » marque le thème en cours",
        |editor, _| {
            let lines: Vec<String> = editor
                .themes()
                .iter()
                .map(|t| {
                    let mark = if t == editor.theme() { ">" } else { " " };
                    format!("{mark} {t}")
                })
                .collect();
            Ok(CommandOutput::Message(if lines.is_empty() {
                format!("> {}", editor.theme())
            } else {
                lines.join("\n")
            }))
        },
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::command::CommandOutput;
    use crate::editor::Editor;

    #[test]
    fn changer_de_theme() {
        let mut e = Editor::new();
        assert_eq!(e.theme(), "padparadscha");
        e.set_themes(vec!["clair".into(), "padparadscha".into(), "sombre".into()]);
        e.execute("theme set Clair").unwrap();
        assert_eq!(e.theme(), "clair");
        let error = e.execute("theme set sombr").unwrap_err().to_string();
        assert!(error.contains("vouliez-vous dire « sombre »"), "{error}");
        assert_eq!(
            e.execute("theme list").unwrap(),
            CommandOutput::Message("> clair\n  padparadscha\n  sombre".into())
        );
        // La configuration rechargée remet son thème.
        e.apply_config(crate::config::Config::default());
        assert_eq!(e.theme(), "padparadscha");
    }

    #[test]
    fn apercu_d_un_theme() {
        let mut e = Editor::new();
        e.set_themes(vec!["padparadscha".into(), "rubis".into(), "saphir".into()]);
        assert!(e.execute("theme cancel").is_err());
        e.execute("theme preview rubis").unwrap();
        e.execute("theme preview saphir").unwrap();
        assert_eq!(e.theme(), "saphir");
        e.execute("theme cancel").unwrap();
        assert_eq!(
            e.theme(),
            "padparadscha",
            "le thème d'avant le premier aperçu"
        );
        // Confirmé : plus rien à annuler.
        e.execute("theme preview rubis").unwrap();
        e.execute("theme set rubis").unwrap();
        assert!(e.execute("theme cancel").is_err());
        assert_eq!(e.theme(), "rubis");
        assert!(e.execute("theme preview inconnu").is_err());
    }
}
