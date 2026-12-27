//! Windows opt-in only. Verify the idle virtual COM9:COM10 pair externally, then
//! start the independent native GH3036 MCU simulator on COM9. Never use a DUT.
//! JANUS_TEST_PAIR=COM9:COM10 and JANUS_GH3036_SIM_SCENARIO=normal | half |
//! cancel | fail:2 | short:3 | reject:4 | timeout:5. The half case uses the
//! simulator's default UID. All others require its full synthetic UID CSV.
//! Launch a fresh simulator instance for each run to reset its secure invoke cache.
#![cfg(windows)]

use janus_protocols::rpc::RpcDecoder;
use janus_services::{
    AppEvent, AppService, ConnectParams, Direction, EventFilter, GhRpcCommand, StreamBinding,
    TypedPhase,
    factory::{
        profile::{Chip, Profile},
        registers::{self, Table},
    },
    factory_mpt::{Fault, Recovery},
    factory_rpc::Phase,
};
use std::{
    fs, thread,
    time::{Duration, Instant},
};

const PLAN: &str = r#"
project: native-simulator
version: "1"
chip: gh3036
compute_mode: probe
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
  base_noise: {enabled: true, mode: 4, channels: 2, global_threshold: {value: 200}}
  ppg_noise: {enabled: true, mode: 8, channels: 16, global_threshold: {value: 200}}
  lpctr: {enabled: true, mode: 16, channels: 16, global_threshold: {value: 200}}
  lplctr: {enabled: true, mode: 32, channels: 16, global_threshold: {value: 200}}
"#;
const HALF_UID: [u16; 16] = [
    0xaaaa, 0xaaaa, 0xaaaa, 0xaaaa, 0xaaaa, 0xaaaa, 0xaaaa, 0xaaaa, 0, 0, 0, 0, 0, 0, 0, 0,
];
const FULL_UID: [u16; 16] = [
    0x0101, 0x0102, 0x0103, 0x0104, 0x0105, 0x0106, 0x0107, 0x0108, 0x0201, 0x0202, 0x0203, 0x0204,
    0x0205, 0x0206, 0x0207, 0x0208,
];

fn tables(yaml: &[u8]) -> Vec<Table> {
    let dir = std::env::temp_dir().join(format!(
        "janus-native-gh3036-{}-{}",
        std::process::id(),
        janus_core::time::unix_now_ms()
    ));
    fs::create_dir(&dir).unwrap();
    let mut files = vec![];
    for (i, name) in ["base_noise", "ppg_noise", "lpctr", "lplctr"]
        .iter()
        .enumerate()
    {
        let path = dir.join(format!("{name}.config"));
        fs::write(
            &path,
            format!("[Register_List]\n{{0x0020,0x{:04X}}}\n", i + 1),
        )
        .unwrap();
        files.push(path);
    }
    let result = registers::load(&Profile::parse(yaml, Chip::Gh3036).unwrap(), &dir).unwrap();
    for path in files {
        fs::remove_file(path).unwrap()
    }
    fs::remove_dir(dir).unwrap();
    result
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
    let b = app
        .bind_protocol(app.stream_binding(device).unwrap(), "gh-rpc", 1, None)
        .unwrap();
    let query = app
        .prepare_gh_rpc(b, &GhRpcCommand::Version { kind: 1 })
        .unwrap();
    let id = app.submit_typed(query).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        app.pump();
        let status = app.typed_status(b).unwrap();
        assert_eq!(status.request_id, id);
        if !matches!(status.phase, TypedPhase::Queued | TypedPhase::Transmitted) {
            assert_eq!(status.phase, TypedPhase::Matched);
            assert_eq!(status.value.as_deref(), Some(b"SIM-GH3036-MCU".as_slice()));
            break;
        }
        assert!(Instant::now() < deadline, "missing simulator version");
        thread::sleep(Duration::from_millis(4));
    }
    thread::sleep(Duration::from_millis(120));
    (app, b)
}

fn verify_tx(bytes: &[u8], scenario: &str) {
    let mut decoder = RpcDecoder::default();
    let mut frames = decoder.feed(bytes).into_iter().map(Result::unwrap);
    decoder.finish().unwrap();
    let mut invoke = 0;
    let mut expect = |key: &str, params: &[u8]| {
        let frame = frames.next().unwrap_or_else(|| panic!("missing {key}"));
        assert_eq!(frame.key, key.as_bytes());
        assert_eq!(frame.index, None);
        assert_eq!(frame.params, params);
        let expected = (key != "F_GetMode").then(|| {
            invoke += 1;
            invoke
        });
        assert_eq!(frame.invoke, expected);
    };
    let switch = "GH3X_SwFunctionCmd";
    let stop_all = [0x29, 0, 0, 0, 0, 0x59, 1];
    expect("GHSetWorkModeCmd", &[0x59, 2]);
    expect(switch, &stop_all);
    for mode in [1, 2] {
        expect("F_SetMode", &[0x59, mode]);
        expect("F_GetMode", &[0x59, mode]);
    }
    for (index, mode) in [4, 8, 16, 32].into_iter().enumerate() {
        expect("F_SetMode", &[0x59, mode]);
        if scenario == "reject:4" && mode == 16 {
            break;
        }
        expect("download_config", &[0x59, 0]);
        expect(
            "GH3X_RegsListWriteCmd",
            &[0x65, 2, 0x20, 0, index as u8 + 1, 0],
        );
        expect("download_config", &[0x59, 1]);
        expect(switch, &[0x29, 0x40, 0, 0, 0, 0x59, 0]);
        expect(switch, &[0x29, 0x40, 0, 0, 0, 0x59, 1]);
        if scenario == "cancel" {
            break;
        }
        expect("F_GetMode", &[0x59, mode]);
        if scenario == "fail:2" || (scenario == "short:3" && mode == 8) {
            break;
        }
    }
    if !matches!(scenario, "reject:4" | "timeout:5") {
        expect(switch, &stop_all);
        expect("GHSetWorkModeCmd", &[0x59, 0]);
    }
    assert!(frames.next().is_none(), "unexpected extra TX");
}

