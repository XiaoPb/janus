use super::*;
use crate::{SessionKey, StreamBinding, TransportType};
use janus_protocols::session::{Session, SessionRegistry};

struct Dir(std::path::PathBuf);
impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "app3220-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

const YAML: &str = r#"
project: lab
version: "1"
chip: gh3220
compute_mode: app
global: {default_operator: lt, fail_action: continue}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: false, mode: 2}
  lpctr: {enabled: true, mode: 16, channels: 1, unit: nA/mA, compute: {min_number: 2, gain_k: 100, led_current_ma: 20}, global_threshold: {operator: present}}
"#;

fn owner() -> Owner {
    Owner {
        session: SessionKey {
            session_id: 1,
            epoch: 2,
        },
        binding: StreamBinding {
            device_id: 1,
            generation: 3,
            transport: TransportType::Serial,
            protocol: SessionRegistry::descriptor("gh-uprotocol", 1).unwrap(),
        },
        route: "fixture".into(),
        run_id: 4,
    }
}

fn ini(dir: &Path, item: &str, count: usize) {
    let entries = (0..count)
        .map(|n| format!("{{{n:x},ABCD}}"))
        .collect::<Vec<_>>()
        .join(",");
    std::fs::write(
        dir.join(format!("{item}.ini")),
        format!(
            "[InitInfo]\nSensorType=GH3220\n[drvregister-table]\n1=reg[{count}]={{{entries}}}\n"
        ),
    )
    .unwrap();
}
fn setup(count: usize) -> Run {
    let dir = Dir::new();
    ini(dir.path(), "lpctr", count);
    Run::offline(owner(), YAML.as_bytes(), dir.path()).unwrap()
}
fn send(run: &mut Run, at: u64, action: Action, data: &[u8]) {
    let req = run.next(&owner(), at).unwrap();
    assert_eq!(req.action, action);
    let ordinal = run.ordinal + 1;
    assert!(run.reply(&owner(), at, &req, action.op(), data, ordinal));
    if let Action::Load { batch, count } = action {
        if data == [0] {
            let pairs: Vec<_> = (0..count)
                .map(|n| ((batch * 50 + n) as u16, 0xabcd))
                .collect();
            assert!(run.readback(&owner(), at, &req, &pairs, ordinal + 1));
        }
    }
}
fn init(run: &mut Run) {
    for version in [1, 14, 17, 16] {
        send(run, 0, Action::Version(version), &[version, 1, b'v']);
    }
    send(run, 0, Action::MaxLength, &[233]);
    send(run, 0, Action::Opened, &[0; 5]);
    send(run, 0, Action::Link, &[0]);
}
fn start(run: &mut Run) {
    init(run);
    send(run, 0, Action::Load { batch: 0, count: 1 }, &[0]);
    send(run, 0, Action::Mode, &[0]);
    send(run, 0, Action::Start, &[0]);
}
fn sample(function: u8, id: u8) -> StructuredEvent {
    let frame = janus_protocols::gh3220::encode_command(
        0x0b,
        &[
            function, 4, 0, 0, 0, 1, 0, 10, id, 0, 129, 0, 0, 1, 12, 1, 0, 0,
        ],
    )
    .unwrap();
    let Session::Structured(mut decoder) = SessionRegistry::open("gh-uprotocol", 1, None).unwrap()
    else {
        panic!("structured protocol");
    };
    decoder
        .feed(&frame)
        .into_iter()
        .find(|event| matches!(event, StructuredEvent::GhSample(_)))
        .unwrap()
}

#[test]
fn preflight_requires_matching_complete_tables_and_disabled_uid() {
    let dir = Dir::new();
    let path = dir.path();
    assert!(Run::offline(owner(), YAML.as_bytes(), path).is_err());
    ini(path, "lpctr", 1);
    for wrong in [
        "SensorType=GH3036\n[drvregister-table]\n1=reg[1]={{1,2}}",
        "SensorType=GH3220\n[drvregister-table]\n1=reg[2]={{1,2}}",
        "SensorType=GH3220\n[driver-config]\n1=reg[1]={{1,2}}",
    ] {
        std::fs::write(path.join("lpctr.ini"), format!("[InitInfo]\n{wrong}")).unwrap();
        assert!(Run::offline(owner(), YAML.as_bytes(), path).is_err());
    }
    ini(path, "lpctr", 1);
    assert!(
        Run::offline(
            owner(),
            YAML.replace("enabled: false", "enabled: true").as_bytes(),
            path
        )
        .is_err()
    );
    assert!(
        Run::offline(
            owner(),
            YAML.replace("min_number: 2", "min_number: 0").as_bytes(),
            path
        )
        .is_err()
    );
}

