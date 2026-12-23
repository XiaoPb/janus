//! Opt-in, real loopback throughput baseline. No physical ports, persisted
//! profiles, UI windows or external peers. The delayed observer is a synthetic
//! FIFO display-consumer workload, not GPUI paint or the production scheduler.
use janus_services::{AppEvent, AppService, Direction, EventFilter, TransportEvent};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Write,
    net::{Shutdown, TcpListener},
    thread,
    time::{Duration, Instant},
};

const CLIENTS: usize = 4;
const BURSTS: usize = 200;
const PERIOD: Duration = Duration::from_millis(100);
const RECORD_BYTES: usize = 64;
const RECORDS_PER_BURST: usize = 256;
const BURST_BYTES: usize = RECORD_BYTES * RECORDS_PER_BURST;
const DISPLAY_PERIOD: Duration = Duration::from_millis(16);
const DISPLAY_BUDGET: usize = 512;

fn fill_burst(route: usize, burst: usize, out: &mut [u8; BURST_BYTES]) {
    const HEX: &[u8] = b"0123456789abcdef";
    for (offset, line) in out.chunks_exact_mut(RECORD_BYTES).enumerate() {
        let seq = (burst * RECORDS_PER_BURST + offset) as u64;
        line[0] = HEX[route];
        line[1] = b',';
        for (index, byte) in line[2..18].iter_mut().enumerate() {
            *byte = HEX[((seq >> ((15 - index) * 4)) & 15) as usize];
        }
        line[18] = b',';
        let mut seed = seq ^ ((route as u64 + 1) << 32) ^ 0x1234_5678_9abc_def0;
        for byte in &mut line[19..63] {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *byte = HEX[(seed & 15) as usize];
        }
        line[63] = b'\n';
    }
}

#[derive(Default)]
struct Route {
    bytes: usize,
    sequence: u64,
    hash: Sha256,
    closed: bool,
}

fn p(samples: &[f64], percentile: usize) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut samples = samples.to_vec();
    samples.sort_by(f64::total_cmp);
    samples[(samples.len() - 1) * percentile / 100]
}

/// Current-process snapshots. Only Windows has measurements in this fixture.
/// CPU is total process-kernel + user time; RSS is process working set, not
/// system memory, and private bytes includes committed but nonresident pages.
#[cfg(windows)]
fn process_sample() -> Option<(f64, usize, usize)> {
    use std::ffi::c_void;
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct MemoryCounters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged_pool: usize,
        quota_paged_pool: usize,
        quota_peak_nonpaged_pool: usize,
        quota_nonpaged_pool: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessTimes(
            process: *mut c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn K32GetProcessMemoryInfo(process: *mut c_void, info: *mut MemoryCounters, cb: u32)
        -> i32;
    }
    let mut creation = FileTime::default();
    let mut exit = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    let mut memory = MemoryCounters::default();
    memory.cb = std::mem::size_of::<MemoryCounters>() as u32;
    let cb = memory.cb;
    // SAFETY: current-process pseudo-handle, initialized FFI layout / output
    // buffers, all are live for the calls; no handle ownership is transferred.
    unsafe {
        let process = GetCurrentProcess();
        if GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) == 0
            || K32GetProcessMemoryInfo(process, &mut memory, cb) == 0
        {
            return None;
        }
    }
    let ticks = |s: FileTime| (u64::from(s.high) << 32) | u64::from(s.low);
    Some((
        (ticks(kernel) + ticks(user)) as f64 / 10_000_000.0,
        memory.working_set,
        memory.private_usage,
    ))
}

#[cfg(not(windows))]
fn process_sample() -> Option<(f64, usize, usize)> {
    None
}

