//! Chemins de fichiers ↔ URI `file://`, comme les échangent les serveurs de langage.

use std::path::{Path, PathBuf};

/// Octets gardés tels quels dans un chemin d'URI (non réservés, et `/`).
fn keep(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/')
}

/// URI `file://` du chemin absolu `path`.
pub fn path_to_uri(path: &Path) -> String {
    let text = path.to_string_lossy();
    // Windows : `C:\dossier` → `/C:/dossier`.
    let text = text.replace('\\', "/");
    let text = if text.starts_with('/') {
        text
    } else {
        format!("/{text}")
    };
    let mut uri = String::from("file://");
    for (index, byte) in text.bytes().enumerate() {
        // Le `:` d'une lettre de lecteur reste lisible.
        if keep(byte) || (byte == b':' && index == 2) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// Chemin du fichier de l'URI `file://` `uri`, ou `None` pour un autre schéma.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // Hôte éventuel (`file://localhost/…`) ignoré.
    let rest = &rest[rest.find('/')?..];
    let mut bytes = Vec::with_capacity(rest.len());
    let mut iter = rest.bytes();
    while let Some(byte) = iter.next() {
        if byte == b'%' {
            let high = iter.next()?;
            let low = iter.next()?;
            let hex = [high, low];
            let hex = std::str::from_utf8(&hex).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    let text = String::from_utf8(bytes).ok()?;
    // `/C:/dossier` → `C:/dossier` (lettre de lecteur Windows).
    let is_drive =
        text.len() >= 3 && text.as_bytes()[2] == b':' && text.as_bytes()[1].is_ascii_alphabetic();
    if is_drive {
        Some(PathBuf::from(text[1..].replace('/', "\\")))
    } else {
        Some(PathBuf::from(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aller_retour() {
        let path = Path::new("/home/moi/projet été/src/main#1.rs");
        let uri = path_to_uri(path);
        assert_eq!(
            uri,
            "file:///home/moi/projet%20%C3%A9t%C3%A9/src/main%231.rs"
        );
        assert_eq!(uri_to_path(&uri).as_deref(), Some(path));
        assert_eq!(
            uri_to_path("file://localhost/tmp/a.c").as_deref(),
            Some(Path::new("/tmp/a.c"))
        );
        assert_eq!(uri_to_path("https://exemple.fr/a"), None);
    }

    #[test]
    fn lecteur_windows() {
        assert_eq!(
            path_to_uri(Path::new("C:\\Users\\moi\\a b.rs")),
            "file:///C:/Users/moi/a%20b.rs"
        );
        assert_eq!(
            uri_to_path("file:///c%3A/Users/moi/a%20b.rs"),
            Some(PathBuf::from("c:\\Users\\moi\\a b.rs"))
        );
    }
}
