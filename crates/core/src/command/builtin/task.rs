//! Groupe `task` : tâches du projet (`.cupride/tasks.toml`), lancées dans un terminal.

use clap::Arg;

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry, CommandResult};
use crate::editor::Editor;
use crate::tasks::{TASKS_FILE, TaskFile};
use crate::ui_request::{TaskRun, UiRequest};

/// Largeur du panneau des problèmes, en part de la fenêtre.
const PROBLEMS_WIDTH: f32 = 0.3;

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "task",
        "list",
        "Tâches du projet (.cupride/tasks.toml) : nom et commande",
        |editor, _| {
            let file = load(editor)?;
            if file.tasks.is_empty() {
                return Ok(CommandOutput::message(format!(
                    "aucune tâche : les décrire dans {TASKS_FILE}"
                )));
            }
            let lines: Vec<String> = file
                .tasks
                .iter()
                .map(|t| format!("{} : {}", t.name, t.command))
                .collect();
            Ok(CommandOutput::message(lines.join("\n")))
        },
    ))?;

    registry.register(
        CommandDef::new(
            "task",
            "run",
            "Lance une tâche du projet dans un terminal ; ses erreurs vont au panneau des problèmes",
            |editor, args| {
                let name: &String = args.get_one("nom").expect("argument requis");
                run(editor, name)
            },
        )
        .arg(Arg::new("nom").required(true).help("Nom de la tâche")),
    )?;

    registry.register(CommandDef::new(
        "task",
        "rerun",
        "Relance la dernière tâche lancée",
        |editor, _| {
            let name = editor.last_task.clone().ok_or_else(|| {
                CommandError::Failed("aucune tâche lancée : task run <nom>".to_owned())
            })?;
            run(editor, &name)
        },
    ))?;

    registry.register(CommandDef::new(
        "ui",
        "problems",
        "Affiche le panneau des erreurs reconnues dans la sortie de la dernière tâche",
        |editor, _| {
            editor.show_side_panel(crate::layout::PanelKind::PROBLEMS, PROBLEMS_WIDTH);
            Ok(CommandOutput::None)
        },
    ))?;
    Ok(())
}

fn load(editor: &Editor) -> Result<TaskFile, CommandError> {
    TaskFile::load(&editor.task_root()).map_err(CommandError::Failed)
}

fn run(editor: &mut Editor, name: &str) -> CommandResult {
    let file = load(editor)?;
    let Some(task) = file.get(name) else {
        let known: Vec<&str> = file.tasks.iter().map(|t| t.name.as_str()).collect();
        let hint = if known.is_empty() {
            format!("aucune tâche dans {TASKS_FILE}")
        } else {
            format!("tâches : {}", known.join(", "))
        };
        return Err(CommandError::Failed(format!(
            "tâche inconnue : « {name} » ({hint})"
        )));
    };
    let root = editor.task_root();
    editor.last_task = Some(task.name.clone());
    editor.request_ui(UiRequest::RunTask(TaskRun {
        name: task.name.clone(),
        command: task.command.clone(),
        cwd: task.cwd.as_ref().map_or(root.clone(), |c| root.join(c)),
        env: task
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    }));
    Ok(CommandOutput::None)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::editor::Editor;
    use crate::layout::PanelKind;
    use crate::ui_request::UiRequest;

    fn project() -> (tempfile::TempDir, Editor) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(".cupride")).unwrap();
        fs::write(
            dir.path().join(".cupride/tasks.toml"),
            "[[task]]\nname = \"build\"\ncommand = \"cargo build\"\n\n[[task]]\nname = \"test\"\ncommand = \"cargo test\"\ncwd = \"core\"\nenv = { A = \"1\" }\n",
        )
        .unwrap();
        let mut editor = Editor::new();
        editor.set_project(dir.path()).unwrap();
        (dir, editor)
    }

    #[test]
    fn lancer_et_relancer() {
        let (_dir, mut e) = project();
        assert!(e.execute("task rerun").is_err(), "rien n'a été lancé");
        let list = e.execute("task list").unwrap();
        assert!(format!("{list:?}").contains("build : cargo build"));
        e.execute("task run test").unwrap();
        let requests = e.take_ui_requests();
        let [UiRequest::RunTask(run)] = &requests[..] else {
            panic!("{requests:?}");
        };
        assert_eq!(run.command, "cargo test");
        assert_eq!(run.cwd, e.project().unwrap().join("core"));
        assert_eq!(run.env, [("A".to_owned(), "1".to_owned())]);
        e.execute("task rerun").unwrap();
        assert!(matches!(&e.take_ui_requests()[..], [UiRequest::RunTask(r)] if r.name == "test"));
        let error = e.execute("task run deploy").unwrap_err().to_string();
        assert!(error.contains("build, test"), "{error}");
    }

    #[test]
    fn erreurs_de_la_sortie_dans_le_panneau() {
        let (_dir, mut e) = project();
        let found = e.set_task_output(
            "build",
            "error[E0425]: cannot find value `x`\n --> src/main.rs:2:5\n",
        );
        assert_eq!(found, 1);
        let list = e.location_list(PanelKind::PROBLEMS).unwrap();
        assert_eq!(list.files[0].path, e.project().unwrap().join("src/main.rs"));
        assert_eq!(list.files[0].items[0].line, 2);
        e.execute("ui problems").unwrap();
        let panel = e.active_panel().unwrap();
        assert_eq!(
            e.workspace().panel(panel).unwrap().kind().as_str(),
            PanelKind::PROBLEMS
        );
    }
}
