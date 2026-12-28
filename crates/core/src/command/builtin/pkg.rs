//! Groupe `pkg` : gestionnaire de paquets (plugins, langages, thèmes, raccourcis). Les
//! opérations sont faites par l'application, en arrière-plan.

use clap::{Arg, ArgAction};

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};
use crate::ui_request::{PackageAction, UiRequest};

/// Action à partir du nom du paquet.
type MakeAction = fn(String) -> PackageAction;

fn names(args: &clap::ArgMatches) -> Vec<String> {
    args.get_many::<String>("noms")
        .map(|values| values.cloned().collect())
        .unwrap_or_default()
}

fn names_arg(required: bool, help: &'static str) -> Arg {
    Arg::new("noms")
        .num_args(if required { 1.. } else { 0.. })
        .required(required)
        .action(ArgAction::Append)
        .help(help)
}

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(
        CommandDef::new(
            "pkg",
            "install",
            "Installe des paquets et leurs dépendances (nom ou nom@versions) ; --yes accepte les permissions des plugins",
            |editor, args| {
                editor.request_ui(UiRequest::Package(PackageAction::Install {
                    names: names(args),
                    yes: args.get_flag("yes"),
                }));
                Ok(CommandOutput::message("installation en cours…"))
            },
        )
        .arg(names_arg(true, "Paquets : java, java@^0.3, java@1.2.0"))
        .arg(
            Arg::new("yes")
                .long("yes")
                .action(ArgAction::SetTrue)
                .help("Accepte les permissions demandées par les plugins installés"),
        ),
    )?;
    registry.register(
        CommandDef::new(
            "pkg",
            "update",
            "Met à jour l'index, puis les paquets indiqués (tous sans nom)",
            |editor, args| {
                editor.request_ui(UiRequest::Package(PackageAction::Update {
                    names: names(args),
                    yes: args.get_flag("yes"),
                }));
                Ok(CommandOutput::message("mise à jour en cours…"))
            },
        )
        .arg(names_arg(
            false,
            "Paquets à mettre à jour ; sans nom : tous",
        ))
        .arg(
            Arg::new("yes")
                .long("yes")
                .action(ArgAction::SetTrue)
                .help("Accepte les permissions des nouvelles versions"),
        ),
    )?;
    registry.register(
        CommandDef::new(
            "pkg",
            "search",
            "Cherche des paquets dans le registre (nom, description, catégorie, mots-clés)",
            |editor, args| {
                editor.request_ui(UiRequest::Package(PackageAction::Search(
                    names(args).join(" "),
                )));
                Ok(CommandOutput::None)
            },
        )
        .arg(names_arg(
            false,
            "Texte cherché ; sans texte : tous les paquets",
        )),
    )?;
    registry.register(CommandDef::new(
        "pkg",
        "list",
        "Paquets installés, et les mises à jour disponibles",
        |editor, _| {
            editor.request_ui(UiRequest::Package(PackageAction::List));
            Ok(CommandOutput::None)
        },
    ))?;
    let single: [(&str, &str, MakeAction); 3] = [
        (
            "remove",
            "Désinstalle un paquet (et les dépendances installées pour lui seul)",
            PackageAction::Remove,
        ),
        (
            "info",
            "Fiche d'un paquet : description, versions, dépendances, permissions",
            PackageAction::Info,
        ),
        (
            "rollback",
            "Revient à la version précédente d'un paquet",
            PackageAction::Rollback,
        ),
    ];
    for (name, description, action) in single {
        registry.register(
            CommandDef::new("pkg", name, description, move |editor, args| {
                let package: &String = args.get_one("nom").expect("argument requis");
                editor.request_ui(UiRequest::Package(action(package.clone())));
                Ok(CommandOutput::None)
            })
            .arg(Arg::new("nom").required(true).help("Nom du paquet")),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::editor::Editor;
    use crate::ui_request::{PackageAction, UiRequest};

    #[test]
    fn demandes_a_l_application() {
        let mut e = Editor::new();
        e.execute("pkg install java python@^1 --yes").unwrap();
        e.execute("pkg update").unwrap();
        e.execute("pkg search langage jvm").unwrap();
        e.execute("pkg rollback java").unwrap();
        assert!(e.execute("pkg install").is_err(), "un nom au moins");
        assert_eq!(
            e.take_ui_requests(),
            [
                UiRequest::Package(PackageAction::Install {
                    names: vec!["java".to_owned(), "python@^1".to_owned()],
                    yes: true
                }),
                UiRequest::Package(PackageAction::Update {
                    names: vec![],
                    yes: false
                }),
                UiRequest::Package(PackageAction::Search("langage jvm".to_owned())),
                UiRequest::Package(PackageAction::Rollback("java".to_owned())),
            ]
        );
    }
}
