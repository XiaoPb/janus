//! Opt-in local loopback to the separately built native SDK probe. No serial access.
use janus_services::{AppService, Gh3220Command::*, TypedPhase};
use std::{
    io::{Read, Write},
    net::TcpListener,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires JANUS_GH3220_PROBE from the independent simulator"]
fn native_link_load_readback() {
    for scenario in [
        "normal",
        "confirm-fail",
        "load-fail",
        "sleep-fail",
        "sampling",
    ] {
        let mut child = Command::new(std::env::var_os("JANUS_GH3220_PROBE").unwrap())
            .args(["--stdio", scenario])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut app = AppService::new();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let b = app
            .bind_protocol(app.stream_binding(id).unwrap(), "gh-uprotocol", 1, None)
            .unwrap();
        let mut tx = child.stdin.take().unwrap();
        let mut rx = child.stdout.take().unwrap();
        let worker = thread::spawn(move || {
            let sequence: &[u8] = match scenario {
                "sampling" => &[0x25],
                "confirm-fail" => &[0x25, 0x1a],
                _ => &[0x25, 0x1a, 0x25, 0xa1, 3],
            };
            let frame = |s: &mut dyn Read| {
                let mut v = vec![0; 4];
                s.read_exact(&mut v).unwrap();
                v.resize(v[3] as usize + 5, 0);
                s.read_exact(&mut v[4..]).unwrap();
                v
            };
            for &op in sequence {
                let wire = frame(&mut peer);
                assert_eq!(wire[2], op);
                let payload = &wire[4..wire.len() - 1];
                match op {
                    0x1a => assert_eq!(payload, [255]),
                    0xa1 => assert_eq!(payload, [2, 52, 171, 205]),
                    3 => assert_eq!(payload, [0, 1, 2, 52]),
                    _ => assert_eq!(payload, [0]),
                }
                // Feed the host its own exact request before the SDK reply.
                peer.write_all(&wire).unwrap();
                tx.write_all(&wire).unwrap();
                let reply = frame(&mut rx);
                peer.write_all(&reply).unwrap();
            }
            peer
        });
        for cmd in [
            None,
            Some(LinkCheck),
            None,
            Some(LoadRegList {
                regs: vec![(0x234, 0xabcd)],
            }),
            Some(RegRead {
                addr: 0x234,
                count: 1,
            }),
        ] {
            let ticket = match &cmd {
                None => app.prepare_typed(b, "gh3220.opened_func", None),
                Some(c) => app.prepare_gh3220(b, c),
            }
            .unwrap();
            let req = app.submit_typed(ticket).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let status = loop {
                app.pump();
                let status = app.typed_status(b).unwrap();
                assert_eq!(status.request_id, req);
                if matches!(status.phase, TypedPhase::Matched | TypedPhase::Rejected) {
                    break status;
                }
                assert!(Instant::now() < deadline, "{scenario} {cmd:?} {status:?}");
                thread::sleep(Duration::from_millis(2));
            };
            let failed = matches!(
                (&cmd, scenario),
                (Some(LinkCheck), "confirm-fail") | (Some(LoadRegList { .. }), "load-fail")
            );
            assert_eq!(
                status.phase,
                if failed {
                    TypedPhase::Rejected
                } else {
                    TypedPhase::Matched
                }
            );
            if scenario == "sampling" {
                assert_eq!(status.value.unwrap(), [0, 18, 52, 86, 120]);
                assert!(app.prepare_gh3220(b, &LinkCheck).is_err());
                assert!(
                    app.prepare_gh3220(
                        b,
                        &LoadRegList {
                            regs: vec![(0x234, 1)]
                        }
                    )
                    .is_err()
                );
                break;
            }
            match cmd {
                None => assert!(app.gh3220_idle_confirmed(b)),
                Some(RegRead { .. }) => assert_eq!(
                    status.value.unwrap(),
                    if scenario == "load-fail" {
                        [0, 0]
                    } else {
                        [171, 205]
                    }
                ),
                _ => assert_eq!(status.value.unwrap(), [u8::from(failed)]),
            }
            if failed && scenario == "confirm-fail" {
                break;
            }
            thread::sleep(Duration::from_millis(110));
        }
        let _peer = worker.join().unwrap();
        assert!(child.wait().unwrap().success());
    }
}