#[test]
fn query_requires_exact_firmware_and_link_evidence() {
    for data in [
        &[1, 0][..],
        &[1, 2, b'a'],
        &[14, 1, b'a'],
        &[1, 1, b' '],
        &[1, 1, 255],
    ] {
        let mut run = setup(1);
        send(&mut run, 0, Action::Version(1), data);
        assert!(run.next(&owner(), 0).is_none());
        assert_eq!(run.fault(), Some(Fault::Initialization));
        assert_eq!(run.recovery(), Recovery::NotEntered);
    }
    let mut run = setup(1);
    for version in [1, 14, 17, 16] {
        send(&mut run, 0, Action::Version(version), &[version, 1, b'v']);
    }
    send(&mut run, 0, Action::MaxLength, &[233]);
    send(&mut run, 0, Action::Opened, &[0; 5]);
    send(&mut run, 0, Action::Link, &[1]);
    assert_eq!(run.fault(), Some(Fault::Initialization));
    assert!(run.next(&owner(), 0).is_none());
}

#[test]
fn batches_are_frozen_and_rejection_stops_before_mode() {
    for n in [1, 50, 51, 101] {
        let mut run = setup(n);
        init(&mut run);
        for batch in 0..n.div_ceil(50) {
            let count = (n - batch * 50).min(50);
            send(
                &mut run,
                0,
                Action::Load { batch, count },
                if batch == 1 { &[1] } else { &[0] },
            );
            if batch == 1 {
                break;
            }
        }
        if n > 50 {
            assert_eq!(run.fault(), Some(Fault::Rejected));
            send(&mut run, 0, Action::Reset, &[0]);
        } else {
            assert_eq!(run.next(&owner(), 0).unwrap().action, Action::Mode);
        }
    }
}

#[test]
fn function_zero_capture_is_only_published_after_stop() {
    let mut run = setup(1);
    start(&mut run);
    let mut other = owner();
    other.session.epoch += 1;
    assert!(!run.sample(&other, 1, 12, &sample(0, 1)));
    assert!(run.sample(&owner(), 1, 12, &sample(1, 1)));
    assert!(run.sample(&owner(), 2, 13, &sample(0, 255)));
    assert!(run.next(&owner(), 2).is_none());
    assert!(run.sample(&owner(), 3, 14, &sample(0, 0)));
    assert!(run.results().is_empty());
    send(&mut run, 3, Action::Stop, &[0]);
    assert_eq!(run.results()[0].analysis.frames, 2);
    assert_eq!(run.results()[0].discarded.not_measurement, 1);
    send(&mut run, 4, Action::Reset, &[0]);
    assert_eq!(run.fault(), None);
    assert_eq!(run.recovery(), Recovery::Confirmed);
}

#[test]
fn capture_deadline_cancel_and_failed_cleanup_preserve_cause() {
    for (at, fault) in [(1499, Fault::Cancelled), (1500, Fault::Timeout)] {
        let mut run = setup(1);
        start(&mut run);
        run.cancel(&owner(), at);
        send(&mut run, at, Action::Stop, &[1]);
        assert_eq!(run.fault(), Some(fault));
        assert_eq!(run.cleanup_error(), Some(Fault::Rejected));
        send(&mut run, at, Action::Reset, &[0]);
        assert!(run.results().is_empty());
        assert_eq!(run.recovery(), Recovery::Unknown);
    }
}

