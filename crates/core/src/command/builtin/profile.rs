//! Profils : configuration, paquets actifs et layouts nommés, par contexte de travail.

use clap::Arg;

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};

/// Nom qui désigne l'absence de profil.
const NONE: &str = "aucun";

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "profile",
        "list",
        "Liste les profils ; « > » marque le profil actif",
        |editor, _| {
            let current = editor.profile().map(ToOwned::to_owned);
            let mut lines = vec![format!(
                "{} {NONE} (configuration de l'utilisateur seule)",
                if current.is_none() { ">" } else { " " }
            )];
            for name in editor.profiles() {
                let mark = if current.as_deref() == Some(name.as_str()) {
                    ">"
                } else {
                    " "
                };
                lines.push(format!("{mark} {name}"));
            }
            Ok(CommandOutput::Message(lines.join("\n")))
        },
    ))?;

    registry.register(
        CommandDef::new(
            "profile",
            "switch",
            "Passe à un autre profil (« aucun » : la configuration de l'utilisateur seule), gardé pour les prochaines sessions",
            |editor, args| {
                let name: &String = args.get_one("nom").expect("argument requis");
                let name = (name != NONE).then_some(name.as_str());
                let messages = editor.switch_profile(name)?;
                let mut message = match name {
                    Some(name) => format!("profil « {name} » actif"),
                    None => "aucun profil : configuration de l'utilisateur seule".to_owned(),
                };
                for line in messages {
                    message.push('\n');
                    message.push_str(&line);
                }
                Ok(CommandOutput::message(message))
            },
        )
        .arg(
            Arg::new("nom")
                .required(true)
                .help("Nom du profil (voir « profile list »), ou « aucun »"),
        ),
    )?;

    registry.register(
        CommandDef::new(
            "profile",
            "create",
            "Crée un profil, et ouvre son fichier de configuration",
            |editor, args| {
                let name: &String = args.get_one("nom").expect("argument requis");
                let file = editor.create_profile(name)?;
                editor.open(&file)?;
                Ok(CommandOutput::message(format!(
                    "profil « {name} » créé : « profile switch {name} » pour l'activer"
                )))
            },
        )
        .arg(Arg::new("nom").required(true).help("Nom du nouveau profil")),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::command::CommandOutput;
    use crate::editor::Editor;

    fn message(e: &mut Editor, command: &str) -> String {
        match e.execute(command).unwrap() {
            CommandOutput::Message(m) => m,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn changer_de_profil() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config").join("config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, "[editor]\nindent_width = 2\nauto_close = false\n").unwrap();
        let mut e = Editor::new();
        e.set_config_path(Some(config.clone()));
        e.set_data_dir(Some(dir.path().join("donnees")));
        e.reload_config();
        assert!(e.profile().is_none());
        assert!(e.execute("profile switch travail").is_err(), "inconnu");
        assert!(e.execute("profile create 'pas bien'").is_err());

        message(&mut e, "profile create travail");
        let profile = dir.path().join("config/profiles/travail/config.toml");
        assert_eq!(
            e.active_document().unwrap().path(),
            Some(profile.canonicalize().unwrap().as_path())
        );
        fs::write(
            &profile,
            "[editor]\nindent_width = 8\n[packages]\ndisabled = [\"bibliotheque\"]\n",
        )
        .unwrap();
        assert_eq!(
            message(&mut e, "profile switch travail"),
            "profil « travail » actif"
        );
        assert_eq!(e.profile(), Some("travail"));
        // Le profil s'ajoute à la configuration de l'utilisateur.
        assert_eq!(e.config().editor.indent_width, 8);
        assert!(!e.config().editor.auto_close);
        assert_eq!(e.config().packages.disabled, ["bibliotheque"]);
        // Layouts nommés propres au profil.
        assert!(
            e.layouts_dir()
                .unwrap()
                .ends_with("profiles/travail/layouts")
        );
        assert!(message(&mut e, "profile list").contains("> travail"));

        // Gardé pour la prochaine session.
        let mut next = Editor::new();
        next.set_config_path(Some(config.clone()));
        next.set_data_dir(Some(dir.path().join("donnees")));
        next.reload_config();
        assert_eq!(next.profile(), Some("travail"));
        assert_eq!(next.config().editor.indent_width, 8);

        message(&mut e, "profile switch aucun");
        assert!(e.profile().is_none());
        assert_eq!(e.config().editor.indent_width, 2);
        assert!(e.layouts_dir().unwrap().ends_with("donnees/layouts"));
        assert!(message(&mut e, "profile list").starts_with("> aucun"));
    }
}
