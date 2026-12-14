use janus_services::{AppEvent, AppService, Direction, EventFilter, ServiceMode, TransportType};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener},
    time::{Duration, Instant},
};

fn pump_until(app: &mut AppService, done: impl Fn(&AppService) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        app.pump();
        if done(app) {
            return;
        }
        assert!(Instant::now() < deadline, "TCP service timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn loopback_preserves_bytes_filters_fields_and_flushes_before_eof() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all());
    let id = app.connect_tcp(addr).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    assert_eq!(
        events.try_recv().unwrap(),
        AppEvent::Connected {
            device_id: id,
            transport: TransportType::Tcp
        }
    );
    let generation = app.bind_plot_key(id, "temp").unwrap();
    let request = b"temp=99\n\x00\xff";
    app.send(id, request).unwrap();
    let mut wire = vec![0; request.len()];
    peer.read_exact(&mut wire).unwrap();
    assert_eq!(wire, request);
    let response = b"rpm=45\r\ntemp=23.5\r\ntail";
    peer.write_all(&response[..11]).unwrap();
    pump_until(&mut app, |app| {
        app.devices_stats(id) == Some((11, request.len() as u64))
    });
    peer.write_all(&response[11..]).unwrap();
    pump_until(&mut app, |app| {
        app.pipeline().channel_count() == 1
            && app.devices_stats(id) == Some((response.len() as u64, request.len() as u64))
    });
    assert_eq!(
        app.pipeline().channels(),
        vec![format!("tcp/{id}/plain/{generation}/temp")]
    );
    peer.shutdown(Shutdown::Write).unwrap();
    pump_until(&mut app, |app| !app.is_connected(id));
    let mut sent = Vec::new();
    let mut raw = Vec::new();
    let mut lines = Vec::new();
    let mut points = Vec::new();
    let mut closed = false;
    for event in events.try_iter() {
        match event {
            AppEvent::FrameReceived { frame, .. } => {
                assert!(!closed);
                match frame.direction {
                    Direction::Rx => {
                        assert_eq!(frame.channel, "tcp/rx");
                        raw.extend(frame.raw);
                    }
                    Direction::Tx => {
                        assert_eq!(frame.channel, "tcp/tx");
                        sent.extend(frame.raw);
                    }
                }
            }
            AppEvent::TextLine {
                direction: Direction::Rx,
                line,
                ..
            } => {
                assert!(!closed);
                lines.push(line);
            }
            AppEvent::PlotPoint {
                device_id,
                channel,
                value,
                generation,
                ..
            } => points.push((device_id, channel, value, generation)),
            AppEvent::Disconnected { device_id, .. } => {
                assert_eq!(device_id, id);
                assert!(!closed);
                closed = true;
            }
            AppEvent::Error { error, .. } => panic!("{error:?}"),
            _ => {}
        }
    }
    assert!(closed);
    assert_eq!(sent, request);
    assert_eq!(raw, response);
    assert_eq!(lines, ["rpm=45", "temp=23.5", "tail"]);
    assert_eq!(points, [(id, "temp".to_owned(), 23.5, generation)]);
    assert_eq!(app.pipeline().channel_count(), 0);
    assert!(app.send(id, b"stale").is_err());
    let next = app.connect_tcp(addr).unwrap();
    let (_peer, _) = listener.accept().unwrap();
    assert_ne!(id, next);
    app.disconnect(next).unwrap();
    assert!(!app.is_connected(next));
}

#[test]
fn rejects_mock_or_invalid_endpoint_without_publishing_a_connection() {
    for mode in [ServiceMode::Mock, ServiceMode::Hardware] {
        let mut app = AppService::with_mode(mode);
        let events = app.subscribe(EventFilter::all());
        let port = if mode == ServiceMode::Mock { 1234 } else { 0 };
        assert!(app.connect_tcp((Ipv4Addr::LOCALHOST, port).into()).is_err());
        assert!(events.try_recv().is_err());
    }
}
