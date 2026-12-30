//! Commandes Git : statut, navigation entre les changements du document, annulation d'un bloc,
//! différences avec le dernier commit.

use clap::{Arg, ArgAction};

use super::active;
use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry, CommandResult};
use crate::editor::Editor;
use crate::git::{ChangeKind, FileStatus, Hunk};
use crate::text::{Edit, EditKind, Selections, TextBuffer};

/// Largeur d'une colonne de la vue côte à côte, en caractères.
pub(crate) const SIDE_BY_SIDE_WIDTH: usize = 60;

/// Option `--side-by-side` des commandes de différences.
pub(crate) fn side_by_side_arg() -> Arg {
    Arg::new("side-by-side")
        .long("side-by-side")
        .short('s')
        .action(ArgAction::SetTrue)
        .help("Les deux versions côte à côte au lieu de la vue unifiée")
}

/// Différences entre `base` et `current`, unifiées ou côte à côte.
pub(crate) fn render_diff(
    base_name: &str,
    current_name: &str,
    base: &str,
    current: &str,
    side_by_side: bool,
) -> String {
    if side_by_side {
        cupride_git::diff::side_by_side(base_name, current_name, base, current, SIDE_BY_SIDE_WIDTH)
    } else {
        cupride_git::diff::unified(base_name, current_name, base, current)
    }
}

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "git",
        "refresh",
        "Recalcule le statut Git (fichiers changés par un autre programme)",
        |editor, _| {
            editor.request_git_refresh();
            Ok(CommandOutput::None)
        },
    ))?;

    registry.register(CommandDef::new(
        "git",
        "status",
        "Affiche la branche courante et le nombre de fichiers changés",
        |editor, _| {
            let git = editor.git();
            let Some(snapshot) = git.snapshot() else {
                return Err(CommandError::Failed(if git.repository().is_some() {
                    "statut Git en cours de calcul".into()
                } else {
                    "pas de dépôt Git pour ce projet".into()
                }));
            };
            if snapshot.is_empty() {
                return Ok(CommandOutput::message(format!(
                    "{} : aucun changement",
                    snapshot.head()
                )));
            }
            let mut counts = std::collections::BTreeMap::<FileStatus, usize>::new();
            for (_, status) in snapshot.files() {
                *counts.entry(status).or_default() += 1;
            }
            let details: Vec<String> = counts
                .iter()
                .rev()
                .map(|(status, count)| format!("{count} {}", status.name()))
                .collect();
            Ok(CommandOutput::message(format!(
                "{} : {} fichier{} changé{} ({})",
                snapshot.head(),
                snapshot.len(),
                plural(snapshot.len()),
                plural(snapshot.len()),
                details.join(", ")
            )))
        },
    ))?;

    registry.register(CommandDef::new(
        "git",
        "next-change",
        "Place le curseur sur le changement suivant depuis le dernier commit",
        |editor, _| jump(editor, true),
    ))?;

    registry.register(CommandDef::new(
        "git",
        "prev-change",
        "Place le curseur sur le changement précédent depuis le dernier commit",
        |editor, _| jump(editor, false),
    ))?;

    registry.register(CommandDef::new(
        "git",
        "revert-change",
        "Annule le bloc de changements sous le curseur : ses lignes reprennent leur texte du dernier commit",
        revert,
    ))?;

    registry.register(
        CommandDef::new(
            "git",
            "diff",
            "Ouvre les différences entre le dernier commit (-) et le document actif (+)",
            |editor, args| {
                let side_by_side = args.get_flag("side-by-side");
                editor.sync_git();
                let (_, document) = active(editor)?;
                let name = document.display_name();
                let path = document
                    .path()
                    .ok_or_else(|| CommandError::Failed(format!("« {name} » n'a pas de fichier")))?
                    .to_path_buf();
                let current = document.buffer().to_string();
                let base = editor.git().base(&path).map(str::to_owned).ok_or_else(|| {
                    CommandError::Failed(format!(
                        "« {name} » : absent du dernier commit, ou statut Git pas encore calculé"
                    ))
                })?;
                let diff = render_diff(
                    &format!("{name} (HEAD)"),
                    &name,
                    &base,
                    &current,
                    side_by_side,
                );
                if diff.is_empty() {
                    return Ok(CommandOutput::message(format!(
                        "« {name} » : aucun changement depuis le dernier commit"
                    )));
                }
                editor.insert_document(crate::Document::from_text(&diff));
                Ok(CommandOutput::message(format!(
                    "changements de « {name} » : - dernier commit, + document"
                )))
            },
        )
        .arg(side_by_side_arg()),
    )?;
    Ok(())
}

