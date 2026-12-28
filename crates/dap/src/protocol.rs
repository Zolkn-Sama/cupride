//! Messages du protocole DAP (Debug Adapter Protocol), cadrés comme ceux de LSP : un en-tête
//! `Content-Length`, une ligne vide, puis le contenu JSON.

use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Un message DAP.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// Requête (du client, ou de l'adaptateur : `runInTerminal`…).
    Request {
        /// Numéro du message.
        seq: i64,
        /// Commande.
        command: String,
        /// Arguments.
        arguments: Value,
    },
    /// Réponse à la requête numéro `request_seq`.
    Response {
        /// Numéro du message.
        seq: i64,
        /// Numéro de la requête.
        request_seq: i64,
        /// Commande de la requête.
        command: String,
        /// Réussite.
        success: bool,
        /// Message d'erreur, en cas d'échec.
        message: Option<String>,
        /// Contenu.
        body: Value,
    },
    /// Évènement de l'adaptateur.
    Event {
        /// Numéro du message.
        seq: i64,
        /// Évènement.
        event: String,
        /// Contenu.
        body: Value,
    },
}

/// Forme brute d'un message, pour (dé)sérialiser.
#[derive(Debug, Serialize, Deserialize)]
struct Raw {
    seq: i64,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    arguments: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    success: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    event: Option<String>,
}

impl Message {
    /// Numéro du message.
    pub fn seq(&self) -> i64 {
        match self {
            Self::Request { seq, .. } | Self::Response { seq, .. } | Self::Event { seq, .. } => {
                *seq
            }
        }
    }

    /// Message en JSON.
    pub fn to_json(&self) -> String {
        let raw = match self.clone() {
            Self::Request {
                seq,
                command,
                arguments,
            } => Raw {
                seq,
                kind: "request".to_owned(),
                command: Some(command),
                arguments: (!arguments.is_null()).then_some(arguments),
                request_seq: None,
                success: None,
                message: None,
                body: None,
                event: None,
            },
            Self::Response {
                seq,
                request_seq,
                command,
                success,
                message,
                body,
            } => Raw {
                seq,
                kind: "response".to_owned(),
                command: Some(command),
                arguments: None,
                request_seq: Some(request_seq),
                success: Some(success),
                message,
                body: (!body.is_null()).then_some(body),
                event: None,
            },
            Self::Event { seq, event, body } => Raw {
                seq,
                kind: "event".to_owned(),
                command: None,
                arguments: None,
                request_seq: None,
                success: None,
                message: None,
                body: (!body.is_null()).then_some(body),
                event: Some(event),
            },
        };
        serde_json::to_string(&raw).unwrap_or_default()
    }

    /// Message lu depuis du JSON.
    pub fn from_json(text: &[u8]) -> io::Result<Self> {
        let raw: Raw = serde_json::from_slice(text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
        Ok(match raw.kind.as_str() {
            "request" => Self::Request {
                seq: raw.seq,
                command: raw
                    .command
                    .ok_or_else(|| invalid("requête sans commande"))?,
                arguments: raw.arguments.unwrap_or(Value::Null),
            },
            "response" => Self::Response {
                seq: raw.seq,
                request_seq: raw
                    .request_seq
                    .ok_or_else(|| invalid("réponse sans request_seq"))?,
                command: raw.command.unwrap_or_default(),
                success: raw.success.unwrap_or(false),
                message: raw.message,
                body: raw.body.unwrap_or(Value::Null),
            },
            "event" => Self::Event {
                seq: raw.seq,
                event: raw.event.ok_or_else(|| invalid("évènement sans nom"))?,
                body: raw.body.unwrap_or(Value::Null),
            },
            other => return Err(invalid(&format!("type de message inconnu : {other}"))),
        })
    }
}

/// Plus gros message accepté.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// Lit un message ; `None` à la fin du flux.
pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Message>> {
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let header = line.trim_end();
        if header.is_empty() {
            if length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.unwrap_or_default();
    if length > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message trop gros",
        ));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Message::from_json(&body).map(Some)
}

/// Écrit un message.
pub fn write_message(writer: &mut impl Write, message: &Message) -> io::Result<()> {
    let json = message.to_json();
    // En un seul bloc : certains adaptateurs lisent mal un message arrivé en morceaux.
    let mut bytes = format!("Content-Length: {}\r\n\r\n", json.len()).into_bytes();
    bytes.extend_from_slice(json.as_bytes());
    writer.write_all(&bytes)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn aller_retour() {
        let messages = [
            Message::Request {
                seq: 1,
                command: "initialize".to_owned(),
                arguments: json!({"adapterID": "lldb", "é": "😀"}),
            },
            Message::Response {
                seq: 2,
                request_seq: 1,
                command: "initialize".to_owned(),
                success: true,
                message: None,
                body: json!({"supportsConfigurationDoneRequest": true}),
            },
            Message::Response {
                seq: 3,
                request_seq: 2,
                command: "launch".to_owned(),
                success: false,
                message: Some("programme introuvable".to_owned()),
                body: Value::Null,
            },
            Message::Event {
                seq: 4,
                event: "initialized".to_owned(),
                body: Value::Null,
            },
        ];
        let mut bytes = Vec::new();
        for message in &messages {
            write_message(&mut bytes, message).unwrap();
        }
        let mut reader = io::BufReader::new(&bytes[..]);
        for message in &messages {
            assert_eq!(read_message(&mut reader).unwrap().as_ref(), Some(message));
        }
        assert_eq!(read_message(&mut reader).unwrap(), None);
        assert!(Message::from_json(br#"{"seq":1,"type":"autre"}"#).is_err());
    }
}
