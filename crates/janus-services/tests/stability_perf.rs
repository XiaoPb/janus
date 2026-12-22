//! Opt-in performance baseline using the production AppService and local-only
//! TCP peers. No real devices, persisted settings, or public network access.
//! This measures service/event-dispatch latency, not GPUI render/drag timing.

use janus_services::{AppEvent, AppService, Direction, EventFilter, TransportEvent};
use std::{
    collections::BTreeMap,
    io::Write,
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "explicit local TCP performance baseline; run with --ignored --nocapture"]
fn four_tcp_streams_preserve_all_raw_bytes_under_burst() {
    const CLIENTS: usize = 4;
    const BLOCKS: usize = 512;
    const BYTES_PER_BLOCK: usize = 4096;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let app = AppService::new();
    // Same broad legacy event subscription as the GUI; consume all events.
    let events = app.subscribe(EventFilter::all());
    let service = app.into_background().unwrap();
    let mut peers = Vec::new();
    let mut counts = BTreeMap::new();
    let mut sequence = BTreeMap::new();
    for _ in 0..CLIENTS {
        let id = service
            .lock()
            .unwrap()
            .connect_tcp(listener.local_addr().unwrap())
            .unwrap();
        let (peer, _) = listener.accept().unwrap();
        counts.insert(id, 0usize);
        sequence.insert(id, 0u64);
        peers.push(peer);
    }
    let mut payload = vec![b'1'; BYTES_PER_BLOCK];
    for block in payload.chunks_exact_mut(64) {
        block[63] = b'\n';
    }
    let start = Instant::now();
    let senders: Vec<_> = peers
        .into_iter()
        .map(|mut peer| {
            let payload = payload.clone();
            thread::spawn(move || {
                for _ in 0..BLOCKS {
                    peer.write_all(&payload).unwrap();
                }
                peer.shutdown(std::net::Shutdown::Write).unwrap();
            })
        })
        .collect();
    let mut latency = Vec::new();
    let mut closed = 0;
    let mut total_events = 0usize;
    let deadline = start + Duration::from_secs(20);
    while closed < CLIENTS {
        let wait = deadline
            .checked_duration_since(Instant::now())
            .expect("fixture deadline exhausted");
        let event = events.recv_timeout(wait).expect("fixture dispatch timeout");
        total_events += 1;
        if let AppEvent::Transport {
            session,
            sequence: n,
            event,
        } = event
        {
            let last = sequence
                .get_mut(&session.session_id)
                .expect("unexpected route");
            assert_eq!(n, *last + 1);
            *last = n;
            match event {
                TransportEvent::Data { packet, .. } => {
                    assert_eq!(packet.direction, Direction::Rx);
                    let received = counts.get_mut(&session.session_id).unwrap();
                    for byte in packet.payload.iter() {
                        let expected = if *received % 64 == 63 { b'\n' } else { b'1' };
                        assert_eq!(*byte, expected);
                        *received += 1;
                    }
                    latency.push(packet.timestamp.elapsed().as_secs_f64() * 1000.0);
                }
                TransportEvent::Closed { .. } => closed += 1,
                TransportEvent::Error(error) => panic!("{error}"),
                _ => {}
            }
        }
    }
    for handle in senders {
        handle.join().unwrap();
    }
    assert!(
        counts
            .values()
            .all(|bytes| *bytes == BLOCKS * BYTES_PER_BLOCK)
    );
    latency.sort_by(f64::total_cmp);
    let p = |q: f64| latency[((latency.len() - 1) as f64 * q).round() as usize];
    let bytes: usize = counts.values().sum();
    let wall = start.elapsed().as_secs_f64();
    eprintln!(
        "janus-stability: streams={CLIENTS} bytes={bytes} events={total_events} packets={} wall_s={wall:.3} MiB_s={:.2} dispatch_ms_p50={:.3} p95={:.3} p99={:.3}",
        latency.len(),
        bytes as f64 / (1024.0 * 1024.0) / wall,
        p(0.50),
        p(0.95),
        p(0.99)
    );
}
