use super::*;
use Duration as D;

fn plan() -> Plan {
    Plan {
        packet_size: 128,
        packet_count: 3,
        interval: D::from_millis(1),
        timeout: D::from_millis(10),
        budget: D::from_secs(1),
    }
}

#[derive(Default)]
struct Fake {
    now: D,
    cancel: bool,
    partial: bool,
    calls: u32,
}

impl Driver for Fake {
    fn elapsed(&self) -> D {
        self.now
    }
    fn cancelled(&self) -> bool {
        self.cancel
    }
    fn wait_until(&mut self, at: D) {
        assert!(at >= self.now);
        self.now = at;
    }
    fn exchange(&mut self, packet: &[u8], deadline: D) -> (usize, Reply) {
        assert_eq!(&packet[..4], &self.calls.to_le_bytes());
        assert_eq!(&packet[4..12], &(self.now.as_nanos() as u64).to_le_bytes());
        self.calls += 1;
        self.now = (self.now + D::from_millis(4)).min(deadline);
        if self.partial {
            return (3, Reply::Error);
        }
        let mut bytes = packet.to_vec();
        match self.calls {
            2 => bytes[127] ^= 1,
            3 => self.now = deadline,
            _ => (),
        }
        (packet.len(), Reply::Echo(bytes))
    }
}

#[test]
fn checks_full_frame_and_rejects_late_echo() {
    let r = LoopbackTesterTool::run(plan(), &mut Fake::default()).unwrap();
    assert_eq!(r.stop, Stop::Complete);
    assert_eq!(
        (r.sent_bytes, r.verified_bytes, r.mismatches, r.timeouts),
        (384, 128, 1, 1)
    );
    assert_eq!(r.samples, [(0, D::from_millis(4))]);
    let half = D::from_millis(2);
    assert_eq!(r.latency(), Some((half, half, half)));
    assert_eq!(r.tx_bytes_per_second(), Some(19200.0));
    assert_eq!(r.verified_bytes_per_second(), Some(6400.0));
    assert!((r.loss_fraction().unwrap() - 2.0 / 3.0).abs() < 1e-10);
}

#[test]
fn deadline_clips_exchange_and_pacing() {
    for millis in [3, 5] {
        let mut fake = Fake::default();
        let r = LoopbackTesterTool::run(
            Plan {
                budget: D::from_millis(millis),
                timeout: D::from_millis(millis),
                ..plan()
            },
            &mut fake,
        )
        .unwrap();
        assert_eq!(fake.calls, 1);
        assert_eq!(r.elapsed, D::from_millis(millis));
        assert_eq!(r.stop, Stop::Deadline);
        assert_eq!(r.timeouts, u32::from(millis == 3));
    }
}

#[test]
fn cancellation_and_partial_write_do_not_retry() {
    let mut fake = Fake {
        cancel: true,
        ..Fake::default()
    };
    let r = LoopbackTesterTool::run(plan(), &mut fake).unwrap();
    assert_eq!(r.stop, Stop::Cancelled);
    assert_eq!(r.latency(), None);
    assert_eq!(r.tx_bytes_per_second(), None);
    assert_eq!(fake.calls, 0);
    fake.cancel = false;
    fake.partial = true;
    let r = LoopbackTesterTool::run(plan(), &mut fake).unwrap();
    assert_eq!(r.stop, Stop::TransportError);
    assert_eq!((r.sent_bytes, r.sent_packets, fake.calls), (3, 0, 1));
}

#[test]
fn rejects_unbounded_runs_before_io() {
    let mut fake = Fake::default();
    for invalid in [
        Plan {
            packet_size: 11,
            ..plan()
        },
        Plan {
            packet_count: 0,
            ..plan()
        },
        Plan {
            packet_count: 100_000,
            packet_size: 65536,
            ..plan()
        },
        Plan {
            timeout: D::ZERO,
            ..plan()
        },
    ] {
        assert!(LoopbackTesterTool::run(invalid, &mut fake).is_err());
    }
    assert_eq!(fake.calls, 0);
}
