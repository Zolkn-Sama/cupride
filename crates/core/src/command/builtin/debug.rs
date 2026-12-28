//! Groupe `debug` : sessions de débogage (DAP), configurations du projet
//! (`.cupride/debug.toml`).

use clap::Arg;

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry, CommandResult};
use crate::debug::{Control, DEBUG_FILE, DebugConfig, Request, configs::TEMPLATE};
use crate::editor::Editor;

fn failed(message: String) -> CommandError {
    CommandError::Failed(message)
}

/// Lance la configuration `name` (sinon la première) du projet.
fn start(editor: &mut Editor, name: Option<&str>) -> CommandResult {
    let file = editor.debug_configs().map_err(failed)?;
    let Some(config) = file.get(name).cloned() else {
        let known: Vec<&str> = file
            .configurations
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        return Err(failed(if known.is_empty() {
            format!("aucune configuration de débogage : debug init crée {DEBUG_FILE}")
        } else {
            format!(
                "configuration « {} » inconnue ; configurations : {}",
                name.unwrap_or_default(),
                known.join(", ")
            )
        }));
    };
    editor.debug_start(&config).map_err(failed)?;
    show_panels(editor);
    Ok(CommandOutput::None)
}

/// À la première session, les panneaux du débogueur s'ouvrent à côté de l'éditeur.
fn show_panels(editor: &mut Editor) {
    let editing = editor
        .active_panel()
        .is_some_and(|p| editor.panel_document(p).is_some());
    if editing && !editor.debug_panels_open() {
        editor.open_debug_panels();
    }
}

/// Texte de plusieurs mots.
fn text_arg(help: &'static str) -> Arg {
    Arg::new("texte")
        .num_args(1..)
        .required(true)
        .action(clap::ArgAction::Append)
        .allow_hyphen_values(true)
        .help(help)
}

