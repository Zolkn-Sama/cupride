//! Publication : un auteur prépare l'archive et l'entrée d'index de chaque version ; une fois
//! l'entrée fusionnée et les empreintes recalculées, le paquet s'installe.

use std::collections::BTreeSet;

use cupride_pkg::{AuthorKey, Index, LocalIndex, Manager, parse_request, write_index};
use cupride_registry::{author_key, publish, snapshot, today};

#[test]
fn publier_deux_versions_puis_installer() {
    let root = std::env::temp_dir().join("cupride-registre-test-publication");
    let _ = std::fs::remove_dir_all(&root);
    let source = root.join("nuit");
    std::fs::create_dir_all(&source).expect("source");
    std::fs::write(source.join("nuit.toml"), "background = \"#000000\"\n").expect("thème");
    let manifest = |version: &str| {
        format!(
            "[package]\nname = \"nuit\"\nversion = \"{version}\"\nkind = \"theme\"\ndescription = \"Thème\"\nlicense = \"MIT\"\n\n[theme]\nfile = \"nuit.toml\"\n"
        )
    };
    std::fs::write(source.join("package.toml"), manifest("1.0.0")).expect("manifeste");
    // Clé créée au premier usage, puis relue.
    let key_path = root.join("cles/ada.cle");
    let (key, created) = author_key(&key_path).expect("clé");
    assert!(created);
    let (again, created) = author_key(&key_path).expect("clé relue");
    assert!(!created && again.public_hex() == key.public_hex());

    // Registre existant : l'index, avec la clé de l'autrice.
    let index_dir = root.join("index");
    let keys = [("ada".to_owned(), key.public_hex())].into();
    write_index(&index_dir, &Default::default(), &keys, &Default::default()).expect("index");
    let archives = root.join("archives");
    let archives_url = archives.to_string_lossy().into_owned();

    let first = publish(
        &source,
        &root.join("pub1"),
        &key,
        "ada",
        Some(&archives_url),
        None,
        &today(),
    )
    .expect("publication");
    assert_eq!(first.manifest.version.to_string(), "1.0.0");
    // Même version : refusée.
    let entry: cupride_pkg::Entry =
        toml::from_str(&std::fs::read_to_string(&first.entry).expect("entrée"))
            .expect("entrée valide");
    assert!(
        publish(
            &source,
            &root.join("pub-bis"),
            &key,
            "ada",
            None,
            Some(entry.clone()),
            "2026-12-28"
        )
        .is_err()
    );
    // Version suivante : l'entrée garde la première.
    std::fs::write(source.join("package.toml"), manifest("1.1.0")).expect("manifeste");
    let second = publish(
        &source,
        &root.join("pub2"),
        &key,
        "ada",
        Some(&archives_url),
        Some(entry),
        "2026-12-29",
    )
    .expect("publication");
    let entry: cupride_pkg::Entry =
        toml::from_str(&std::fs::read_to_string(&second.entry).expect("entrée"))
            .expect("entrée valide");
    assert_eq!(entry.releases.len(), 2);

    // Fusion (pull request acceptée) : archives déposées, entrée copiée, empreintes recalculées.
    std::fs::create_dir_all(&archives).expect("archives");
    for publication in [&first, &second] {
        std::fs::copy(
            &publication.archive,
            archives.join(publication.archive.file_name().expect("nom")),
        )
        .expect("dépôt");
    }
    std::fs::copy(&second.entry, index_dir.join("packages/nuit.toml")).expect("entrée fusionnée");
    assert_eq!(snapshot(&index_dir).expect("empreintes"), 1);
    let (index, _) = Index::update(&root.join("cache-verif"), &LocalIndex(index_dir.clone()))
        .expect("index valide");
    assert_eq!(
        index
            .package("nuit")
            .expect("publié")
            .latest()
            .expect("version")
            .version
            .to_string(),
        "1.1.0"
    );

    // Installé par un utilisateur.
    let manager = Manager::new(
        root.join("donnees/packages"),
        root.join("donnees/registry"),
        &index_dir.to_string_lossy(),
    );
    let (index, _) = manager.update_index().expect("index");
    let plan = manager
        .plan(
            &index,
            &[parse_request("nuit@=1.0.0").expect("demande")],
            &BTreeSet::new(),
        )
        .expect("plan");
    let installed = manager.commit(plan).expect("installé");
    assert_eq!(installed[0].manifest.version.to_string(), "1.0.0");
    let _ = AuthorKey::from_secret([0; 32]);
}

#[test]
fn date_du_jour() {
    let date = today();
    assert_eq!(date.len(), 10);
    assert!(date.starts_with("20"), "{date}");
}
