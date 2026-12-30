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
            "stage",
            "Indexe un fichier tel qu'il est sur le disque (par défaut, celui du document actif)",
            |editor, args| {
                let (repository, path) = file_arg(editor, args)?;
                repository.stage_file(&path).map_err(failed)?;
                editor.request_git_refresh();
                Ok(CommandOutput::message(format!(
                    "« {} » indexé",
                    name(&path)
                )))
            },
        )
        .arg(path_arg()),
    )?;

    registry.register(
        CommandDef::new(
            "git",
            "unstage",
            "Retire un fichier de l'index (par défaut, celui du document actif) ; le fichier ne change pas",
            |editor, args| {
                let (repository, path) = file_arg(editor, args)?;
                repository.unstage_file(&path).map_err(failed)?;
                editor.request_git_refresh();
                Ok(CommandOutput::message(format!(
                    "« {} » retiré de l'index",
                    name(&path)
                )))
            },
        )
        .arg(path_arg()),
    )?;

    registry.register(CommandDef::new(
        "git",
        "stage-change",
        "Indexe seulement le bloc de changements sous le curseur",
        |editor, _| stage_change(editor, true),
    ))?;

    registry.register(CommandDef::new(
        "git",
        "unstage-change",
        "Retire de l'index le bloc de changements indexé sous le curseur",
        |editor, _| stage_change(editor, false),
    ))?;

    registry.register(
        CommandDef::new(
            "git",
            "commit",
            "Valide l'index : ouvre un document pour le message ; relancée depuis ce document, crée le commit",
            commit,
        )
        .arg(
            Arg::new("message")
                .long("message")
                .short('m')
                .help("Message du commit, sans passer par un document"),
        ),
    )?;

    registry.register(
        CommandDef::new(
            "git",
            "log",
            "Ouvre l'historique d'un fichier (par défaut, celui du document actif) : les commits qui l'ont changé",
            |editor, args| {
                let (repository, path) = file_arg(editor, args)?;
                let limit = *args.get_one::<usize>("max").expect("valeur par défaut");
                let history = repository.file_history(&path, limit).map_err(failed)?;
                if history.is_empty() {
                    return Ok(CommandOutput::message(format!(
                        "« {} » : aucun commit",
                        name(&path)
                    )));
                }
                let author_width = history.iter().map(|c| c.author.chars().count()).max().unwrap_or(0);
                let mut text = format!("Historique de {} ({} commits)\n\n", name(&path), history.len());
                for commit in &history {
                    text.push_str(&format!(
                        "{}  {}  {:<author_width$}  {}\n",
                        commit.id, commit.date, commit.author, commit.summary
                    ));
                }
                editor.insert_document(crate::Document::from_text(&text));
                Ok(CommandOutput::message(format!(
                    "historique de « {} » : {} commit{}",
                    name(&path),
                    history.len(),
                    plural(history.len())
                )))
            },
        )
        .arg(path_arg())
        .arg(
            Arg::new("max")
                .long("max")
                .value_parser(clap::value_parser!(usize))
                .default_value("200")
                .help("Nombre maximal de commits"),
        ),
    )?;

    registry.register(
        CommandDef::new(
            "git",
            "blame",
            "Ouvre l'annotation d'un fichier : pour chaque ligne du dernier commit, le commit, l'auteur et la date qui l'ont introduite",
            |editor, args| {
                let (repository, path) = file_arg(editor, args)?;
                let blame = repository.blame(&path).map_err(failed)?;
                let author_width = blame
                    .commits
                    .iter()
                    .map(|c| c.author.chars().count().min(20))
                    .max()
                    .unwrap_or(0);
                let mut text = String::new();
                for (line, index) in blame.text.split_inclusive('\n').zip(&blame.lines) {
                    let commit = &blame.commits[*index];
                    let author: String = commit.author.chars().take(20).collect();
                    text.push_str(&format!(
                        "{} {:<author_width$} {} │ {}",
                        commit.id, author, commit.date, line
                    ));
                }
                editor.insert_document(crate::Document::from_text(&text));
                Ok(CommandOutput::message(format!(
                    "annotation de « {} » (dernier commit) : {} commit{}",
                    name(&path),
                    blame.commits.len(),
                    plural(blame.commits.len())
                )))
            },
        )
        .arg(path_arg()),
    )?;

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

/// Préfixe des lignes ignorées du message de commit.
const COMMENT: &str = "#";

fn path_arg() -> Arg {
    Arg::new("chemin")
        .value_parser(clap::value_parser!(std::path::PathBuf))
        .help("Fichier (par défaut, celui du document actif)")
}

fn failed(error: cupride_git::Error) -> CommandError {
    CommandError::Failed(error.to_string())
}

fn name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn repository(editor: &mut Editor) -> Result<crate::git::Repository, CommandError> {
    if editor.git().repository().is_none() {
        editor.request_git_refresh();
        if let Some(request) = editor.take_git_request() {
            let update = request.run();
            editor.apply_git(update);
        }
    }
    editor
        .git()
        .repository()
        .cloned()
        .ok_or_else(|| CommandError::Failed("pas de dépôt Git pour ce projet".into()))
}