fn text(args: &clap::ArgMatches) -> String {
    args.get_many::<String>("texte")
        .map(|values| values.cloned().collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(
        CommandDef::new(
            "debug",
            "start",
            "Lance une session de débogage (configuration du projet, la première par défaut)",
            |editor, args| {
                let name = args.get_one::<String>("nom").map(String::as_str);
                start(editor, name)
            },
        )
        .arg(Arg::new("nom").help("Nom de la configuration (.cupride/debug.toml)")),
    )?;

    registry.register(
        CommandDef::new(
            "debug",
            "attach",
            "Se rattache au processus indiqué, avec l'adaptateur du langage du fichier actif",
            |editor, args| {
                let pid: u32 = *args.get_one("pid").expect("argument requis");
                let config = DebugConfig {
                    name: format!("processus {pid}"),
                    request: Request::Attach,
                    pid: Some(pid),
                    adapter: args.get_one::<String>("adaptateur").cloned(),
                    ..DebugConfig::default()
                };
                editor.debug_start(&config).map_err(failed)?;
                show_panels(editor);
                Ok(CommandOutput::None)
            },
        )
        .arg(
            Arg::new("pid")
                .required(true)
                .value_parser(clap::value_parser!(u32))
                .help("Identifiant du processus"),
        )
        .arg(
            Arg::new("adaptateur")
                .long("adapter")
                .value_name("programme")
                .help("Programme de l'adaptateur (par défaut : celui du langage du fichier actif)"),
        ),
    )?;

    registry.register(CommandDef::new(
        "debug",
        "stop",
        "Termine la session de débogage (le programme lancé est arrêté)",
        |editor, _| {
            editor.debug_stop().map_err(failed)?;
            Ok(CommandOutput::None)
        },
    ))?;

    registry.register(CommandDef::new(
        "debug",
        "continue",
        "Continue jusqu'au prochain arrêt ; sans session, lance la première configuration du projet",
        |editor, _| {
            if !editor.debugger().is_active() {
                return start(editor, None);
            }
            editor.debug_control(Control::Continue).map_err(failed)?;
            Ok(CommandOutput::None)
        },
    ))?;
    for (name, control, description) in [
        ("pause", Control::Pause, "Met le programme en pause"),
        (
            "next",
            Control::StepOver,
            "Passe à la ligne suivante, sans entrer dans les appels",
        ),
        ("step-in", Control::StepIn, "Entre dans l'appel de la ligne"),
        ("step-out", Control::StepOut, "Sort de la fonction en cours"),
    ] {
        registry.register(CommandDef::new(
            "debug",
            name,
            description,
            move |editor, _| {
                editor.debug_control(control).map_err(failed)?;
                Ok(CommandOutput::None)
            },
        ))?;
    }
    registry.register(
        CommandDef::new(
            "debug",
            "eval",
            "Évalue une expression dans le cadre choisi ; le résultat va à la console de débogage",
            |editor, args| {
                editor.debug_evaluate(&text(args)).map_err(failed)?;
                Ok(CommandOutput::None)
            },
        )
        .arg(text_arg("Expression, dans le langage du programme")),
    )?;
    registry.register(
        CommandDef::new(
            "debug",
            "watch",
            "Surveille une expression : réévaluée à chaque arrêt",
            |editor, args| {
                editor.debug_watch(&text(args));
                Ok(CommandOutput::None)
            },
        )
        .arg(text_arg("Expression")),
    )?;
    registry.register(
        CommandDef::new(
            "debug",
            "unwatch",
            "Ne surveille plus l'expression numéro N (à partir de 1)",
            |editor, args| {
                let index: usize = *args.get_one("numero").expect("argument requis");
                if index == 0 || !editor.debug_unwatch(index - 1) {
                    return Err(failed(format!("pas d'expression surveillée n° {index}")));
                }
                Ok(CommandOutput::None)
            },
        )
        .arg(
            Arg::new("numero")
                .required(true)
                .value_parser(clap::value_parser!(usize))
                .help("Numéro de l'expression"),
        ),
    )?;
    registry.register(
        CommandDef::new(
            "debug",
            "frame",
            "Choisit le cadre N de la pile d'appels (0 : en haut) : variables et ligne montrées",
            |editor, args| {
                let index: usize = *args.get_one("numero").expect("argument requis");
                let id = editor
                    .debugger()
                    .session()
                    .and_then(|s| s.frames().get(index))
                    .map(|f| f.id)
                    .ok_or_else(|| failed(format!("pas de cadre n° {index}")))?;
                editor.debug_select_frame(id);
                Ok(CommandOutput::None)
            },
        )
        .arg(
            Arg::new("numero")
                .required(true)
                .value_parser(clap::value_parser!(usize))
                .help("Numéro du cadre"),
        ),
    )?;
    registry.register(CommandDef::new(
        "debug",
        "panels",
        "Affiche les panneaux du débogueur : variables, expressions surveillées, pile, console",
        |editor, _| {
            editor.open_debug_panels();
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(CommandDef::new(
        "debug",
        "clear",
        "Vide la console de débogage",
        |editor, _| {
            editor.debugger_mut().clear_console();
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(CommandDef::new(
        "debug",
        "restart",
        "Relance la session (la dernière configuration lancée)",
        |editor, _| {
            editor.debug_restart().map_err(failed)?;
            Ok(CommandOutput::None)
        },
    ))?;

    registry.register(CommandDef::new(
        "debug",
        "list",
        "Configurations de débogage du projet",
        |editor, _| {
            let file = editor.debug_configs().map_err(failed)?;
            if file.configurations.is_empty() {
                return Ok(CommandOutput::message(format!(
                    "aucune configuration : debug init crée {DEBUG_FILE}"
                )));
            }
            let lines: Vec<String> = file
                .configurations
                .iter()
                .map(|c| {
                    let what = match c.request {
                        Request::Launch => c.program.clone().unwrap_or_default(),
                        Request::Attach => {
                            format!(
                                "rattachement{}",
                                c.pid.map(|p| format!(" à {p}")).unwrap_or_default()
                            )
                        }
                    };
                    format!("{} : {what}", c.name)
                })
                .collect();
            Ok(CommandOutput::message(lines.join("\n")))
        },
    ))?;

    registry.register(CommandDef::new(
        "debug",
        "init",
        "Crée les configurations de débogage du projet (.cupride/debug.toml) et les ouvre",
        |editor, _| {
            let path = editor.task_root().join(DEBUG_FILE);
            if !path.exists() {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir).map_err(|source| crate::DocumentError::Io {
                        path: dir.to_owned(),
                        source,
                    })?;
                }
                std::fs::write(&path, TEMPLATE).map_err(|source| crate::DocumentError::Io {
                    path: path.clone(),
                    source,
                })?;
            }
            editor.open(&path)?;
            Ok(CommandOutput::message(format!("{} ouvert", path.display())))
        },
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::debug::testing::{fake, wait_until};
    use crate::editor::Editor;

    #[test]
    fn commandes() {
        let dir = tempfile::tempdir().unwrap();
        let mut editor = Editor::new();
        editor.set_project(dir.path()).unwrap();
        let project = editor.project().unwrap().to_owned();
        let received = fake(&mut editor, PathBuf::from("/src/main.c"));
        assert!(
            editor
                .execute("debug start")
                .unwrap_err()
                .to_string()
                .contains("debug init")
        );
        editor.execute("debug init").unwrap();
        assert!(dir.path().join(".cupride/debug.toml").exists());
        std::fs::write(
            dir.path().join(".cupride/debug.toml"),
            "[[configuration]]\nname = \"Démo\"\nadapter = \"faux\"\nprogram = \"${project}/demo\"\n",
        )
        .unwrap();
        assert!(editor.execute("debug list").is_ok());
        assert!(
            editor
                .execute("debug start autre")
                .unwrap_err()
                .to_string()
                .contains("Démo")
        );
        editor.execute("debug start").unwrap();
        wait_until(&mut editor, |e| !e.debugger().is_active());
        let launch = received.lock().unwrap().clone().unwrap().lock().unwrap()[1].clone();
        assert_eq!(launch.1["program"], format!("{}/demo", project.display()));
        assert!(editor.execute("debug stop").is_err());
        editor.execute("debug attach 4242 --adapter faux").unwrap();
        wait_until(&mut editor, |e| !e.debugger().is_active());
        let attach = received.lock().unwrap().clone().unwrap().lock().unwrap()[1].clone();
        assert_eq!(
            (attach.0.as_str(), attach.1["pid"].clone()),
            ("attach", 4242.into())
        );
    }
}
