//! Groupe `breakpoint` : points d'arrêt du fichier actif, à la ligne du curseur (ou
//! `--line N`).

use std::path::PathBuf;

use clap::{Arg, ArgAction, ArgMatches};
use cupride_text::TextBuffer;

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry, CommandResult};
use crate::debug::Breakpoint;
use crate::editor::Editor;

fn line_arg() -> Arg {
    Arg::new("line")
        .long("line")
        .value_name("N")
        .value_parser(clap::value_parser!(usize))
        .help("Ligne (à partir de 1) au lieu de celle du curseur principal")
}

fn text_arg(help: &'static str) -> Arg {
    Arg::new("texte")
        .num_args(0..)
        .action(ArgAction::Append)
        .allow_hyphen_values(true)
        .help(help)
}

fn text(args: &ArgMatches) -> Option<String> {
    let words: Vec<String> = args
        .get_many::<String>("texte")
        .map(|values| values.cloned().collect())
        .unwrap_or_default();
    let text = words.join(" ");
    (!text.trim().is_empty()).then_some(text)
}

/// Fichier actif et ligne visée (à partir de 0).
fn target(editor: &Editor, args: &ArgMatches) -> Result<(PathBuf, usize), CommandError> {
    let document = editor
        .active_document()
        .ok_or(CommandError::NoActiveDocument)?;
    let path = document
        .path()
        .ok_or_else(|| {
            CommandError::Failed("document sans fichier : l'enregistrer d'abord".to_owned())
        })?
        .to_owned();
    let last = document.buffer().len_lines().saturating_sub(1);
    let line = match args.get_one::<usize>("line") {
        Some(&line) if line >= 1 => (line - 1).min(last),
        Some(_) => return Err(CommandError::Failed("ligne à partir de 1".to_owned())),
        None => document
            .buffer()
            .byte_to_line(document.selections().primary().head)
            .unwrap_or_default(),
    };
    Ok((path, line))
}

