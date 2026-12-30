//! Groupe `ui` : éléments de l'interface (ligne de commande, palette…).

use clap::Arg;

use crate::command::{CommandDef, CommandError, CommandOutput, CommandRegistry};
use crate::ui_request::UiRequest;

pub(super) fn register(registry: &mut CommandRegistry) -> Result<(), CommandError> {
    registry.register(CommandDef::new(
        "update",
        "check",
        "Vérifie tout de suite si une nouvelle version de CuprIDE est publiée (même avec [updates] check = false)",
        |editor, _| {
            editor.request_ui(UiRequest::CheckUpdates);
            Ok(CommandOutput::message("recherche d'une nouvelle version…"))
        },
    ))?;

    registry.register(
        CommandDef::new(
            "ui",
            "command-line",
            "Ouvre la ligne de commande, éventuellement préremplie",
            |editor, args| {
                let text = args.get_one::<String>("texte").cloned().unwrap_or_default();
                editor.request_ui(UiRequest::CommandLine(text));
                Ok(CommandOutput::None)
            },
        )
        .arg(Arg::new("texte").help("Texte placé dans la ligne de commande")),
    )?;
    registry.register(CommandDef::new(
        "ui",
        "palette",
        "Ouvre la palette : recherche floue parmi toutes les commandes",
        |editor, _| {
            editor.request_ui(UiRequest::Palette);
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(CommandDef::new(
        "ui",
        "quick-open",
        "Ouvre un fichier du projet en tapant une partie de son chemin (recherche floue)",
        |editor, _| {
            editor.request_ui(UiRequest::QuickOpen);
            Ok(CommandOutput::None)
        },
    ))?;
    registry.register(
        CommandDef::new(
            "ui",
            "open-url",
            "Ouvre une adresse web (http, https, file) dans le navigateur par défaut",
            |_, args| {
                let url: &String = args.get_one("adresse").expect("argument requis");
                check_url(url)?;
                open_url(url)?;
                Ok(CommandOutput::message(format!("ouverture de {url}")))
            },
        )
        .arg(Arg::new("adresse").required(true).help("Adresse à ouvrir")),
    )?;
    Ok(())
}

/// Seules les adresses web et de fichiers sont ouvertes : jamais un programme ou un script.
fn check_url(url: &str) -> Result<(), CommandError> {
    let lower = url.to_ascii_lowercase();
    let allowed = ["http://", "https://", "file://"]
        .iter()
        .any(|scheme| lower.starts_with(scheme));
    if !allowed || url.chars().any(char::is_control) {
        return Err(CommandError::Failed(format!(
            "adresse refusée : « {url} » (http, https ou file seulement)"
        )));
    }
    Ok(())
}

/// Ouvre `url` avec le programme du système (`open`, `xdg-open`, gestionnaire d'URL de
/// Windows), sans l'attendre.
fn open_url(url: &str) -> Result<(), CommandError> {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        // Pas `cmd /C start` : cmd interpréterait les « & » de l'adresse.
        let mut command = std::process::Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        std::process::Command::new("xdg-open")
    };
    command
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|e| CommandError::Failed(format!("navigateur introuvable : {e}")))?;
    // Le processus est attendu ailleurs, pour ne pas laisser de zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod url_tests {
    use super::check_url;

    #[test]
    fn seules_les_adresses_web_sont_ouvertes() {
        assert!(check_url("https://exemple.org/a?b=1&c=2").is_ok());
        assert!(check_url("HTTP://exemple.org").is_ok());
        assert!(check_url("file:///tmp/rapport.html").is_ok());
        assert!(check_url("javascript:alert(1)").is_err());
        assert!(check_url("/Applications/Calculator.app").is_err());
        assert!(check_url("https://a.org\n").is_err());
    }
}

#[cfg(test)]
mod tests {
    use crate::editor::Editor;
    use crate::ui_request::UiRequest;

    #[test]
    fn demande_d_ouverture() {
        let mut e = Editor::new();
        e.execute("ui command-line 'file open '").unwrap();
        assert_eq!(
            e.take_ui_requests(),
            [UiRequest::CommandLine("file open ".into())]
        );
        assert!(e.take_ui_requests().is_empty(), "lues une seule fois");
    }
}
