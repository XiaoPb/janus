//! Explicit acceptance against a separately launched native MCU software simulator.
//! Confirm the idle virtual pair before starting the simulator on COM9. No DUT.
//! JANUS_TEST_PAIR=COM9:COM10 and JANUS_GH3220_SIM_SCENARIO=normal | cancel |
//! fail:2 | short:3 | reject:4 | timeout:5. Run each in its own simulator session.
#![cfg(windows)]
use janus_services::{
    AppEvent, AppService, ConnectParams, Direction, EventFilter, Gh3220Command, StreamBinding,
    TypedPhase, TypedPreview, TypedStatus,
    factory_mpt::{Fault, Phase, Recovery},
};
use std::{
    thread,
    time::{Duration, Instant},
};

const PLAN: &[u8] = br#"
project: native-simulator
version: '1'
chip: gh3220
compute_mode: mcu
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
  base_noise: {enabled: true, mode: 4, global_threshold: {value: 200}}
  ppg_noise: {enabled: true, mode: 8, global_threshold: {value: 200}}
  lpctr: {enabled: true, mode: 16, global_threshold: {value: 200}}
  lplctr: {enabled: true, mode: 32, global_threshold: {value: 200}}
"#;
const WIDTHS: [usize; 6] = [1, 16, 4, 24, 24, 24];

fn submit(app: &mut AppService, b: StreamBinding, ticket: TypedPreview) -> TypedStatus {
    let id = app.submit_typed(ticket).unwrap();
    let end = Instant::now() + Duration::from_secs(4);
    loop {
        app.pump();
        let s = app.typed_status(b).unwrap();
        assert_eq!(s.request_id, id);
        if !matches!(s.phase, TypedPhase::Queued | TypedPhase::Transmitted) {
            return s;
        }
        assert!(Instant::now() < end, "pending {s:?}");
        thread::sleep(Duration::from_millis(4));
    }
}
fn connect() -> (AppService, StreamBinding) {
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let mut app = AppService::new();
    let device = app
        .connect(ConnectParams {
            port_name: "COM10".into(),
            ..Default::default()
        })
        .unwrap();
    let binding = app
        .bind_protocol(app.stream_binding(device).unwrap(), "gh-uprotocol", 1, None)
        .unwrap();
    let query = app
        .prepare_typed(binding, "gh3220.version", Some(1))
        .unwrap();
    let status = submit(&mut app, binding, query);
    assert_eq!(status.phase, TypedPhase::Matched);
    assert_eq!(status.value.as_deref(), Some(b"SIM-GH3220-MCU".as_slice()));
    thread::sleep(Duration::from_millis(120));
    (app, binding)
}

#[test]
#[ignore = "only the external GH3220 native simulator on the confirmed COM9:COM10 virtual pair"]
fn gh3220_native_single() {
    use Gh3220Command::*;
    use TypedPhase::{Matched, Rejected};
    assert_eq!(
        std::env::var("JANUS_GH3220_SIM_SCENARIO").as_deref(),
        Ok("normal")
    );
    let (mut app, b) = connect();
    for (cmd, phase, value) in [
        (MptEnter, Matched, vec![0]),
        (MptStatus, Matched, vec![255, 0]),
        (MptStop, Rejected, vec![1]),
        (MptStart { item: 2 }, Matched, vec![0]),
        (MptStatus, Matched, vec![2, 1]),
        (MptStop, Matched, vec![0]),
        (MptExit, Matched, vec![0]),
    ] {
        let ticket = app.prepare_gh3220(b, &cmd).unwrap();
        let s = submit(&mut app, b, ticket);
        eprintln!("{cmd:?} {:?} {:?}", s.phase, s.value);
        assert_eq!(s.phase, phase);
        assert_eq!(s.value, Some(value));
        thread::sleep(Duration::from_millis(match cmd {
            MptEnter => 320,
            MptExit => 220,
            _ => 120,
        }));
    }
    app.disconnect(b.device_id).unwrap();
}

