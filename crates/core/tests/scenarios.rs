//! Scénarios de bout en bout sur le noyau, sans interface : ce que fait un utilisateur, par les
//! commandes, comme depuis la palette ou les raccourcis — ouvrir, éditer, annuler, enregistrer,
//! réorganiser l'espace de travail, travailler dans plusieurs fenêtres, reprendre la session.

use std::path::{Path, PathBuf};

use cupride_core::Editor;
use cupride_core::layout::PanelKind;

/// Projet de test : quelques fichiers dans un dossier temporaire.
struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().expect("dossier");
        for (name, text) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dossier");
            std::fs::write(path, text).expect("fichier");
        }
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).expect("fichier")
    }
}

/// Éditeur d'un utilisateur : sa configuration et ses données dans le projet de test.
fn editor(project: &Project) -> Editor {
    let mut editor = Editor::new();
    editor.set_config_path(Some(project.path(".config/config.toml")));
    editor.set_data_dir(Some(project.path(".data")));
    editor.set_project(project.dir.path()).expect("projet");
    editor
}

/// Chemin entre guillemets dans une ligne de commande (barres obliques inverses de Windows).
fn quoted(path: &Path) -> String {
    cupride_core::command::quote(&path.to_string_lossy())
}

/// Lance une commande, comme depuis la palette ; échoue avec son erreur.
fn run(editor: &mut Editor, line: &str) {
    if let Err(error) = editor.execute(line) {
        panic!("{line} : {error}");
    }
}

fn text(editor: &Editor) -> String {
    editor
        .active_document()
        .expect("document actif")
        .buffer()
        .to_string()
}

fn active_file(editor: &Editor) -> Option<String> {
    editor
        .active_document()
        .and_then(|d| d.path())
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
}

/// Nombre de zones et d'onglets de la fenêtre active.
fn shape(editor: &Editor) -> Vec<usize> {
    editor
        .workspace()
        .tree()
        .groups()
        .iter()
        .map(|g| g.panels().len())
        .collect()
}

#[test]
fn ouvrir_editer_annuler_enregistrer() {
    let project = Project::new(&[("src/main.rs", "fn main() {\n    println!(\"a\");\n}\n")]);
    let mut editor = editor(&project);
    run(
        &mut editor,
        &format!("file open {}", quoted(&project.path("src/main.rs"))),
    );
    assert_eq!(active_file(&editor).as_deref(), Some("main.rs"));
    assert_eq!(editor.active_document().unwrap().language(), Some("Rust"));

    // Édition : une ligne ajoutée à la fin de la fonction.
    run(&mut editor, "edit goto 2:100");
    run(&mut editor, "edit insert \"\\n    println!(\\\"b\\\");\"");
    assert!(text(&editor).contains("println!(\"b\");"));
    assert!(editor.active_document().unwrap().is_modified());

    // Annuler, rétablir.
    run(&mut editor, "edit undo");
    assert_eq!(text(&editor), project.read("src/main.rs"));
    run(&mut editor, "edit redo");
    assert!(text(&editor).contains("println!(\"b\");"));

    // Fermer sans enregistrer : refusé.
    assert!(editor.execute("file close").is_err());

    // Enregistrer : le fichier change sur le disque.
    run(&mut editor, "file save");
    assert!(!editor.active_document().unwrap().is_modified());
    assert_eq!(project.read("src/main.rs"), text(&editor));

    // Modifié ailleurs : la relecture reprend le disque.
    std::fs::write(project.path("src/main.rs"), "fn main() {}\n").unwrap();
    run(&mut editor, "file reload");
    assert_eq!(text(&editor), "fn main() {}\n");

    // Enregistrer sous un autre nom, puis fermer.
    run(
        &mut editor,
        &format!("file save-as {}", quoted(&project.path("src/copie.rs"))),
    );
    assert_eq!(project.read("src/copie.rs"), "fn main() {}\n");
    assert_eq!(active_file(&editor).as_deref(), Some("copie.rs"));
    run(&mut editor, "file close");
    assert!(
        editor.active_document().is_none() || active_file(&editor).as_deref() != Some("copie.rs")
    );
}

