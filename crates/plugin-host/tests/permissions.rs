//! Tout accès que le plugin n'a pas déclaré ou que l'utilisateur ne lui a pas accordé est
//! refusé par l'hôte ; une révocation prend effet aussitôt.

mod common;

use std::sync::{Arc, Mutex};

use common::{Guest, NOTIFY, component, component_in, host, manifest, manifest_with};
use cupride_plugin_host::{
    ClipboardAccess, DocumentSnapshot, Documents, Effect, LoadError, NoticeLevel, PathVars,
    Permission, PluginHost,
};

/// Notification « ok » si le résultat écrit à l'adresse 64 est `ok`, sinon « refusé ».
const REPORT: &str = "(if (i32.load8_u (i32.const 64))
       (then i32.const 1 i32.const 2000 i32.const 7 call $notify)
       (else i32.const 0 i32.const 2010 i32.const 2 call $notify))
     i32.const 16";
const REPORT_DATA: &str = r#"(data (i32.const 2000) "refusé") (data (i32.const 2010) "ok")"#;

/// Messages des notifications du dernier appel.
fn reports(host: &mut PluginHost) -> Vec<String> {
    host.take_effects()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Notify { level, message, .. } => Some(format!(
                "{}{message}",
                if level == NoticeLevel::Info { "" } else { "!" }
            )),
            _ => None,
        })
        .collect()
}

#[derive(Default)]
struct Memory(Option<String>);

impl ClipboardAccess for Memory {
    fn read(&mut self) -> Option<String> {
        self.0.clone()
    }
    fn write(&mut self, text: String) -> Result<(), String> {
        self.0 = Some(text);
        Ok(())
    }
}