#[test]
#[ignore = "only the external GH3220 native simulator on the confirmed COM9:COM10 virtual pair"]
fn gh3220_native_mcu() {
    let scenario = std::env::var("JANUS_GH3220_SIM_SCENARIO").expect("explicit simulator scenario");
    let (fault, completed, attempts) = match scenario.as_str() {
        "normal" => (None, 6, 6),
        "cancel" => (Some(Fault::Cancelled), 2, 3),
        "fail:2" => (Some(Fault::Threshold), 3, 3),
        "short:3" => (Some(Fault::Rejected), 3, 4),
        "reject:4" => (Some(Fault::Rejected), 4, 5),
        // This scenario returns a published item with zero words, not a missing frame.
        "timeout:5" => (Some(Fault::Rejected), 5, 6),
        _ => panic!("unknown scenario"),
    };
    let (mut app, b) = connect();
    let events = app.subscribe(EventFilter::all());
    let owner = app.start_factory_mcu(b, PLAN).unwrap();
    assert!(app.prepare_gh3220(b, &Gh3220Command::MptEnter).is_err());
    assert!(!app.confirm_factory_environment(&owner));
    let mut gates = 0;
    let mut cancelled = false;
    let mut tx = vec![];
    let end = Instant::now() + Duration::from_secs(45);
    loop {
        app.pump();
        for event in events.try_iter() {
            if let AppEvent::FrameReceived { device_id, frame } = event
                && device_id == b.device_id
                && frame.direction == Direction::Tx
            {
                tx.extend(frame.raw);
            }
        }
        let run = app.factory_run(&owner).unwrap();
        if run.phase() == Phase::Finished {
            break;
        }
        assert!(Instant::now() < end, "job stalled at {:?}", run.phase());
        if run.phase() == Phase::Environment {
            assert_eq!(run.rows().len(), 5);
            assert!(app.confirm_factory_environment(&owner));
            gates += 1;
        } else if scenario == "cancel"
            && !cancelled
            && run.phase() == Phase::Status
            && run.rows().len() == 2
        {
            assert!(app.cancel_factory(&owner));
            cancelled = true;
        }
        thread::sleep(Duration::from_millis(4));
    }
    let run = app.factory_run(&owner).unwrap();
    eprintln!(
        "{scenario} rows={} fault={:?} rejection={:?} recovery={:?} gates={gates} tx_bytes={}",
        run.rows().len(),
        run.fault(),
        run.last_rejection(),
        run.recovery(),
        tx.len()
    );
    assert_eq!(run.fault(), fault);
    assert_eq!(run.cleanup_error(), None);
    assert_eq!(run.recovery(), Recovery::Confirmed);
    assert_eq!(run.rows().len(), completed);
    assert_eq!(gates, usize::from(attempts == 6));
    assert!(!app.factory_busy());
    assert!(!app.gh3220_factory_active(b));
    for (item, r) in run.rows().iter().enumerate() {
        assert_eq!(r.words.len(), WIDTHS[item]);
        assert!(!r.retried);
        assert_eq!(r.channels.len(), WIDTHS[item]);
        assert_eq!(
            r.fault,
            if scenario == "fail:2" && item == 2 {
                Some(Fault::Threshold)
            } else {
                None
            }
        );
        match item {
            0 => assert_eq!(r.words, [1]),
            1 => assert_eq!(
                r.words,
                [769, 513, 240, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
            ),
            2 if scenario == "fail:2" => assert_eq!(r.words, [65535, 36, 37, 38]),
            2 => assert_eq!(r.words, [35, 36, 37, 38]),
            3 => assert_eq!(
                r.words,
                [
                    70, 83, 96, 109, 122, 72, 85, 98, 111, 124, 74, 87, 100, 113, 126, 76, 89, 102,
                    115, 128, 78, 91, 104, 117
                ]
            ),
            4 => assert_eq!(
                r.words,
                [
                    4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 4,
                    5
                ]
            ),
            5 => assert_eq!(
                r.words,
                [
                    8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 8, 9, 10, 11,
                    12, 13, 14
                ]
            ),
            _ => unreachable!(),
        }
    }
    match scenario.as_str() {
        "short:3" => {
            let p = run.last_rejection().unwrap();
            assert_eq!(p.len(), 48);
            assert_eq!(p[..2], [3, 23]);
        }
        "reject:4" => assert_eq!(run.last_rejection(), Some([1].as_slice())),
        "timeout:5" => assert_eq!(run.last_rejection(), Some([5, 0].as_slice())),
        _ => assert_eq!(run.last_rejection(), None),
    }
    let (frames, tail) = tx.as_chunks::<6>();
    assert!(tail.is_empty());
    let mut starts = 0;
    let mut stops = 0;
    for (i, &[a, h, op, len, arg, _]) in frames.iter().enumerate() {
        assert_eq!([a, h, len], [0xaa, 0x11, 1]);
        match (op, arg) {
            (0x10, 7) if i == 0 => {}
            (0x10, 3) if i + 1 == frames.len() => {}
            (0x80, 0..=5) => {
                assert_eq!(usize::from(arg), starts);
                starts += 1
            }
            (0x81 | 0x83, 0) => {}
            (0x82, 0) => stops += 1,
            _ => panic!("unexpected TX {:?}", frames[i]),
        }
    }
    assert_eq!(starts, attempts);
    assert_eq!(stops, usize::from(cancelled));
    assert_eq!(frames.first().unwrap()[2..5], [0x10, 1, 7]);
    assert_eq!(frames.last().unwrap()[2..5], [0x10, 1, 3]);
    app.disconnect(b.device_id).unwrap();
}
