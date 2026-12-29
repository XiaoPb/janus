//! Hardware-mode Windows virtual UART acceptance; no application codec on COM10.
//! Run alone with JANUS_TEST_PAIR=COM9:COM10, --ignored --exact gh3220_pair.
//! For interactive Janus on COM9, run only --ignored --exact gh3220_peer.
use janus_services::{
    AppEvent, AppService, ConnectParams, Direction, EventFilter, Gh3220Command, TypedPhase,
};
use std::time::{Duration, Instant};

struct Query {
    id: &'static str,
    op: u8,
    kind: Option<u8>,
    reply: &'static [u8],
    value: &'static [u8],
}
const CASES: [Query; 4] = [
    Query {
        id: "gh3220.version",
        op: 0x19,
        kind: Some(1),
        reply: b"\x01\x03V01",
        value: b"V01",
    },
    Query {
        id: "gh3220.max_len",
        op: 0xa0,
        kind: None,
        reply: &[233],
        value: &[233],
    },
    Query {
        id: "gh3220.opened_func",
        op: 0x25,
        kind: None,
        reply: &[1, 0, 0, 0, 3],
        value: &[1, 0, 0, 0, 3],
    },
    Query {
        id: "gh3220.debug_status",
        op: 0xa2,
        kind: Some(1),
        reply: &[1, 2, 7, 9, 0, 0],
        value: &[7, 9],
    },
];
// Independent bitwise implementation of the pinned gh-uprotocol frame/CRC contract.
fn wire(op: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0xaa, 0x11, op, u8::try_from(payload.len()).unwrap()];
    bytes.extend(payload);
    let mut crc = 0xffu8;
    for byte in &bytes {
        crc ^= byte;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 128 != 0 { 7 } else { 0 };
        }
    }
    bytes.push(crc);
    bytes
}
impl Query {
    fn request(&self) -> Vec<u8> {
        wire(self.op, &[self.kind.unwrap_or_default()])
    }
}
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
// Independent legacy examples, not the production encoder. Peer accepts these
// precise fixtures only; they do not assert support by any particular firmware.
struct Vector {
    cmd: Gh3220Command,
    op: u8,
    tx: &'static [u8],
    rx: &'static [u8],
}
fn extra() -> Vec<Vector> {
    use Gh3220Command::*;
    vec![
        Vector {
            cmd: LoadRegList {
                regs: vec![(0x1234, 0x5678), (0x9abc, 0xfedc)],
            },
            op: 0xa1,
            tx: &[18, 52, 86, 120, 154, 188, 254, 220],
            rx: &[0],
        },
        Vector {
            cmd: RegRead {
                addr: 0x1234,
                count: 1,
            },
            op: 3,
            tx: &[0, 1, 18, 52],
            rx: &[0, 1, 18, 52, 86, 120],
        },
        Vector {
            cmd: WorkMode {
                mode: 1,
                mask: 0x42,
            },
            op: 0x10,
            tx: &[1, 66, 0, 0, 0],
            rx: &[0],
        },
        Vector {
            cmd: SwitchSlotFunc {
                slot: 1,
                extra: 0,
                mask: 2,
                on: true,
            },
            op: 0x1c,
            tx: &[1, 0, 2, 0, 0, 0, 0],
            rx: &[0],
        },
        Vector {
            cmd: FifoThr { thr: 0x0123 },
            op: 0x12,
            tx: &[1, 35],
            rx: &[0],
        },
        Vector {
            cmd: ReportEvent { mask: 1 },
            op: 0x13,
            tx: &[0, 1],
            rx: &[0],
        },
        Vector {
            cmd: ChipCtrl { ctrl: 0xc2 },
            op: 0x17,
            tx: &[0xc2],
            rx: &[0],
        },
        Vector {
            cmd: PackageTest { data: vec![12, 45] },
            op: 5,
            tx: &[2, 12, 45],
            rx: &[2, 12], // gh_uprotocol.c:1041 returns the first length bytes, including LEN.
        },
        Vector {
            cmd: EcgCascade { op: 1, value: 1 },
            op: 0x26,
            tx: &[1, 1],
            rx: &[],
        },
        Vector {
            cmd: EcgCascade { op: 2, value: 0 },
            op: 0x26,
            tx: &[2, 0],
            rx: &[],
        },
        Vector {
            cmd: EcgCascade { op: 3, value: 0 },
            op: 0x26,
            tx: &[3, 0],
            rx: &[],
        },
        Vector {
            cmd: EcgCascade { op: 1, value: 0 },
            op: 0x26,
            tx: &[1, 0],
            rx: &[],
        },
        Vector {
            cmd: MptEnter,
            op: 0x10,
            tx: &[7],
            rx: &[0],
        },
        Vector {
            cmd: MptStart { item: 3 },
            op: 0x80,
            tx: &[3],
            rx: &[0],
        },
        Vector {
            cmd: MptStatus,
            op: 0x83,
            tx: &[0],
            rx: &[3, 1],
        },
        Vector {
            cmd: MptResult,
            op: 0x81,
            tx: &[0],
            rx: &[
                3, 24, 1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8, 0, 9, 0, 10, 0, 11, 0, 12, 0,
                13, 0, 14, 0, 15, 0, 16, 0, 17, 0, 18, 0, 19, 0, 20, 0, 21, 0, 22, 0, 23, 0, 24, 0,
            ],
        },
        Vector {
            cmd: MptStop,
            op: 0x82,
            tx: &[0],
            rx: &[0],
        },
        Vector {
            cmd: MptExit,
            op: 0x10,
            tx: &[3],
            rx: &[0],
        },
    ]
}
fn peer(ready: std::sync::mpsc::Sender<()>, interactive: bool) {
    let mut server = AppService::new();
    let rx = server.subscribe(EventFilter::all());
    let device = server.connect(port("COM10")).unwrap();
    ready.send(()).unwrap();
    let mut pending = Vec::new();
    let mut count = 0;
    let mut factory = false;
    let mut item = None;
    let mut running: Option<u32> = None;
    let mut reject_once = !interactive;
    let mut bank = std::collections::BTreeMap::new();
    let until = Instant::now() + Duration::from_secs(if interactive { 180 } else { 45 });
    while Instant::now() < until {
        server.pump();
        for event in rx.try_iter() {
            match event {
                AppEvent::FrameReceived { device_id, frame }
                    if device_id == device && frame.direction == Direction::Rx =>
                {
                    pending.extend(frame.raw)
                }
                AppEvent::Error { error, .. } => panic!("{error:?}"),
                _ => {}
            }
        }
        while pending.len() >= 4 {
            let len = usize::from(pending[3]) + 5;
            if pending.len() < len {
                break;
            }
            let request: Vec<_> = pending.drain(..len).collect();
            let payload = &request[4..len - 1];
            assert_eq!(request, wire(request[2], payload));
            let reply = if request == wire(0x25, &[0]) && (interactive || count >= CASES.len()) {
                let mut status = [0; 5];
                status[1..].copy_from_slice(&running.unwrap_or_default().to_be_bytes());
                wire(0x25, &status)
            } else if request[2] == 0x0c {
                // Pinned Request::start_ctrl: 0=start, 1=stop, mode, slots, LE function bits.
                let [op, 0, slots, a, b, c, d] = payload else {
                    panic!("bad sampling request")
                };
                let mask = u32::from_le_bytes([*a, *b, *c, *d]);
                assert_ne!(mask, 0);
                let status = match *op {
                    0 if reject_once => {
                        reject_once = false;
                        1
                    }
                    0 if running.is_none() => {
                        running = Some(mask);
                        0
                    }
                    1 if running == Some(mask) && *slots == 0 => {
                        running = None;
                        0
                    }
                    _ => 1,
                };
                wire(0x0c, &[status])
            } else if request[2] == 3 {
                if !interactive {
                    assert!(count >= CASES.len());
                }
                // Legacy gh-uprotocol/src/cmd.rs: op, count, BE address and 16-bit words.
                match payload {
                    [1, 1, h, l, a, b] => {
                        bank.insert((*h, *l), [*a, *b]);
                        request.clone() // Wire-identical write echo is not a receipt.
                    }
                    [0, 1, h, l] => {
                        let [a, b] = bank.get(&(*h, *l)).copied().unwrap_or_default();
                        if !interactive {
                            server
                                .send(device, &wire(3, &[0, 1, *h, *l ^ 1, 0xde, 0xad]))
                                .unwrap();
                            std::thread::sleep(Duration::from_millis(60));
                        }
                        wire(3, &[0, 1, *h, *l, a, b])
                    }
                    _ => panic!("unexpected register request {request:02X?}"),
                }
            } else if let Some(vector) = extra()
                .into_iter()
                .find(|v| v.op == request[2] && v.tx == payload)
            {
                match (vector.op, payload) {
                    (0xa1, pairs) => {
                        for pair in pairs.as_chunks::<4>().0 {
                            bank.insert((pair[0], pair[1]), [pair[2], pair[3]]);
                        }
                    }
                    (0x10, [7]) => {
                        assert!(!factory && running.is_none());
                        factory = true;
                    }
                    (0x10, [3]) => {
                        assert!(factory && item.is_none());
                        factory = false;
                    }
                    (0x80, [v]) => {
                        assert!(factory && item.is_none());
                        item = Some(*v);
                    }
                    (0x81 | 0x83, _) => {
                        assert!(factory);
                        assert_eq!(item, Some(3));
                    }
                    (0x82, _) => {
                        assert!(factory);
                        assert_eq!(item.take(), Some(3));
                    }
                    _ => {}
                }
                if vector.op == 0x26 {
                    Vec::new()
                } else {
                    wire(vector.op, vector.rx)
                }
            } else {
                let case = CASES
                    .iter()
                    .find(|q| q.request() == request)
                    .unwrap_or_else(|| panic!("unexpected UART bytes {request:02X?}"));
                if !interactive {
                    assert_eq!(case.id, CASES[count].id);
                }
                wire(case.op, case.reply)
            };
            eprintln!("COM10 RX {request:02X?}, reply {reply:02X?}");
            if !reply.is_empty() {
                server.send(device, &reply[..2]).unwrap();
                std::thread::sleep(Duration::from_millis(10));
                server.send(device, &reply[2..]).unwrap();
            }
            count += 1;
        }
        if !interactive && count == CASES.len() + 6 + extra().len() {
            break;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    std::thread::sleep(Duration::from_millis(100));
    server.disconnect(device).unwrap();
    assert!(pending.is_empty());
    if !interactive {
        assert_eq!(count, CASES.len() + 6 + extra().len());
        assert_eq!(running, None);
        assert!(!reject_once);
        assert!(!factory);
    }
}
#[test]
fn sdk_vector() {
    assert_eq!(CASES[0].request(), [0xaa, 0x11, 0x19, 1, 1, 0xec]);
}
#[test]
#[ignore = "Interactive COM10 peer only; requires exclusive access and JANUS_TEST_PAIR=COM9:COM10"]
fn gh3220_peer() {
    let (tx, _rx) = std::sync::mpsc::channel();
    peer(tx, true)
}
#[test]
#[ignore = "requires exclusive JANUS_TEST_PAIR=COM9:COM10; run alone"]
fn gh3220_pair() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = AppService::new();
    let device = app.connect(port("COM9")).unwrap();
    let worker = std::thread::spawn(move || peer(tx, false));
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let binding = app
        .bind_protocol(app.stream_binding(device).unwrap(), "gh-uprotocol", 1, None)
        .unwrap();
    for q in CASES {
        let preview = app.prepare_typed(binding, q.id, q.kind).unwrap();
        assert_eq!(preview.bytes(), q.request());
        let request = app.submit_typed(preview).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            app.pump();
            let status = app.typed_status(binding).unwrap();
            assert_eq!(request, status.request_id);
            if status.phase == TypedPhase::Matched {
                assert_eq!(status.value.as_deref(), Some(q.value));
                break;
            }
            assert!(Instant::now() < until, "{} {:?}", q.id, status.phase);
            std::thread::sleep(Duration::from_millis(3));
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    // First verify the peer on this same live connection through the preceding queries.
    let rx = app.subscribe(EventFilter::all());
    for (cmd, expected, goal) in [
        (
            Gh3220Command::RegWrite {
                addr: 0x1234,
                values: vec![0xabcd],
            },
            wire(3, &[1, 1, 0x12, 0x34, 0xab, 0xcd]),
            TypedPhase::SentWithoutReply,
        ),
        (
            Gh3220Command::RegRead {
                addr: 0x1234,
                count: 1,
            },
            wire(3, &[0, 1, 0x12, 0x34]),
            TypedPhase::Matched,
        ),
    ] {
        let preview = app.prepare_gh3220(binding, &cmd).unwrap();
        assert_eq!(preview.bytes(), expected);
        let request = app.submit_typed(preview).unwrap();
        let write = goal == TypedPhase::SentWithoutReply;
        let expected_rx = if write {
            expected
        } else {
            [
                wire(3, &[0, 1, 0x12, 0x35, 0xde, 0xad]),
                wire(3, &[0, 1, 0x12, 0x34, 0xab, 0xcd]),
            ]
            .concat()
        };
        let mut actual = Vec::new();
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            app.pump();
            for event in rx.try_iter() {
                if let AppEvent::FrameReceived { device_id, frame } = event
                    && device_id == device
                    && frame.direction == Direction::Rx
                {
                    actual.extend(frame.raw);
                }
            }
            let status = app.typed_status(binding).unwrap();
            assert_eq!(request, status.request_id);
            if status.phase == TypedPhase::Matched {
                assert!(!write);
                assert_eq!(status.value, Some(vec![0xab, 0xcd]));
            }
            if status.phase == goal && actual.len() >= expected_rx.len() {
                assert_eq!(actual, expected_rx);
                if write {
                    assert!(status.value.is_none());
                }
                break;
            }
            assert!(Instant::now() < until, "{cmd:?}: {status:?}, {actual:02X?}");
            std::thread::sleep(Duration::from_millis(3));
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    for (op, code, goal) in [
        (0, 1, TypedPhase::Rejected),
        (0, 0, TypedPhase::Matched),
        (1, 0, TypedPhase::Matched),
    ] {
        let cmd = if op == 0 {
            Gh3220Command::Start {
                slot_en: 0,
                mask: 2,
            }
        } else {
            Gh3220Command::Stop { mask: 2 }
        };
        let preview = app.prepare_gh3220(binding, &cmd).unwrap();
        assert_eq!(preview.bytes(), wire(0x0c, &[op, 0, 0, 2, 0, 0, 0]));
        let request = app.submit_typed(preview).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            app.pump();
            let status = app.typed_status(binding).unwrap();
            assert_eq!(request, status.request_id);
            if status.phase == goal {
                assert_eq!(status.value, Some(vec![code]));
                assert_eq!(
                    app.gh3220_started_mask(binding),
                    (op == 0 && code == 0).then_some(2)
                );
                break;
            }
            assert!(Instant::now() < until, "{cmd:?}: {status:?}");
            std::thread::sleep(Duration::from_millis(3));
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    assert!(!app.gh3220_factory_active(binding));
    assert!(
        app.prepare_gh3220(binding, &Gh3220Command::MptStatus)
            .is_err()
    );
    let idle = app
        .prepare_typed(binding, "gh3220.opened_func", None)
        .unwrap();
    app.submit_typed(idle).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !app.gh3220_idle_confirmed(binding) {
        assert!(Instant::now() < deadline);
        app.pump();
        std::thread::sleep(Duration::from_millis(3));
    }
    std::thread::sleep(Duration::from_millis(120));
    for v in extra() {
        let preview = app.prepare_gh3220(binding, &v.cmd).unwrap();
        assert_eq!(preview.bytes(), wire(v.op, v.tx));
        let request = app.submit_typed(preview).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            app.pump();
            let status = app.typed_status(binding).unwrap();
            assert_eq!(request, status.request_id);
            if v.op == 0x26 && status.phase == TypedPhase::SentWithoutReply {
                break;
            }
            if status.phase == TypedPhase::Matched {
                assert_ne!(v.op, 0x26);
                assert_eq!(
                    status.value.as_deref(),
                    Some(if v.op == 3 { &v.rx[4..] } else { v.rx })
                );
                break;
            }
            assert!(Instant::now() < until, "{:?}: {status:?}", v.cmd);
            std::thread::sleep(Duration::from_millis(3));
        }
        match v.cmd {
            Gh3220Command::MptEnter => {
                assert!(app.gh3220_factory_active(binding));
                assert!(
                    app.prepare_gh3220(binding, &Gh3220Command::MptStart { item: 3 })
                        .is_err()
                );
                std::thread::sleep(Duration::from_millis(325));
                assert!(
                    app.prepare_gh3220(
                        binding,
                        &Gh3220Command::RegRead {
                            addr: 0x1234,
                            count: 1
                        }
                    )
                    .is_err()
                );
            }
            Gh3220Command::MptExit => {
                assert!(!app.gh3220_factory_active(binding));
                let read = Gh3220Command::RegRead {
                    addr: 0x1234,
                    count: 1,
                };
                assert!(app.prepare_gh3220(binding, &read).is_err());
                std::thread::sleep(Duration::from_millis(225));
                assert!(
                    app.prepare_gh3220(binding, &Gh3220Command::MptStatus)
                        .is_err()
                );
                assert!(app.prepare_gh3220(binding, &read).is_ok());
            }
            _ => std::thread::sleep(Duration::from_millis(120)),
        }
    }
    app.disconnect(device).unwrap();
    worker.join().unwrap();
}
