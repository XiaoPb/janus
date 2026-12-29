//! Two independent loopback transports. No device or simulator executable required.
use super::{
    gh3036_app::{packet, sample},
    tests::{PLAN, connect, mpt_peer, six_items},
    *,
};
use crate::{
    dashboard::{self, Feed, Field},
    factory::archive::Provenance,
};
use std::{
    io::{Read, Write},
    net::TcpStream,
    thread,
    time::{Duration, Instant},
};

fn pump(app: &mut AppService, ready: impl Fn(&AppService) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ready(app) {
        assert!(Instant::now() < end, "dual-chip fixture stalled");
        app.pump();
        thread::sleep(Duration::from_millis(3));
    }
}

fn rpc_peer(mut peer: TcpStream) -> TcpStream {
    let mut decoder = janus_protocols::rpc::RpcDecoder::default();
    for (key, arg) in [
        ("GHSetWorkModeCmd", 2),
        ("GH3X_SwFunctionCmd", 0),
        ("F_SetMode", 1),
        ("F_GetMode", 1),
        ("F_SetMode", 2),
        ("F_GetMode", 2),
        ("GH3X_SwFunctionCmd", 0),
        ("GHSetWorkModeCmd", 0),
    ] {
        let mut head = [0; 3];
        peer.read_exact(&mut head).unwrap();
        let mut bytes = head.to_vec();
        bytes.resize(4 + head[2] as usize, 0);
        peer.read_exact(&mut bytes[3..]).unwrap();
        let f = decoder.feed(&bytes).pop().unwrap().unwrap();
        assert_eq!(f.key, key.as_bytes());
        let mut reply = vec![0x9e, key.len() as u8];
        reply.extend(key.as_bytes());
        if key == "GH3X_SwFunctionCmd" {
            assert_eq!(f.params, [41, 0, 0, 0, 0, 89, 1])
        } else {
            assert_eq!(f.params, [89, arg])
        }
        if key == "F_GetMode" {
            let count = if arg == 1 { 1 } else { 16 };
            reply.extend([0x65, count]);
            reply.extend([1, arg - 1].repeat(count.into()));
        } else {
            reply.extend([25, 2, 25, f.invoke.unwrap()]);
        }
        peer.write_all(&packet(&reply)).unwrap();
    }
    peer
}

