//! Faux adaptateur de débogage, pour les tests (de ce crate et de l'IDE) : un thread qui joue un
//! programme simple.
//!
//! Le programme a un thread `main` ; sa pile a deux cadres (`main` puis `start`) dans le fichier
//! `program`. Il s'arrête au premier point d'arrêt vérifié (ligne demandée), sinon il se termine
//! (code 0) dès la configuration finie. À l'arrêt : une portée `Locals` (`x = 42`, `v` qui a un
//! enfant `[0] = 1`) ; `evaluate` renvoie `<expression> = 84` (`erreur` échoue) ; `next`,
//! `stepIn` et `stepOut` s'arrêtent à la ligne suivante ; `continue` termine le programme.
//! Un point d'arrêt sur une ligne au-delà de 1000 n'est pas vérifié. Les points de
//! journalisation écrivent leur message sans arrêter.

use std::io::{self, BufReader};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::connection::{Connection, Waker};
use crate::protocol::{Message, read_message, write_message};

/// Ce que le faux adaptateur a reçu : (commande, arguments), dans l'ordre.
pub type Received = Arc<Mutex<Vec<(String, Value)>>>;

/// Commandes reçues.
pub fn commands(received: &Received) -> Vec<String> {
    received
        .lock()
        .map(|r| r.iter().map(|(c, _)| c.clone()).collect())
        .unwrap_or_default()
}

/// Lance le faux adaptateur sur des tubes ; `capabilities` : ses capacités ajoutées.
pub fn adapter(
    program: PathBuf,
    capabilities: Value,
    waker: Waker,
) -> io::Result<(Connection, Received)> {
    let (client_reader, adapter_writer) = io::pipe()?;
    let (adapter_reader, client_writer) = io::pipe()?;
    let received: Received = Arc::default();
    let log = Arc::clone(&received);
    std::thread::spawn(move || {
        let mut reader = BufReader::new(adapter_reader);
        let mut writer = adapter_writer;
        let mut seq = 1000;
        let mut stop_line: Option<usize> = None;
        let mut current = 0;
        let mut logs: Vec<(usize, String)> = Vec::new();
        while let Ok(Some(message)) = read_message(&mut reader) {
            let Message::Request {
                seq: request_seq,
                command,
                arguments,
            } = message
            else {
                continue;
            };
            if let Ok(mut log) = log.lock() {
                log.push((command.clone(), arguments.clone()));
            }
            let mut body = Value::Null;
            let mut success = true;
            let mut error = None;
            let mut after: Vec<(&str, Value)> = Vec::new();
            match command.as_str() {
                "initialize" => {
                    body = json!({
                        "supportsConfigurationDoneRequest": true,
                        "supportsConditionalBreakpoints": true,
                        "supportsHitConditionalBreakpoints": true,
                        "supportsLogPoints": true,
                        "supportsEvaluateForHovers": true,
                    });
                    if let (Some(body), Some(extra)) =
                        (body.as_object_mut(), capabilities.as_object())
                    {
                        for (k, v) in extra {
                            body.insert(k.clone(), v.clone());
                        }
                    }
                }
                "launch" | "attach" => {
                    if arguments.get("program").and_then(Value::as_str) == Some("introuvable") {
                        success = false;
                        error = Some("programme introuvable".to_owned());
                    } else {
                        after.push(("initialized", Value::Null));
                    }
                }
                "setBreakpoints" => {
                    let list = arguments["breakpoints"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    let mut answers = Vec::new();
                    stop_line = None;
                    logs.retain(|_| false);
                    for (i, b) in list.iter().enumerate() {
                        let line = b["line"].as_u64().unwrap_or_default() as usize;
                        let verified = line <= 1000;
                        if verified {
                            if let Some(message) = b.get("logMessage").and_then(Value::as_str) {
                                logs.push((line, message.to_owned()));
                            } else if stop_line.is_none_or(|l| line < l) {
                                stop_line = Some(line);
                            }
                        }
                        answers.push(json!({
                            "id": i + 1,
                            "verified": verified,
                            "line": line,
                            "message": if verified { Value::Null } else { json!("pas de code à cette ligne") },
                        }));
                    }
                    body = json!({ "breakpoints": answers });
                }
                "configurationDone" => {
                    for (_, message) in &logs {
                        after.push((
                            "output",
                            json!({ "category": "console", "output": format!("{message}\n") }),
                        ));
                    }
                    match stop_line {
                        Some(line) => {
                            current = line;
                            after.push((
                                "stopped",
                                json!({ "reason": "breakpoint", "threadId": 1 }),
                            ));
                        }
                        None => {
                            after.push(("exited", json!({ "exitCode": 0 })));
                            after.push(("terminated", Value::Null));
                        }
                    }
                }
                "threads" => body = json!({ "threads": [{ "id": 1, "name": "main" }] }),
                "stackTrace" => {
                    let source = json!({ "name": "main.c", "path": program });
                    body = json!({ "stackFrames": [
                        { "id": 1, "name": "main", "source": source, "line": current, "column": 1 },
                        { "id": 2, "name": "start", "source": source, "line": 1, "column": 1 },
                    ], "totalFrames": 2 });
                }
                "scopes" => {
                    let frame = arguments["frameId"].as_i64().unwrap_or_default();
                    body = json!({ "scopes": [
                        { "name": "Locals", "variablesReference": 10 * frame, "expensive": false },
                        { "name": "Registres", "variablesReference": 99, "expensive": true },
                    ] });
                }
                "variables" => {
                    let reference = arguments["variablesReference"].as_i64().unwrap_or_default();
                    body = match reference {
                        11 => {
                            json!({ "variables": [{ "name": "[0]", "value": "1", "variablesReference": 0 }] })
                        }
                        99 => {
                            json!({ "variables": [{ "name": "pc", "value": "0x10", "variablesReference": 0 }] })
                        }
                        _ => json!({ "variables": [
                            { "name": "x", "value": "42", "type": "int", "variablesReference": 0 },
                            { "name": "v", "value": "[1]", "type": "vec", "variablesReference": 11 },
                        ] }),
                    };
                }
                "evaluate" => {
                    let expression = arguments["expression"].as_str().unwrap_or_default();
                    if expression == "erreur" {
                        success = false;
                        error = Some("expression invalide".to_owned());
                    } else {
                        body = json!({ "result": format!("{expression} = 84"), "variablesReference": 0 });
                    }
                }
                "next" | "stepIn" | "stepOut" => {
                    current += 1;
                    after.push(("stopped", json!({ "reason": "step", "threadId": 1 })));
                }
                "continue" => {
                    body = json!({ "allThreadsContinued": true });
                    after.push((
                        "output",
                        json!({ "category": "stdout", "output": "fini\n" }),
                    ));
                    after.push(("exited", json!({ "exitCode": 3 })));
                    after.push(("terminated", Value::Null));
                }
                "pause" => after.push(("stopped", json!({ "reason": "pause", "threadId": 1 }))),
                "disconnect" => {}
                _ => {}
            }
            seq += 1;
            let _ = write_message(
                &mut writer,
                &Message::Response {
                    seq,
                    request_seq,
                    command: command.clone(),
                    success,
                    message: error,
                    body,
                },
            );
            for (name, body) in after {
                seq += 1;
                let _ = write_message(
                    &mut writer,
                    &Message::Event {
                        seq,
                        event: name.to_owned(),
                        body,
                    },
                );
            }
            if command == "disconnect" {
                return;
            }
        }
    });
    Ok((
        Connection::from_streams("faux", client_reader, client_writer, waker),
        received,
    ))
}
