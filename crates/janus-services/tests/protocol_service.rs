use janus_services::{
    AppService, ProtocolCommand, ProtocolConfig,
    line_rules::{
        DelimitedFormat, LineField, LineKind, LineRule, LineSource, NamedField, PayloadSelector,
    },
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

#[test]
fn numeric_placeholders_keep_the_whole_sample_cursor_without_zero_filling() {
    let config = || ProtocolConfig {
        id: "line-delimited".into(),
        version: 1,
        line: Some(LineRule::comma(vec![
            LineField {
                source: LineSource::Column(0),
                alias: "left".into(),
                kind: LineKind::Number,
            },
            LineField {
                source: LineSource::Column(1),
                alias: "right".into(),
                kind: LineKind::Number,
            },
        ])),
    };
    let snap = preview_protocol(config(), b"31,ld\r\nNA,LD\r\n0,1e-3\r\n").unwrap();
    assert_eq!((snap.cursor, snap.records.len(), snap.errors), (3, 3, 0));
    assert_eq!(snap.records[0].fields, [("left".into(), 31.)]);
    assert!(snap.records[1].fields.is_empty());
    assert_eq!(snap.records[1].seq, 2);
    assert_eq!(
        snap.records[2].fields,
        [("left".into(), 0.), ("right".into(), 0.001)]
    );
}

#[test]
fn prefixed_delimited_preview_retains_columns_and_does_not_guess_from_info() {
    let route = |selector: PayloadSelector, fields: Vec<LineField>| ProtocolConfig {
        id: "line-delimited".into(),
        version: 1,
        line: Some(LineRule::LogDelimited {
            selector,
            format: DelimitedFormat::Columns {
                delimiter: ",".into(),
                fields,
            },
        }),
    };
    let one = route(
        PayloadSelector::RegexCapture(
            r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+\]\s*(?<payload>[+-]?\d+,.*)$".into(),
        ),
        vec![LineField {
            source: LineSource::Column(1),
            alias: "device_time".into(),
            kind: LineKind::Text,
        }],
    );
    let result = preview_protocol(one,
        b"INFO throttled 1,2,3\n2026-01-02 11:07:51.313] 31,2002/3/2 23:0:15,-166,54,477,0,0,0,0,9110632,ld,8760262,9356759,9364497,9947187,31\r\n").unwrap();
    assert_eq!((result.cursor, result.errors, result.unmatched), (1, 0, 1));
    let r = &result.records[0];
    assert_eq!(r.text, [("device_time".into(), "2002/3/2 23:0:15".into())]);
    assert!(r.fields.contains(&("ch0".into(), 31.)));
    assert!(r.fields.contains(&("ch2".into(), -166.)));
    assert!(!r.fields.iter().any(|(k, _)| k == "ch10"));
    assert!(r.fields.contains(&("ch11".into(), 8760262.)));

    let two = route(PayloadSelector::AfterLiteral("[GH][D][HRV]".into()), vec![]);
    let result = preview_protocol(
        two,
        b"00> [00:00:43.490,339] <dbg> driver: sensor: [GH][D][HRV] 440, 338, 0, 0, 25, 2\n",
    )
    .unwrap();
    assert_eq!(
        result.records[0]
            .fields
            .iter()
            .map(|(_, v)| *v)
            .collect::<Vec<_>>(),
        [440., 338., 0., 0., 25., 2.]
    );
}