#[test]
fn reorganiser_l_espace_de_travail() {
    let project = Project::new(&[("a.rs", "// a\n"), ("b.rs", "// b\n"), ("c.rs", "// c\n")]);
    let mut editor = editor(&project);
    for name in ["a.rs", "b.rs"] {
        run(
            &mut editor,
            &format!("file open {}", quoted(&project.path(name))),
        );
    }
    assert_eq!(shape(&editor), [2], "deux onglets dans une zone");

    // Deux zones côte à côte (la nouvelle montre le document actif) ; c.rs à droite.
    run(&mut editor, "split right");
    assert_eq!(shape(&editor).len(), 2);
    run(
        &mut editor,
        &format!("file open {}", quoted(&project.path("c.rs"))),
    );
    assert_eq!(active_file(&editor).as_deref(), Some("c.rs"));
    let total = shape(&editor).iter().sum::<usize>();

    // Retour à gauche, onglet suivant, puis l'onglet part à droite avec son document.
    run(&mut editor, "panel focus left");
    run(&mut editor, "tab next");
    let moved = active_file(&editor);
    run(&mut editor, "panel move right");
    assert_eq!(active_file(&editor), moved, "le document suit son panneau");
    assert_eq!(
        shape(&editor).iter().sum::<usize>(),
        total,
        "aucun panneau perdu"
    );
    assert!(
        editor.execute("panel focus right").is_err(),
        "déjà dans la zone de droite"
    );

    // Une zone en bas, puis on la ferme : sa place revient aux voisines.
    run(&mut editor, "split down");
    assert_eq!(shape(&editor).len(), 3);
    run(&mut editor, "panel close --force");
    assert_eq!(shape(&editor).len(), 2);

    // Layout nommé : enregistré, la disposition changée, puis rechargé.
    run(&mut editor, "layout save revue");
    let saved = shape(&editor);
    run(&mut editor, "panel close");
    assert_ne!(shape(&editor), saved);
    run(&mut editor, "layout load revue");
    assert_eq!(shape(&editor), saved);
    assert!(editor.execute("layout load inconnu").is_err());
}

#[test]
fn plusieurs_fenetres() {
    let project = Project::new(&[("a.rs", "// a\n"), ("b.rs", "// b\n")]);
    let mut editor = editor(&project);
    run(
        &mut editor,
        &format!("file open {}", quoted(&project.path("a.rs"))),
    );
    let first = editor.active_window().expect("fenêtre");

    // Une deuxième fenêtre : un document vide, puis b.rs.
    run(&mut editor, "window new");
    let second = editor.active_window().expect("fenêtre");
    assert_ne!(first, second);
    run(
        &mut editor,
        &format!("file open {}", quoted(&project.path("b.rs"))),
    );
    assert_eq!(active_file(&editor).as_deref(), Some("b.rs"));
    assert_eq!(editor.window_panels(second).len(), 2);

    // b.rs envoyé dans la première fenêtre, à côté de a.rs.
    run(&mut editor, &format!("panel move --window {first}"));
    assert_eq!(editor.active_window(), Some(first));
    assert_eq!(editor.window_panels(first).len(), 2);
    assert_eq!(active_file(&editor).as_deref(), Some("b.rs"));

    // Retour dans la deuxième : un document modifié empêche de la fermer sans --force.
    run(&mut editor, &format!("window focus {second}"));
    run(&mut editor, "edit insert brouillon");
    assert!(editor.execute(&format!("window close {second}")).is_err());
    run(&mut editor, &format!("window close {second} --force"));
    assert_eq!(editor.active_window(), Some(first));
    assert!(editor.execute(&format!("window focus {second}")).is_err());
    // Les documents de la première fenêtre sont toujours là.
    assert_eq!(editor.window_panels(first).len(), 2);
    let listed = editor.execute("window list");
    assert!(listed.is_ok());
}

#[test]
fn reprendre_la_session() {
    let project = Project::new(&[("a.rs", "fn a() {}\n"), ("b.rs", "fn b() {}\n")]);
    let mut editor = editor(&project);
    run(
        &mut editor,
        &format!("file open {}", quoted(&project.path("a.rs"))),
    );
    run(&mut editor, "split right");
    run(
        &mut editor,
        &format!("file open {}", quoted(&project.path("b.rs"))),
    );
    run(&mut editor, "edit goto 1:4");
    run(&mut editor, "breakpoint toggle");
    run(&mut editor, "debug watch x + 1");
    let session = editor.capture_session();

    // Un nouveau lancement reprend la disposition, les curseurs, les points d'arrêt.
    let mut restored = self::editor(&project);
    let problems = restored.restore_session(session);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(shape(&restored), shape(&editor));
    assert_eq!(active_file(&restored).as_deref(), Some("b.rs"));
    let cursor = |e: &Editor| e.active_document().unwrap().selections().primary().head;
    assert_eq!(cursor(&restored), cursor(&editor));
    let b = restored
        .active_document()
        .unwrap()
        .path()
        .unwrap()
        .to_owned();
    assert!(restored.debugger().breakpoints().get(&b, 0).is_some());
    assert_eq!(restored.debug_watch_expressions(), ["x + 1"]);

    // Un fichier supprimé entre-temps : signalé, son panneau fermé.
    let session = restored.capture_session();
    std::fs::remove_file(project.path("a.rs")).unwrap();
    let mut third = self::editor(&project);
    let problems = third.restore_session(session);
    assert!(
        !problems.is_empty() && problems.iter().all(|p| p.contains("a.rs")),
        "{problems:?}"
    );
    assert!(
        third
            .workspace()
            .panels()
            .all(|p| p.kind().as_str() == PanelKind::EDITOR)
    );
    assert!(third.workspace().panels().all(|p| {
        third
            .panel_document(p.id())
            .and_then(|d| third.document(d))
            .and_then(|d| d.path())
            .is_some_and(|path| path.ends_with("b.rs"))
    }));
}