#[test]
fn stale_replies_disconnect_and_timeouts_never_advance_a_new_run() {
    let mut run = setup(51);
    init(&mut run);
    let first = run.next(&owner(), 0).unwrap();
    assert!(run.reply(&owner(), 0, &first, 0xa1, &[0], first.serial));
    let pairs: Vec<_> = (0..50).map(|n| (n, 0xabcd)).collect();
    assert!(run.readback(&owner(), 0, &first, &pairs, first.serial + 1));
    let second = run.next(&owner(), 0).unwrap();
    assert!(!run.reply(&owner(), 1, &first, 0xa1, &[0], second.serial));
    assert!(!run.reply(&owner(), 1, &second, 0xa1, &[0], first.serial));
    assert!(run.next(&owner(), 2000).is_none());
    assert_eq!(run.fault(), Some(Fault::Timeout));
    assert_eq!(run.recovery(), Recovery::Unknown);
    let mut run = setup(1);
    start(&mut run);
    run.disconnect(&owner(), 1);
    assert!(run.next(&owner(), 2).is_none());
    assert_eq!(run.fault(), Some(Fault::Disconnected));
    assert_eq!(run.recovery(), Recovery::Unknown);
}

#[test]
fn lplctr_only_requires_confirmation_and_uses_configured_timeout() {
    let dir = Dir::new();
    ini(dir.path(), "lplctr", 1);
    let yaml = YAML
        .replace("lpctr:", "lplctr:")
        .replace("mode: 16", "mode: 32")
        .replace("min_number: 2", "timeout_ms: 7, min_number: 2");
    let mut run = Run::offline(owner(), yaml.as_bytes(), dir.path()).unwrap();
    init(&mut run);
    assert!(run.next(&owner(), 0).is_none());
    assert!(run.confirm(&owner(), 1));
    send(&mut run, 1, Action::Load { batch: 0, count: 1 }, &[0]);
    send(&mut run, 1, Action::Mode, &[0]);
    send(&mut run, 1, Action::Start, &[0]);
    assert!(run.next(&owner(), 7).is_none());
    send(&mut run, 8, Action::Stop, &[0]);
    send(&mut run, 9, Action::Reset, &[0]);
    assert_eq!(run.fault(), Some(Fault::Timeout));
}

#[test]
fn link_echo_cannot_consume_pending_request() {
    let mut run = setup(1);
    for version in [1, 14, 17, 16] {
        send(&mut run, 0, Action::Version(version), &[version, 1, b'v']);
    }
    send(&mut run, 0, Action::MaxLength, &[233]);
    send(&mut run, 0, Action::Opened, &[0; 5]);
    let req = run.next(&owner(), 0).unwrap();
    assert_eq!(req.payload(), Some(&[0xff][..]));
    assert!(!run.reply(&owner(), 1, &req, 0x1a, &[0xff], 7));
    assert!(run.reply(&owner(), 2, &req, 0x1a, &[0], 8));
}

#[test]
fn load_echo_cannot_consume_pending_request() {
    let mut run = setup(1);
    init(&mut run);
    let req = run.next(&owner(), 0).unwrap();
    assert_eq!(req.payload(), Some(&[0, 0, 0xab, 0xcd][..]));
    assert!(!run.reply(&owner(), 1, &req, 0xa1, &[0, 0, 0xab, 0xcd], 8));
    assert!(run.reply(&owner(), 2, &req, 0xa1, &[0], 9));
    assert!(!run.reply(&owner(), 3, &req, 0xa1, &[0], 10));
    assert!(run.next(&owner(), 3).is_none());
    assert!(run.readback(&owner(), 3, &req, &[(0, 0xabcd)], 10));
    assert_eq!(run.next(&owner(), 3).unwrap().action, Action::Mode);
}

