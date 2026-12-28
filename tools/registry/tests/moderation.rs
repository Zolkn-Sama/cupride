//! Modération : la revue d'une pull request sur l'index refuse les versions modifiées,
//! supprimées ou mal signées ; une version retirée n'est plus installée, et les utilisateurs
//! qui l'ont installée en sont avertis.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use cupride_pkg::{AuthorKey, Entry, Manager, parse_request, write_index};
use cupride_registry::{check, publish, snapshot, yank};

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("dossier");
    for entry in std::fs::read_dir(from).expect("dossier").flatten() {
        let path = entry.path();
        if path.is_dir() {
            copy_dir(&path, &to.join(entry.file_name()));
        } else {
            std::fs::copy(&path, to.join(entry.file_name())).expect("copie");
        }
    }
}

fn entry_file(index: &Path) -> PathBuf {
    index.join("packages/nuit.toml")
}

fn read_entry(index: &Path) -> Entry {
    toml::from_str(&std::fs::read_to_string(entry_file(index)).expect("entrée")).expect("valide")
}

fn write_entry(index: &Path, entry: &Entry) {
    std::fs::write(
        entry_file(index),
        toml::to_string(entry).expect("sérialisée"),
    )
    .expect("écrite");
    snapshot(index).expect("empreintes");
}

#[test]
fn revue_retrait_et_avertissement() {
    let root = std::env::temp_dir().join("cupride-registre-test-moderation");
    let _ = std::fs::remove_dir_all(&root);
    let source = root.join("nuit");
    std::fs::create_dir_all(&source).expect("source");
    std::fs::write(source.join("nuit.toml"), "background = \"#000000\"\n").expect("thème");
    let manifest = |version: &str| {
        format!(
            "[package]\nname = \"nuit\"\nversion = \"{version}\"\nkind = \"theme\"\ndescription = \"Thème\"\nlicense = \"MIT\"\n\n[theme]\nfile = \"nuit.toml\"\n"
        )
    };
    let key = AuthorKey::from_secret([9; 32]);
    let archives = root.join("archives");
    std::fs::create_dir_all(&archives).expect("archives");
    let archives_url = archives.to_string_lossy().into_owned();

    // Index fusionné (base) : nuit 1.0.0.
    let base = root.join("base");
    let keys = [("ada".to_owned(), key.public_hex())].into();
    write_index(&base, &Default::default(), &keys, &Default::default()).expect("index");
    std::fs::write(source.join("package.toml"), manifest("1.0.0")).expect("manifeste");
    let first = publish(
        &source,
        &root.join("pub1"),
        &key,
        "ada",
        Some(&archives_url),
        None,
        "2026-12-01",
    )
    .expect("publication");
    std::fs::copy(&first.archive, archives.join("nuit-1.0.0.tar.gz")).expect("dépôt");
    std::fs::copy(&first.entry, entry_file(&base)).expect("entrée");
    snapshot(&base).expect("empreintes");
    assert!(
        check(&base, None, true)
            .expect("vérifié")
            .problems
            .is_empty()
    );

    // Pull request : nuit 1.1.0 ajoutée.
    let proposed = root.join("proposee");
    copy_dir(&base, &proposed);
    std::fs::write(source.join("package.toml"), manifest("1.1.0")).expect("manifeste");
    let second = publish(
        &source,
        &root.join("pub2"),
        &key,
        "ada",
        Some(&archives_url),
        Some(read_entry(&base)),
        "2026-12-02",
    )
    .expect("publication");
    std::fs::copy(&second.entry, entry_file(&proposed)).expect("entrée");
    snapshot(&proposed).expect("empreintes");
    // Archive pas encore déposée : refusée si on vérifie les archives.
    let review = check(&proposed, Some(&base), true).expect("vérifié");
    assert_eq!(review.added, ["nuit 1.1.0"]);
    assert!(review.problems[0].contains("archive"), "{review:?}");
    std::fs::copy(&second.archive, archives.join("nuit-1.1.0.tar.gz")).expect("dépôt");
    let review = check(&proposed, Some(&base), true).expect("vérifié");
    assert!(review.problems.is_empty(), "{review:?}");

    // Une version publiée modifiée, supprimée, ou une signature fausse : refusées.
    let mut entry = read_entry(&proposed);
    entry.releases[0].description = "Autre".to_owned();
    write_entry(&proposed, &entry);
    let review = check(&proposed, Some(&base), false).expect("vérifié");
    assert!(review.problems[0].contains("modifiée"), "{review:?}");
    let mut entry = read_entry(&proposed);
    entry.releases.remove(0);
    write_entry(&proposed, &entry);
    let review = check(&proposed, Some(&base), false).expect("vérifié");
    assert!(review.problems[0].contains("supprimée"), "{review:?}");
    let mut entry = read_entry(&proposed);
    entry.releases[0].signature = AuthorKey::from_secret([1; 32]).sign(&entry.releases[0].sha256);
    write_entry(&proposed, &entry);
    let review = check(&proposed, None, false).expect("vérifié");
    assert!(review.problems[0].contains("signature"), "{review:?}");
    // Licence retirée d'une version : refusée à la revue.
    let mut entry = read_entry(&proposed);
    entry.releases[0].license = String::new();
    write_entry(&proposed, &entry);
    let review = check(&proposed, None, false).expect("vérifié");
    assert!(
        review.problems.iter().any(|p| p.contains("licence")),
        "{review:?}"
    );
    // Entrée modifiée sans recalcul des empreintes : l'index lui-même est refusé.
    std::fs::write(entry_file(&base), "[[release]]\n").expect("entrée");
    assert!(check(&base, None, false).is_err());
    std::fs::copy(&first.entry, entry_file(&base)).expect("entrée");

    // Un utilisateur installe nuit 1.0.0.
    let manager = Manager::new(
        root.join("donnees/packages"),
        root.join("donnees/registry"),
        &base.to_string_lossy(),
    );
    let (index, _) = manager.update_index().expect("index");
    let plan = manager
        .plan(
            &index,
            &[parse_request("nuit").expect("demande")],
            &BTreeSet::new(),
        )
        .expect("plan");
    manager.commit(plan).expect("installé");
    assert!(manager.withdrawn(&index).is_empty());

    // Compromise : les mainteneurs la retirent ; la revue le montre comme un retrait.
    let before = root.join("avant-retrait");
    copy_dir(&base, &before);
    yank(
        &base,
        "nuit",
        &"1.0.0".parse().expect("version"),
        "clé de l'autrice compromise",
    )
    .expect("retirée");
    let review = check(&base, Some(&before), false).expect("vérifié");
    assert_eq!(review.yanked, ["nuit 1.0.0"]);
    assert!(review.problems.is_empty(), "{review:?}");

    // À la lecture suivante de l'index, l'utilisateur en est averti ; elle ne s'installe plus.
    let (index, _) = manager.update_index().expect("index");
    let withdrawn = manager.withdrawn(&index);
    assert_eq!(withdrawn.len(), 1);
    assert_eq!(withdrawn[0].reason, "clé de l'autrice compromise");
    assert_eq!(withdrawn[0].replacement, None);
    let other = Manager::new(
        root.join("autre/packages"),
        root.join("autre/registry"),
        &base.to_string_lossy(),
    );
    let (index, _) = other.update_index().expect("index");
    assert!(
        other
            .plan(
                &index,
                &[parse_request("nuit@=1.0.0").expect("demande")],
                &BTreeSet::new()
            )
            .is_err()
    );
    assert!(yank(&base, "nuit", &"9.0.0".parse().expect("version"), "x").is_err());
}
