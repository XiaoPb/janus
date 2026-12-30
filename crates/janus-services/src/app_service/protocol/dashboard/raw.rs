//! Bounded, display-only RX ingress from the exact ordered transport event.
//! No decoder output is reconstructed into bytes and no recording is started.
use crate::Boundary;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

const MAX_ROWS: usize = 256;
const MAX_BYTES: usize = 1024;
// Global process bound includes old frozen snapshots, not just live sessions.
// Every retained allocation is at most 1024 bytes, plus fixed row metadata.
const MAX_GLOBAL_ROWS: usize = 8192;
static LIVE_ROWS: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug)]
pub struct RawRx {
    pub seq: u64,
    pub time_ms: u64,
    pub boundary: Boundary,
    pub original_len: usize,
    payload: Arc<[u8]>,
}
impl RawRx {
    pub fn bytes(&self) -> &[u8] {
        &self.payload
    }
    pub fn truncated(&self) -> bool {
        self.original_len > self.payload.len()
    }
}
impl Drop for RawRx {
    fn drop(&mut self) {
        LIVE_ROWS.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RawWindow {
    rows: VecDeque<Arc<RawRx>>,
    received: u64,
    omitted: u64,
}
impl RawWindow {
    pub(crate) fn record(&mut self, time_ms: u64, packet: &crate::Packet) {
        self.received = self.received.saturating_add(1);
        if self.rows.len() == MAX_ROWS {
            self.rows.pop_front();
            self.omitted = self.omitted.saturating_add(1);
        }
        if LIVE_ROWS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_GLOBAL_ROWS).then_some(n + 1)
            })
            .is_err()
        {
            self.omitted = self.omitted.saturating_add(1);
            return;
        }
        let original_len = packet.payload.len();
        let payload = if original_len > MAX_BYTES {
            Arc::from(&packet.payload[..MAX_BYTES])
        } else {
            Arc::clone(&packet.payload)
        };
        self.rows.push_back(Arc::new(RawRx {
            seq: self.received,
            time_ms,
            boundary: packet.boundary,
            original_len,
            payload,
        }));
    }
    pub(crate) fn mark(&self) -> (u64, u64) {
        (self.received, self.omitted)
    }
    pub(crate) fn rows(&self) -> impl DoubleEndedIterator<Item = &RawRx> {
        self.rows.iter().map(Arc::as_ref)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(bytes: Arc<[u8]>) -> crate::Packet {
        crate::Packet {
            timestamp: std::time::Instant::now(),
            direction: crate::Direction::Rx,
            route: crate::Route::Default,
            boundary: Boundary::Stream,
            payload: bytes,
            retain: false,
            mqtt_qos: None,
        }
    }
    #[test]
    fn bytes_reused_without_decoder_and_frozen_history_is_bounded() {
        let original: Arc<[u8]> = Arc::from([0u8, 0xff, b'\n']);
        let mut w = RawWindow::default();
        w.record(4, &packet(original.clone()));
        assert_eq!(w.rows().next().unwrap().bytes(), original.as_ref());
        assert_eq!(w.rows().next().unwrap().bytes().as_ptr(), original.as_ptr());
        let frozen = w.clone();
        for i in 0..MAX_ROWS {
            w.record(i as u64, &packet(Arc::from([i as u8])));
        }
        assert_eq!(w.mark(), (257, 1));
        assert_eq!(w.rows().count(), MAX_ROWS);
        assert_eq!(w.rows().next().unwrap().seq, 2);
        assert_eq!(frozen.rows().next().unwrap().seq, 1);
    }
    #[test]
    fn records_original_size_without_retaining_large_packet() {
        let p = packet(Arc::from(vec![0x5a; MAX_BYTES + 1]));
        let mut w = RawWindow::default();
        w.record(10, &p);
        let row = w.rows().next().unwrap();
        assert_eq!(row.bytes().len(), MAX_BYTES);
        assert_eq!(row.original_len, MAX_BYTES + 1);
        assert!(row.truncated());
        assert_eq!(row.time_ms, 10);
        assert_eq!(w.clone().mark(), (1, 0));
    }
}
