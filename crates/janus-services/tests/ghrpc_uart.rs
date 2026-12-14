//! Opt-in hardware-mode Janus COM9<->COM10 virtual serial acceptance.
//! Use JANUS_TEST_PAIR=COM9:COM10 and --ignored --exact ghrpc_pair OR
//! --ignored --exact ghrpc_peer (COM10-only companion for manual Janus).
//! Peer frames and parameter vectors intentionally do not use Janus RPC code.
use janus_services::{
    AppEvent, AppService, ConnectParams, Direction, EventFilter, GhRpcCommand, TypedPhase,
};
use std::time::{Duration, Instant};
const VERSION: &str = "GH3X_GetVersion";
const WRITE: &str = "GH3X_RegsWriteCmd";
const READ: &str = "GH3X_RegsReadCmd";
fn port(name: &str) -> ConnectParams {
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    assert!(matches!(name, "COM9" | "COM10"));
    ConnectParams {
        port_name: name.into(),
        ..Default::default()
    }
}
// protocol_rust/rpc frame.rs canonical signed array key, FIN, optional invoke.
// RPC checksum is wrapping addition, NOT the GH3220 CRC.
fn packet(key: &str, invoke: Option<u8>, params: &[u8]) -> Vec<u8> {
    assert!((2..=31).contains(&key.len()));
    let mut bytes = vec![
        0xaa,
        0x11,
        0,
        if invoke.is_some() { 0xde } else { 0x9e },
        key.len() as u8,
    ];
    bytes.extend(key.as_bytes());
    bytes.extend(invoke);
    bytes.extend(params);
    bytes[2] = u8::try_from(bytes.len() - 3).unwrap();
    bytes.push(bytes[3..].iter().copied().fold(0u8, u8::wrapping_add));
    bytes
}
fn secure(key: &str, code: u8, invoke: u8) -> Vec<u8> {
    packet(key, None, &[25, code, 25, invoke])
}
#[derive(Default)]
struct Peer {
    pending: Vec<u8>,
    reg: u16,
    staged: Option<Vec<(u16, u16)>>,
    seen: usize,
}
impl Peer {
    fn next(&mut self) -> Option<Vec<u8>> {
        if self.pending.len() < 3 {
            return None;
        }
        let n = usize::from(self.pending[2]) + 4;
        if self.pending.len() < n {
            return None;
        }
        Some(self.pending.drain(..n).collect())
    }
    fn reply(&mut self, request: &[u8], reject: bool) -> Vec<u8> {
        self.seen += 1;
        let end = 5 + usize::from(request[4]);
        let key = std::str::from_utf8(&request[5..end]).unwrap();
        let id = (request[3] == 0xde).then(|| request[end]);
        let p = &request[end + usize::from(id.is_some())..request.len() - 1];
        assert_eq!(request, packet(key, id, p));
        match (key, id, p) {
            (VERSION, None, [0x59, _]) => packet(key, None, b"\x5d\x03V01"),
            (WRITE, Some(i), [0x65, 2, 0x34, 0x12, l, h]) => {
                if reject {
                    return secure(key, 3, i);
                }
                self.reg = u16::from_le_bytes([*l, *h]);
                secure(key, 2, i)
            }
            (READ, None, [0x21, 0x34, 0x12, 0x6a, 1, 0, 0, 0]) => {
                let [l, h] = self.reg.to_le_bytes();
                packet(key, None, &[0x65, 1, l, h])
            }
            ("get_chip_link_status", None, [89, 0]) => packet(key, None, &[0x5e, 1, 1]),
            ("F_GetMode", None, [89, 1]) => packet(key, None, &[0x65, 1, 3, 0]),
            ("GH3X_ChipCtrl", Some(i), [89, 0xc2])
            | ("GHSetWorkModeCmd", Some(i), [89, 1])
            | ("F_SetMode", Some(i), [89, 1])
            | ("GH3X_RegBitFieldWriteCmd", Some(i), [33, 52, 18, 25, 0, 25, 3, 97, 5, 0])
            | ("GH3X_SwFunctionCmd", Some(i), [41, 2, 0, 0, 0, 89, 0 | 1]) => secure(key, 2, i),
            ("gh_low_power_cmd", None, [41, 2, 0, 0, 0, 89, 0]) => Vec::new(),
            ("download_config", Some(i), [89, 0]) => {
                assert!(self.staged.is_none());
                self.staged = Some(Vec::new());
                secure(key, 2, i)
            }
            ("GH3X_RegsListWriteCmd", Some(i), [0x65, n, data @ ..]) => {
                assert_eq!(*n as usize * 2, data.len());
                assert!((4..=200).contains(&data.len()));
                let (pairs, rem) = data.as_chunks::<4>();
                assert!(rem.is_empty());
                let stage = self.staged.as_mut().expect("batch before begin");
                for [a, b, c, d] in pairs {
                    stage.push((u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d])));
                }
                assert!(stage.len() <= 300);
                secure(key, 2, i)
            }
            ("download_config", Some(i), [89, 1]) => {
                let stage = self.staged.take().expect("end without begin");
                assert!(!stage.is_empty());
                for (a, v) in stage {
                    if a == 0x1234 {
                        self.reg = v;
                    }
                }
                secure(key, 2, i)
            }
            _ => panic!("unrecognized RPC fixture {key} {request:02X?}"),
        }
    }
}
fn observe(peer: &mut Peer, event: AppEvent) {
    match event {
        AppEvent::FrameReceived { frame, .. } if frame.direction == Direction::Rx => {
            peer.pending.extend(frame.raw)
        }
        AppEvent::Error { error, .. } => panic!("{error:?}"),
        _ => {}
    }
}
#[test]
#[ignore = "Manual COM10-only fixture, JANUS_TEST_PAIR=COM9:COM10, run alone"]
fn ghrpc_peer() {
    let mut service = AppService::new();
    let rx = service.subscribe(EventFilter::all());
    let device = service.connect(port("COM10")).unwrap();
    let mut peer = Peer::default();
    let until = Instant::now() + Duration::from_secs(180);
    while Instant::now() < until {
        service.pump();
        for e in rx.try_iter() {
            observe(&mut peer, e);
        }
        while let Some(request) = peer.next() {
            let reply = peer.reply(&request, false);
            eprintln!("COM10 RX {request:02X?} TX {reply:02X?}");
            if !reply.is_empty() {
                service.send(device, &reply).unwrap();
            }
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    service.disconnect(device).unwrap();
}
#[test]
fn independent_version() {
    let request = packet(VERSION, None, &[0x59, 1]);
    assert_eq!(&request[..5], &[170, 17, 19, 158, 15]);
    assert_eq!(
        Peer::default().reply(&request, false),
        packet(VERSION, None, b"\x5d\x03V01")
    );
}
#[test]
#[ignore = "Real virtual serial pair only, JANUS_TEST_PAIR=COM9:COM10, run alone"]
fn ghrpc_pair() {
    use GhRpcCommand::*;
    let mut server = AppService::new();
    let rx = server.subscribe(EventFilter::all());
    let com10 = server.connect(port("COM10")).unwrap();
    let mut app = AppService::new();
    let com9 = app.connect(port("COM9")).unwrap();
    let binding = app
        .bind_protocol(app.stream_binding(com9).unwrap(), "gh-rpc", 1, None)
        .unwrap();
    let mut peer = Peer::default();
    let mut counter = 0u8;
    let write = RegWrite {
        regs: vec![(0x1234, 0xabcd)],
    };
    let mut cases = vec![
        (
            Version { kind: 1 },
            VERSION,
            false,
            vec![0x59, 1],
            TypedPhase::Matched,
            Some(b"V01".to_vec()),
        ),
        (
            write.clone(),
            WRITE,
            true,
            vec![0x65, 2, 52, 18, 205, 171],
            TypedPhase::Rejected,
            None,
        ),
        (
            write,
            WRITE,
            true,
            vec![0x65, 2, 52, 18, 205, 171],
            TypedPhase::Matched,
            None,
        ),
        (
            RegRead {
                addr: 0x1234,
                count: 1,
            },
            READ,
            false,
            vec![0x21, 52, 18, 0x6a, 1, 0, 0, 0],
            TypedPhase::Matched,
            Some(vec![205, 171]),
        ),
        (
            LinkStatus { kind: 0 },
            "get_chip_link_status",
            false,
            vec![89, 0],
            TypedPhase::Matched,
            Some(vec![1]),
        ),
        (
            ChipCtrl { ctrl: 0xc2 },
            "GH3X_ChipCtrl",
            true,
            vec![89, 0xc2],
            TypedPhase::Matched,
            None,
        ),
        (
            WorkMode { mode: 1 },
            "GHSetWorkModeCmd",
            true,
            vec![89, 1],
            TypedPhase::Matched,
            None,
        ),
        (
            BitWrite {
                addr: 0x1234,
                msb: 3,
                lsb: 0,
                value: 5,
            },
            "GH3X_RegBitFieldWriteCmd",
            true,
            vec![33, 52, 18, 25, 0, 25, 3, 97, 5, 0],
            TypedPhase::Matched,
            None,
        ),
        (
            Switch { mask: 2, on: true },
            "GH3X_SwFunctionCmd",
            true,
            vec![41, 2, 0, 0, 0, 89, 0],
            TypedPhase::Matched,
            None,
        ),
        (
            Switch { mask: 2, on: false },
            "GH3X_SwFunctionCmd",
            true,
            vec![41, 2, 0, 0, 0, 89, 1],
            TypedPhase::Matched,
            None,
        ),
        (
            LowPower { mask: 2, ctrl: 0 },
            "gh_low_power_cmd",
            false,
            vec![41, 2, 0, 0, 0, 89, 0],
            TypedPhase::SentWithoutReply,
            None,
        ),
        (
            FactorySet { mode: 1 },
            "F_SetMode",
            true,
            vec![89, 1],
            TypedPhase::Matched,
            None,
        ),
        (
            FactoryGet { mode: 1 },
            "F_GetMode",
            false,
            vec![89, 1],
            TypedPhase::Matched,
            Some(vec![3, 0]),
        ),
    ];
    let one = RegList {
        regs: vec![(0x1234, 1)],
    };
    assert!(app.prepare_gh_rpc(binding, &one).is_err());
    assert!(app.prepare_gh_rpc(binding, &DownloadEnd).is_err());
    cases.push((
        DownloadBegin,
        "download_config",
        true,
        vec![89, 0],
        TypedPhase::Matched,
        None,
    ));
    for batch in 0..6u16 {
        let regs: Vec<_> = (0..50u16)
            .map(|i| {
                let index = batch * 50 + i;
                (0x1234 + index, 0x5678 + index)
            })
            .collect();
        let mut params = vec![0x65, 100];
        for (addr, value) in &regs {
            params.extend(addr.to_le_bytes());
            params.extend(value.to_le_bytes());
        }
        cases.push((
            RegList { regs },
            "GH3X_RegsListWriteCmd",
            true,
            params,
            TypedPhase::Matched,
            None,
        ));
    }
    cases.push((
        DownloadEnd,
        "download_config",
        true,
        vec![89, 1],
        TypedPhase::Matched,
        None,
    ));
    cases.push((
        RegRead {
            addr: 0x1234,
            count: 1,
        },
        READ,
        false,
        vec![0x21, 52, 18, 0x6a, 1, 0, 0, 0],
        TypedPhase::Matched,
        Some(vec![0x78, 0x56]),
    ));
    let mut acknowledged = None;
    let total = cases.len();
    for (cmd, key, is_send, params, goal, expected) in cases {
        counter += u8::from(is_send);
        assert_eq!(app.gh_rpc_config_count(binding), acknowledged);
        match cmd {
            DownloadBegin => {
                acknowledged = Some(0);
            }
            RegList { ref regs } => {
                let count = acknowledged.unwrap();
                if count == 0 {
                    assert!(app.prepare_gh_rpc(binding, &DownloadEnd).is_err());
                    assert!(app.prepare_gh_rpc(binding, &DownloadBegin).is_err());
                    assert!(app.prepare_gh_rpc(binding, &Version { kind: 1 }).is_err());
                    assert!(app.send(com9, b"not sent").is_err());
                    assert!(
                        app.prepare_gh_rpc(
                            binding,
                            &RegList {
                                regs: vec![(1, 2); 51]
                            }
                        )
                        .is_err()
                    );
                }
                acknowledged = Some(count + regs.len());
            }
            DownloadEnd => {
                assert_eq!(acknowledged, Some(300));
                assert!(app.prepare_gh_rpc(binding, &one).is_err());
                assert_eq!(peer.reg, 0xabcd);
                acknowledged = None;
            }
            _ => {}
        }
        let preview = app.prepare_gh_rpc(binding, &cmd).unwrap();
        let request = packet(key, is_send.then_some(counter), &params);
        assert_eq!(preview.bytes(), request);
        let id = app.submit_typed(preview).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            server.pump();
            app.pump();
            for e in rx.try_iter() {
                observe(&mut peer, e);
            }
            if let Some(bytes) = peer.next() {
                assert_eq!(bytes, request);
                break;
            }
            assert!(Instant::now() < until, "COM10 did not see {key}");
            std::thread::sleep(Duration::from_millis(3));
        }
        let reply = peer.reply(&request, goal == TypedPhase::Rejected);
        eprintln!("COM10 {key} RX {request:02X?} TX {reply:02X?}");
        if key == WRITE {
            let bad = [
                packet(WRITE, None, &[25, 0, 25, counter, 89, 0]),
                secure(WRITE, 2, counter + 1),
                secure("F_SetMode", 2, counter),
            ]
            .concat();
            let old = app.devices_stats(com9).unwrap().0;
            server.send(com10, &bad).unwrap();
            loop {
                app.pump();
                server.pump();
                if app.devices_stats(com9).unwrap().0 - old >= bad.len() as u64 {
                    break;
                }
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(3));
            }
            assert_eq!(
                app.typed_status(binding).unwrap().phase,
                TypedPhase::Transmitted
            );
        }
        if !reply.is_empty() {
            server.send(com10, &reply[..2]).unwrap();
            std::thread::sleep(Duration::from_millis(10));
            server.send(com10, &reply[2..]).unwrap();
        }
        loop {
            app.pump();
            server.pump();
            let status = app.typed_status(binding).unwrap();
            assert_eq!(status.request_id, id);
            if status.phase == goal {
                if let Some(value) = expected {
                    assert_eq!(status.value, Some(value));
                }
                break;
            }
            assert!(Instant::now() < until, "{key}: {status:?}");
            std::thread::sleep(Duration::from_millis(3));
        }
        if key == WRITE && goal == TypedPhase::Rejected {
            assert_eq!(peer.reg, 0);
        }
        assert_eq!(app.gh_rpc_config_count(binding), acknowledged);
        std::thread::sleep(Duration::from_millis(120));
    }
    assert_eq!(peer.seen, total);
    assert!(peer.pending.is_empty());
    app.disconnect(com9).unwrap();
    server.disconnect(com10).unwrap();
}