/// Dépôt, et fichier visé : l'argument `chemin`, ou le fichier du document actif.
fn file_arg(
    editor: &mut Editor,
    args: &clap::ArgMatches,
) -> Result<(crate::git::Repository, std::path::PathBuf), CommandError> {
    let path = match args.get_one::<std::path::PathBuf>("chemin") {
        Some(path) => {
            let path = editor.resolve_path(path);
            crate::editor::normalize(&path).unwrap_or(path)
        }
        None => {
            let (_, document) = active(editor)?;
            document
                .path()
                .ok_or_else(|| CommandError::Failed("le document actif n'a pas de fichier".into()))?
                .to_path_buf()
        }
    };
    Ok((repository(editor)?, path))
}

/// Ligne `line` de la version courante, ramenée dans la référence des blocs `hunks`.
fn base_line(hunks: &[Hunk], line: usize) -> usize {
    let mut shift: isize = 0;
    for hunk in hunks {
        if line < hunk.lines.start {
            break;
        }
        if hunk.lines.contains(&line) {
            return hunk.base.start;
        }
        shift += hunk.base.len() as isize - hunk.lines.len() as isize;
    }
    line.saturating_add_signed(shift)
}

/// Remplace dans `base` les lignes du bloc par celles de `current`.
fn apply_hunk(base: &str, current: &str, hunk: &Hunk) -> String {
    let lines =
        |text: &str, range: std::ops::Range<usize>| cupride_git::diff::lines_text(text, range);
    let count = base.split_inclusive('\n').count();
    let mut out = lines(base, 0..hunk.base.start);
    out.push_str(&lines(current, hunk.lines.clone()));
    out.push_str(&lines(base, hunk.base.end..count));
    out
}

/// Indexe (ou retire de l'index) le bloc sous le curseur.
fn stage_change(editor: &mut Editor, stage: bool) -> CommandResult {
    let repository = repository(editor)?;
    let (_, document) = active(editor)?;
    let path = document
        .path()
        .ok_or_else(|| CommandError::Failed("le document actif n'a pas de fichier".into()))?
        .to_path_buf();
    let buffer = document.buffer();
    let line = buffer.byte_to_line(document.selections().primary().head)?;
    let current = buffer.to_string();
    let head = repository
        .head_text(&path)
        .map_err(failed)?
        .unwrap_or_default();
    let index = repository.index_text(&path).map_err(failed)?;
    let index_text = index.clone().unwrap_or_else(|| head.clone());
    let text = if stage {
        // Bloc entre l'index et le document, appliqué à l'index.
        let hunks = cupride_git::diff::hunks(&index_text, &current);
        let hunk = hunks.iter().find(|h| h.contains(line)).ok_or_else(|| {
            CommandError::Failed("aucun changement à indexer sous le curseur".into())
        })?;
        apply_hunk(&index_text, &current, hunk)
    } else {
        // Bloc entre le commit et l'index, à la ligne de l'index qui correspond au curseur.
        let to_index = cupride_git::diff::hunks(&index_text, &current);
        let at = base_line(&to_index, line);
        let hunks = cupride_git::diff::hunks(&head, &index_text);
        let hunk = hunks.iter().find(|h| h.contains(at)).ok_or_else(|| {
            CommandError::Failed("aucun changement indexé sous le curseur".into())
        })?;
        // Inverse : les lignes du commit remplacent celles de l'index.
        let reverse = Hunk {
            kind: hunk.kind,
            lines: hunk.base.clone(),
            base: hunk.lines.clone(),
        };
        apply_hunk(&index_text, &head, &reverse)
    };
    repository.stage_text(&path, &text).map_err(failed)?;
    editor.request_git_refresh();
    Ok(CommandOutput::message(if stage {
        "bloc indexé"
    } else {
        "bloc retiré de l'index"
    }))
}

/// `git commit` : depuis le document du message, valide ; sinon, ouvre ce document.
fn commit(editor: &mut Editor, args: &clap::ArgMatches) -> CommandResult {
    let repository = repository(editor)?;
    let from_document = editor
        .git
        .message_document
        .filter(|id| editor.active_id() == Some(*id) && editor.document(*id).is_some());
    let message = match (args.get_one::<String>("message"), from_document) {
        (Some(message), _) => message.clone(),
        (None, Some(id)) => {
            let text = editor
                .document(id)
                .map(|d| d.buffer().to_string())
                .unwrap_or_default();
            text.lines()
                .filter(|l| !l.starts_with(COMMENT))
                .collect::<Vec<_>>()
                .join("\n")
        }
        (None, None) => return open_message(editor, &repository),
    };
    let id = repository.commit(&message).map_err(failed)?;
    if let Some(document) = from_document {
        editor.close(document);
        editor.git.message_document = None;
    }
    editor.request_git_refresh();
    let summary = message.trim().lines().next().unwrap_or_default().to_owned();
    Ok(CommandOutput::message(format!("commit {id} : {summary}")))
}