#[test]
fn same_project_parallel_cancel_capture_retry_and_archive() {
    let mut app = AppService::new();
    let (a, mut left) = connect(&mut app);
    let (b, right) = connect(&mut app);
    let b = app.bind_protocol(b, "gh-rpc", 1, None).unwrap();
    let yaml = std::str::from_utf8(PLAN)
        .unwrap()
        .replace("gh3220", "gh3036")
        .replace("mcu", "probe");
    let x = app.start_factory_mcu(a, &six_items()).unwrap();
    let y = app.start_factory_rpc(b, yaml.as_bytes(), &[]).unwrap();
    assert_ne!(x.run_id, y.run_id);
    assert!(app.factory_history().is_empty());
    let mpt = thread::spawn(move || mpt_peer(left, 5));
    let rpc = thread::spawn(move || rpc_peer(right));
    pump(&mut app, |app| {
        app.factory_task(&x).unwrap().phase() == Phase::Environment
            && app.factory_task(&y).unwrap().phase() == Phase::Finished
    });
    assert_eq!(app.factory_task(&y).unwrap().fault(), None);
    assert_eq!(app.factory_task(&y).unwrap().rows().len(), 2);
    assert_eq!(app.factory_task(&x).unwrap().rows().len(), 5);
    let mut right = rpc.join().unwrap();
    let dir = std::env::temp_dir().join(format!(
        "dual-{}-{}",
        std::process::id(),
        janus_core::time::unix_now_ms()
    ));
    std::fs::create_dir(&dir).unwrap();
    assert!(app.start_protocol_csv(a, &dir, &[0]).is_err());
    app.start_protocol_csv(b, &dir, &[6]).unwrap();
    right.write_all(&sample(1)).unwrap();
    pump(&mut app, |app| {
        app.protocol_csv_status(b).unwrap().queued == 1
    });
    let mut second = Feed::attach(&app, b).unwrap();
    let other = dashboard::Group::Rpc(Some(6));
    assert_eq!(second.points(other, Field::Frame).count(), 1);
    second.set_paused(true);
    assert!(app.cancel_factory(&x));
    right.write_all(&sample(2)).unwrap();
    pump(&mut app, |app| {
        app.factory_task(&x).unwrap().phase() == Phase::Finished
    });
    left = mpt.join().unwrap();
    assert_eq!(
        app.factory_task(&x).unwrap().fault(),
        Some(Fault::Cancelled)
    );
    assert_eq!(
        app.factory_task(&x).unwrap().recovery(),
        Recovery::Confirmed
    );
    assert!(app.protocol_csv_status(b).unwrap().active);
    left.write_all(
        &janus_protocols::gh3220::encode_command(
            0x0b,
            &[0, 4, 0, 0, 0, 1, 0, 10, 1, 0, 129, 0, 0, 1, 12, 1, 0, 0],
        )
        .unwrap(),
    )
    .unwrap();
    right.write_all(&sample(3)).unwrap();
    pump(&mut app, |app| {
        app.protocol_csv_status(b).unwrap().queued == 3
            && app.protocol_summary(a).unwrap().records > 0
    });
    let first = Feed::attach(&app, a).unwrap();
    assert!(second.refresh(&app));
    assert_eq!(second.points(other, Field::Frame).count(), 1);
    second.set_paused(false);
    assert!(second.refresh(&app));
    let group = dashboard::group(first.rows().find(|r| r.gh.is_some()).unwrap());
    assert_eq!(
        first
            .points(group, Field::Frame)
            .filter(|p| p.value.is_some())
            .count(),
        1
    );
    assert_eq!(
        second
            .points(other, Field::Frame)
            .filter(|p| p.value.is_some())
            .count(),
        3
    );
    assert!(first.points(other, Field::Frame).next().is_none());
    assert!(second.points(group, Field::Frame).next().is_none());
    app.stop_protocol_csv(b).unwrap();
    pump(&mut app, |app| app.protocol_csv_status(b).unwrap().finished);
    let csv = app.protocol_csv_status(b).unwrap();
    assert_eq!((csv.queued, csv.written, csv.synced), (3, 3, 3));
    assert_eq!(csv.files.len(), 1);
    assert!(csv.files[0].is_file() && csv.error.is_none());
    let retry = app.start_factory_mcu(a, &six_items()).unwrap();
    let mpt = thread::spawn(move || mpt_peer(left, 6));
    pump(&mut app, |app| {
        app.factory_task(&retry).unwrap().phase() == Phase::Environment
    });
    assert!(!app.confirm_factory_environment(&x));
    assert!(!app.cancel_factory(&x));
    assert_eq!(
        app.factory_task(&retry).unwrap().phase(),
        Phase::Environment
    );
    assert!(app.confirm_factory_environment(&retry));
    pump(&mut app, |app| {
        app.factory_task(&retry).unwrap().phase() == Phase::Finished
    });
    let _peer = mpt.join().unwrap();
    assert_eq!(app.factory_task(&retry).unwrap().fault(), None);
    let archive = dir.join("archive");
    std::fs::create_dir(&archive).unwrap();
    let mut records = vec![];
    for owner in [&x, &y, &retry] {
        let snapshot = app
            .factory_archive_snapshot(owner.run_id, Provenance::Simulator)
            .unwrap();
        FactoryTask::archive_save(&archive, &snapshot).unwrap();
        records.push(snapshot);
    }
    assert_eq!(FactoryTask::archive_history(&archive).unwrap().len(), 3);
    for (i, record) in records.iter().enumerate() {
        let summary = record.summary();
        assert_eq!(
            FactoryTask::archive_read(&archive, summary).unwrap(),
            app.factory_history_report(summary.key.run_id).unwrap()
        );
        FactoryTask::archive_sync_daily(&archive, summary).unwrap();
        let (name, bytes) = FactoryTask::archive_daily_csv(&archive, summary).unwrap();
        assert!(name.starts_with(if i == 1 {
            "factory_gh3036_job_"
        } else {
            "factory_gh3220_job_"
        }));
        assert_eq!(std::fs::read(archive.join(name)).unwrap(), bytes);
        let body = String::from_utf8(bytes).unwrap();
        assert_eq!(body.matches(&summary.key.id()).count(), 1);
        for (j, other) in records.iter().enumerate() {
            if (i == 1) != (j == 1) {
                assert!(!body.contains(&other.summary().key.id()));
            }
        }
    }
}

