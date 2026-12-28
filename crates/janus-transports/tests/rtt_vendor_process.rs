//! Real anonymous-pipe process fixture. Both parent and child are this test executable.
#![allow(dead_code)] // Pure contract symbols not all needed by this fixture.
#[path = "../src/rtt_vendor_contract.rs"]
mod rtt_vendor_contract;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "../src/rtt_vendor_parent_unix.rs"]
mod rtt_vendor_parent;
#[path = "../src/rtt_vendor_process.rs"]
mod rtt_vendor_process;
use rtt_vendor_contract::{CloseReceipt, Config, Frame, Opcode, OpenRequest};
use rtt_vendor_process::WorkerProcess;
use std::{
    io::{Read, Write},
    process::Command,
    thread,
    time::{Duration, Instant},
};
const HELLO: [u8; 16] = *b"JRTT-MOCK-V6-001";
const START_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const SHORT_TIMEOUT: Duration = Duration::from_millis(200);

fn start(mode: &str) -> std::io::Result<WorkerProcess> {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--janus-test-only-peer", mode]);
    WorkerProcess::spawn(command, HELLO, START_TIMEOUT)
}
fn peer(mode: &str) {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if rtt_vendor_parent::verify().is_err() {
        std::process::exit(87);
    }
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut challenge = [0; 16];
    input.read_exact(&mut challenge).unwrap();
    assert_eq!(challenge, HELLO);
    if mode == "bad-hello" {
        challenge[0] = 0;
    }
    output.write_all(&challenge).unwrap();
    output.flush().unwrap();
    if mode == "bad-hello" {
        return;
    }
    if mode == "no-read" {
        // Stall before any request read; a max-size request can block the
        // parent's anonymous-pipe writer, not only its reader.
        loop {
            thread::park();
        }
    }
    let mut last = 0u32;
    while let Ok(req) = Frame::get(&mut input) {
        assert!(!req.reply && req.seq == last + 1);
        last = req.seq;
        if matches!(mode, "hung" | "no-read") {
            loop {
                thread::park();
            } // deliberately unresponsive mock, never touches hardware.
        }
        if mode == "crash" {
            std::process::exit(13);
        }
        if mode == "stall" {
            // no timer race: wait for another input while host waits for this reply.
            let mut unused = [0; 1];
            let _ = input.read(&mut unused);
            return;
        }
        let payload = match req.opcode {
            Opcode::Open => {
                let request = OpenRequest::decode(&req.payload).unwrap();
                let mut receipt = vec![0];
                receipt.extend(request.expected_version.unwrap_or(98000).to_le_bytes());
                for stage in rtt_vendor_contract::OPEN_ORDER
                    .into_iter()
                    .chain([rtt_vendor_contract::Stage::Catalog])
                {
                    receipt.push(stage as u8);
                    receipt.extend(0u32.to_le_bytes());
                }
                receipt
            }
            Opcode::Catalog => vec![0, 1, 1, 0, 128, 0, 0, 0, 1, b'u', 1, 128, 0, 0, 0, 1, b'd'],
            Opcode::Read => {
                assert_eq!(req.payload, [0, 3, 0, 0, 0]);
                vec![0, 0, 255, 0x55]
            }
            Opcode::Write => {
                assert_eq!(req.payload, [0, 255, 0x55]);
                vec![0, 2, 0, 0, 0] // partial local acknowledgement
            }
            Opcode::Close => {
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                if mode == "fork-hold" {
                    // Synthetic, time-bounded descendant holds inherited fd on fork.
                    // No executable, network, or hardware is accessed by it.
                    let pid = unsafe { libc::fork() };
                    assert!(pid >= 0);
                    if pid == 0 {
                        unsafe {
                            libc::sleep(2);
                            libc::_exit(0);
                        }
                    }
                }
                match mode {
                    "close-fail" => vec![1, 255, 255, 255, 255], // unknown legacy failure
                    "stop-only" | "stop-only-crash" => CloseReceipt {
                        stopped: false,
                        released: true,
                    }
                    .encode(),
                    "release-fail" => CloseReceipt {
                        stopped: true,
                        released: false,
                    }
                    .encode(),
                    "both-fail" => CloseReceipt {
                        stopped: false,
                        released: false,
                    }
                    .encode(),
                    _ => CloseReceipt {
                        stopped: true,
                        released: true,
                    }
                    .encode(),
                }
            }
        };
        let frame = Frame {
            seq: if mode == "wrong-seq" {
                req.seq + 1
            } else {
                req.seq
            },
            reply: true,
            opcode: req.opcode,
            payload,
        };
        if mode == "partial" {
            let mut wire = Vec::new();
            frame.put(&mut wire).unwrap();
            output.write_all(&wire[..wire.len() - 1]).unwrap();
            output.flush().unwrap();
            return;
        }
        frame.put(&mut output).unwrap();
        output.flush().unwrap();
        if req.opcode == Opcode::Close {
            if matches!(
                mode,
                "close-crash" | "stop-only-crash" | "release-fail" | "both-fail"
            ) {
                std::process::exit(13);
            }
            if mode == "close-hung" {
                loop {
                    thread::park();
                }
            }
            if mode == "close-extra" {
                frame.put(&mut output).unwrap();
                output.flush().unwrap();
            }
            if mode == "close-partial" {
                output.write_all(b"JRT").unwrap();
                output.flush().unwrap();
            }
        }
        if mode == "wrong-seq" || req.opcode == Opcode::Close {
            return;
        }
    }
}
fn normal() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--janus-test-only-peer", "normal"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(
            status.code(),
            Some(87),
            "manual worker invocation must fail before protocol hello"
        );
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let mut p = start("fork-hold").unwrap();
        let start = Instant::now();
        assert!(p.close(IO_TIMEOUT, SHORT_TIMEOUT).is_err());
        let exit = p.finish(Duration::ZERO).unwrap();
        assert!(!exit.clean_pipe && !exit.forced && exit.status.success());
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "inherited socket must not stall cleanup"
        );
    }
    let mut p = start("normal").unwrap();
    let request = OpenRequest {
        expected_version: Some(98000),
        expected_digest: [7; 32],
        expected_file: [8; 24],
        explicit: true,
        vendor: 0x1366,
        product: 1,
        interface: None,
        usb_serial: "123456789".into(),
        config: Config {
            serial: 123456789,
            device: "TEST_M4".into(),
            speed_khz: 1000,
            address: 0x20000100,
            up: Some(0),
            additional_up: vec![],
            down: Some(1),
            inspect_only: false,
        },
    };
    let opened = p
        .call(Opcode::Open, request.encode().unwrap(), IO_TIMEOUT)
        .unwrap();
    assert_eq!(opened.payload.first(), Some(&0));
    assert_eq!(
        rtt_vendor_contract::decode_open_receipt(&opened.payload[1..]).map(|(v, _)| v),
        request.expected_version
    );
    let catalog = p.call(Opcode::Catalog, vec![], IO_TIMEOUT).unwrap();
    assert_eq!(&catalog.payload[..3], &[0, 1, 1]);
    let read = p
        .call(Opcode::Read, vec![0, 3, 0, 0, 0], IO_TIMEOUT)
        .unwrap();
    assert_eq!(read.payload, [0, 0, 255, 0x55]);
    let ack = p
        .call(Opcode::Write, vec![0, 255, 0x55], IO_TIMEOUT)
        .unwrap();
    assert_eq!(ack.payload, [0, 2, 0, 0, 0]);
    p.close(IO_TIMEOUT, IO_TIMEOUT).unwrap();
    assert!(
        p.call(Opcode::Read, vec![0, 1, 0, 0, 0], IO_TIMEOUT)
            .is_err()
    );
    let exit = p.finish(IO_TIMEOUT).unwrap();
    assert!(exit.status.success() && !exit.forced && exit.clean_pipe);
}
fn independent_close_evidence() {
    for (mode, expect_release, expect_cleanup) in [
        ("normal", true, true),
        ("stop-only", true, false),
        ("stop-only-crash", false, false),
        ("release-fail", false, false),
        ("both-fail", false, false),
        ("close-fail", false, false),
        ("close-extra", false, false),
    ] {
        let mut p = start(mode).unwrap();
        let evidence = p.close_with_evidence(IO_TIMEOUT, IO_TIMEOUT);
        assert_eq!(evidence.release_confirmed(), expect_release, "{mode}");
        assert_eq!(evidence.cleanup_confirmed(), expect_cleanup, "{mode}");
        assert!(
            p.call(Opcode::Close, vec![], IO_TIMEOUT).is_err(),
            "{mode} retired"
        );
        if expect_release {
            // A separate worker can start and close immediately following an
            // acknowledged release; no wait/retry or hardware access needed.
            let mut next = start("normal").unwrap();
            assert!(
                next.close_with_evidence(IO_TIMEOUT, IO_TIMEOUT)
                    .cleanup_confirmed()
            );
        }
    }
}
fn failure_modes() {
    assert!(start("bad-hello").is_err());
    for mode in ["wrong-seq", "crash", "stall", "hung", "partial", "no-read"] {
        let mut p = start(mode).unwrap();
        let timeout = if matches!(mode, "stall" | "hung" | "no-read") {
            SHORT_TIMEOUT
        } else {
            IO_TIMEOUT
        };
        let started = Instant::now();
        let data = if mode == "no-read" {
            vec![0; rtt_vendor_contract::MAX_IO]
        } else {
            vec![0, 255, 0x55]
        };
        assert!(
            p.call(Opcode::Write, data.clone(), timeout).is_err(),
            "{mode}"
        );
        assert!(
            p.call(Opcode::Write, data.clone(), timeout).is_err(),
            "{mode} retired"
        );
        let grace = if matches!(mode, "hung" | "no-read" | "stall") {
            SHORT_TIMEOUT
        } else {
            IO_TIMEOUT
        };
        let exit = p.finish(grace).unwrap();
        if matches!(mode, "hung" | "no-read") {
            assert!(exit.forced);
        }
        if mode == "crash" {
            assert_eq!(exit.status.code(), Some(13));
        }
        if mode == "partial" {
            assert!(!exit.clean_pipe);
        }
        assert!(started.elapsed() < Duration::from_secs(5), "{mode} bounded");
        // The cached status from the actual reaped child is stable.
        assert_eq!(p.finish(Duration::ZERO).unwrap().status, exit.status);
    }
    for mode in [
        "close-fail",
        "close-crash",
        "close-hung",
        "close-extra",
        "close-partial",
    ] {
        let mut p = start(mode).unwrap();
        assert!(
            p.close(
                IO_TIMEOUT,
                if mode == "close-hung" {
                    SHORT_TIMEOUT
                } else {
                    IO_TIMEOUT
                }
            )
            .is_err(),
            "{mode} must not claim cleanup"
        );
        assert!(p.call(Opcode::Catalog, vec![], IO_TIMEOUT).is_err());
        let exit = p.finish(IO_TIMEOUT).unwrap();
        if mode == "close-hung" {
            assert!(exit.forced);
        } else if mode == "close-crash" {
            assert_eq!(exit.status.code(), Some(13));
        } else if matches!(mode, "close-extra" | "close-partial") {
            assert!(!exit.clean_pipe);
        } else {
            // An explicit vendor close failure can still have a normal process exit.
            assert!(exit.status.success() && !exit.forced);
        }
    }
}
fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--janus-test-only-peer") {
        let mode = args.get(2).expect("mode");
        assert!(matches!(
            mode.as_str(),
            "normal"
                | "fork-hold"
                | "bad-hello"
                | "wrong-seq"
                | "crash"
                | "stall"
                | "hung"
                | "partial"
                | "no-read"
                | "close-fail"
                | "close-crash"
                | "close-hung"
                | "close-extra"
                | "close-partial"
                | "stop-only"
                | "stop-only-crash"
                | "release-fail"
                | "both-fail"
        ));
        peer(mode);
    } else {
        normal();
        failure_modes();
        independent_close_evidence();
        println!(
            "17 real mock process scenarios and independent close evidence passed (no vendor or hardware)"
        );
    }
}