#[test]
fn presse_papiers_accorde_puis_revoque() {
    let mut host = host();
    let clipboard: Arc<Mutex<Box<dyn ClipboardAccess>>> =
        Arc::new(Mutex::new(Box::new(Memory::default())));
    host.set_clipboard(Arc::clone(&clipboard));
    let imports = format!(
        "{NOTIFY} (import \"cm32p2|cupride:plugin/clipboard@0.2\" \"write-text\" (func $write (param i32 i32 i32)))"
    );
    let run = format!("i32.const 1024 i32.const 5 i32.const 64 call $write {REPORT}");
    let data = format!(r#"(data (i32.const 1024) "copie") {REPORT_DATA}"#);
    let bytes = component(&Guest {
        imports: &imports,
        run_command: &run,
        data: &data,
        ..Guest::default()
    });
    let name = host
        .load_bytes(
            manifest_with("copieur", "0.2.0", "[permissions]\nclipboard = true\n"),
            &bytes,
        )
        .unwrap();
    // Déclarée mais pas encore accordée : refusée.
    host.run_command(&name, "x", &[]).unwrap();
    assert_eq!(reports(&mut host), ["!refusé"]);
    assert_eq!(
        host.permissions(&name),
        Some(vec![(Permission::Clipboard, false)])
    );
    // Accordée (validation par l'utilisateur) : permise, sans recharger le plugin.
    assert_eq!(host.grant_all(&name), Some(vec![Permission::Clipboard]));
    host.run_command(&name, "x", &[]).unwrap();
    assert_eq!(reports(&mut host), ["ok"]);
    assert_eq!(clipboard.lock().unwrap().read().as_deref(), Some("copie"));
    // Révoquée : refusée aussitôt.
    assert!(host.revoke(&name, &Permission::Clipboard));
    host.run_command(&name, "x", &[]).unwrap();
    assert_eq!(reports(&mut host), ["!refusé"]);
}

#[test]
fn permission_accordee_mais_non_declaree() {
    let mut host = host();
    let mut grants = cupride_plugin_host::Grants::default();
    grants.grant("discret", [Permission::Clipboard]);
    host.set_grants(grants);
    let imports = format!(
        "{NOTIFY} (import \"cm32p2|cupride:plugin/clipboard@0.2\" \"read-text\" (func $read (param i32)))"
    );
    let run = format!("i32.const 64 call $read {REPORT}");
    let bytes = component(&Guest {
        imports: &imports,
        run_command: &run,
        data: REPORT_DATA,
        ..Guest::default()
    });
    host.load_bytes(manifest("discret", "0.2.0"), &bytes)
        .unwrap();
    host.run_command("discret", "x", &[]).unwrap();
    assert_eq!(reports(&mut host), ["!refusé"]);
}

/// Plugin dont la commande lit le fichier passé en premier argument.
fn reader() -> Vec<u8> {
    let imports = format!(
        "{NOTIFY} (import \"cm32p2|cupride:plugin/files@0.2\" \"read\" (func $read (param i32 i32 i32)))"
    );
    // Arguments : liste de (ptr, len) à l'adresse du 3e paramètre.
    let run = format!(
        "(call $read (i32.load (local.get 2)) (i32.load offset=4 (local.get 2)) (i32.const 64)) {REPORT}"
    );
    component(&Guest {
        imports: &imports,
        run_command: &run,
        data: REPORT_DATA,
        ..Guest::default()
    })
}

#[test]
fn fichiers_dans_la_portee_seulement() {
    let root = std::env::temp_dir().join("cupride-plugin-fichiers");
    let project = root.join("projet");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/a.rs"), "fn a() {}").unwrap();
    std::fs::write(root.join("secret"), "x").unwrap();
    let mut host = host();
    host.set_path_vars(PathVars {
        project: Some(project.clone()),
        ..PathVars::default()
    });
    let name = host
        .load_bytes(
            manifest_with(
                "lecteur",
                "0.2.0",
                "[permissions]\nfiles = [{ path = \"${project}\" }]\n",
            ),
            &reader(),
        )
        .unwrap();
    host.grant_all(&name).unwrap();
    let read = |host: &mut PluginHost, path: &str| {
        host.run_command(&name, "lire", &[path.to_owned()]).unwrap();
        reports(host)
    };
    assert_eq!(
        read(&mut host, &project.join("src/a.rs").to_string_lossy()),
        ["ok"]
    );
    assert_eq!(read(&mut host, "src/a.rs"), ["ok"], "relatif au projet");
    assert_eq!(
        read(&mut host, &root.join("secret").to_string_lossy()),
        ["!refusé"]
    );
    assert_eq!(read(&mut host, "../secret"), ["!refusé"], "sortie par ..");
    // Portée retirée : plus rien.
    host.revoke(
        &name,
        &Permission::Files {
            path: "${project}".to_owned(),
            write: false,
        },
    );
    assert_eq!(read(&mut host, "src/a.rs"), ["!refusé"]);
}

#[test]
fn ecriture_sans_permission_d_ecriture() {
    let root = std::env::temp_dir().join("cupride-plugin-ecriture");
    std::fs::create_dir_all(&root).unwrap();
    let mut host = host();
    host.set_path_vars(PathVars {
        project: Some(root.clone()),
        ..PathVars::default()
    });
    let imports = format!(
        "{NOTIFY} (import \"cm32p2|cupride:plugin/files@0.2\" \"write\" (func $write (param i32 i32 i32 i32 i32)))"
    );
    let run = format!(
        "i32.const 1024 i32.const 7 i32.const 1040 i32.const 1 i32.const 64 call $write {REPORT}"
    );
    let data =
        format!(r#"(data (i32.const 1024) "ecrit.t") (data (i32.const 1040) "x") {REPORT_DATA}"#);
    let bytes = component(&Guest {
        imports: &imports,
        run_command: &run,
        data: &data,
        ..Guest::default()
    });
    let name = host
        .load_bytes(
            manifest_with(
                "ecrivain",
                "0.2.0",
                "[permissions]\nfiles = [{ path = \"${project}\" }]\n",
            ),
            &bytes,
        )
        .unwrap();
    host.grant_all(&name).unwrap();
    let _ = std::fs::remove_file(root.join("ecrit.t"));
    host.run_command(&name, "x", &[]).unwrap();
    assert_eq!(reports(&mut host), ["!refusé"], "lecture seule");
    assert!(!root.join("ecrit.t").exists());
}

#[test]
fn documents_et_commandes() {
    let mut host = host();
    host.set_documents(Documents {
        documents: vec![DocumentSnapshot {
            id: 7,
            path: None,
            name: "a".to_owned(),
            language: None,
            modified: false,
            revision: 3,
            text: Arc::from("abc"),
            selections: vec![((0, 0), (0, 0))],
        }],
        active: Some(7),
    });
    let imports = format!(
        "{NOTIFY}
         (import \"cm32p2|cupride:plugin/documents@0.2\" \"apply\" (func $apply (param i64 i64 i32 i32 i32)))
         (import \"cm32p2|cupride:plugin/commands@0.2\" \"execute\" (func $execute (param i32 i32 i32)))"
    );
    let run = format!(
        "(call $apply (i64.const 7) (i64.const 3) (i32.const 0) (i32.const 0) (i32.const 64)) {REPORT} drop
         i32.const 1024 i32.const 9 i32.const 64 call $execute {REPORT}"
    );
    let data = format!(r#"(data (i32.const 1024) "file save") {REPORT_DATA}"#);
    let bytes = component(&Guest {
        imports: &imports,
        run_command: &run,
        data: &data,
        ..Guest::default()
    });
    let name = host
        .load_bytes(
            manifest_with(
                "editeur",
                "0.2.0",
                "[permissions]\ndocuments = \"write\"\ncommands = true\n",
            ),
            &bytes,
        )
        .unwrap();
    host.run_command(&name, "x", &[]).unwrap();
    assert_eq!(reports(&mut host), ["!refusé", "!refusé"]);
    host.grant_all(&name).unwrap();
    host.run_command(&name, "x", &[]).unwrap();
    let effects = host.take_effects();
    assert!(effects.iter().any(|e| matches!(
        e,
        Effect::Edit {
            document: 7,
            revision: 3,
            ..
        }
    )));
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::Execute { line, .. } if line == "file save"))
    );
}

#[test]
fn ni_reseau_ni_processus_hors_de_l_api() {
    // Un composant qui importe une interface que l'API ne fournit pas (réseau ici) n'est pas
    // chargé : l'hôte ne lie que les interfaces de l'API, sans WASI.
    let wit = r#"
package test:reseau;

interface sockets {
    connect: func(address: string) -> bool;
}

world plugin-reseau {
    include cupride:plugin/plugin@0.2.0;
    import sockets;
}
"#;
    let bytes = component_in(
        &Guest {
            imports: r#"(import "cm32p2|test:reseau/sockets" "connect" (func (param i32 i32) (result i32)))"#,
            ..Guest::default()
        },
        Some((wit, "plugin-reseau")),
    );
    let mut host = host();
    let error = host
        .load_bytes(
            manifest_with("espion", "0.2.0", "[permissions]\nnetwork = true\n"),
            &bytes,
        )
        .unwrap_err();
    assert!(matches!(error, LoadError::Component { .. }), "{error}");
    assert!(error.to_string().contains("sockets"), "{error}");
}
