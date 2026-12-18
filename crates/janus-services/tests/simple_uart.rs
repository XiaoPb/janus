//! Explicit virtual UART regression. No real device or global settings involved.
//! JANUS_TEST_PAIR=COM9:COM10 cargo test -p janus-services --test simple_uart -- --ignored --exact simple_pair
use janus_services::{
    AppEvent, AppService, ConnectParams, Direction, EventFilter, ProtocolCommand, ProtocolConfig,
    line_rules::{DelimitedFormat, LineField, LineKind, LineRule, LineSource, PayloadSelector},
    list_protocol_profiles, load_protocol_profile, preview_protocol, save_protocol_profile,
};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn folder() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "janus-simple-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    dir
}
fn field(source: LineSource, alias: &str) -> LineField {
    LineField {
        source,
        alias: alias.into(),
        kind: LineKind::Number,
    }
}
fn delimited() -> ProtocolConfig {
    ProtocolConfig {
        id: "line-delimited".into(),
        version: 1,
        line: Some(LineRule::Delimited {
            delimiter: ";".into(),
            fields: vec![
                field(LineSource::Column(0), "temp"),
                field(LineSource::Column(2), "hum"),
            ],
        }),
    }
}
fn regex() -> ProtocolConfig {
    ProtocolConfig {
        id: "line-regex".into(),
        version: 1,
        line: Some(LineRule::Regex {
            pattern: r"^T=(?<t>-?[0-9.]+)$".into(),
            fields: vec![field(LineSource::Name("t".into()), "temp")],
        }),
    }
}
#[test]
fn saved_drafts_roundtrip_with_exact_aliases() {
    let dir = folder();
    let path = dir.join("drafts.json");
    save_protocol_profile(&path, "D", "serial/rx", &delimited()).unwrap();
    save_protocol_profile(&path, "R", "serial/rx", &regex()).unwrap();
    assert_eq!(list_protocol_profiles(&path).unwrap().len(), 2);
    for (name, bytes, values) in [
        (
            "D",
            &b"-1.5;skip;42\r\n"[..],
            vec![("temp".into(), -1.5), ("hum".into(), 42.)],
        ),
        ("R", &b"T=-2.5\n"[..], vec![("temp".into(), -2.5)]),
    ] {
        let (route, cfg) = load_protocol_profile(&path, name).unwrap();
        assert_eq!(route, "serial/rx");
        assert_eq!(
            preview_protocol(cfg, bytes).unwrap().records[0].fields,
            values
        );
    }
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
fn wait(app: &mut AppService, mut done: impl FnMut(&AppService) -> bool) {
    let end = Instant::now() + Duration::from_secs(4);
    loop {
        app.pump();
        if done(app) {
            break;
        }
        assert!(Instant::now() < end, "serial/recording timeout");
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn start(app: &mut AppService, binding: janus_services::StreamBinding) {
    let root = PathBuf::from(app.settings().data_path());
    app.start_simple_protocol_csv(binding, &root, "Bench")
        .unwrap();
    assert!(
        app.start_simple_protocol_csv(binding, &root, "Bench")
            .is_err()
    );
    assert!(app.bind_protocol_config(binding, regex()).is_err());
}
fn verify(
    app: &mut AppService,
    binding: janus_services::StreamBinding,
    group: &str,
    rows: &[&str],
) {
    app.stop_protocol_csv(binding).unwrap();
    wait(app, |a| a.protocol_csv_status(binding).unwrap().finished);
    let status = app.protocol_csv_status(binding).unwrap();
    assert!(status.error.is_none(), "{status:?}");
    assert_eq!(status.synced, rows.len() as u64, "{status:?}");
    assert_eq!(status.queued, status.synced);
    assert_eq!(status.written, status.synced);
    assert_eq!(status.first_gap, None);
    assert!(!status.publish_failed);
    assert_eq!(status.files.len(), 1);
    let file = &status.files[0];
    let expected_dir = PathBuf::from(app.settings().data_path()).join(group);
    assert_eq!(file.parent().unwrap(), expected_dir);
    let label = match group {
        "PlainText" => "Plain-text",
        "JsonLines" => "JSON-Lines",
        s => s,
    };
    assert!(
        file.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(&format!("{group}-Bench-{label}-"))
    );
    assert_eq!(file.extension().unwrap(), "csv");
    let data = fs::read_to_string(file).unwrap();
    eprintln!("{group}: {data:?}");
    assert!(data.ends_with("\r\n"));
    let mut lines = data.split_terminator("\r\n");
    assert_eq!(lines.next(), Some("TimeMs,Field,Value,Text"));
    let mut last = 0;
    for expected in rows {
        let (ms, fields) = lines.next().unwrap().split_once(',').unwrap();
        let now = ms.parse::<u64>().unwrap();
        assert!(now >= last);
        last = now;
        assert_eq!(fields, *expected);
    }
    assert!(lines.next().is_none());
    fs::remove_file(file).unwrap();
    fs::remove_dir(expected_dir).unwrap();
}
#[test]
#[ignore = "requires exclusive JANUS_TEST_PAIR=COM9:COM10, run alone"]
fn simple_pair() {
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let dir = folder();
    let path = dir.join("drafts.json");
    let root = dir.join("recordings");
    fs::create_dir(&root).unwrap();
    let mut app = AppService::new();
    app.settings_mut()
        .set_data_path(root.to_str().unwrap().to_owned());
    let port = |name: &str| ConnectParams {
        port_name: name.into(),
        ..Default::default()
    };
    let rx = app.subscribe(EventFilter::all());
    let peer = app.connect(port("COM10")).unwrap();
    let client = app.connect(port("COM9")).unwrap();
    let initial = app.stream_binding(client).unwrap();
    save_protocol_profile(&path, "D", "serial/rx", &delimited()).unwrap();
    save_protocol_profile(&path, "R", "serial/rx", &regex()).unwrap();
    let (route, cfg) = load_protocol_profile(&path, "D").unwrap();
    assert_eq!(app.stream_binding(client).unwrap(), initial);
    let first = app.bind_protocol_config(initial, cfg).unwrap();
    assert_eq!(app.protocol_route(first).unwrap(), route);
    let cmd = app
        .preview_command(first, ProtocolCommand::Line("read".into()))
        .unwrap();
    assert_eq!(cmd.bytes(), b"read\n");
    app.pump();
    assert_eq!(app.devices_stats(client).unwrap(), (0, 0));
    assert_eq!(app.devices_stats(peer).unwrap(), (0, 0));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    app.send_command(cmd).unwrap();
    let mut out = Vec::new();
    wait(&mut app, |_| {
        for event in rx.try_iter() {
            if let AppEvent::FrameReceived { device_id, frame } = event
                && device_id == peer
                && frame.direction == Direction::Rx
            {
                out.extend(frame.raw);
            }
        }
        out.len() >= 5
    });
    assert_eq!(out, b"read\n");
    let incoming = |app: &mut AppService, bytes: &[u8]| {
        let target = app.devices_stats(client).unwrap().0 + bytes.len() as u64;
        app.send(peer, bytes).unwrap();
        wait(app, |a| a.devices_stats(client).unwrap().0 >= target);
        let mut raw = Vec::new();
        for event in rx.try_iter() {
            match event {
                AppEvent::FrameReceived { device_id, frame }
                    if device_id == client && frame.direction == Direction::Rx =>
                {
                    raw.extend(frame.raw)
                }
                AppEvent::Error { error, .. } => panic!("{error:?}"),
                _ => {}
            }
        }
        assert_eq!(raw, bytes);
    };
    incoming(&mut app, b"0;before;1\n");
    assert_eq!(app.protocol_summary(first).unwrap().records, 1);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    start(&mut app, first);
    incoming(&mut app, b"-1.");
    assert_eq!(app.protocol_summary(first).unwrap().records, 1);
    incoming(&mut app, b"5;skip;42\r\ninvalid;skip;nan\n7;skip;9\n");
    let rows = app.protocol_snapshot(first, 1).unwrap();
    assert_eq!(rows.records.len(), 2);
    assert!(rows.errors >= 1);
    assert_eq!(
        rows.records[0].fields,
        [("temp".into(), -1.5), ("hum".into(), 42.)]
    );
    assert_eq!(
        rows.records[1].fields,
        [("temp".into(), 7.), ("hum".into(), 9.)]
    );
    assert!(rows.records.iter().all(|r| r.route == route));
    verify(
        &mut app,
        first,
        "Delimited",
        &["temp,-1.5,", "hum,42,", "temp,7,", "hum,9,"],
    );
    let first = {
        let mut current = first;
        for (mapping, alias) in [
            (vec![], "ch1"),
            (
                vec![LineField {
                    source: LineSource::Column(1),
                    alias: "temperature".into(),
                    kind: LineKind::Number,
                }],
                "temperature",
            ),
        ] {
            current = app
                .bind_protocol_config(
                    current,
                    ProtocolConfig {
                        id: "line-delimited".into(),
                        version: 1,
                        line: Some(LineRule::comma(mapping)),
                    },
                )
                .unwrap();
            start(&mut app, current);
            incoming(&mut app, b"1,20,3\n4,,6\n7,NaN,9\n");
            let rows = app.protocol_snapshot(current, 0).unwrap();
            assert_eq!(rows.records.len(), 3);
            let mut first_row = vec![("ch0".into(), 1.), (alias.into(), 20.), ("ch2".into(), 3.)];
            if alias == "temperature" {
                first_row.swap(0, 1);
            }
            assert_eq!(rows.records[0].fields, first_row);
            assert_eq!(
                rows.records[1].fields,
                [("ch0".into(), 4.), ("ch2".into(), 6.)]
            );
            assert_eq!(
                rows.records[2].fields,
                [("ch0".into(), 7.), ("ch2".into(), 9.)]
            );
            let named = format!("{alias},20,");
            let mut csv = [
                "ch0,1,", &named, "ch2,3,", "ch0,4,", "ch2,6,", "ch0,7,", "ch2,9,",
            ];
            if alias == "temperature" {
                csv.swap(0, 1);
            }
            verify(&mut app, current, "Delimited", &csv);
        }
        current
    };
    let stale = app
        .preview_command(first, ProtocolCommand::Line("old".into()))
        .unwrap();
    incoming(&mut app, b"99;partial;");
    let (_, cfg) = load_protocol_profile(&path, "R").unwrap();
    let second = app.bind_protocol_config(first, cfg).unwrap();
    assert!(app.protocol_snapshot(first, 0).is_err());
    assert!(app.send_command(stale).is_err());
    assert_eq!(app.protocol_summary(second).unwrap().records, 0);
    assert!(
        app.start_simple_protocol_csv(first, &root, "Bench")
            .is_err()
    );
    start(&mut app, second);
    incoming(&mut app, b"T=500\nT=-10");
    assert_eq!(app.protocol_summary(second).unwrap().records, 0);
    incoming(&mut app, b".5\r\nignored\nT=4\n");
    let rows = app.protocol_snapshot(second, 0).unwrap();
    assert_eq!(rows.unmatched, 1);
    assert_eq!(rows.records.len(), 2);
    assert_eq!(rows.records[0].fields, [("temp".into(), -10.5)]);
    assert_eq!(rows.records[1].fields, [("temp".into(), 4.)]);
    verify(&mut app, second, "Regex", &["temp,-10.5,", "temp,4,"]);
    let plain = app.bind_protocol(second, "plain-text", 1, None).unwrap();
    incoming(&mut app, b"pre=1");
    start(&mut app, plain);
    incoming(&mut app, b"9\r\nrate=-2.5\nbad=nan\n");
    incoming(&mut app, "消息,\"ok\"\n@SUM(1)\n".as_bytes());
    verify(
        &mut app,
        plain,
        "PlainText",
        &[
            "rate,-2.5,",
            "text,0,\"消息,\"\"ok\"\"\"",
            "text,0,'@SUM(1)",
        ],
    );
    let json = app
        .bind_protocol(
            plain,
            "json-lines",
            1,
            Some(janus_services::NumericMapping {
                pointer: "/sensor/0",
                channel: "rpm",
            }),
        )
        .unwrap();
    start(&mut app, json);
    incoming(&mut app, b"{\"sensor\":[1");
    incoming(&mut app, b"25]}\r\n{}\n{bad}\n{\"sensor\":[-2]}\n");
    verify(&mut app, json, "JsonLines", &["rpm,125,", "rpm,-2,"]);
    incoming(&mut app, b"{\"sensor\":[999]}\n");
    assert_eq!(app.protocol_csv_status(json).unwrap().synced, 2);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    assert_eq!(app.devices_stats(client).unwrap().1, 5);
    app.disconnect(client).unwrap();
    app.disconnect(peer).unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_dir(root).unwrap();
    fs::remove_dir(dir).unwrap();
}

/// Manual UI companion: opens COM10 only and never sends an unsolicited byte.
/// Console: --test simple_uart -- --ignored --exact simple_ui_peer --nocapture
#[test]
#[ignore = "manual COM10 peer; requires exclusive JANUS_TEST_PAIR=COM9:COM10"]
fn simple_ui_peer() {
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let mut service = AppService::new();
    let rx = service.subscribe(EventFilter::all());
    let peer = service
        .connect(ConnectParams {
            port_name: "COM10".into(),
            ..Default::default()
        })
        .unwrap();
    let mut pending = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(180);
    eprintln!("COM10 ready: read LF only; semicolon columns 1:temp,3:hum");
    while Instant::now() < deadline {
        service.pump();
        for event in rx.try_iter() {
            match event {
                AppEvent::FrameReceived { device_id, frame }
                    if device_id == peer && frame.direction == Direction::Rx =>
                {
                    pending.extend(frame.raw);
                    while let Some(end) = pending.iter().position(|&v| v == b'\n') {
                        let command = pending.drain(..=end).collect::<Vec<_>>();
                        assert_eq!(command, b"read\n");
                        eprintln!("RX read LF; TX -1.5;skip;42, invalid;skip;nan, 7;skip;9");
                        service.send(peer, b"-1.").unwrap();
                        std::thread::sleep(Duration::from_millis(45));
                        service
                            .send(peer, b"5;skip;42\r\ninvalid;skip;nan\n7;skip;9\n")
                            .unwrap();
                    }
                    assert!(b"read\n".starts_with(&pending));
                }
                AppEvent::Error { error, .. } => panic!("{error:?}"),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    service.disconnect(peer).unwrap();
}

/// Run on the known virtual pair only, never a physical device.
#[cfg(windows)]
#[test]
#[ignore = "requires exclusive JANUS_TEST_PAIR=COM9:COM10, run alone"]
fn mixed_log_pair() {
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let dir = folder();
    let mut app = AppService::new();
    app.settings_mut()
        .set_data_path(dir.to_str().unwrap().to_owned());
    let params = |name: &str| ConnectParams {
        port_name: name.into(),
        ..Default::default()
    };
    let tx = app.connect(params("COM10")).unwrap();
    let rx = app.connect(params("COM9")).unwrap();
    let events = app.subscribe(EventFilter::all());
    let cfg = ProtocolConfig {
        id: "line-delimited".into(),
        version: 1,
        line: Some(LineRule::LogDelimited {
            selector: PayloadSelector::AfterLiteral("DATA ".into()),
            format: DelimitedFormat::Columns {
                delimiter: ",".into(),
                fields: vec![
                    field(LineSource::Column(0), "left"),
                    field(LineSource::Column(1), "right"),
                ],
            },
        }),
    };
    let binding = app
        .bind_protocol_config(app.stream_binding(rx).unwrap(), cfg)
        .unwrap();
    start(&mut app, binding);
    let mut original = Vec::new();
    for piece in [
        b"INFO 900,1\nDATA 31,l".as_slice(),
        b"d\r\nDATA NA,ld\nDATA 0,1e-3\n",
    ] {
        app.send(tx, piece).unwrap();
        original.extend_from_slice(piece);
    }
    let mut received = Vec::new();
    wait(&mut app, |app| {
        for event in events.try_iter() {
            if let AppEvent::FrameReceived { device_id, frame } = event
                && device_id == rx
                && frame.direction == Direction::Rx
            {
                received.extend_from_slice(&frame.raw);
            }
        }
        received.len() >= original.len() && app.protocol_summary(binding).unwrap().records >= 3
    });
    assert_eq!(received, original);
    let snap = app.protocol_snapshot(binding, 0).unwrap();
    assert_eq!((snap.cursor, snap.errors, snap.unmatched), (3, 0, 1));
    assert_eq!(snap.records[0].fields, [("left".into(), 31.)]);
    assert!(snap.records[1].fields.is_empty());
    assert_eq!(
        snap.records[2].fields,
        [("left".into(), 0.), ("right".into(), 0.001)]
    );
    verify(
        &mut app,
        binding,
        "Delimited",
        &["left,31,", "left,0,", "right,0.001,"],
    );
    app.disconnect(rx).unwrap();
    app.disconnect(tx).unwrap();
    fs::remove_dir(dir).unwrap();
}