#[test]
fn ordered_batches_and_readback_fail_closed() {
    let mut run = setup(101);
    init(&mut run);
    for batch in 0..3 {
        let req = run.next(&owner(), 0).unwrap();
        let pairs: Vec<(u16, u16)> = (batch * 50..(batch * 50 + 50).min(101))
            .map(|n| (n, 0xabcd))
            .collect();
        let payload = req.payload().unwrap();
        assert_eq!(payload.len(), pairs.len() * 4);
        for (chunk, &(address, value)) in payload.chunks_exact(4).zip(&pairs) {
            assert_eq!(chunk[..2], address.to_be_bytes());
            assert_eq!(chunk[2..], value.to_be_bytes());
        }
        let ordinal = run.ordinal + 1;
        assert!(run.reply(&owner(), 0, &req, 0xa1, &[0], ordinal));
        assert!(run.readback(&owner(), 0, &req, &pairs, ordinal + 1));
    }
    assert_eq!(run.next(&owner(), 0).unwrap().action, Action::Mode);
    for pairs in [
        &[][..],
        &[(1, 0xabcd)],
        &[(0, 0xcdab)],
        &[(0, 0xabcd), (1, 0xabcd)],
    ] {
        let mut run = setup(1);
        init(&mut run);
        let req = run.next(&owner(), 0).unwrap();
        assert!(run.reply(&owner(), 0, &req, 0xa1, &[0], 8));
        assert!(run.readback(&owner(), 1, &req, pairs, 9));
        assert_eq!(run.fault(), Some(Fault::InvalidReply));
        assert_eq!(run.next(&owner(), 1).unwrap().action, Action::Reset);
    }
    let mut run = setup(1);
    init(&mut run);
    let req = run.next(&owner(), 0).unwrap();
    assert!(run.reply(&owner(), 0, &req, 0xa1, &[0], 8));
    assert!(!run.readback(&owner(), 2000, &req, &[(0, 0xabcd)], 9));
    assert_eq!(run.fault(), Some(Fault::Timeout));
    assert_eq!(run.recovery(), Recovery::Unknown);
}

#[test]
fn high_address_and_invalid_ack_do_not_alias_success() {
    let dir = Dir::new();
    ini(dir.path(), "lpctr", 1);
    let path = dir.path().join("lpctr.ini");
    let input = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, input.replace("0,ABCD", "1234,ABCD")).unwrap();
    let mut run = Run::offline(owner(), YAML.as_bytes(), dir.path()).unwrap();
    init(&mut run);
    let req = run.next(&owner(), 0).unwrap();
    assert_eq!(req.payload(), Some(&[0x12, 0x34, 0xab, 0xcd][..]));
    let mut stale = owner();
    stale.session.epoch += 1;
    assert!(!run.reply(&stale, 1, &req, 0xa1, &[0], 8));
    assert!(run.reply(&owner(), 1, &req, 0xa1, &[2], 8));
    assert_eq!(run.fault(), Some(Fault::InvalidReply));
    assert_eq!(run.recovery(), Recovery::Unknown);
    assert!(run.finished());

    let mut run = Run::offline(owner(), YAML.as_bytes(), dir.path()).unwrap();
    init(&mut run);
    let req = run.next(&owner(), 0).unwrap();
    assert!(run.reply(&owner(), 1, &req, 0xa1, &[0], 8));
    assert!(!run.reply(&owner(), 2, &req, 0x03, &[0xab, 0xcd], 9));
    assert!(run.next(&owner(), 2000).is_none());
    assert!(run.next(&owner(), 2001).is_none());
    assert_eq!(run.fault(), Some(Fault::Timeout));
    assert_eq!(run.recovery(), Recovery::Unknown);
}

#[test]
fn opened_requires_zero_status_and_idle_mask() {
    for data in [[1, 0, 0, 0, 0], [0, 0, 0, 0, 3], [0, 0x80, 0, 0, 0]] {
        let mut run = setup(1);
        for version in [1, 14, 17, 16] {
            send(&mut run, 0, Action::Version(version), &[version, 1, b'v']);
        }
        send(&mut run, 0, Action::MaxLength, &[233]);
        send(&mut run, 0, Action::Opened, &data);
        assert!(run.next(&owner(), 1).is_none());
        assert_eq!(run.fault(), Some(Fault::Initialization));
        assert_eq!(run.recovery(), Recovery::NotEntered);
    }
}

#[test]
fn link_ignores_unknown_status_until_rejection() {
    let mut run = setup(1);
    for version in [1, 14, 17, 16] {
        send(&mut run, 0, Action::Version(version), &[version, 1, b'v']);
    }
    send(&mut run, 0, Action::MaxLength, &[233]);
    send(&mut run, 0, Action::Opened, &[0; 5]);
    let req = run.next(&owner(), 0).unwrap();
    for data in [&[2][..], &[0xff], &[], &[0, 0]] {
        assert!(!run.reply(&owner(), 1, &req, 0x1a, data, 7));
    }
    assert!(run.reply(&owner(), 2, &req, 0x1a, &[1], 8));
    assert_eq!(run.fault(), Some(Fault::Initialization));
    assert!(run.finished());
}
