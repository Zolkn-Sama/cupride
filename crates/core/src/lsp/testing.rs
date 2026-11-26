//! Faux serveur de langage pour les tests : un thread qui répond à `initialize`, garde les
//! messages reçus, et s'arrête (« plante ») à la demande.

use std::io::{self, BufReader};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cupride_lsp::jsonrpc::{read_message, write_message};
use cupride_lsp::{Connection, Message};
use serde_json::{Value, json};

use super::Launcher;
use crate::editor::Editor;

/// Ce que le faux serveur a reçu : (méthode, paramètres), dans l'ordre.
pub(crate) type Received = Arc<Mutex<Vec<(String, Value)>>>;

/// Lanceur de faux serveurs. Une notification `test/crash` fait « planter » le serveur ;
/// `answers` donne la réponse à chaque méthode de requête (null sinon), et pour `initialize`
/// les capacités ajoutées. `encoding` est l'encodage annoncé.
pub(crate) fn launcher(
    received: Received,
    encoding: &'static str,
    answers: Vec<(&'static str, Value)>,
) -> (Launcher, Arc<Mutex<usize>>) {
    let launches = Arc::new(Mutex::new(0));
    let count = Arc::clone(&launches);
    let launcher: Launcher = Box::new(move |spec, _root, waker, trace| {
        *count.lock().unwrap() += 1;
        let (client_reader, server_writer) = io::pipe()?;
        let (server_reader, client_writer) = io::pipe()?;
        let received = Arc::clone(&received);
        let answers = answers.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(server_reader);
            let mut writer = server_writer;
            while let Ok(Some(message)) = read_message(&mut reader) {
                match message {
                    Message::Request { id, method, params } => {
                        let result = if method == "initialize" {
                            // Capacités de base, complétées par la réponse prévue à `initialize`.
                            let mut capabilities = json!({
                                "positionEncoding": encoding,
                                "textDocumentSync": 2,
                            });
                            if let Some((_, extra)) =
                                answers.iter().find(|(m, _)| *m == "initialize")
                                && let Some(extra) = extra.as_object()
                            {
                                for (k, v) in extra {
                                    capabilities[k] = v.clone();
                                }
                            }
                            json!({ "capabilities": capabilities })
                        } else {
                            answers
                                .iter()
                                .find(|(m, _)| *m == method)
                                .map_or(Value::Null, |(_, v)| v.clone())
                        };
                        received.lock().unwrap().push((method, params));
                        let _ = write_message(
                            &mut writer,
                            &Message::Response {
                                id,
                                result: Ok(result),
                            },
                        );
                    }
                    Message::Notification { method, params } => {
                        let stop = method == "test/crash" || method == "exit";
                        received.lock().unwrap().push((method, params));
                        if stop {
                            return;
                        }
                    }
                    Message::Response { .. } => {}
                }
            }
        });
        Ok(Connection::from_streams(
            &spec.language,
            client_reader,
            client_writer,
            waker,
            trace,
        ))
    });
    (launcher, launches)
}

/// Relève les messages des serveurs jusqu'à ce que `done` soit vrai (5 s au plus).
pub(crate) fn wait_until(editor: &mut Editor, mut done: impl FnMut(&mut Editor) -> bool) {
    let start = Instant::now();
    loop {
        editor.poll_lsp();
        if done(editor) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "attente trop longue"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Méthodes reçues par le faux serveur.
pub(crate) fn methods(received: &Received) -> Vec<String> {
    received
        .lock()
        .unwrap()
        .iter()
        .map(|(m, _)| m.clone())
        .collect()
}
