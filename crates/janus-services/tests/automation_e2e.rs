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

#[test]
fn sequence_and_timer_on_different_sessions_stop_independently() {
    let mut app = AppService::new();
    let (a, mut peer_a) = pair(&mut app);
    let (b, mut peer_b) = pair(&mut app);
    let now = Instant::now();
    let a_id = app
        .automation_sequence(
            a,
            SendRequest::bytes(vec![]),
            Route::Default,
            &[Step::Send(b"A".to_vec()), expect("ack")],
            now,
        )
        .unwrap();
    let b_id = app
        .automation_start(
            b,
            SendRequest::bytes(b"B".to_vec()),
            Duration::from_millis(100),
            None,
            true,
            now,
        )
        .unwrap();
    drive(&mut app, |app| {
        [a, b]
            .iter()
            .all(|&k| app.automation_snapshot(k).unwrap().written >= 1)
    });
    let mut wire = [0];
    peer_a.read_exact(&mut wire).unwrap();
    assert_eq!(wire, *b"A");
    peer_b.read_exact(&mut wire).unwrap();
    assert_eq!(wire, *b"B");
    assert!(!app.automation_stop(b, a_id, Instant::now()));
    assert!(app.automation_stop(a, a_id, Instant::now()));
    assert_eq!(
        app.automation_snapshot(a).unwrap().state,
        AutomationState::Stopped
    );
    drive(&mut app, |app| {
        app.automation_snapshot(b).unwrap().written >= 2
    });
    assert!(app.automation_stop(b, b_id, Instant::now()));
}

#[test]
fn mqtt_send_once_without_any_rx_subscription() {
    let mut app = AppService::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut connect = [0; 16];
        socket.read_exact(&mut connect).unwrap();
        assert_eq!(&connect, b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02j1");
        socket.write_all(&[0x20, 2, 0, 0]).unwrap();
        let mut publish = [0; 6];
        socket.read_exact(&mut publish).unwrap();
        assert_eq!(&publish, b"\x30\x04\0\x01aX");
        wait.recv_timeout(Duration::from_secs(4)).unwrap();
    });
    let key = app
        .connect_mqtt(addr, "j1", Duration::from_secs(1))
        .unwrap();
    let mut request = SendRequest::bytes(b"X".to_vec());
    request.route = Route::Topic("a".into());
    assert!(
        app.automation_send_once(
            SessionKey {
                epoch: key.epoch + 1,
                ..key
            },
            request.clone(),
            Instant::now()
        )
        .is_err()
    );
    for route in [Route::Default, Route::Topic("a/#".into())] {
        let wrong = SendRequest {
            route,
            ..request.clone()
        };
        assert!(
            app.automation_send_once(key, wrong, Instant::now())
                .is_err()
        );
    }
    assert!(
        app.automation_sequence(
            key,
            request.clone(),
            Route::Topic("missing".into()),
            &[expect("ACK")],
            Instant::now()
        )
        .is_err()
    );
    app.automation_send_once(key, request, Instant::now())
        .unwrap();
    drive(&mut app, |app| {
        app.automation_snapshot(key).unwrap().state == AutomationState::Completed
    });
    assert_eq!(app.automation_snapshot(key).unwrap().written, 1);
    release.send(()).unwrap();
    drop(app);
    peer.join().unwrap();
}

#[cfg(feature = "ble-native")]
mod ble_tx_only {
    use super::*;
    use futures_util::{Stream, stream};
    use janus_services::ble::{Advertisement, BleBackend, BleConfig, Channel, Gatt, Path};
    use janus_transports::TransportError;

    type R<T> = Result<T, TransportError>;
    const RX: Path = Path {
        service: 3,
        characteristic: 1,
    };
    const TX: Path = Path {
        service: 4,
        characteristic: 1,
    };

    const UNAVAILABLE: Path = Path {
        service: 5,
        characteristic: 1,
    };

    #[derive(Clone)]
    struct Fixture(flume::Sender<(Path, Vec<u8>)>);
    impl BleBackend for Fixture {
        type Id = u8;
        type Connection = Self;

        async fn advertisements(&self) -> R<impl Stream<Item = Advertisement<u8>> + '_> {
            Ok(stream::empty())
        }
        async fn connect(&self, _: &u8) -> R<Self> {
            Ok(self.clone())
        }
    }
    impl Gatt for Fixture {
        async fn discover(&mut self) -> R<Vec<Channel>> {
            Ok(vec![
                Channel {
                    path: RX,
                    notify: true,
                    write: false,
                    write_without_response: false,
                },
                Channel {
                    path: UNAVAILABLE,
                    notify: true,
                    write: false,
                    write_without_response: false,
                },
                Channel {
                    path: TX,
                    notify: false,
                    write: true,
                    write_without_response: false,
                },
            ])
        }
        async fn subscribe(&self, rx: Path) -> R<impl Stream<Item = R<Vec<u8>>> + '_> {
            if rx == UNAVAILABLE {
                return Err(TransportError::Operation("simulated CCCD failure".into()));
            }
            assert_eq!(rx, RX);
            Ok(stream::pending())
        }
        async fn write(&self, tx: Path, payload: &[u8], _: bool) -> R<()> {
            self.0.send((tx, payload.to_vec())).unwrap();
            Ok(())
        }
        async fn disconnect(self) -> R<()> {
            Ok(())
        }
    }

    #[test]
    fn direct_ble_send_checks_actual_write_characteristic_not_rx() {
        let (tx, wire) = flume::bounded(1);
        let mut app = AppService::new();
        let ready = app
            .begin_ble(
                Fixture(tx),
                BleConfig {
                    id: 1,
                    rx: RX,
                    tx: TX,
                    without_response: false,
                },
            )
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        let id = app.attach_ble(ready).unwrap();
        let key = app.session_key(id).unwrap();
        let mut request = SendRequest::bytes(b"AT".to_vec());
        request.route = RX.into();
        assert!(
            app.automation_send_once(key, request.clone(), Instant::now())
                .is_err()
        );
        request.route = TX.into();
        assert!(
            app.ble_unavailable_notifications(key)
                .contains(&UNAVAILABLE)
        );
        assert!(
            app.automation_sequence(
                key,
                request.clone(),
                UNAVAILABLE.into(),
                &[expect("PONG")],
                Instant::now()
            )
            .is_err()
        );
        assert!(
            app.automation_sequence(
                key,
                request.clone(),
                TX.into(),
                &[expect("PONG")],
                Instant::now()
            )
            .is_err()
        );
        app.automation_send_once(key, request, Instant::now())
            .unwrap();
        drive(&mut app, |app| {
            app.automation_snapshot(key).unwrap().state == AutomationState::Completed
        });
        assert_eq!(wire.try_recv().unwrap(), (TX, b"AT".to_vec()));
        assert!(wire.is_empty());
    }
}