#[test]
#[ignore = "only the independent GH3036 MCU simulator on a verified virtual COM9:COM10 pair"]
fn gh3036_native_mcu() {
    let scenario = std::env::var("JANUS_GH3036_SIM_SCENARIO").expect("explicit simulator scenario");
    let scenario = scenario.as_str();
    let (fault, completed, gates) = match scenario {
        "normal" => (None, 6, 1),
        "half" => (Some(Fault::Threshold), 6, 1),
        "cancel" => (Some(Fault::Cancelled), 2, 0),
        "fail:2" => (Some(Fault::Threshold), 3, 0),
        "short:3" => (Some(Fault::InvalidReply), 4, 0),
        // Native reject suppresses the FS ACK. Native timeout suppresses FG.
        "reject:4" => (Some(Fault::Transport), 4, 0),
        "timeout:5" => (Some(Fault::Transport), 5, 1),
        _ => panic!("unknown scenario"),
    };
    let yaml = if scenario == "half" {
        PLAN.replace("fail_action: stop", "fail_action: continue")
    } else {
        PLAN.into()
    };
    let config = tables(yaml.as_bytes());
    let (mut app, b) = connect();
    let events = app.subscribe(EventFilter::all());
    let owner = app.start_factory_rpc(b, yaml.as_bytes(), &config).unwrap();
    assert!(
        app.prepare_gh_rpc(b, &GhRpcCommand::Version { kind: 1 })
            .is_err()
    );
    assert!(!app.confirm_factory_environment(&owner));
    let end = Instant::now() + Duration::from_secs(45);
    let mut tx = vec![];
    let mut confirmed = 0;
    let mut cancelled = false;
    loop {
        app.pump();
        for event in events.try_iter() {
            if let AppEvent::FrameReceived { device_id, frame } = event
                && device_id == b.device_id
                && frame.direction == Direction::Tx
            {
                tx.extend(frame.raw)
            }
        }
        let run = app.factory_rpc_run(&owner).unwrap();
        if run.phase() == Phase::Finished {
            break;
        }
        assert!(Instant::now() < end, "job stalled at {:?}", run.phase());
        if run.phase() == Phase::Environment {
            assert_eq!(run.rows().len(), 5);
            assert!(app.confirm_factory_environment(&owner));
            confirmed += 1;
        } else if scenario == "cancel"
            && !cancelled
            && run.phase() == Phase::Stop
            && run.rows().len() == 2
        {
            assert!(app.cancel_factory(&owner));
            cancelled = true;
        }
        thread::sleep(Duration::from_millis(4));
    }
    let run = app.factory_rpc_run(&owner).unwrap();
    eprintln!(
        "{scenario} fault={:?} recovery={:?} rows={} gates={confirmed} tx_bytes={}",
        run.fault(),
        run.recovery(),
        run.rows().len(),
        tx.len()
    );
    assert_eq!(run.fault(), fault);
    assert_eq!(run.rows().len(), completed);
    assert_eq!(confirmed, gates);
    assert_eq!(cancelled, scenario == "cancel");
    assert_eq!(
        run.recovery(),
        if fault == Some(Fault::Transport) {
            Recovery::Unknown
        } else {
            Recovery::Confirmed
        }
    );
    for (index, row) in run.rows().iter().enumerate() {
        eprintln!(
            "item={:?} words={} fault={:?}",
            row.item,
            row.words.len(),
            row.fault
        );
        match index {
            0 => assert_eq!(row.words, [1]),
            1 if scenario == "half" => {
                assert_eq!(row.words, HALF_UID);
                assert!(row.channels[0].passed);
                assert!(!row.channels[1].passed);
                assert_eq!(row.fault, Some(Fault::Threshold));
            }
            1 => assert_eq!(row.words, FULL_UID),
            2 if scenario == "fail:2" => assert_eq!(row.words, [65535, 36]),
            2 => assert_eq!(row.words, [35, 36]),
            3 => {
                let expected = [
                    70, 83, 96, 109, 122, 72, 85, 98, 111, 124, 74, 87, 100, 113, 126, 76,
                ];
                let count = if scenario == "short:3" { 15 } else { 16 };
                assert_eq!(row.words, expected[..count]);
            }
            4 => assert_eq!(
                row.words,
                [4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 4, 5, 6, 7, 8]
            ),
            5 => assert_eq!(
                row.words,
                [8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23]
            ),
            _ => unreachable!(),
        }
    }
    assert!(run.engineering_report().is_some());
    verify_tx(&tx, scenario);
    app.disconnect(b.device_id).unwrap();
}
