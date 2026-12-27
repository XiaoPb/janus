//! Operator-confirmed native MCU software simulation, never a DUT.
//! Start a fresh default native GH3036 instance (no UID override) on the
//! verified virtual COM9 peer. Set JANUS_TEST_PAIR=COM9:COM10 and
//! JANUS_GH3036_SIM_SCENARIO=normal only for this ignored test.
#![cfg(windows)]

use janus_services::{AppService, ConnectParams, GhRpcCommand, StreamBinding, TypedPhase};
use std::time::{Duration, Instant};

fn exchange(app: &mut AppService, binding: StreamBinding, command: GhRpcCommand, expected: &[u8]) {
    let ticket = app.prepare_gh_rpc(binding, &command).unwrap();
    let id = app.submit_typed(ticket).unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        app.pump();
        let status = app.typed_status(binding).unwrap();
        assert_eq!(status.request_id, id);
        if !matches!(status.phase, TypedPhase::Queued | TypedPhase::Transmitted) {
            assert_eq!(status.phase, TypedPhase::Matched, "{command:?}");
            assert_eq!(status.value.as_deref(), Some(expected), "{command:?}");
            eprintln!("{id}: {command:?} matched {} value bytes", expected.len());
            break;
        }
        assert!(Instant::now() < until, "pending {command:?}");
        std::thread::sleep(Duration::from_millis(3));
    }
    std::thread::sleep(Duration::from_millis(110));
}

#[test]
#[ignore = "only for the native GH3036 MCU simulator on a verified COM9:COM10 virtual pair"]
fn gh3036_native_single() {
    use GhRpcCommand::*;
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    assert_eq!(
        std::env::var("JANUS_GH3036_SIM_SCENARIO").as_deref(),
        Ok("normal")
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
    exchange(&mut app, b, Version { kind: 1 }, b"SIM-GH3036-MCU");
    exchange(&mut app, b, LinkStatus { kind: 0 }, &[0]);
    assert!(app.prepare_gh_rpc(b, &StopAll).is_err());
    assert!(app.prepare_gh_rpc(b, &WorkMode { mode: 1 }).is_err());
    exchange(&mut app, b, ChipCtrl { ctrl: 0xc3 }, &[]);
    exchange(&mut app, b, FactorySet { mode: 1 }, &[]);
    exchange(&mut app, b, FactoryGet { mode: 1 }, &[1, 0]);
    exchange(&mut app, b, FactorySet { mode: 2 }, &[]);
    let mut uid = [0; 32];
    uid[..16].fill(0xaa);
    exchange(&mut app, b, FactoryGet { mode: 2 }, &uid);
    for mode in [4, 8, 16, 32] {
        exchange(&mut app, b, FactoryGet { mode }, &[]);
    }
    exchange(&mut app, b, RegRead { addr: 0, count: 1 }, &[0x4a, 0x4b]);
    exchange(
        &mut app,
        b,
        RegWrite {
            regs: vec![(0x20, 0x2919)],
        },
        &[],
    );
    exchange(
        &mut app,
        b,
        RegRead {
            addr: 0x20,
            count: 1,
        },
        &[0x19, 0x29],
    );
    exchange(&mut app, b, WorkMode { mode: 2 }, &[]);
    exchange(&mut app, b, WorkMode { mode: 0 }, &[]);
    app.disconnect(device).unwrap();
}
