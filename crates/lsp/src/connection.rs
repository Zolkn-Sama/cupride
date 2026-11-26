//! Dialogue avec un serveur : un thread lit ses messages, un autre écrit les nôtres, un
//! troisième garde la fin de sa sortie d'erreur. Le thread principal envoie sans attendre et
//! relève les messages reçus ([`Connection::poll`]) quand il est réveillé.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::jsonrpc::{Message, RequestId, ResponseError, read_message, write_message};

/// Lignes de la sortie d'erreur gardées, pour expliquer un plantage.
const STDERR_TAIL: usize = 30;

/// Appelé depuis les threads de lecture quand un message arrive : l'application y réveille sa
/// boucle d'événements.
#[derive(Clone)]
pub struct Waker(Arc<dyn Fn() + Send + Sync>);

impl Waker {
    /// Réveil qui appelle `wake`.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(wake))
    }

    /// Réveil qui ne fait rien (tests, console).
    pub fn none() -> Self {
        Self::new(|| {})
    }

    fn wake(&self) {
        (self.0)();
    }
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Waker")
    }
}

/// Ce qui arrive du serveur.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Un message : réponse, notification, ou requête du serveur.
    Message(Message),
    /// Le flux est fermé (le serveur s'est arrêté ou a planté). `stderr` : les dernières lignes
    /// de sa sortie d'erreur.
    Closed { stderr: String },
}

/// Dialogue avec un serveur de langage.
pub struct Connection {
    name: String,
    outgoing: Sender<Message>,
    events: Receiver<Event>,
    next_id: i64,
    child: Option<Child>,
    trace: Arc<AtomicBool>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("name", &self.name)
            .field("pid", &self.child.as_ref().map(Child::id))
            .finish_non_exhaustive()
    }
}

/// Journal du trafic (cible `cupride_lsp::trafic`), si activé.
fn log(trace: &AtomicBool, name: &str, direction: &str, message: &Message) {
    if trace.load(Ordering::Relaxed) {
        tracing::info!(
            target: "cupride_lsp::trafic",
            serveur = name,
            "{direction} {}",
            message.to_json()
        );
    }
}