/// Ouvre le document du message, avec ce que le commit contiendra en commentaire.
fn open_message(editor: &mut Editor, repository: &crate::git::Repository) -> CommandResult {
    let snapshot = repository.snapshot().map_err(failed)?;
    let staged: Vec<String> = snapshot
        .staged()
        .map(|(path, status)| format!("{COMMENT}   {} : {}", status.name(), path.display()))
        .collect();
    if staged.is_empty() {
        return Err(CommandError::Failed(
            "rien à valider : indexez d'abord des changements (git stage, git stage-change)".into(),
        ));
    }
    if let Some(id) = editor.git.message_document
        && editor.document(id).is_some()
    {
        editor.set_active(id);
        return Ok(CommandOutput::message(
            "message du commit déjà ouvert : « git commit » pour valider",
        ));
    }
    let text = format!(
        "\n{COMMENT} Message du commit : une ligne qui résume, une ligne vide, puis le détail.\n\
         {COMMENT} Les lignes qui commencent par « {COMMENT} » sont ignorées. « git commit » valide ; \
         fermer le document abandonne.\n\
         {COMMENT}\n\
         {COMMENT} Branche {}. Changements indexés :\n{}\n",
        snapshot.head(),
        staged.join("\n")
    );
    let id = editor.insert_document(crate::Document::from_text(&text));
    editor.git.message_document = Some(id);
    Ok(CommandOutput::message(
        "rédigez le message, puis « git commit » pour valider",
    ))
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
    fn indexer_un_bloc_et_valider() {
        let base = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let Some(dir) = repo(&[("f.txt", base)]) else {
            return;
        };
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("f.txt");
        // Deux blocs éloignés : seul le premier est indexé.
        fs::write(&path, "A\nb\nc\nd\ne\nf\ng\nH\n").unwrap();
        let mut e = Editor::new();
        e.set_project(&root).unwrap();
        e.open(&path).unwrap();
        settle(&mut e);
        let repository = e.git().repository().unwrap().clone();
        assert!(e.execute("git commit").is_err(), "rien d'indexé");
        assert_eq!(message(&mut e, "git stage-change"), "bloc indexé");
        assert_eq!(
            repository.index_text(&path).unwrap().as_deref(),
            Some("A\nb\nc\nd\ne\nf\ng\nh\n")
        );
        // Le second bloc : indexé puis retiré, le curseur dessus.
        e.execute("git next-change").unwrap();
        message(&mut e, "git stage-change");
        assert_eq!(
            repository.index_text(&path).unwrap().as_deref(),
            Some("A\nb\nc\nd\ne\nf\ng\nH\n")
        );
        assert_eq!(
            message(&mut e, "git unstage-change"),
            "bloc retiré de l'index"
        );
        assert_eq!(
            repository.index_text(&path).unwrap().as_deref(),
            Some("A\nb\nc\nd\ne\nf\ng\nh\n")
        );
        settle(&mut e);

        // Message rédigé dans un document.
        assert!(message(&mut e, "git commit").contains("rédigez le message"));
        let template = e.active_document().unwrap().buffer().to_string();
        assert!(template.contains("modifié : f.txt"), "{template}");
        assert!(template.contains("Branche main"), "{template}");
        e.execute("edit insert 'Première ligne en capitale'")
            .unwrap();
        let done = message(&mut e, "git commit");
        assert!(done.ends_with(": Première ligne en capitale"), "{done}");
        assert!(
            e.documents().all(|(_, d)| d.path().is_some()),
            "document du message fermé"
        );
        assert_eq!(
            repository.head_text(&path).unwrap().as_deref(),
            Some("A\nb\nc\nd\ne\nf\ng\nh\n")
        );
        settle(&mut e);
        assert_eq!(
            e.git().status(&path),
            Some(crate::git::FileStatus::Modified)
        );

        // Fichier entier, puis commit en une ligne.
        message(&mut e, "git stage");
        message(&mut e, "git commit -m 'le reste'");
        settle(&mut e);
        assert_eq!(e.git().status(&path), None);
        assert!(e.git().hunks(&path).is_empty());
    }

    #[test]
    fn historique_et_annotation() {
        let Some(dir) = repo(&[("f.txt", "un\ndeux\n")]) else {
            return;
        };
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("f.txt");
        let mut e = Editor::new();
        e.set_project(&root).unwrap();
        e.open(&path).unwrap();
        settle(&mut e);
        assert!(message(&mut e, "git log").contains("1 commit"));
        let log = e.active_document().unwrap().buffer().to_string();
        assert!(log.starts_with("Historique de f.txt (1 commits)"), "{log}");
        assert!(log.contains("  Test  test\n"), "{log}");
        let id = e
            .documents()
            .find(|(_, d)| d.path() == Some(&path))
            .unwrap()
            .0;
        e.set_active(id);
        message(&mut e, "git blame");
        let blame = e.active_document().unwrap().buffer().to_string();
        let lines: Vec<&str> = blame.lines().collect();
        assert_eq!(lines.len(), 2, "{blame}");
        assert!(
            lines[0].ends_with("│ un") && lines[1].ends_with("│ deux"),
            "{blame}"
        );
        assert!(lines[0].contains(" Test "), "{blame}");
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