fn plural(n: usize) -> &'static str {
    if n > 1 { "s" } else { "" }
}

/// Blocs du document actif et ligne du curseur.
fn active_hunks(editor: &mut Editor) -> Result<(Vec<Hunk>, usize, usize), CommandError> {
    editor.sync_git();
    let (_, document) = active(editor)?;
    let buffer = document.buffer();
    let line = buffer.byte_to_line(document.selections().primary().head)?;
    let line_count = buffer.len_lines();
    let path = document.path().map(std::path::Path::to_path_buf);
    let hunks = path.map_or_else(Vec::new, |p| editor.git().hunks(&p).to_vec());
    Ok((hunks, line, line_count))
}

fn jump(editor: &mut Editor, forward: bool) -> CommandResult {
    let (hunks, line, line_count) = active_hunks(editor)?;
    if hunks.is_empty() {
        return Ok(CommandOutput::message(
            "aucun changement depuis le dernier commit",
        ));
    }
    let anchors: Vec<usize> = hunks.iter().map(|h| h.anchor(line_count)).collect();
    // Au bout, on repart de l'autre extrémité.
    let (target, wrapped) = if forward {
        match anchors.iter().find(|&&a| a > line) {
            Some(&a) => (a, false),
            None => (anchors[0], true),
        }
    } else {
        match anchors.iter().rev().find(|&&a| a < line) {
            Some(&a) => (a, false),
            None => (anchors[anchors.len() - 1], true),
        }
    };
    editor.goto(target + 1, 1)?;
    let index = anchors.iter().position(|&a| a == target).unwrap_or(0) + 1;
    let mut message = format!("changement {index} sur {}", anchors.len());
    if wrapped {
        message.push_str(if forward {
            " (retour au début)"
        } else {
            " (retour à la fin)"
        });
    }
    Ok(CommandOutput::message(message))
}

fn revert(editor: &mut Editor, _: &clap::ArgMatches) -> CommandResult {
    let (hunks, line, _) = active_hunks(editor)?;
    let Some(hunk) = hunks.iter().find(|h| h.contains(line)).cloned() else {
        return Err(CommandError::Failed(
            "aucun changement sous le curseur".into(),
        ));
    };
    let (_, document) = active(editor)?;
    let path = document.path().map(std::path::Path::to_path_buf);
    let base = path
        .and_then(|p| editor.git().base(&p).map(str::to_owned))
        .ok_or_else(|| CommandError::Failed("contenu du dernier commit inconnu".into()))?;
    let original = cupride_git::diff::lines_text(&base, hunk.base.clone());
    let (_, document) = active(editor)?;
    let buffer = document.buffer();
    let start = line_start(buffer, hunk.lines.start)?;
    let end = line_start(buffer, hunk.lines.end)?;
    // Bloc à la fin d'un fichier sans fin de ligne finale : le texte du commit aussi peut en
    // manquer, ou en avoir une de trop.
    let mut original = original;
    if end == buffer.len_bytes()
        && start == end
        && start > 0
        && !buffer.slice(start - 1..start)?.ends_with('\n')
    {
        original.insert(0, '\n');
        original.truncate(original.trim_end_matches('\n').len());
    }
    document.transact(EditKind::Other, |buffer, tx| {
        let edit = Edit::replace(buffer, start..end, original.clone())?;
        tx.apply(buffer, edit)
    })?;
    let document = active(editor)?.1;
    document.set_selections(Selections::cursor(start.min(document.buffer().len_bytes())));
    editor.sync_git();
    Ok(CommandOutput::message(match hunk.kind {
        ChangeKind::Added => "lignes ajoutées retirées",
        ChangeKind::Modified => "lignes remises comme au dernier commit",
        ChangeKind::Deleted => "lignes supprimées rétablies",
    }))
}

