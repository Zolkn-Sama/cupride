//! Téléchargements : index et archives, par HTTPS (ou HTTP), ou depuis le disque.

use std::io::Read;
use std::path::PathBuf;
use std::sync::Once;
use std::time::Duration;

use crate::registry::{Fetch, LocalIndex};

/// Taille maximale d'un fichier téléchargé.
const MAX_DOWNLOAD: u64 = 256 << 20;

/// Fournisseur cryptographique de `rustls`, installé une fois.
fn install_crypto() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // `ring` plutôt qu'`aws-lc-rs` (sans échange de clés post-quantique) : il se compile
        // sans CMake ni NASM sur les trois OS. Les paquets sont de toute façon vérifiés par leur
        // empreinte et leur signature, quel que soit le transport.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let _ = provider.install_default();
    });
}

fn agent() -> ureq::Agent {
    install_crypto();
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent(concat!("CuprIDE/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

/// Contenu de `url` : `https://`, `http://`, `file://` ou chemin local.
pub fn download(url: &str) -> Result<Vec<u8>, String> {
    if let Some(path) = url.strip_prefix("file://") {
        return std::fs::read(path).map_err(|e| format!("{path} : {e}"));
    }
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return std::fs::read(url).map_err(|e| format!("{url} : {e}"));
    }
    let response = agent()
        .get(url)
        .call()
        .map_err(|e| format!("{url} : {e}"))?;
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_DOWNLOAD + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{url} : {e}"))?;
    if bytes.len() as u64 > MAX_DOWNLOAD {
        return Err(format!("{url} : plus de {} Mio", MAX_DOWNLOAD >> 20));
    }
    Ok(bytes)
}

/// Index servi en fichiers bruts (par exemple `https://raw.githubusercontent.com/…/main`).
#[derive(Debug, Clone)]
pub struct HttpIndex(pub String);

impl Fetch for HttpIndex {
    fn fetch(&self, path: &str) -> Result<Vec<u8>, String> {
        download(&format!("{}/{path}", self.0.trim_end_matches('/')))
    }
}

/// Source de l'index d'après son adresse : HTTP(S), `file://` ou dossier.
pub fn source(url: &str) -> Box<dyn Fetch> {
    if url.starts_with("https://") || url.starts_with("http://") {
        Box::new(HttpIndex(url.to_owned()))
    } else {
        let path = url.strip_prefix("file://").unwrap_or(url);
        Box::new(LocalIndex(PathBuf::from(path)))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use super::*;

    /// Serveur HTTP minimal : sert `/snapshot.toml`, 404 sinon, pour `count` requêtes.
    fn serve(count: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(count) {
                let mut stream = stream.unwrap();
                let mut request = String::new();
                BufReader::new(&stream).read_line(&mut request).unwrap();
                let (status, body) = if request.starts_with("GET /index/snapshot.toml ") {
                    ("200 OK", "[packages]\n")
                } else {
                    ("404 Not Found", "")
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://{address}/index")
    }

    #[test]
    fn index_par_http() {
        let base = serve(2);
        let index = source(&base);
        assert_eq!(index.fetch("snapshot.toml").unwrap(), b"[packages]\n");
        let error = index.fetch("absent.toml").unwrap_err();
        assert!(error.contains("404"), "{error}");
    }

    #[test]
    fn fichiers_locaux() {
        let path = std::env::temp_dir().join("cupride-telechargement.txt");
        std::fs::write(&path, "contenu").unwrap();
        let text = path.to_string_lossy().into_owned();
        assert_eq!(download(&text).unwrap(), b"contenu");
        assert_eq!(download(&format!("file://{text}")).unwrap(), b"contenu");
        assert!(download("/chemin/qui/n/existe/pas").is_err());
        assert!(download("http://127.0.0.1:9/").is_err(), "port fermé");
    }
}
