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
fn peer(ready: std::sync::mpsc::Sender<()>, interactive: bool) {
    let mut server = AppService::new();
    let rx = server.subscribe(EventFilter::all());
    let device = server.connect(port("COM10")).unwrap();
    ready.send(()).unwrap();
    let mut pending = Vec::new();
    let mut count = 0;
    let mut running = None;
    let mut reject_once = !interactive;
    let mut bank = std::collections::BTreeMap::new();
    let until = Instant::now() + Duration::from_secs(if interactive { 180 } else { 12 });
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
            let reply = if request[2] == 0x0c {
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
            server.send(device, &reply[..2]).unwrap();
            std::thread::sleep(Duration::from_millis(10));
            server.send(device, &reply[2..]).unwrap();
            count += 1;
        }
        if !interactive && count == CASES.len() + 5 {
            break;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    std::thread::sleep(Duration::from_millis(100));
    server.disconnect(device).unwrap();
    assert!(pending.is_empty());
    if !interactive {
        assert_eq!(count, CASES.len() + 5);
        assert_eq!(running, None);
        assert!(!reject_once);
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
                break;
            }
            assert!(Instant::now() < until, "{cmd:?}: {status:?}");
            std::thread::sleep(Duration::from_millis(3));
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    app.disconnect(device).unwrap();
    worker.join().unwrap();
}
