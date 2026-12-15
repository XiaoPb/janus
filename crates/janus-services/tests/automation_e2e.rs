use janus_services::{
    AppService, Route, SendRequest, SessionKey, TransportState,
    automation::AutomationState,
    automation_plans::{ReplyRule, Step},
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    time::{Duration, Instant},
};

fn pair(app: &mut AppService) -> (SessionKey, TcpStream) {
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let id = app.connect_tcp(server.local_addr().unwrap()).unwrap();
    let (peer, _) = server.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let key = app.session_key(id).unwrap();
    drive(app, |app| {
        app.live_session(key)
            .is_some_and(|session| session.state == TransportState::Open)
    });
    (key, peer)
}

fn drive(app: &mut AppService, mut ready: impl FnMut(&AppService) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        app.pump();
        app.automation_tick(Instant::now());
        if ready(app) {
            break;
        }
        assert!(Instant::now() < deadline, "automation fixture timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn expect(pattern: &str) -> Step {
    Step::Expect {
        mode: "text".into(),
        pattern: pattern.into(),
        timeout_ms: 1500,
    }
}

#[test]
fn timer_and_sequence_share_one_session_executor() {
    let mut app = AppService::new();
    let (key, mut peer) = pair(&mut app);
    let id = app
        .automation_start(
            key,
            SendRequest::bytes(b"T".to_vec()),
            Duration::from_millis(100),
            None,
            true,
            Instant::now(),
        )
        .unwrap();
    assert!(
        app.automation_sequence(
            key,
            SendRequest::bytes(Vec::new()),
            Route::Default,
            &[Step::Send(b"X".to_vec())],
            Instant::now(),
        )
        .is_err()
    );
    drive(&mut app, |app| {
        app.automation_snapshot(key).unwrap().written == 1
    });
    let mut byte = [0];
    peer.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"T");

    assert!(app.automation_stop(key, id, Instant::now()));
    drive(&mut app, |app| {
        app.automation_snapshot(key).unwrap().state == AutomationState::Stopped
    });
    let next = app
        .automation_sequence(
            key,
            SendRequest::bytes(Vec::new()),
            Route::Default,
            &[Step::Send(b"S".to_vec())],
            Instant::now(),
        )
        .unwrap();
    assert_ne!(next, id);
    drive(&mut app, |app| {
        app.automation_snapshot(key).unwrap().state == AutomationState::Completed
    });
    peer.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"S");
}

#[test]
fn sequence_ignores_earlier_rx_and_consumes_split_matching_bytes_once() {
    let mut app = AppService::new();
    let (key, mut peer) = pair(&mut app);
    peer.write_all(b"PONG\nOK\n").unwrap();
    drive(&mut app, |app| {
        app.devices_stats(key.session_id).unwrap().0 >= 8
    });

    app.automation_sequence(
        key,
        SendRequest::bytes(Vec::new()),
        Route::Default,
        &[
            Step::Send(b"PING\n".to_vec()),
            expect("PONG\n"),
            expect("OK\n"),
        ],
        Instant::now(),
    )
    .unwrap();
    drive(&mut app, |app| {
        app.automation_snapshot(key).unwrap().written == 1
    });
    let mut wire = [0; 5];
    peer.read_exact(&mut wire).unwrap();
    assert_eq!(&wire, b"PING\n");
    assert_eq!(app.automation_snapshot(key).unwrap().matched, 0);

    peer.write_all(b"PO").unwrap();
    drive(&mut app, |app| {
        app.devices_stats(key.session_id).unwrap().0 >= 10
    });
    assert_eq!(app.automation_snapshot(key).unwrap().matched, 0);
    peer.write_all(b"NG\nOK\n").unwrap();
    drive(&mut app, |app| {
        app.automation_snapshot(key).unwrap().state == AutomationState::Completed
    });
    assert_eq!(app.automation_snapshot(key).unwrap().matched, 2);
}

#[test]
fn reply_is_isolated_to_selected_session() {
    let mut app = AppService::new();
    let (key, mut peer) = pair(&mut app);
    let (other_key, mut other) = pair(&mut app);
    app.automation_reply(
        key,
        SendRequest::bytes(Vec::new()),
        Route::Default,
        &[ReplyRule {
            mode: "text".into(),
            pattern: "PING\n".into(),
            reply: b"PONG\n".to_vec(),
            delay_ms: 0,
            cooldown_ms: 0,
            limit: Some(1),
        }],
        Instant::now(),
    )
    .unwrap();
    other.write_all(b"PING\n").unwrap();
    drive(&mut app, |app| {
        app.devices_stats(other_key.session_id).unwrap().0 >= 5
    });
    assert_eq!(app.automation_snapshot(key).unwrap().matched, 0);

    peer.write_all(b"PING\n").unwrap();
    drive(&mut app, |app| {
        app.automation_snapshot(key).unwrap().written == 1
    });
    let mut wire = [0; 5];
    peer.read_exact(&mut wire).unwrap();
    assert_eq!(&wire, b"PONG\n");
    assert_eq!(app.devices_stats(other_key.session_id).unwrap().1, 0);
}

#[test]
fn disconnect_discards_a_delayed_reply_and_its_session_generation() {
    let mut app = AppService::new();
    let (key, mut peer) = pair(&mut app);
    let id = app
        .automation_reply(
            key,
            SendRequest::bytes(Vec::new()),
            Route::Default,
            &[ReplyRule {
                mode: "text".into(),
                pattern: "PING\n".into(),
                reply: b"late".to_vec(),
                delay_ms: 500,
                cooldown_ms: 0,
                limit: None,
            }],
            Instant::now(),
        )
        .unwrap();
    peer.write_all(b"PING\n").unwrap();
    drive(&mut app, |app| {
        app.automation_snapshot(key).unwrap().matched == 1
    });
    assert_eq!(app.automation_snapshot(key).unwrap().submitted, 0);

    app.disconnect(key.session_id).unwrap();
    drive(&mut app, |app| app.live_session(key).is_none());
    assert!(app.automation_snapshot(key).is_none());
    assert!(!app.automation_resume(key, id, Instant::now()));

    let (next, _other) = pair(&mut app);
    app.automation_tick(Instant::now() + Duration::from_secs(2));
    assert!(app.automation_snapshot(next).is_none());
    assert_eq!(app.devices_stats(next.session_id).unwrap().1, 0);
}
