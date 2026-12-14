use janus_services::{
    AppEvent, AppEventKind, AppService, Control, Direction, EventFilter, NetworkTarget, Route,
    SendRequest, TransportEvent,
};
use std::{
    hash::{BuildHasher, RandomState},
    time::{Duration, Instant},
};

fn roundtrip(target: NetworkTarget, topic: Option<String>) {
    let mut service = AppService::new();
    let raw = service.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let ready = target.open().expect("network handshake");
    let key = service.attach_network(ready).unwrap();
    let service = service.into_background().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let next = || {
        let AppEvent::Transport { event, session, .. } = raw
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(session, key);
        if let TransportEvent::Error(e) = &event {
            panic!("{e}");
        }
        event
    };
    assert_eq!(next(), TransportEvent::Opening);
    assert_eq!(next(), TransportEvent::Opened);
    let payload = RandomState::new().hash_one("janus").to_le_bytes();
    let request = if let Some(name) = topic {
        let id = service
            .lock()
            .unwrap()
            .execute(key, Control::Subscribe(name.clone()))
            .unwrap();
        assert_eq!(
            next(),
            TransportEvent::CommandCompleted {
                request_id: id,
                result: Ok(())
            }
        );
        SendRequest::topic(name, payload.to_vec())
    } else {
        SendRequest::bytes(payload.to_vec())
    };
    let route = request.route.clone();
    let id = service.lock().unwrap().send_request(key, request).unwrap();
    let mut received = Vec::new();
    let mut sent = false;
    while !sent || received.len() < payload.len() {
        let TransportEvent::Data { packet, request_id } = next() else {
            panic!("expected data")
        };
        assert_eq!(packet.route, route);
        assert!(!packet.retain);
        match packet.direction {
            Direction::Tx => {
                assert_eq!(request_id, Some(id));
                assert_eq!(&*packet.payload, payload);
                sent = true;
            }
            Direction::Rx => {
                assert!(request_id.is_none());
                received.extend_from_slice(&packet.payload);
            }
        }
    }
    assert_eq!(received, payload);
    assert_eq!(
        service.lock().unwrap().devices_stats(key.session_id),
        Some((8, 8))
    );
    {
        let mut app = service.lock().unwrap();
        let live = app.live_session(key).unwrap();
        assert_eq!((live.rx_bytes, live.tx_bytes), (8, 8));
        assert_eq!(live.state, janus_services::TransportState::Open);
        assert_eq!(live.capabilities.topics, matches!(route, Route::Topic(_)));
        if !live.capabilities.topics {
            assert_eq!(live.capabilities.boundary, janus_services::Boundary::Stream);
            assert!(
                app.send_request(key, SendRequest::topic("x", vec![1]))
                    .is_err()
            );
            assert!(app.execute(key, Control::Subscribe("x".into())).is_err());
        }
        app.request_disconnect(key).unwrap();
        assert_ne!(
            app.live_session(key).unwrap().state,
            janus_services::TransportState::Open
        );
        assert!(
            app.send_request(
                key,
                SendRequest {
                    route: route.clone(),
                    payload: vec![1].into(),
                    retain: false
                }
            )
            .is_err()
        );
    }
    assert_eq!(next(), TransportEvent::Closing);
    assert!(matches!(next(), TransportEvent::Closed { .. }));
    assert!(service.lock().unwrap().live_session(key).is_none());
    println!(
        "{}: independent TX + matching RX, 8 bytes, closed",
        if matches!(route, Route::Topic(_)) {
            "MQTT/TLS"
        } else {
            "TCP"
        }
    );
}

#[test]
fn real_local_echo() {
    roundtrip(NetworkTarget::LocalEcho, None);
}

#[test]
#[ignore = "public broker.emqx.io:8883, requires JANUS_EMQX_CA"]
fn emqx_app_session() {
    let id = format!("j{:016x}", RandomState::new().hash_one("session"));
    let topic = format!("janus/{id}/check");
    roundtrip(
        NetworkTarget::MqttTls {
            host: "broker.emqx.io".into(),
            port: 8883,
            client_id: id,
            ca: std::env::var_os("JANUS_EMQX_CA").unwrap().into(),
        },
        Some(topic),
    );
}
