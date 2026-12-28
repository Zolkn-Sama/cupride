//! Dialogue avec un adaptateur de débogage : par son entrée et sa sortie standard, ou par une
//! connexion TCP à un port qu'il écoute. Un thread lit ses messages, un autre écrit les nôtres ;
//! le thread principal envoie sans attendre et relève les messages reçus
//! ([`Connection::poll`]) quand il est réveillé.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::protocol::{Message, read_message, write_message};

/// Lignes de la sortie d'erreur gardées, pour expliquer un plantage.
const STDERR_TAIL: usize = 30;

/// Attente au plus de l'écoute d'un adaptateur lancé en TCP.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Appelé depuis les threads de lecture quand un message arrive : l'application y réveille sa
/// boucle d'évènements.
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

/// Ce qui arrive de l'adaptateur.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Un message.
    Message(Message),
    /// Le flux est fermé (l'adaptateur s'est arrêté, a planté, ou n'a pas pu être joint).
    /// `stderr` : les dernières lignes de sa sortie d'erreur, ou la raison.
    Closed {
        /// Explication.
        stderr: String,
    },
}

/// Flux ouverts vers l'adaptateur.
type Streams = (Box<dyn Read + Send>, Box<dyn Write + Send>);

/// Dialogue avec un adaptateur.
pub struct Connection {
    name: String,
    outgoing: Sender<Message>,
    events: Receiver<Event>,
    next_seq: i64,
    child: Option<Child>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("name", &self.name)
            .field("pid", &self.child.as_ref().map(Child::id))
            .finish_non_exhaustive()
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
            return Err(io::Error::other("flux de l'adaptateur indisponibles"));
        };
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        spawn_stderr(name, stderr, Arc::clone(&tail));
        let streams: Streams = (Box::new(stdout), Box::new(stdin));
        let mut connection = Self::start(name, move || Ok(streams), waker, tail);
        connection.child = Some(child);
        Ok(connection)
    }

    /// Lance `program`, qui écoute sur le port `port` de la machine, et s'y connecte (dès
    /// qu'il écoute, en arrière-plan : les messages envoyés d'ici là attendent).
    pub fn spawn_tcp(
        name: &str,
        program: &str,
        args: &[String],
        cwd: &Path,
        port: u16,
        waker: Waker,
    ) -> io::Result<Self> {
        let mut child = Command::new(program)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(stdout) = child.stdout.take() {
            spawn_stderr(name, stdout, Arc::clone(&tail));
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_stderr(name, stderr, Arc::clone(&tail));
        }
        let mut connection = Self::start(name, move || connect(port), waker, tail);
        connection.child = Some(child);
        Ok(connection)
    }

    /// Dialogue sur des flux quelconques (tests, adaptateur déjà lancé).
    pub fn from_streams(
        name: &str,
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        waker: Waker,
    ) -> Self {
        let streams: Streams = (Box::new(reader), Box::new(writer));
        Self::start(
            name,
            move || Ok(streams),
            waker,
            Arc::new(Mutex::new(VecDeque::new())),
        )
    }

    fn start(
        name: &str,
        open: impl FnOnce() -> io::Result<Streams> + Send + 'static,
        waker: Waker,
        stderr: Arc<Mutex<VecDeque<String>>>,
    ) -> Self {
        let (outgoing, to_write) = mpsc::channel::<Message>();
        let (sender, events) = mpsc::channel();
        let thread_name = name.to_owned();
        let _ = std::thread::Builder::new()
            .name(format!("dap-lecture-{name}"))
            .spawn(move || {
                let close = |reason: String| {
                    let _ = sender.send(Event::Closed { stderr: reason });
                    waker.wake();
                };
                let (reader, mut writer) = match open() {
                    Ok(streams) => streams,
                    Err(error) => return close(format!("adaptateur injoignable : {error}")),
                };
                let writer_name = thread_name.clone();
                let _ = std::thread::Builder::new()
                    .name(format!("dap-ecriture-{thread_name}"))
                    .spawn(move || {
                        for message in to_write {
                            tracing::trace!(target: "cupride_dap::trafic", adaptateur = writer_name, "→ {}", message.to_json());
                            if let Err(error) = write_message(&mut writer, &message) {
                                tracing::debug!(adaptateur = writer_name, %error, "écriture impossible");
                                break;
                            }
                        }
                    });
                let mut reader = BufReader::new(reader);
                loop {
                    match read_message(&mut reader) {
                        Ok(Some(message)) => {
                            tracing::trace!(target: "cupride_dap::trafic", adaptateur = thread_name, "← {}", message.to_json());
                            if sender.send(Event::Message(message)).is_err() {
                                return;
                            }
                            waker.wake();
                        }
                        Ok(None) => break,
                        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                            tracing::warn!(adaptateur = thread_name, %error, "message illisible ignoré");
                        }
                        Err(error) => {
                            tracing::debug!(adaptateur = thread_name, %error, "lecture impossible");
                            break;
                        }
                    }
                }
                // Laisse au thread de la sortie d'erreur le temps de finir.
                std::thread::sleep(Duration::from_millis(50));
                let tail = stderr
                    .lock()
                    .map(|lines| lines.iter().cloned().collect::<Vec<_>>().join("\n"))
                    .unwrap_or_default();
                close(tail);
            });
        Self {
            name: name.to_owned(),
            outgoing,
            events,
            next_seq: 1,
            child: None,
        }
    }

    /// Nom de l'adaptateur (pour les messages).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Identifiant du processus de l'adaptateur, s'il a été lancé par l'IDE.
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    fn next(&mut self) -> i64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }

    /// Envoie une requête ; sa réponse arrivera en [`Event::Message`]. Renvoie son numéro.
    pub fn request(&mut self, command: &str, arguments: Value) -> i64 {
        let seq = self.next();
        self.send(Message::Request {
            seq,
            command: command.to_owned(),
            arguments,
        });
        seq
    }

    /// Répond à une requête de l'adaptateur.
    pub fn respond(&mut self, request_seq: i64, command: &str, result: Result<Value, String>) {
        let seq = self.next();
        let (success, message, body) = match result {
            Ok(body) => (true, None, body),
            Err(message) => (false, Some(message), Value::Null),
        };
        self.send(Message::Response {
            seq,
            request_seq,
            command: command.to_owned(),
            success,
            message,
            body,
        });
    }

    fn send(&self, message: Message) {
        // Thread d'écriture arrêté : l'adaptateur est fermé, ce qui sera signalé par Closed.
        let _ = self.outgoing.send(message);
    }

    /// Messages reçus depuis le dernier appel, sans attendre.
    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// Attend le prochain message au plus `timeout` (tests).
    pub fn wait(&self, timeout: Duration) -> Option<Event> {
        self.events.recv_timeout(timeout).ok()
    }

    /// Arrête l'adaptateur de force.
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

