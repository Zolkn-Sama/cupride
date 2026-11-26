//! Messages JSON-RPC 2.0, cadrés comme le veut LSP : un en-tête `Content-Length`, une ligne
//! vide, puis le contenu JSON.

use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Identifiant d'une requête : nombre ou texte.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    Text(String),
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(n) => write!(f, "{n}"),
            Self::Text(t) => f.write_str(t),
        }
    }
}

/// Erreur renvoyée par l'autre côté.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[error("{message} (code {code})")]
pub struct ResponseError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Codes d'erreur JSON-RPC et LSP utiles.
pub mod codes {
    /// Méthode inconnue.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// Requête annulée par le client.
    pub const REQUEST_CANCELLED: i64 = -32800;
    /// Le contenu a changé : résultat périmé.
    pub const CONTENT_MODIFIED: i64 = -32801;
}

/// Un message JSON-RPC.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// Requête : une réponse est attendue.
    Request {
        id: RequestId,
        method: String,
        params: Value,
    },
    /// Réponse à une requête.
    Response {
        id: RequestId,
        result: Result<Value, ResponseError>,
    },
    /// Notification : pas de réponse.
    Notification { method: String, params: Value },
}

/// Forme brute d'un message, pour (dé)sérialiser.
#[derive(Debug, Serialize, Deserialize)]
struct Raw {
    jsonrpc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<RequestId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    params: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<ResponseError>,
}

impl Message {
    /// Méthode d'une requête ou d'une notification.
    pub fn method(&self) -> Option<&str> {
        match self {
            Self::Request { method, .. } | Self::Notification { method, .. } => Some(method),
            Self::Response { .. } => None,
        }
    }

    /// Message en JSON.
    pub fn to_json(&self) -> String {
        let raw = match self.clone() {
            Self::Request { id, method, params } => Raw {
                jsonrpc: "2.0".to_owned(),
                id: Some(id),
                method: Some(method),
                params: Some(params),
                result: None,
                error: None,
            },
            Self::Response { id, result } => {
                let (result, error) = match result {
                    Ok(value) => (Some(value), None),
                    Err(error) => (None, Some(error)),
                };
                Raw {
                    jsonrpc: "2.0".to_owned(),
                    id: Some(id),
                    method: None,
                    params: None,
                    // Une réponse réussie a toujours un `result`, même nul.
                    result: result.or(error.is_none().then_some(Value::Null)),
                    error,
                }
            }
            Self::Notification { method, params } => Raw {
                jsonrpc: "2.0".to_owned(),
                id: None,
                method: Some(method),
                params: Some(params),
                result: None,
                error: None,
            },
        };
        serde_json::to_string(&raw).unwrap_or_default()
    }

    /// Message lu depuis du JSON.
    pub fn from_json(text: &str) -> io::Result<Self> {
        let raw: Raw = serde_json::from_str(text).map_err(invalid)?;
        let params = raw.params.unwrap_or(Value::Null);
        Ok(match (raw.id, raw.method) {
            (Some(id), Some(method)) => Self::Request { id, method, params },
            (None, Some(method)) => Self::Notification { method, params },
            (Some(id), None) => Self::Response {
                id,
                result: match raw.error {
                    Some(error) => Err(error),
                    None => Ok(raw.result.unwrap_or(Value::Null)),
                },
            },
            (None, None) => return Err(invalid("message sans identifiant ni méthode")),
        })
    }
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

/// Écrit `message`, cadré, puis vide le tampon.
pub fn write_message(writer: &mut impl Write, message: &Message) -> io::Result<()> {
    let json = message.to_json();
    write!(writer, "Content-Length: {}\r\n\r\n{json}", json.len())?;
    writer.flush()
}

/// Lit un message ; `None` à la fin du flux.
pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Message>> {
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            if length.is_some() {
                break;
            }
            // Lignes vides avant l'en-tête : ignorées.
            continue;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>().map_err(invalid)?);
        }
    }
    let length = length.unwrap_or_default();
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let text = String::from_utf8(body).map_err(invalid)?;
    Message::from_json(&text).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn aller_retour() {
        let messages = [
            Message::Request {
                id: RequestId::Number(1),
                method: "initialize".to_owned(),
                params: json!({"processId": null}),
            },
            Message::Notification {
                method: "textDocument/didOpen".to_owned(),
                params: json!({"text": "é😀"}),
            },
            Message::Response {
                id: RequestId::Text("a".to_owned()),
                result: Ok(Value::Null),
            },
            Message::Response {
                id: RequestId::Number(2),
                result: Err(ResponseError {
                    code: codes::METHOD_NOT_FOUND,
                    message: "inconnue".to_owned(),
                    data: None,
                }),
            },
        ];
        let mut bytes = Vec::new();
        for message in &messages {
            write_message(&mut bytes, message).unwrap();
        }
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.starts_with("Content-Length: "));
        assert!(text.contains(r#""result":null"#), "réponse nulle explicite");
        let mut reader = io::BufReader::new(&bytes[..]);
        for message in &messages {
            assert_eq!(read_message(&mut reader).unwrap().as_ref(), Some(message));
        }
        assert_eq!(read_message(&mut reader).unwrap(), None);
    }

    #[test]
    fn en_tetes_supplementaires_et_longueur_en_octets() {
        let body = r#"{"jsonrpc":"2.0","method":"x","params":{"t":"é"}}"#;
        let framed = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut reader = io::BufReader::new(framed.as_bytes());
        let message = read_message(&mut reader).unwrap().unwrap();
        assert_eq!(message.method(), Some("x"));
    }

    #[test]
    fn message_invalide() {
        let framed = "Content-Length: 2\r\n\r\n{}";
        let mut reader = io::BufReader::new(framed.as_bytes());
        assert!(read_message(&mut reader).is_err());
    }
}