#[test]
#[ignore = "20-second real TCP loopback baseline; explicit --ignored --nocapture"]
fn sustained_four_tcp_routes_retain_every_byte_and_sequence() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut service = AppService::new();
    let reliable = service.subscribe(EventFilter::all());
    let display = service.subscribe(EventFilter::all());
    let ready = service.wakeups();
    let mut routes = BTreeMap::new();
    let mut peers = Vec::new();
    for index in 0..CLIENTS {
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let key = service.session_key(id).unwrap();
        let (peer, _) = listener.accept().unwrap();
        peer.set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        routes.insert(id, (key, index, Route::default()));
        peers.push((id, index, peer));
    }

    let start = Instant::now();
    let deadline = start + Duration::from_secs(35);
    let go = start + Duration::from_millis(30);
    let senders: Vec<_> = peers
        .into_iter()
        .map(|(id, index, mut peer)| {
            thread::spawn(move || {
                let mut payload = [0; BURST_BYTES];
                let mut digest = Sha256::new();
                let mut sent = 0;
                for burst in 0..BURSTS {
                    let at = go + PERIOD * burst as u32;
                    thread::sleep(at.saturating_duration_since(Instant::now()));
                    fill_burst(index, burst, &mut payload);
                    peer.write_all(&payload).unwrap();
                    digest.update(payload);
                    sent += payload.len();
                }
                peer.shutdown(Shutdown::Write).unwrap();
                (id, sent, digest.finalize())
            })
        })
        .collect();

    let initial = process_sample();
    let mut next_sample = start;
    let mut next_display = start;
    let mut last_report = start;
    let mut last_event_count = 0usize;
    let mut total_events = 0usize;
    let mut shown = 0usize;
    let mut peak_pending = 0usize;
    let mut dispatch = Vec::new();
    let mut latency = Vec::new();
    let mut display_latency = Vec::new();
    let mut display_slice = Vec::new();
    let mut plateau = Vec::new();

    loop {
        assert!(Instant::now() < deadline, "TCP fixture exceeded deadline");
        let _ = ready.recv_timeout(Duration::from_millis(1));
        let before = Instant::now();
        service.dispatch_ready();
        dispatch.push(before.elapsed().as_secs_f64() * 1000.);
        for event in reliable.try_iter() {
            total_events += 1;
            if let AppEvent::Transport {
                session,
                sequence,
                event,
            } = event
            {
                let (key, _, route) = routes.get_mut(&session.session_id).expect("unknown route");
                assert_eq!(session, *key);
                assert_eq!(sequence, route.sequence + 1, "transport sequence gap");
                route.sequence = sequence;
                match event {
                    TransportEvent::Data { packet, .. } => {
                        assert!(!route.closed, "data after close");
                        assert_eq!(packet.direction, Direction::Rx);
                        route.bytes += packet.payload.len();
                        route.hash.update(packet.payload.as_ref());
                        latency.push(packet.timestamp.elapsed().as_secs_f64() * 1000.);
                    }
                    TransportEvent::Closed { .. } => {
                        assert!(!route.closed, "duplicate closed");
                        route.closed = true;
                    }
                    TransportEvent::Error(error) => panic!("TCP fixture error: {error}"),
                    _ => {}
                }
            }
        }

        // No independent service worker: both subscribers have the exact same
        // published event stream, and dispatch publishes synchronously. The
        // difference is the synthetic subscriber's pending-event estimate.
        peak_pending = peak_pending.max(total_events.saturating_sub(shown));
        let now = Instant::now();
        if now >= next_display {
            let before = Instant::now();
            for event in display.try_iter().take(DISPLAY_BUDGET) {
                shown += 1;
                if let AppEvent::Transport {
                    event: TransportEvent::Data { packet, .. },
                    ..
                } = event
                {
                    display_latency.push(packet.timestamp.elapsed().as_secs_f64() * 1000.);
                }
            }
            display_slice.push(before.elapsed().as_secs_f64() * 1000.);
            next_display = now + DISPLAY_PERIOD;
        }

        if now >= next_sample {
            if let Some((cpu, rss, private)) = process_sample() {
                let elapsed = now.duration_since(start).as_secs_f64();
                if elapsed >= 5.0 && elapsed <= 19.0 {
                    plateau.push((rss, private));
                }
                let cpu_s = initial.map_or(0., |(s, _, _)| (cpu - s).max(0.));
                let core_pct = if elapsed > 0. {
                    cpu_s / elapsed * 100.
                } else {
                    0.
                };
                println!(
                    "sample t_s={elapsed:.3} cpu_core_pct={core_pct:.2} rss_bytes={rss} private_bytes={private} pending={} events_s={:.1}",
                    total_events.saturating_sub(shown),
                    (total_events - last_event_count) as f64
                        / now.duration_since(last_report).as_secs_f64().max(0.001)
                );
            }
            last_report = now;
            last_event_count = total_events;
            next_sample = now + Duration::from_secs(1);
        }
        if routes.values().all(|(_, _, route)| route.closed) && shown == total_events {
            break;
        }
    }

    for sender in senders {
        let (id, count, hash) = sender.join().expect("peer sender");
        let (_, _, received) = routes.remove(&id).unwrap();
        assert_eq!(count, BURSTS * BURST_BYTES);
        assert_eq!(received.bytes, count, "received bytes must match source");
        assert_eq!(
            received.hash.finalize(),
            hash,
            "stream bytes/order corrupted"
        );
    }
    assert_eq!(shown, total_events, "display queue did not drain");
    let elapsed = start.elapsed().as_secs_f64();
    let bytes = CLIENTS * BURSTS * BURST_BYTES;
    println!(
        "throughput-v052: clients={CLIENTS} bytes={bytes} events={total_events} shown={shown} peak_pending_events={peak_pending} wall_s={elapsed:.3} MiB_s={:.3} dispatch_slices={} dispatch_ms_p95={:.3} p99={:.3} transport_packets={} reliable_latency_ms_p95={:.3} p99={:.3} synthetic_display_latency_ms_p95={:.3} p99={:.3} display_slice_ms_p95={:.3} p99={:.3}",
        bytes as f64 / (1024. * 1024.) / elapsed,
        dispatch.len(),
        p(&dispatch, 95),
        p(&dispatch, 99),
        latency.len(),
        p(&latency, 95),
        p(&latency, 99),
        p(&display_latency, 95),
        p(&display_latency, 99),
        p(&display_slice, 95),
        p(&display_slice, 99)
    );
    if let Some((cpu, rss, private)) = process_sample() {
        let cpu_s = initial.map_or(0., |(s, _, _)| (cpu - s).max(0.));
        let rss_min = plateau.iter().map(|v| v.0).min().unwrap_or(rss);
        let rss_max = plateau.iter().map(|v| v.0).max().unwrap_or(rss);
        let priv_min = plateau.iter().map(|v| v.1).min().unwrap_or(private);
        let priv_max = plateau.iter().map(|v| v.1).max().unwrap_or(private);
        println!(
            "process cpu_s={cpu_s:.3} cpu_core_pct={:.2} plateau_5_to_19s_samples={} rss_min={rss_min} rss_max={rss_max} private_min={priv_min} private_max={priv_max}",
            cpu_s / elapsed * 100.,
            plateau.len()
        );
    } else {
        println!("process memory and CPU metrics unsupported on this platform");
    }
}

#[test]
fn fixture_records_are_fixed_numbered_distinct_and_reproducible() {
    let mut a = [0; BURST_BYTES];
    let mut b = [0; BURST_BYTES];
    fill_burst(0, 0, &mut a);
    fill_burst(0, 0, &mut b);
    assert_eq!(a, b);
    assert_eq!(&a[..18], b"0,0000000000000000");
    assert_eq!(&a[64..82], b"0,0000000000000001");
    assert!(a.chunks_exact(RECORD_BYTES).all(|r| r[63] == b'\n'));
    fill_burst(1, 0, &mut b);
    assert_ne!(a, b);
    fill_burst(0, 1, &mut b);
    assert_eq!(&b[..18], b"0,0000000000000100");
    assert_ne!(a, b);
}
