//! Une session complète contre le faux adaptateur : lancement, points d'arrêt, arrêt, pile,
//! variables, évaluation, pas à pas, fin.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use cupride_dap::fake::{adapter, commands};
use cupride_dap::{Session, SessionEvent, SourceBreakpoint, StartKind, StartOptions, State, Waker};
use serde_json::json;

/// Relève les évènements jusqu'à `done` (5 s au plus) ; renvoie tous ceux reçus.
fn until(
    session: &mut Session,
    mut done: impl FnMut(&Session, &[SessionEvent]) -> bool,
) -> Vec<SessionEvent> {
    let start = Instant::now();
    let mut all = Vec::new();
    loop {
        all.extend(session.poll());
        if done(session, &all) {
            return all;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "attente trop longue : {all:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn options(program: &str) -> StartOptions {
    StartOptions {
        adapter_id: "faux".to_owned(),
        kind: StartKind::Launch,
        arguments: json!({ "program": program }),
    }
}

#[test]
fn session_complete() {
    let program = PathBuf::from("/src/main.c");
    let (connection, received) = adapter(program.clone(), json!({}), Waker::none()).unwrap();
    let breakpoints = BTreeMap::from([(
        program.clone(),
        vec![
            SourceBreakpoint {
                line: 7,
                ..Default::default()
            },
            SourceBreakpoint {
                line: 5000,
                ..Default::default()
            },
            SourceBreakpoint {
                line: 3,
                log_message: Some("x vaut {x}".to_owned()),
                ..Default::default()
            },
        ],
    )]);
    let mut session = Session::start(connection, options("/src/a.out"), breakpoints);
    assert_eq!(session.state(), State::Starting);

    // Arrêt au point d'arrêt : pile, cadre choisi, variables des portées bon marché.
    let events = until(&mut session, |s, _| s.variables(10).is_some());
    assert!(events.contains(&SessionEvent::Ready));
    assert!(events.contains(&SessionEvent::Stopped));
    assert!(events.contains(&SessionEvent::Output {
        category: "console".to_owned(),
        text: "x vaut {x}\n".to_owned()
    }));
    assert_eq!(
        commands(&received)[..5],
        [
            "initialize",
            "launch",
            "setBreakpoints",
            "configurationDone",
            "threads"
        ]
    );
    let set = received.lock().unwrap()[2].1.clone();
    assert_eq!(set["breakpoints"][2]["logMessage"], "x vaut {x}");
    assert_eq!(session.state(), State::Stopped);
    assert_eq!(session.stop().unwrap().reason, "breakpoint");
    let statuses = session.breakpoint_statuses(&program);
    assert_eq!(
        statuses.iter().map(|s| s.verified).collect::<Vec<_>>(),
        [true, false, true]
    );
    assert_eq!(
        statuses[1].message.as_deref(),
        Some("pas de code à cette ligne")
    );
    assert_eq!(session.frames().len(), 2);
    let frame = session.frame().unwrap();
    assert_eq!((frame.name.as_str(), frame.line), ("main", 7));
    assert_eq!(frame.path.as_deref(), Some(program.as_path()));
    assert!(
        session.variables(99).is_none(),
        "portée coûteuse : à la demande"
    );
    let locals = session.variables(10).unwrap();
    assert_eq!(locals[0].value, "42");
    assert_eq!(locals[1].reference, 11);
    assert!(session.supports("supportsLogPoints"));

    // Enfants d'une variable, évaluation, erreur d'évaluation.
    session.expand(11);
    let ok = session.evaluate("x * 2", "repl");
    let bad = session.evaluate("erreur", "watch");
    until(&mut session, |s, _| {
        s.variables(11).is_some() && s.evaluation(ok).is_some() && s.evaluation(bad).is_some()
    });
    assert_eq!(session.variables(11).unwrap()[0].name, "[0]");
    assert_eq!(
        session.evaluation(ok).unwrap().as_ref().unwrap().value,
        "x * 2 = 84"
    );
    assert_eq!(
        session.evaluation(bad).unwrap().as_ref().unwrap_err(),
        "expression invalide"
    );

    // Cadre appelant.
    session.select_frame(2);
    until(&mut session, |s, _| s.variables(20).is_some());
    assert_eq!(session.frame().unwrap().name, "start");

    // Pas à pas : la ligne suivante.
    assert!(session.step_over());
    assert_eq!(session.state(), State::Running);
    assert!(session.frames().is_empty());
    until(&mut session, |s, _| s.frame().is_some());
    assert_eq!(session.frame().unwrap().line, 8);
    assert_eq!(session.stop().unwrap().reason, "step");
    assert!(!session.pause(), "déjà arrêté");

    // Point d'arrêt changé en cours de session : envoyé tout de suite.
    session.set_breakpoints(
        &program,
        vec![SourceBreakpoint {
            line: 9,
            ..Default::default()
        }],
    );
    until(&mut session, |s, _| {
        s.breakpoint_statuses(&program).len() == 1
    });

    // Continuer : le programme se termine, la session aussi.
    assert!(session.resume());
    let events = until(&mut session, |s, _| s.state() == State::Terminated);
    assert!(events.contains(&SessionEvent::Exited { code: 3 }));
    assert!(events.contains(&SessionEvent::Terminated { reason: None }));
    assert_eq!(session.exit_code(), Some(3));
    assert_eq!(
        commands(&received).last().map(String::as_str),
        Some("disconnect")
    );
    assert!(!session.resume());
}

#[test]
fn lancement_rate_et_rattachement() {
    let (connection, _) = adapter(PathBuf::from("/a.c"), json!({}), Waker::none()).unwrap();
    let mut session = Session::start(connection, options("introuvable"), BTreeMap::new());
    let events = until(&mut session, |_, e| !e.is_empty());
    assert_eq!(
        events,
        [SessionEvent::Failed {
            command: "launch".to_owned(),
            message: "programme introuvable".to_owned()
        }]
    );

    // Rattachement, sans point d'arrêt : le programme se termine ; la déconnexion le laisse
    // tourner.
    let (connection, received) = adapter(PathBuf::from("/a.c"), json!({}), Waker::none()).unwrap();
    let mut session = Session::start(
        connection,
        StartOptions {
            adapter_id: "faux".to_owned(),
            kind: StartKind::Attach,
            arguments: json!({ "pid": 1234 }),
        },
        BTreeMap::new(),
    );
    until(&mut session, |s, _| s.state() == State::Terminated);
    let received = received.lock().unwrap();
    assert_eq!(received[1].0, "attach");
    assert_eq!(received[1].1["pid"], 1234);
    let disconnect = received.iter().find(|(c, _)| c == "disconnect").unwrap();
    assert_eq!(disconnect.1["terminateDebuggee"], false);
}