/// Se connecte au port `port` de la machine, en réessayant tant que l'adaptateur n'écoute pas.
fn connect(port: u16) -> io::Result<Streams> {
    let start = Instant::now();
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => {
                let reader = stream.try_clone()?;
                return Ok((Box::new(reader), Box::new(stream)));
            }
            Err(error) if start.elapsed() > CONNECT_TIMEOUT => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Port libre de la machine, pour un adaptateur qui écoute en TCP.
pub fn free_port() -> io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

/// Garde les dernières lignes d'une sortie de l'adaptateur, et les journalise.
fn spawn_stderr(
    name: &str,
    stream: impl Read + Send + 'static,
    tail: Arc<Mutex<VecDeque<String>>>,
) {
    let name = name.to_owned();
    let _ = std::thread::Builder::new()
        .name(format!("dap-erreurs-{name}"))
        .spawn(move || {
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                tracing::debug!(target: "cupride_dap::stderr", adaptateur = name, "{line}");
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
    use serde_json::json;

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn requetes_et_reponses_en_tcp() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            while let Ok(Some(Message::Request { seq, command, .. })) = read_message(&mut reader) {
                write_message(
                    &mut writer,
                    &Message::Response {
                        seq: 100 + seq,
                        request_seq: seq,
                        command,
                        success: true,
                        message: None,
                        body: json!({"ok": seq}),
                    },
                )
                .unwrap();
            }
        });
        let streams = connect(port).unwrap();
        let mut connection = Connection::from_streams("tcp", streams.0, streams.1, Waker::none());
        let seq = connection.request("threads", Value::Null);
        assert_eq!(seq, 1);
        let Some(Event::Message(Message::Response {
            request_seq, body, ..
        })) = connection.wait(WAIT)
        else {
            panic!("réponse attendue");
        };
        assert_eq!((request_seq, body), (1, json!({"ok": 1})));
        assert!(free_port().unwrap() > 0);
    }

    #[test]
    fn adaptateur_injoignable() {
        let error = Connection::spawn(
            "x",
            "cupride-adaptateur-qui-n-existe-pas",
            &[],
            &std::env::temp_dir(),
            Waker::none(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
