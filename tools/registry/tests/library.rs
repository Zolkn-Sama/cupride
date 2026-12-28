//! La bibliothèque de paquets est elle-même un paquet : publiée, installée par le
//! gestionnaire, chargée comme plugin, elle parcourt le registre et installe en un clic.

use std::collections::BTreeSet;
use std::path::PathBuf;

use cupride_pkg::{AuthorKey, Manager, parse_request};
use cupride_plugin_host::{Effect, Limits, Manifest, PackageInfo, PanelLine, PluginHost};
use cupride_registry::{Build, build};

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("dépôt")
}

fn text(line: &PanelLine) -> String {
    line.spans.iter().map(|s| s.text.as_str()).collect()
}

fn content(effects: &[Effect]) -> Vec<PanelLine> {
    effects
        .iter()
        .rev()
        .find_map(|e| match e {
            Effect::PanelContent { lines, .. } => Some(lines.clone()),
            _ => None,
        })
        .expect("contenu du panneau")
}

#[test]
fn bibliotheque_de_bout_en_bout() {
    let root = std::env::temp_dir().join("cupride-registre-test-bibliotheque");
    let _ = std::fs::remove_dir_all(&root);
    // Un thème à découvrir.
    let theme = root.join("sources/nuit");
    std::fs::create_dir_all(&theme).expect("source");
    std::fs::write(theme.join("nuit.toml"), "background = \"#101010\"\n").expect("thème");
    std::fs::write(
        theme.join("package.toml"),
        "[package]\nname = \"nuit\"\nversion = \"1.0.0\"\nkind = \"theme\"\ndescription = \"Thème sombre\"\nlicense = \"MIT\"\n\n[theme]\nfile = \"nuit.toml\"\n",
    )
    .expect("manifeste");
    let key = AuthorKey::from_secret([5; 32]);
    build(&Build {
        sources: vec![workspace().join("registry/plugins/bibliotheque"), theme],
        out: root.join("dist"),
        key: &key,
        key_id: "essai".to_owned(),
        name: "essai".to_owned(),
        archives: None,
        date: "2026-12-28".to_owned(),
    })
    .expect("registre construit");

    // Installée comme tout paquet, puis chargée comme plugin.
    let manager = Manager::new(
        root.join("donnees/packages"),
        root.join("donnees/registry"),
        &root.join("dist/index").to_string_lossy(),
    );
    let (index, _) = manager.update_index().expect("index");
    let plan = manager
        .plan(
            &index,
            &[parse_request("bibliotheque").expect("demande")],
            &BTreeSet::new(),
        )
        .expect("préparée");
    assert_eq!(
        plan.permissions(),
        [("bibliotheque", &["commands".to_owned()][..])]
    );
    let installed = manager.commit(plan).expect("installée");
    let mut host = PluginHost::new(Limits::default());
    host.install(Manifest::load(&installed[0].dir).expect("plugin.toml"))
        .expect("installé");
    host.grant_all("bibliotheque");
    host.set_packages(
        index
            .packages()
            .filter_map(|(name, entry)| {
                let latest = entry.latest()?;
                Some(PackageInfo {
                    name: name.to_owned(),
                    version: latest.version.to_string(),
                    kind: latest.kind.as_str().to_owned(),
                    description: latest.description.clone(),
                    category: latest.category.clone(),
                    license: latest.license.clone(),
                    published: latest.published.clone(),
                    versions: vec![latest.version.to_string()],
                    permissions: latest.permissions.clone(),
                    installed: (name == "bibliotheque").then(|| "0.1.0".to_owned()),
                    ..PackageInfo::default()
                })
            })
            .collect(),
    );

    // Accueil : le thème parmi les nouveautés, sa catégorie.
    host.panel_opened("bibliotheque", 1, "parcourir")
        .expect("panneau");
    let lines: Vec<String> = content(&host.take_effects()).iter().map(text).collect();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("nuit") && l.contains("Thème sombre")),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.starts_with("thèmes")), "{lines:?}");
    // Fiche, puis installation en un clic.
    host.panel_activated("bibliotheque", 1, "paquet:nuit")
        .expect("fiche");
    let lines: Vec<String> = content(&host.take_effects()).iter().map(text).collect();
    assert!(
        lines.iter().any(|l| l.contains("Licence : MIT")),
        "{lines:?}"
    );
    host.panel_activated("bibliotheque", 1, "installer:nuit")
        .expect("installer");
    assert!(host.take_effects().contains(&Effect::Execute {
        plugin: "bibliotheque".to_owned(),
        line: "pkg install nuit --yes".to_owned(),
    }));
    // Recherche par commande.
    host.run_command("bibliotheque", "chercher", &["sombre".to_owned()])
        .expect("recherche");
    let lines: Vec<String> = content(&host.take_effects()).iter().map(text).collect();
    assert!(lines.iter().any(|l| l.contains("1 paquet")), "{lines:?}");
}