#[test]
fn reconnect_same_endpoint_ignores_old_enter_ack_and_keeps_external_stream_running() {
    use janus_protocols::gh3220::encode_command;
    use std::net::TcpListener;
    let mut app = AppService::new();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let open = |app: &mut AppService| {
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let b = app
            .bind_protocol(app.stream_binding(id).unwrap(), "gh-uprotocol", 1, None)
            .unwrap();
        let owner = app.start_factory_mcu(b, PLAN).unwrap();
        app.pump();
        let mut enter = [0; 6];
        peer.read_exact(&mut enter).unwrap();
        assert_eq!(enter.to_vec(), encode_command(16, &[7]).unwrap());
        (owner, peer)
    };
    let (old, _old_peer) = open(&mut app);
    let stale = Instant::now();
    app.disconnect(old.binding.device_id).unwrap();
    assert_eq!(
        app.factory_task(&old).unwrap().fault(),
        Some(Fault::Disconnected)
    );
    let (new, mut peer) = open(&mut app);
    assert_ne!(old.session, new.session);
    assert!(!app.cancel_factory(&old));
    // A queued legacy RX event belonging to the retired connection, and
    // a pre-binding packet in the new queue, both carry a valid success.
    for (id, timestamp) in [
        (old.binding.device_id, Instant::now()),
        (new.binding.device_id, stale),
    ] {
        app.handle_device_event(
            id,
            DeviceEvent::Packet(DataPacket {
                direction: Direction::Rx,
                timestamp,
                payload: encode_command(16, &[0]).unwrap(),
            }),
        );
    }
    app.pump();
    assert_eq!(app.factory_task(&new).unwrap().phase(), Phase::Enter);
    peer.write_all(&encode_command(16, &[1]).unwrap()).unwrap();
    pump(&mut app, |app| {
        app.factory_task(&new).unwrap().phase() == Phase::Finished
    });
    assert_eq!(
        app.factory_task(&new).unwrap().fault(),
        Some(Fault::Rejected)
    );
    assert_eq!(
        app.factory_run(&new).unwrap().last_rejection(),
        Some([1u8].as_slice())
    );
    app.disconnect(new.binding.device_id).unwrap();

    // Passive recording on a fresh binding is deliberately separate from
    // automatic 10/0C ownership. The peer never receives any command.
    let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let b = app
        .bind_protocol(app.stream_binding(id).unwrap(), "gh-uprotocol", 1, None)
        .unwrap();
    let frame = encode_command(
        0x0b,
        &[0, 4, 0, 0, 0, 1, 0, 10, 1, 0, 129, 0, 0, 1, 12, 1, 0, 0],
    )
    .unwrap();
    peer.write_all(&frame).unwrap();
    pump(&mut app, |app| {
        app.protocol_summary(b).unwrap().records == 1
    });
    let dir = std::env::temp_dir().join(format!(
        "external-{}-{}",
        std::process::id(),
        janus_core::time::unix_now_ms()
    ));
    app.start_protocol_csv(b, &dir, &[0]).unwrap();
    peer.write_all(&frame).unwrap();
    pump(&mut app, |app| {
        app.protocol_csv_status(b).unwrap().queued == 1
    });
    app.stop_protocol_csv(b).unwrap();
    pump(&mut app, |app| app.protocol_csv_status(b).unwrap().finished);
    peer.write_all(&frame).unwrap();
    pump(&mut app, |app| {
        app.protocol_summary(b).unwrap().records == 3
    });
    let status = app.protocol_csv_status(b).unwrap();
    assert_eq!((status.queued, status.written, status.synced), (1, 1, 1));
    assert!(status.error.is_none() && status.files.len() == 1 && status.files[0].is_file());
    peer.set_nonblocking(true).unwrap();
    assert_eq!(
        peer.read(&mut [0]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
