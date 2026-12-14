use janus_services::{
    AppService, ProtocolCommand, ProtocolConfig,
    line_rules::{LineField, LineKind, LineRule, LineSource},
    preview_protocol,
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    time::{Duration, Instant},
};

fn comma() -> ProtocolConfig {
    ProtocolConfig {
        id: "line-delimited".into(),
        version: 1,
        line: Some(LineRule::comma(vec![
            LineField {
                source: LineSource::Column(0),
                alias: "x".into(),
                kind: LineKind::Number,
            },
            LineField {
                source: LineSource::Column(2),
                alias: "y".into(),
                kind: LineKind::Number,
            },
            LineField {
                source: LineSource::Column(3),
                alias: "name".into(),
                kind: LineKind::Text,
            },
        ])),
    }
}

#[test]
fn preview_uses_complete_records_and_discloses_cursor_gaps() {
    let data = b"1,,3,name\r\n".repeat(300);
    let snap = preview_protocol(comma(), &data).unwrap();
    assert_eq!(
        (snap.cursor, snap.records.len(), snap.dropped),
        (300, 256, 44)
    );
    assert_eq!(snap.records[0].seq, 45);
    assert_eq!(snap.records[0].fields, [("x".into(), 1.), ("y".into(), 3.)]);
    assert_eq!(snap.records[0].text, [("name".into(), "name".into())]);
    assert_eq!(preview_protocol(comma(), b"1,,2,name").unwrap().errors, 1);
    assert!(preview_protocol(comma(), &vec![0; 65537]).is_err());
}

#[test]
fn tcp_commands_and_two_bindings_are_isolated() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut app = AppService::new();
    let a = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let b = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (mut other, _) = listener.accept().unwrap();
    let one = app
        .bind_protocol_config(app.stream_binding(a).unwrap(), comma())
        .unwrap();
    let two = app
        .bind_protocol_config(app.stream_binding(b).unwrap(), comma())
        .unwrap();
    assert_eq!(app.protocol_bindings(), [one, two]);
    assert!(
        app.protocol_catalog()
            .iter()
            .any(|p| p.id == "gh-uprotocol")
    );
    let mut bad = comma();
    bad.version = 10;
    assert!(app.bind_protocol_config(one, bad).is_err());
    assert!(app.preview_command(one, ProtocolCommand::Version).is_err());
    let preview = app
        .preview_command(one, ProtocolCommand::Line("read".into()))
        .unwrap();
    assert_eq!(preview.bytes(), b"read\n");
    assert_eq!(app.devices_stats(a), Some((0, 0)));
    app.send_command(preview.clone()).unwrap();
    assert!(app.send_command(preview).is_err());
    let mut sent = [0; 5];
    peer.read_exact(&mut sent).unwrap();
    assert_eq!(&sent, b"read\n");
    peer.write_all(b"1,,3,a\n").unwrap();
    other.write_all(b"8,,2,b\n").unwrap();
    let start = Instant::now();
    while app.protocol_summary(one).unwrap().records == 0
        || app.protocol_summary(two).unwrap().records == 0
    {
        assert!(start.elapsed() < Duration::from_secs(3));
        app.pump();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        app.protocol_snapshot(one, 0).unwrap().records[0].fields[0].1,
        1.
    );
    assert_eq!(
        app.protocol_snapshot(two, 0).unwrap().records[0].fields[0].1,
        8.
    );
    assert!(app.protocol_snapshot(two, 1).unwrap().records.is_empty());
    let stale = app
        .preview_command(one, ProtocolCommand::Line("read".into()))
        .unwrap();
    let gh = app
        .bind_protocol_config(
            one,
            ProtocolConfig {
                id: "gh-uprotocol".into(),
                version: 1,
                line: None,
            },
        )
        .unwrap();
    assert!(app.protocol_snapshot(one, 0).is_err());
    assert!(app.send_command(stale).is_err());
    let version = app.preview_command(gh, ProtocolCommand::Version).unwrap();
    assert_eq!(version.bytes(), [0xaa, 0x11, 0x19, 1, 1, 0xec]);
    assert_eq!(app.devices_stats(a).unwrap().1, 5);
    app.disconnect(a).unwrap();
    assert!(app.send_command(version).is_err());
    app.disconnect(b).unwrap();
}

#[test]
fn named_regex_keeps_the_same_row_and_rejects_invalid_configuration() {
    let config = |pattern: &str| ProtocolConfig {
        id: "line-regex".into(),
        version: 1,
        line: Some(LineRule::Regex {
            pattern: pattern.into(),
            fields: vec![LineField {
                source: LineSource::Name("t".into()),
                alias: "temperature".into(),
                kind: LineKind::Number,
            }],
        }),
    };
    let snapshot =
        preview_protocol(config("^T=(?<t>-?[0-9.]+)$"), b"ignored\nT=-10.5\r\nT=4\n").unwrap();
    assert_eq!(snapshot.unmatched, 1);
    assert_eq!(snapshot.records[0].fields, [("temperature".into(), -10.5)]);
    assert_eq!(snapshot.records[1].fields, [("temperature".into(), 4.)]);
    assert!(preview_protocol(config("^("), b"").is_err());
}