/// Octet de début de la ligne `line` ; la fin du texte au-delà de la dernière ligne.
fn line_start(buffer: &crate::text::Rope, line: usize) -> Result<usize, CommandError> {
    if line >= buffer.len_lines() {
        return Ok(buffer.len_bytes());
    }
    Ok(buffer.line_to_byte(line)?)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::command::CommandOutput;
    use crate::editor::Editor;
    use crate::git::tests::{repo, settle};
    use crate::text::TextBuffer;

    fn message(e: &mut Editor, command: &str) -> String {
        match e.execute(command).unwrap() {
            CommandOutput::Message(m) => m,
            other => panic!("{other:?}"),
        }
    }

    fn cursor_line(e: &Editor) -> usize {
        let d = e.active_document().unwrap();
        d.buffer()
            .byte_to_line(d.selections().primary().head)
            .unwrap()
    }

    #[test]
    fn naviguer_et_annuler_les_changements() {
        let base = "a\nb\nc\nd\ne\nf\n";
        let Some(dir) = repo(&[("f.txt", base)]) else {
            return;
        };
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("f.txt");
        fs::write(&path, "A\nb\nc\ne\nf\ng\n").unwrap();
        let mut e = Editor::new();
        e.set_project(&root).unwrap();
        e.open(&path).unwrap();
        settle(&mut e);
        assert_eq!(e.git().hunks(&path).len(), 3);
        assert!(message(&mut e, "git status").contains("main : 1 fichier changé (1 modifié)"));

        assert_eq!(message(&mut e, "git next-change"), "changement 2 sur 3");
        assert_eq!(cursor_line(&e), 3);
        message(&mut e, "git next-change");
        assert_eq!(cursor_line(&e), 5);
        assert!(message(&mut e, "git next-change").contains("retour au début"));
        assert_eq!(cursor_line(&e), 0);
        assert!(message(&mut e, "git prev-change").contains("retour à la fin"));
        assert_eq!(cursor_line(&e), 5);

        // Ligne ajoutée à la fin, puis suppression, puis modification : chaque bloc annulé.
        message(&mut e, "git revert-change");
        message(&mut e, "git prev-change");
        assert_eq!(cursor_line(&e), 3);
        message(&mut e, "git revert-change");
        message(&mut e, "git prev-change");
        message(&mut e, "git revert-change");
        let text = e.active_document().unwrap().buffer().to_string();
        assert_eq!(text, base);
        assert!(e.git().hunks(&path).is_empty());
        assert!(e.execute("git revert-change").is_err());
        // Annulable comme toute modification.
        e.execute("edit undo").unwrap();
        assert_ne!(e.active_document().unwrap().buffer().to_string(), base);
    }

    #[test]
    fn differences_avec_le_dernier_commit() {
        let Some(dir) = repo(&[("f.txt", "un\ndeux\n")]) else {
            return;
        };
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("f.txt");
        let mut e = Editor::new();
        e.set_project(&root).unwrap();
        e.open(&path).unwrap();
        settle(&mut e);
        assert!(message(&mut e, "git diff").contains("aucun changement"));
        e.execute("edit insert 'zéro\n'").unwrap();
        message(&mut e, "git diff");
        let diff = e.active_document().unwrap().buffer().to_string();
        assert!(diff.starts_with("--- f.txt (HEAD)\n+++ f.txt\n"), "{diff}");
        assert!(diff.contains("+zéro\n"), "{diff}");
        e.execute("tab prev").ok();
        let id = e
            .documents()
            .find(|(_, d)| d.path() == Some(&path))
            .unwrap()
            .0;
        e.set_active(id);
        message(&mut e, "git diff --side-by-side");
        let diff = e.active_document().unwrap().buffer().to_string();
        assert!(diff.contains("│ + 1 zéro"), "{diff}");
    }
}