impl Connection {
    /// Lance `program` (dans le dossier `cwd`) et dialogue sur son entrée et sa sortie
    /// standard. Erreur `NotFound` si le programme est introuvable.
    pub fn spawn(
        name: &str,
        program: &str,
        args: &[String],
        cwd: &Path,
        waker: Waker,
        trace: bool,
    ) -> io::Result<Self> {
        let mut child = Command::new(program)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            return Err(io::Error::other("flux du serveur indisponibles"));
        };
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        spawn_stderr(name, stderr, Arc::clone(&tail));
        let mut connection = Self::start(name, stdout, stdin, waker, trace, tail);
        connection.child = Some(child);
        Ok(connection)
    }

    /// Dialogue sur des flux quelconques (tests, serveur déjà lancé).
    pub fn from_streams(
        name: &str,
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        waker: Waker,
        trace: bool,
    ) -> Self {
        Self::start(
            name,
            reader,
            writer,
            waker,
            trace,
            Arc::new(Mutex::new(VecDeque::new())),
        )
    }

    fn start(
        name: &str,
        reader: impl Read + Send + 'static,
        mut writer: impl Write + Send + 'static,
        waker: Waker,
        trace: bool,
        stderr: Arc<Mutex<VecDeque<String>>>,
    ) -> Self {
        let trace = Arc::new(AtomicBool::new(trace));
        let (outgoing, to_write) = mpsc::channel::<Message>();
        let (sender, events) = mpsc::channel();

        let writer_name = name.to_owned();
        let writer_trace = Arc::clone(&trace);
        let _ = std::thread::Builder::new()
            .name(format!("lsp-ecriture-{name}"))
            .spawn(move || {
                for message in to_write {
                    log(&writer_trace, &writer_name, "→", &message);
                    if let Err(error) = write_message(&mut writer, &message) {
                        tracing::debug!(serveur = writer_name, %error, "écriture impossible");
                        break;
                    }
                }
            });

        let reader_name = name.to_owned();
        let reader_trace = Arc::clone(&trace);
        let _ = std::thread::Builder::new()
            .name(format!("lsp-lecture-{name}"))
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                loop {
                    match read_message(&mut reader) {
                        Ok(Some(message)) => {
                            log(&reader_trace, &reader_name, "←", &message);
                            if sender.send(Event::Message(message)).is_err() {
                                return;
                            }
                            waker.wake();
                        }
                        Ok(None) => break,
                        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                            tracing::warn!(serveur = reader_name, %error, "message illisible ignoré");
                        }
                        Err(error) => {
                            tracing::debug!(serveur = reader_name, %error, "lecture impossible");
                            break;
                        }
                    }
                }
                // Laisse au thread de la sortie d'erreur le temps de finir.
                std::thread::sleep(Duration::from_millis(50));
                let stderr = stderr
                    .lock()
                    .map(|lines| lines.iter().cloned().collect::<Vec<_>>().join("\n"))
                    .unwrap_or_default();
                let _ = sender.send(Event::Closed { stderr });
                waker.wake();
            });

        Self {
            name: name.to_owned(),
            outgoing,
            events,
            next_id: 1,
            child: None,
            trace,
        }
    }

    /// Nom du serveur (pour les messages).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Identifiant du processus du serveur, s'il a été lancé par [`Connection::spawn`].
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// Active ou coupe le journal du trafic.
    pub fn set_trace(&self, trace: bool) {
        self.trace.store(trace, Ordering::Relaxed);
    }

    /// Envoie une requête ; sa réponse arrivera en [`Event::Message`]. Renvoie son identifiant.
    pub fn request(&mut self, method: &str, params: Value) -> RequestId {
        let id = RequestId::Number(self.next_id);
        self.next_id += 1;
        self.send(Message::Request {
            id: id.clone(),
            method: method.to_owned(),
            params,
        });
        id
    }

    /// Envoie une notification.
    pub fn notify(&self, method: &str, params: Value) {
        self.send(Message::Notification {
            method: method.to_owned(),
            params,
        });
    }

    /// Répond à une requête du serveur.
    pub fn respond(&self, id: RequestId, result: Result<Value, ResponseError>) {
        self.send(Message::Response { id, result });
    }

    /// Annule une requête en cours : le serveur peut répondre par une erreur, ou plus du tout.
    pub fn cancel(&self, id: &RequestId) {
        self.notify("$/cancelRequest", serde_json::json!({ "id": id }));
    }

    fn send(&self, message: Message) {
        // Thread d'écriture arrêté : le serveur est fermé, ce qui sera signalé par Closed.
        let _ = self.outgoing.send(message);
    }

    /// Messages reçus depuis le dernier appel, sans attendre.
    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// Attend le prochain message au plus `timeout` (arrêt, tests).
    pub fn wait(&self, timeout: Duration) -> Option<Event> {
        match self.events.recv_timeout(timeout) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => None,
        }
    }

    /// Code de sortie du serveur, s'il s'est arrêté.
    pub fn exit_status(&mut self) -> Option<std::process::ExitStatus> {
        self.child.as_mut()?.try_wait().ok().flatten()
    }

    /// Arrête le serveur de force.
    pub fn kill(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child
            && child.try_wait().ok().flatten().is_none()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Garde les dernières lignes de la sortie d'erreur, et les journalise.
fn spawn_stderr(
    name: &str,
    stderr: impl Read + Send + 'static,
    tail: Arc<Mutex<VecDeque<String>>>,
) {
    let name = name.to_owned();
    let _ = std::thread::Builder::new()
        .name(format!("lsp-erreurs-{name}"))
        .spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                tracing::debug!(target: "cupride_lsp::stderr", serveur = name, "{line}");
                if let Ok(mut tail) = tail.lock() {
                    if tail.len() == STDERR_TAIL {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use serde_json::json;

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    /// Faux serveur dans un thread : répond `{"echo": params}` à chaque requête, signale les
    /// annulations par une notification, et s'arrête sur `exit`.
    fn fake_server() -> (Connection, Arc<AtomicUsize>) {
        let (client_reader, server_writer) = io::pipe().unwrap();
        let (server_reader, client_writer) = io::pipe().unwrap();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(server_reader);
            let mut writer = server_writer;
            // Le serveur demande quelque chose au client dès le début.
            write_message(
                &mut writer,
                &Message::Request {
                    id: RequestId::Text("s1".to_owned()),
                    method: "workspace/configuration".to_owned(),
                    params: json!({}),
                },
            )
            .unwrap();
            while let Ok(Some(message)) = read_message(&mut reader) {
                let reply = match message {
                    Message::Request { id, params, .. } => Message::Response {
                        id,
                        result: Ok(json!({ "echo": params })),
                    },
                    Message::Notification { method, params } if method == "$/cancelRequest" => {
                        Message::Notification {
                            method: "annulé".to_owned(),
                            params,
                        }
                    }
                    Message::Notification { method, .. } if method == "exit" => return,
                    _ => continue,
                };
                write_message(&mut writer, &reply).unwrap();
            }
        });
        let woken = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&woken);
        let waker = Waker::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let connection =
            Connection::from_streams("faux", client_reader, client_writer, waker, true);
        (connection, woken)
    }

    #[test]
    fn requetes_reponses_notifications_et_annulation() {
        let (mut connection, woken) = fake_server();
        // Requête du serveur.
        let Some(Event::Message(Message::Request { id, method, .. })) = connection.wait(WAIT)
        else {
            panic!("requête du serveur attendue");
        };
        assert_eq!(method, "workspace/configuration");
        connection.respond(id, Ok(json!([])));
        // Requête du client et sa réponse.
        let id = connection.request("textDocument/hover", json!({"x": 1}));
        assert_eq!(id, RequestId::Number(1));
        assert_eq!(
            connection.wait(WAIT),
            Some(Event::Message(Message::Response {
                id,
                result: Ok(json!({"echo": {"x": 1}})),
            }))
        );
        let second = connection.request("autre", Value::Null);
        assert_eq!(second, RequestId::Number(2), "identifiants croissants");
        assert!(matches!(connection.wait(WAIT), Some(Event::Message(_))));
        // Annulation.
        connection.cancel(&RequestId::Number(7));
        assert_eq!(
            connection.wait(WAIT),
            Some(Event::Message(Message::Notification {
                method: "annulé".to_owned(),
                params: json!({"id": 7}),
            }))
        );
        assert!(woken.load(Ordering::SeqCst) >= 3, "réveil à chaque message");
        // Fin du serveur.
        connection.notify("exit", Value::Null);
        assert_eq!(
            connection.wait(WAIT),
            Some(Event::Closed {
                stderr: String::new()
            })
        );
        assert!(connection.poll().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn processus_enfant() {
        // `cat` renvoie ce qu'il reçoit : notre notification revient.
        let dir = std::env::temp_dir();
        let mut connection =
            Connection::spawn("cat", "cat", &[], &dir, Waker::none(), false).unwrap();
        assert!(connection.pid().is_some());
        connection.notify("ping", json!({"é": "😀"}));
        assert_eq!(
            connection.wait(WAIT),
            Some(Event::Message(Message::Notification {
                method: "ping".to_owned(),
                params: json!({"é": "😀"}),
            }))
        );
        connection.kill();
        assert!(matches!(connection.wait(WAIT), Some(Event::Closed { .. })));
        assert!(connection.exit_status().is_some());
    }

    #[test]
    fn programme_introuvable() {
        let error = Connection::spawn(
            "x",
            "cupride-serveur-qui-n-existe-pas",
            &[],
            &std::env::temp_dir(),
            Waker::none(),
            false,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