#[test]
fn named_vectors_live_tcp_preserve_holes_and_csv_records_only_values() {
    let field = |name: &str, count: usize| NamedField {
        key: name.into(),
        alias: name.into(),
        count,
        kind: LineKind::Number,
    };
    let config = ProtocolConfig {
        id: "line-delimited".into(),
        version: 1,
        line: Some(LineRule::LogDelimited {
            selector: PayloadSelector::AfterLiteral("DATA ".into()),
            format: DelimitedFormat::Named {
                fields: vec![
                    field("hrv_fi", 1),
                    field("gs", 3),
                    field("GF", 2),
                    field("raw", 2),
                ],
            },
        }),
    };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut app = AppService::new();
    let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let b = app
        .bind_protocol_config(app.stream_binding(id).unwrap(), config)
        .unwrap();
    let root = std::env::temp_dir().join(format!(
        "janus-mixed-log-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    app.start_simple_protocol_csv(b, &root, "Harness").unwrap();
    peer.write_all(b"noise,1,2,3\nDATA hrv_fi=302,gs=0,ld,2,CF:0,3,GF=l")
        .unwrap();
    peer.write_all(b"d,ld,raw:101,102,\r\nDATA hrv_fi=ld,gs=ld,ld,ld,GF=ld,ld,raw:ld,ld\nDATA hrv_fi=303,gs=1,2,3,GF=8,ld,raw:104,105\n").unwrap();
    let start = Instant::now();
    while app.protocol_summary(b).unwrap().records < 3 {
        assert!(start.elapsed() < Duration::from_secs(4));
        app.pump();
        std::thread::sleep(Duration::from_millis(2));
    }
    let snap = app.protocol_snapshot(b, 0).unwrap();
    assert_eq!(
        (snap.cursor, snap.records.len(), snap.errors, snap.unmatched),
        (3, 3, 0, 1)
    );
    assert!(
        !snap.records[0]
            .fields
            .iter()
            .any(|(k, _)| k.starts_with("CF") || k.starts_with("GF"))
    );
    assert!(snap.records[0].fields.contains(&("raw_ch0".into(), 101.)));
    assert!(snap.records[1].fields.is_empty());
    assert!(snap.records[2].fields.contains(&("GF_ch0".into(), 8.)));
    assert!(!snap.records[2].fields.iter().any(|(k, _)| k == "GF_ch1"));
    let mut table = janus_services::WaveTable {
        names: snap.fields.clone(),
        ..Default::default()
    };
    for row in snap.records {
        table.push(row.seq, row.fields);
    }
    let gi = table.names.iter().position(|k| k == "GF_ch0").unwrap();
    let ri = table.names.iter().position(|k| k == "raw_ch0").unwrap();
    assert_eq!(
        table
            .rows
            .iter()
            .map(|r| (r.0, r.1[gi], r.1[ri]))
            .collect::<Vec<_>>(),
        [
            (1, None, Some(101.)),
            (2, None, None),
            (3, Some(8.), Some(104.))
        ]
    );
    app.stop_protocol_csv(b).unwrap();
    let start = Instant::now();
    let status = loop {
        let status = app.protocol_csv_status(b).unwrap();
        if status.finished {
            break status;
        }
        assert!(start.elapsed() < Duration::from_secs(4));
        std::thread::sleep(Duration::from_millis(2));
    };
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.error, None);
    let csv = std::fs::read_to_string(&status.files[0]).unwrap();
    assert!(csv.lines().any(|line| line.contains(",GF_ch0,8,")));
    assert!(
        !csv.lines().any(|line| line.contains(",GF_ch1,")
            || line.contains(",ld,")
            || line.contains(",CF,"))
    );
    assert_eq!(csv.lines().count(), 1 + 5 + 7);
    app.disconnect(id).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn one_tcp_connection_switches_three_protocols_without_stale_history() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut app = AppService::new();
    let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let key = app.session_key(id).unwrap();
    let receive = |app: &mut AppService, bytes: &[u8], peer: &mut std::net::TcpStream| {
        let expected = app.devices_stats(id).unwrap().0 + bytes.len() as u64;
        peer.write_all(bytes).unwrap();
        let start = Instant::now();
        while app.devices_stats(id).unwrap().0 < expected {
            assert!(start.elapsed() < Duration::from_secs(3));
            app.pump();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let wait_record = |app: &mut AppService, binding| {
        let start = Instant::now();
        while app.protocol_summary(binding).unwrap().records == 0 {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "{} {:?}",
                binding.protocol.id,
                app.protocol_summary(binding).unwrap()
            );
            app.pump();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let mut binding = app.stream_binding(id).unwrap();
    for cycle in 0..8 {
        let old = binding;
        binding = app.bind_protocol_config(old, comma()).unwrap();
        assert!(app.protocol_snapshot(old, 0).is_err());
        assert_eq!(app.protocol_bindings(), [binding]);
        receive(&mut app, b"12,,34,name\n", &mut peer);
        wait_record(&mut app, binding);
        assert_eq!(
            app.protocol_snapshot(binding, 0).unwrap().records[0].fields,
            [("x".into(), 12.), ("y".into(), 34.)]
        );
        receive(&mut app, b"999,,", &mut peer); // incomplete old frame
        let old = binding;
        binding = app.bind_protocol(old, "justfloat", 1, None).unwrap();
        assert!(app.protocol_snapshot(old, 0).is_err());
        assert_eq!(app.protocol_bindings(), [binding]);
        let mut binary = vec![0, 0, 128, 127]; // synchronization tail
        binary.extend_from_slice(&(42.0_f32 + cycle as f32).to_le_bytes());
        binary.extend_from_slice(&[0, 0, 128, 127]);
        receive(&mut app, &binary, &mut peer);
        wait_record(&mut app, binding);
        let snapshot = app.protocol_snapshot(binding, 0).unwrap();
        assert_eq!(snapshot.records.len(), 1);
        assert_eq!(
            snapshot.records[0].fields,
            [("CH1".into(), 42. + cycle as f64)]
        );
        receive(&mut app, &[1, 2], &mut peer); // incomplete binary frame
        let old = binding;
        binding = app.bind_protocol(old, "wave-text", 1, None).unwrap();
        assert!(app.protocol_snapshot(old, 0).is_err());
        assert_eq!(app.protocol_bindings(), [binding]);
        receive(&mut app, b"speed:7,temp:8\n", &mut peer);
        wait_record(&mut app, binding);
        let snapshot = app.protocol_snapshot(binding, 0).unwrap();
        assert_eq!(snapshot.records.len(), 1);
        assert_eq!(
            snapshot.records[0].fields,
            [("speed".into(), 7.), ("temp".into(), 8.)]
        );
        assert_eq!(app.session_key(id), Some(key));
    }
    app.disconnect(id).unwrap();
}
