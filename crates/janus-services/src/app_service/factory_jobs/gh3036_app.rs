//! Local TCP fixture with explicit synthetic register and TEST1 observations.
//! No physical device, calibration or firmware binary is involved.
use crate::{
    AppService,
    factory::{
        profile::{Chip, Profile},
        registers,
    },
    factory_mpt::{Fault, Recovery},
    factory_rpc::Phase,
};
use janus_protocols::rpc::RpcDecoder;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};
const PLAN:&[u8]=br#"
project: GH3036-lab
version: "1"
chip: gh3036
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
  base_noise: {mode: 4, enabled: true, channels: 1, unit: uV, compute: {skip_number: 0, min_number: 4, timeout_ms: 750, gain_k: 100.0}, global_threshold: {value: 200}}
"#;
pub(super) fn packet(body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![170, 17, body.len() as u8];
    bytes.extend(body);
    bytes.push(body.iter().copied().fold(0, u8::wrapping_add));
    bytes
}
pub(super) fn sample(n: u8) -> Vec<u8> {
    packet(&[
        0x9a,
        b'G',
        0x5d,
        19,
        198,
        7,
        2,
        192 + 2 * n,
        154,
        12,
        2,
        208 + 2 * n,
        15,
        2,
        130,
        132,
        128,
        1,
        0,
        n * 20,
        0,
        2 * n,
        12,
    ])
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    Normal,
    Single,
    Gap,
    Disconnect,
    Cancel,
    NotReady,
    WrongChip,
}
fn peer(mut stream: TcpStream, case: Case) -> TcpStream {
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let mut decoder = RpcDecoder::default();
    let mut invoke = 0;
    let mut restored = 0;
    let mut triggered = 0;
    let mut selection = 0;
    let mut switches = vec![];
    let mut download = vec![];
    for _ in 0..64 {
        let mut header = [0; 3];
        stream.read_exact(&mut header).unwrap();
        let mut bytes = header.to_vec();
        bytes.resize(header[2] as usize + 4, 0);
        stream.read_exact(&mut bytes[3..]).unwrap();
        let f = decoder.feed(&bytes).pop().unwrap().unwrap();
        let k = std::str::from_utf8(&f.key).unwrap();
        let mut response = vec![0x9e, f.key.len() as u8];
        response.extend(&f.key);
        let mut start = false;
        let mut exit = false;
        match k {
            "get_chip_link_status" => response.extend([0x5e, 1, u8::from(case == Case::WrongChip)]),
            "GH3X_RegsReadCmd" => {
                assert_ne!(case, Case::Single);
                let addr = u16::from_le_bytes([f.params[1], f.params[2]]);
                let words: Vec<u16> = match addr {
                    0x20 => vec![0x2919],
                    0x580 => vec![0x4002],
                    0x584 => vec![0x0004],
                    0x58a => vec![0],
                    0x5a6 => vec![u16::from(case != Case::NotReady)],
                    0x59e => vec![1 + selection, 2, 3, 4],
                    _ => panic!("unexpected read {addr:x}"),
                };
                assert_eq!(f.params[4] as usize, words.len());
                response.extend([0x65, words.len() as u8]);
                response.extend(words.into_iter().flat_map(u16::to_le_bytes));
            }
            _ => {
                invoke += 1;
                assert_eq!(f.invoke, Some(invoke));
                response.extend([25, 2, 25, invoke]);
                match k {
                    "GHSetWorkModeCmd" => {
                        exit = f.params == [89, 0];
                        if !exit {
                            assert_eq!(f.params, [89, 2]);
                        }
                    }
                    "GH3X_SwFunctionCmd" => {
                        switches.push(f.params.clone());
                        start = f.params == [41, 64, 0, 0, 0, 89, 0];
                    }
                    "GH3X_RegsWriteCmd" => {
                        assert_ne!(case, Case::WrongChip);
                        assert_ne!(case, Case::Single);
                        let p = &f.params;
                        match (
                            u16::from_le_bytes([p[2], p[3]]),
                            u16::from_le_bytes([p[4], p[5]]),
                        ) {
                            (0x20, 0x2919) => {}
                            (0x580, v) => {
                                assert_eq!(v, 0x4002 + 4 * restored);
                                selection = restored
                            }
                            (0x584, 5) => {}
                            (0x584, 4) => restored += 1,
                            (0x58a, 1) => triggered += 1,
                            x => panic!("unexpected register write {x:?}"),
                        }
                    }
                    "download_config" | "GH3X_RegsListWriteCmd" => download.push(k.to_owned()),
                    _ => panic!("unexpected command {k}"),
                }
            }
        }
        let mut reply = packet(&response);
        if start {
            let mut body = sample(5);
            body.append(&mut reply);
            reply = body;
            for i in [0, 1, 2, 3] {
                if !(case == Case::Gap && i == 2 || matches!(case, Case::Cancel | Case::Disconnect))
                {
                    reply.extend(sample(i))
                }
            }
        }
        stream.write_all(&reply).unwrap();
        if start && case == Case::Disconnect {
            stream.shutdown(std::net::Shutdown::Both).unwrap();
            return stream;
        }
        if exit {
            assert_eq!(triggered, restored);
            assert_eq!(
                restored,
                match case {
                    Case::NotReady => 1,
                    Case::WrongChip | Case::Single => 0,
                    _ => 4,
                }
            );
            let stop = vec![41, 0, 0, 0, 0, 89, 1];
            if matches!(case, Case::WrongChip | Case::NotReady) {
                assert_eq!(switches, [stop.clone(), stop]);
                assert!(download.is_empty())
            } else {
                assert_eq!(
                    download,
                    [
                        "download_config",
                        "GH3X_RegsListWriteCmd",
                        "download_config"
                    ]
                );
                assert_eq!(
                    switches,
                    [
                        stop.clone(),
                        vec![41, 64, 0, 0, 0, 89, 0],
                        vec![41, 64, 0, 0, 0, 89, 1],
                        stop
                    ]
                );
            }
            return stream;
        }
    }
    panic!("missing mode exit");
}
fn check(case: Case) {
    let dir = std::env::temp_dir().join(format!("janus-test1-{}-{case:?}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("base_noise.config");
    std::fs::write(&file, "[Register_List]\n{0020,0001}\n").unwrap();
    let tables = registers::load(&Profile::parse(PLAN, Chip::Gh3036).unwrap(), &dir).unwrap();
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut app = AppService::new();
    let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (socket, _) = listener.accept().unwrap();
    let b = app
        .bind_protocol(app.stream_binding(id).unwrap(), "gh-rpc", 1, None)
        .unwrap();
    let owner = if case == Case::Single {
        app.start_factory_rpc_sample(b, PLAN, &tables, tables[0].item)
    } else {
        app.reserve_factory(b, PLAN, Some(&tables), super::Mode::SyntheticIdentity)
    }
    .unwrap();
    assert!(app.send(id, b"outside").is_err());
    let worker = thread::spawn(move || peer(socket, case));
    let until = Instant::now() + Duration::from_secs(16);
    let mut cancelled = false;
    loop {
        app.pump();
        let run = app.factory_rpc_run(&owner).unwrap();
        if run.phase() == Phase::Finished {
            break;
        }
        assert!(Instant::now() < until, "{:?}", run.phase());
        if case == Case::Cancel && run.phase() == Phase::Collect && !cancelled {
            assert!(app.cancel_factory(&owner));
            cancelled = true;
        }
        thread::sleep(Duration::from_millis(3));
    }
    let run = app.factory_rpc_run(&owner).unwrap();
    if case == Case::Disconnect {
        worker.join().unwrap();
        assert_eq!(run.recovery(), Recovery::Unknown);
        assert_eq!(run.fault(), Some(Fault::Disconnected));
        assert!(run.app_measurements().is_empty());
        assert!(run.engineering_report().is_some());
        return;
    }
    assert_eq!(
        run.recovery(),
        Recovery::Confirmed,
        "{:?}",
        run.engineering_report()
            .map(|x| String::from_utf8_lossy(&x).into_owned())
    );
    let mut socket = worker.join().unwrap();
    assert_eq!(
        run.fault(),
        match case {
            Case::WrongChip => Some(Fault::Initialization),
            Case::NotReady | Case::Gap => Some(Fault::IdleTimeout),
            Case::Disconnect => unreachable!(),
            Case::Cancel => Some(Fault::Cancelled),
            Case::Normal | Case::Single => None,
        }
    );
    if case == Case::Single {
        assert_eq!(run.rows().len(), 1);
        let steps = run.planned_steps();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].item, tables[0].item);
        let json: serde_json::Value =
            serde_json::from_slice(&run.engineering_report().unwrap()).unwrap();
        assert_eq!(json["source"], "engineering_rpc_sample");
        assert_eq!(run.app_measurements()[0].analysis.frames, 4);
    } else if case == Case::Normal {
        assert_eq!(run.rows()[1].words.len(), 16);
        assert_eq!(run.app_measurements()[0].analysis.frames, 4);
        assert_eq!(run.app_measurements()[0].analysis.gaps, 0);
        assert_eq!(run.rows()[2].channels.len(), 1);
        assert!(run.rows()[2].channels[0].passed);
    } else {
        assert!(run.app_measurements().is_empty());
    }
    let report = run.engineering_report().unwrap();
    assert_eq!(
        crate::FactoryTask::engineering_csv(&report).is_some(),
        case != Case::Single,
        "{case:?}"
    );
    // Exercise the public send entry point after the exact run releases its lease.
    // The fixture is a local TCP peer, never a real device.
    let marker = b"released-lease";
    app.send(id, marker).unwrap();
    let mut received = [0; 14];
    socket.read_exact(&mut received).unwrap();
    assert_eq!(&received, marker);
}
#[test]
fn app_normal() {
    check(Case::Normal)
}
#[test]
fn app_gap() {
    check(Case::Gap)
}
#[test]
fn app_disconnect_after_start_ack() {
    check(Case::Disconnect);
}
#[test]
fn app_cancel() {
    check(Case::Cancel)
}
#[test]
fn app_not_ready() {
    check(Case::NotReady)
}
#[test]
fn app_wrong_chip() {
    check(Case::WrongChip)
}

#[test]
fn app_single_no_identity_writes() {
    check(Case::Single)
}