/// Modifie (ou crée) le point d'arrêt visé.
fn modify(
    editor: &mut Editor,
    args: &ArgMatches,
    change: impl FnOnce(&mut Breakpoint),
) -> CommandResult {
    let (path, line) = target(editor, args)?;
    let mut breakpoint = editor
        .debugger()
        .breakpoints()
        .get(&path, line)
        .cloned()
        .unwrap_or_else(|| Breakpoint::at(line));
    change(&mut breakpoint);
    let description = breakpoint.describe();
    editor.set_breakpoint(&path, breakpoint);
    Ok(CommandOutput::message(format!(
        "point d'arrêt ligne {}{}",
        line + 1,
        if description.is_empty() {
            String::new()
        } else {
            format!(" : {description}")
        }
    )))
}

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(
        CommandDef::new(
            "breakpoint",
            "toggle",
            "Pose un point d'arrêt à la ligne du curseur, ou retire celui qui y est",
            |editor, args| {
                let (path, line) = target(editor, args)?;
                editor.toggle_breakpoint(&path, line);
                Ok(CommandOutput::None)
            },
        )
        .arg(line_arg()),
    )?;

    registry.register(
        CommandDef::new(
            "breakpoint",
            "condition",
            "Point d'arrêt conditionnel : le programme ne s'arrête que si l'expression est vraie (sans expression : condition retirée)",
            |editor, args| {
                let condition = text(args);
                modify(editor, args, |b| b.condition = condition)
            },
        )
        .arg(line_arg())
        .arg(text_arg("Expression, dans le langage du programme (x > 3)")),
    )?;

    registry.register(
        CommandDef::new(
            "breakpoint",
            "hit",
            "Compteur : le programme ne s'arrête qu'au passage indiqué (sans compte : retiré)",
            |editor, args| {
                let hit = text(args);
                modify(editor, args, |b| b.hit_condition = hit)
            },
        )
        .arg(line_arg())
        .arg(text_arg("Passage (3, >= 10… selon l'adaptateur)")),
    )?;

    registry.register(
        CommandDef::new(
            "breakpoint",
            "log",
            "Point de journalisation : écrit le message dans la console sans arrêter ({expression} remplacée ; sans message : point d'arrêt ordinaire)",
            |editor, args| {
                let message = text(args);
                modify(editor, args, |b| b.log_message = message)
            },
        )
        .arg(line_arg())
        .arg(text_arg("Message (x vaut {x})")),
    )?;

    for (name, enabled, description) in [
        ("enable", true, "Réactive le point d'arrêt de la ligne"),
        (
            "disable",
            false,
            "Désactive le point d'arrêt de la ligne, sans le retirer",
        ),
    ] {
        registry.register(
            CommandDef::new("breakpoint", name, description, move |editor, args| {
                let (path, line) = target(editor, args)?;
                if editor.debugger().breakpoints().get(&path, line).is_none() {
                    return Err(CommandError::Failed(format!(
                        "pas de point d'arrêt ligne {}",
                        line + 1
                    )));
                }
                modify(editor, args, |b| b.enabled = enabled)
            })
            .arg(line_arg()),
        )?;
    }

    registry.register(
        CommandDef::new(
            "breakpoint",
            "clear",
            "Retire les points d'arrêt du fichier actif (tous avec --all)",
            |editor, args| {
                let count = if args.get_flag("all") {
                    editor.clear_breakpoints(None)
                } else {
                    let path = editor
                        .active_document()
                        .and_then(|d| d.path())
                        .map(ToOwned::to_owned)
                        .ok_or(CommandError::NoActiveDocument)?;
                    editor.clear_breakpoints(Some(&path))
                };
                Ok(CommandOutput::message(format!(
                    "{count} point(s) d'arrêt retiré(s)"
                )))
            },
        )
        .arg(
            Arg::new("all")
                .long("all")
                .action(ArgAction::SetTrue)
                .help("Tous les fichiers"),
        ),
    )?;

    registry.register(CommandDef::new(
        "breakpoint",
        "list",
        "Points d'arrêt de tous les fichiers",
        |editor, _| {
            let debugger = editor.debugger();
            let lines: Vec<String> = debugger
                .breakpoints()
                .iter()
                .map(|(path, b)| {
                    let status = match debugger.breakpoint_status(path, b.line) {
                        Some(s) if s.verified => " ✓".to_owned(),
                        Some(s) => format!(
                            " (non posé{})",
                            s.message
                                .as_ref()
                                .map(|m| format!(" : {m}"))
                                .unwrap_or_default()
                        ),
                        None => String::new(),
                    };
                    let description = b.describe();
                    let description = if description.is_empty() {
                        String::new()
                    } else {
                        format!(" — {description}")
                    };
                    format!("{}:{}{description}{status}", path.display(), b.line + 1)
                })
                .collect();
            Ok(CommandOutput::message(if lines.is_empty() {
                "aucun point d'arrêt".to_owned()
            } else {
                lines.join("\n")
            }))
        },
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::debug::testing::{fake, wait_until};
    use crate::debug::{DebugConfig, Request};
    use crate::editor::Editor;

    #[test]
    fn poser_suivre_et_envoyer() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.c");
        std::fs::write(&file, "a\nb\nc\nd\n").unwrap();
        let mut editor = Editor::new();
        let received = fake(&mut editor, file.clone());
        editor.open(&file).unwrap();
        let path = editor.active_document().unwrap().path().unwrap().to_owned();
        editor.execute("breakpoint toggle --line 3").unwrap();
        editor
            .execute("breakpoint condition --line 2 x > 3")
            .unwrap();
        editor
            .execute("breakpoint log --line 4 x vaut {x}")
            .unwrap();
        let bps = editor.debugger().breakpoints();
        assert_eq!(
            bps.for_path(&path)
                .iter()
                .map(|b| b.line)
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(
            bps.get(&path, 1).unwrap().condition.as_deref(),
            Some("x > 3")
        );
        assert_eq!(
            bps.get(&path, 3).unwrap().log_message.as_deref(),
            Some("x vaut {x}")
        );
        editor.execute("breakpoint disable --line 4").unwrap();
        assert!(editor.execute("breakpoint enable --line 1").is_err());
        editor.execute("breakpoint toggle --line 3").unwrap();
        editor.execute("breakpoint toggle --line 3").unwrap();

        // Deux lignes insérées au début : les points d'arrêt descendent.
        editor
            .active_document_mut()
            .unwrap()
            .transact(cupride_text::EditKind::Other, |buffer, tx| {
                tx.apply(buffer, cupride_text::Edit::insert(0, "z\nz\n"))
            })
            .unwrap();
        editor.flush_events();
        let lines: Vec<usize> = editor
            .debugger()
            .breakpoints()
            .for_path(&path)
            .iter()
            .map(|b| b.line)
            .collect();
        assert_eq!(lines, [3, 4, 5]);

        // Session : les points d'arrêt actifs sont donnés à l'adaptateur.
        let config = DebugConfig {
            name: "essai".to_owned(),
            adapter: Some("faux".to_owned()),
            program: Some("/a.out".to_owned()),
            request: Request::Launch,
            ..DebugConfig::default()
        };
        editor.debug_start(&config).unwrap();
        wait_until(&mut editor, |e| {
            e.debugger().session().is_some_and(|s| s.stop().is_some())
        });
        let received = received.lock().unwrap().clone().unwrap();
        let sent = received
            .lock()
            .unwrap()
            .iter()
            .find(|(c, _)| c == "setBreakpoints")
            .cloned()
            .unwrap();
        let lines: Vec<u64> = sent.1["breakpoints"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["line"].as_u64().unwrap())
            .collect();
        assert_eq!(lines.len(), 2, "le désactivé n'est pas envoyé : {lines:?}");
        assert_eq!(sent.1["breakpoints"][0]["condition"], "x > 3");
        let status = editor.debugger().breakpoint_status(
            &path,
            editor.debugger().breakpoints().for_path(&path)[0].line,
        );
        assert!(status.is_some_and(|s| s.verified));
        // Retrait en cours de session : envoyé tout de suite.
        editor.execute("breakpoint clear").unwrap();
        let sent = || {
            received
                .lock()
                .unwrap()
                .iter()
                .filter(|(c, _)| c == "setBreakpoints")
                .map(|(_, a)| a.clone())
                .collect::<Vec<_>>()
        };
        wait_until(&mut editor, |_| sent().len() == 2);
        assert_eq!(sent()[1]["breakpoints"], serde_json::json!([]));
        assert_eq!(editor.debugger().breakpoints().len(), 0);
    }

    #[test]
    fn gardes_dans_la_session() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.c");
        std::fs::write(&file, "a\nb\n").unwrap();
        let mut editor = Editor::new();
        editor.open(&file).unwrap();
        editor.execute("breakpoint hit --line 2 3").unwrap();
        let session = editor.capture_session();
        let mut restored = Editor::new();
        restored.restore_session(session);
        let path = editor.active_document().unwrap().path().unwrap().to_owned();
        assert_eq!(
            restored
                .debugger()
                .breakpoints()
                .get(&path, 1)
                .unwrap()
                .hit_condition
                .as_deref(),
            Some("3")
        );
        assert!(editor.execute("breakpoint list").is_ok());
    }
}
