//! Groupe `plugin` : gérer les plugins installés. Les plugins sont exécutés par l'application,
//! qui fait les actions demandées.

use clap::Arg;

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};
use crate::ui_request::{PluginAction, UiRequest};

/// Action à partir du nom du plugin.
type MakeAction = fn(String) -> PluginAction;

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "plugin",
        "list",
        "Plugins installés : état, version, temps de chargement et mémoire",
        |editor, _| {
            editor.request_ui(UiRequest::Plugin(PluginAction::List));
            Ok(CommandOutput::None)
        },
    ))?;
    let actions: [(&str, &str, MakeAction); 5] = [
        (
            "permissions",
            "Permissions déclarées par un plugin, et celles accordées",
            PluginAction::Permissions,
        ),
        (
            "grant",
            "Accorde à un plugin toutes les permissions de son manifeste",
            PluginAction::Grant,
        ),
        (
            "enable",
            "Réactive un plugin : il sera chargé à son prochain déclencheur",
            PluginAction::Enable,
        ),
        (
            "disable",
            "Désactive un plugin : il est déchargé, ses commandes restent sans effet",
            PluginAction::Disable,
        ),
        (
            "reload",
            "Recharge un plugin depuis son dossier (développement)",
            PluginAction::Reload,
        ),
    ];
    for (name, description, action) in actions {
        registry.register(
            CommandDef::new("plugin", name, description, move |editor, args| {
                let plugin: &String = args.get_one("nom").expect("argument requis");
                editor.request_ui(UiRequest::Plugin(action(plugin.clone())));
                Ok(CommandOutput::None)
            })
            .arg(Arg::new("nom").required(true).help("Nom du plugin")),
        )?;
    }
    registry.register(
        CommandDef::new(
            "plugin",
            "revoke",
            "Retire une permission à un plugin (clipboard, commands, documents.write, files:<portée>…)",
            |editor, args| {
                let plugin: &String = args.get_one("nom").expect("argument requis");
                let permission: &String = args.get_one("permission").expect("argument requis");
                editor.request_ui(UiRequest::Plugin(PluginAction::Revoke {
                    plugin: plugin.clone(),
                    permission: permission.clone(),
                }));
                Ok(CommandOutput::None)
            },
        )
        .arg(Arg::new("nom").required(true).help("Nom du plugin"))
        .arg(
            Arg::new("permission")
                .required(true)
                .help("Permission à retirer, telle que l'affiche plugin permissions"),
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::editor::Editor;
    use crate::ui_request::{PluginAction, UiRequest};

    #[test]
    fn demandes_a_l_application() {
        let mut e = Editor::new();
        e.execute("plugin grant bonjour").unwrap();
        e.execute("plugin revoke bonjour clipboard").unwrap();
        e.execute("plugin list").unwrap();
        assert_eq!(
            e.take_ui_requests(),
            [
                UiRequest::Plugin(PluginAction::Grant("bonjour".to_owned())),
                UiRequest::Plugin(PluginAction::Revoke {
                    plugin: "bonjour".to_owned(),
                    permission: "clipboard".to_owned()
                }),
                UiRequest::Plugin(PluginAction::List),
            ]
        );
    }
}
