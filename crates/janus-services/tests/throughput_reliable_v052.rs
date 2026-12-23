//! Explicit Release fixture: real loopback TCP + reliable JCAP and timer ACK path.
//! Peer read timestamps include OS buffering; this is not GPUI or physical UART.
use janus_services::{
    AppEvent, AppEventKind, AppService, Direction, EventFilter, RecordingStatus, SendRequest,
    SessionKey, TransportEvent, TransportState,
    automation::AutomationState,
    capture_v2::{Reader, Status},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{atomic::AtomicBool, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const ROUTES: usize = 4;
const BURSTS: usize = 120;
const BURST_BYTES: usize = 4096;
const TICKS: usize = 250;
const MARKER: &[u8] = b"TICK\n";

fn payload(route: usize, burst: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(BURST_BYTES);
    for line in 0..BURST_BYTES / 64 {
        let prefix = format!("{route:02}:{:08x}:", burst * (BURST_BYTES / 64) + line);
        bytes.extend_from_slice(prefix.as_bytes());
        bytes.resize(bytes.len() + 63 - prefix.len(), b'x');
        bytes.push(b'\n');
    }
    bytes
}

fn pair(app: &mut AppService) -> (SessionKey, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    peer.set_write_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    peer.set_nodelay(true).unwrap();
    let key = app.session_key(id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !app
        .live_session(key)
        .is_some_and(|s| s.state == TransportState::Open)
    {
        app.pump();
        assert!(Instant::now() < deadline, "TCP pair failed to open");
        thread::sleep(Duration::from_millis(1));
    }
    (key, peer)
}

#[derive(Default)]
struct RouteState {
    received: usize,
    digest: Sha256,
    last_sequence: Option<u64>,
    records: Vec<(u64, usize, [u8; 32])>,
    closed: bool,
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[test]
#[ignore = "opt-in: actual loopback TCP, local temporary JCAP and 10ms timer under load"]
fn reliable_capture_and_timer_under_four_tcp_bursts() {
    run(false);
}

#[test]
#[ignore = "opt-in: service scheduler under always-deferred synthetic GUI workload"]
fn sparse_dispatch_keeps_timer_and_four_ordinary_routes_progressing() {
    run(true);
}

fn run(deferred: bool) {
    let root = std::env::temp_dir().join(format!(
        "janus-throughput-reliable-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("burst.jcap");
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let mut sessions = Vec::new();
    let mut peers = Vec::new();
    let mut states = BTreeMap::new();
    for _ in 0..ROUTES {
        let (key, peer) = pair(&mut app);
        sessions.push(key);
        peers.push(peer);
        states.insert(key.session_id, RouteState::default());
    }
    let (timer_key, mut timer_peer) = pair(&mut app);
    states.insert(timer_key.session_id, RouteState::default());
    app.start_capture_v2(sessions[0].session_id, &path).unwrap();
    let begin = Instant::now() + Duration::from_millis(100);
    let mut workers = Vec::new();
    let mut releases = Vec::new();
    for (route, mut peer) in peers.into_iter().enumerate() {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        releases.push(release_tx);
        workers.push(thread::spawn(move || {
            let mut hash = Sha256::new();
            for burst in 0..BURSTS {
                let at = begin + Duration::from_millis(30) * burst as u32;
                thread::sleep(at.saturating_duration_since(Instant::now()));
                let bytes = payload(route, burst);
                peer.write_all(&bytes).unwrap();
                hash.update(&bytes);
            }
            // Keep the stream open until the recording footer is complete.
            release_rx.recv_timeout(Duration::from_secs(12)).unwrap();
            peer.shutdown(Shutdown::Write).unwrap();
            let d: [u8; 32] = hash.finalize().into();
            d
        }));
    }
    // The baseline remains TX-only on the timer peer. In the sparse
    // scheduler experiment, a second writer concurrently delivers distinct
    // numbered RX data over the very same TCP session.
    let timer_rx_worker = deferred.then(|| {
        let mut writer = timer_peer.try_clone().unwrap();
        thread::spawn(move || {
            let mut hash = Sha256::new();
            for burst in 0..BURSTS {
                let at = begin + Duration::from_millis(30) * burst as u32;
                thread::sleep(at.saturating_duration_since(Instant::now()));
                let bytes = payload(ROUTES, burst);
                writer.write_all(&bytes).unwrap();
                hash.update(&bytes);
            }
            let d: [u8; 32] = hash.finalize().into();
            d
        })
    });
    let (timer_release_tx, timer_release_rx) = mpsc::channel::<()>();
    let (timer_done_tx, timer_done_rx) = mpsc::channel();
    let timer_worker = thread::spawn(move || {
        let mut times = Vec::with_capacity(TICKS);
        let mut read = [0; MARKER.len()];
        for _ in 0..TICKS {
            timer_peer.read_exact(&mut read).unwrap();
            assert_eq!(&read, MARKER);
            times.push(Instant::now());
        }
        timer_done_tx.send(times).unwrap();
        timer_release_rx
            .recv_timeout(Duration::from_secs(12))
            .unwrap();
        timer_peer.shutdown(Shutdown::Write).unwrap();
    });

    let ready = app.wakeups();
    let timer_wakes = app.take_automation_timer_wake().unwrap();
    let deadline = begin + Duration::from_secs(12);
    let mut started = false;
    let mut timer_id = None;
    let mut tx_count = 0usize;
    let mut last_ack = None;
    let mut recorded = false;
    let mut released = false;
    let mut timer_times = None;
    let mut cursor = None;
    let mut slice = 0usize;
    let mut sparse_progress = BTreeMap::new();
    let mut timer_halfway_at: Option<Vec<usize>> = None;
    let mut timer_finished_at = None;
    loop {
        if deferred {
            // Synthetic continuously deferred GUI: no ordinary full drain.
            // Pending timer ACK processing may encounter earlier RX data;
            // never assume TCP write boundaries match transport packets.
            app.dispatch_pending_timer_ready();
            if slice % 8 == 0 {
                if let Some(dispatched) = app.dispatch_deferred_ui_one(cursor) {
                    cursor = Some(dispatched);
                    *sparse_progress
                        .entry(dispatched.session_id)
                        .or_insert(0usize) += 1;
                }
            }
            slice += 1;
        } else {
            app.dispatch_ready();
        }
        for event in events.try_iter() {
            let AppEvent::Transport {
                session,
                sequence,
                event,
            } = event
            else {
                continue;
            };
            let state = states
                .get_mut(&session.session_id)
                .expect("unexpected route");
            assert!(session == timer_key || sessions.contains(&session));
            if let Some(last) = state.last_sequence {
                assert_eq!(sequence, last + 1, "lost source event");
            }
            state.last_sequence = Some(sequence);
            match event {
                TransportEvent::Data { packet, request_id }
                    if session == timer_key && packet.direction == Direction::Tx =>
                {
                    assert_eq!(packet.direction, Direction::Tx);
                    let ack = request_id.expect("timer TX without request identity");
                    assert!(last_ack.is_none_or(|last| ack > last));
                    last_ack = Some(ack);
                    assert_eq!(packet.payload.as_ref(), MARKER);
                    tx_count += 1;
                }
                TransportEvent::Data { packet, .. } => {
                    assert_eq!(packet.direction, Direction::Rx);
                    assert!(
                        session != timer_key || deferred,
                        "unexpected baseline timer RX"
                    );
                    assert!(!state.closed);
                    state.received += packet.payload.len();
                    state.digest.update(packet.payload.as_ref());
                    if session == sessions[0] {
                        state.records.push((
                            sequence,
                            packet.payload.len(),
                            digest(packet.payload.as_ref()),
                        ));
                    }
                }
                TransportEvent::Closed { .. } => {
                    assert!(!state.closed);
                    state.closed = true;
                }
                TransportEvent::Error(error) => panic!("transport: {error}"),
                _ => {}
            }
        }
        let now = Instant::now();
        if !started && now >= begin {
            timer_id = Some(
                app.automation_start(
                    timer_key,
                    SendRequest::bytes(MARKER.to_vec()),
                    Duration::from_millis(10),
                    Some(TICKS as u64),
                    false,
                    now,
                )
                .unwrap(),
            );
            started = true;
        }
        app.automation_tick_timers(now);
        if timer_times.is_none() {
            timer_times = timer_done_rx.try_recv().ok();
        }
        if started && !released {
            let snapshot = app.automation_snapshot(timer_key).unwrap();
            assert_eq!(Some(snapshot.id), timer_id);
            assert!(snapshot.submitted - snapshot.written <= 1);
            let all = sessions
                .iter()
                .all(|s| states[&s.session_id].received == BURSTS * BURST_BYTES);
            let timer_rx_complete =
                !deferred || states[&timer_key.session_id].received == BURSTS * BURST_BYTES;
            if deferred && snapshot.written >= (TICKS / 2) as u64 && timer_halfway_at.is_none() {
                timer_halfway_at = Some(
                    sessions
                        .iter()
                        .map(|s| states[&s.session_id].received)
                        .collect(),
                );
            }
            if snapshot.state == AutomationState::Completed && timer_finished_at.is_none() {
                timer_finished_at = Some(
                    sessions
                        .iter()
                        .map(|s| states[&s.session_id].received)
                        .collect::<Vec<_>>(),
                );
            }
            if all
                && timer_rx_complete
                && snapshot.state == AutomationState::Completed
                && timer_times.is_some()
            {
                assert_eq!(snapshot.submitted as usize, TICKS);
                assert_eq!(snapshot.written as usize, TICKS);
                assert_eq!(tx_count, TICKS);
                if !recorded {
                    app.stop_recording(sessions[0].session_id).unwrap();
                    recorded = true;
                }
                match app.recording_status(sessions[0].session_id) {
                    Some(RecordingStatus::Finished) => {
                        for release in releases.drain(..) {
                            release.send(()).unwrap();
                        }
                        timer_release_tx.send(()).unwrap();
                        released = true;
                    }
                    Some(RecordingStatus::Failed(error)) => panic!("JCAP: {error}"),
                    _ => {}
                }
            }
        }
        if released && states.values().all(|route| route.closed) {
            break;
        }
        assert!(now < deadline, "reliable fixture timed out");
        let next = app
            .automation_timer_next_wake()
            .unwrap_or(now + Duration::from_millis(1));
        let wait = next
            .saturating_duration_since(now)
            .min(Duration::from_millis(1));
        let _ = flume::Selector::new()
            .recv(&ready, |_| ())
            .recv(&timer_wakes, |_| ())
            .wait_timeout(wait);
    }
    drop(app);
    for (key, worker) in sessions.iter().zip(workers) {
        let source = worker.join().unwrap();
        let state = &states[&key.session_id];
        assert_eq!(state.received, BURSTS * BURST_BYTES);
        let observed: [u8; 32] = state.digest.clone().finalize().into();
        assert_eq!(observed, source, "source bytes changed");
    }
    timer_worker.join().unwrap();
    if let Some(worker) = timer_rx_worker {
        let source = worker.join().unwrap();
        let timer_state = &states[&timer_key.session_id];
        assert_eq!(timer_state.received, BURSTS * BURST_BYTES);
        let observed: [u8; 32] = timer_state.digest.clone().finalize().into();
        assert_eq!(observed, source);
        for key in &sessions {
            assert!(sparse_progress.get(&key.session_id).is_some_and(|&n| n > 0));
        }
        let halfway = timer_halfway_at.unwrap();
        let progress = timer_finished_at.unwrap();
        assert!(
            halfway.iter().all(|&bytes| bytes > 0),
            "ordinary route starved in first half of timer"
        );
        assert!(
            halfway
                .iter()
                .zip(&progress)
                .all(|(&a, &b)| a == BURSTS * BURST_BYTES || b > a),
            "ordinary route stalled in second half of timer"
        );
        assert!(
            progress.iter().all(|&bytes| bytes > 0),
            "ordinary route starved while timer running"
        );
        println!(
            "synthetic service deferred scheduler: slices={slice} sparse_dispatch={sparse_progress:?} ordinary_rx_at_timer_halfway={halfway:?} ordinary_rx_at_timer_completion={progress:?} timer_rx={}",
            timer_state.received
        );
    }
    let state = &states[&sessions[0].session_id];
    let mut reader = Reader::open(&path, &AtomicBool::new(false)).unwrap();
    assert_eq!(reader.status(), Status::Complete);
    assert_eq!(reader.header().session, sessions[0]);
    let mut recorded_hash = Sha256::new();
    let mut count = 0;
    while let Some(record) = reader.next_record().unwrap() {
        assert_eq!(record.direction, Direction::Rx);
        assert_eq!(
            (
                record.source_sequence,
                record.bytes.len(),
                digest(&record.bytes)
            ),
            state.records[count],
            "recording source sequence or bytes changed"
        );
        recorded_hash.update(&record.bytes);
        count += 1;
    }
    assert_eq!(count, state.records.len());
    assert_eq!(recorded_hash.finalize(), state.digest.clone().finalize());
    drop(reader);

    let times = timer_times.unwrap();
    let mut intervals: Vec<_> = times
        .windows(2)
        .map(|w| w[1].duration_since(w[0]).as_secs_f64() * 1000.)
        .collect();
    intervals.sort_by(f64::total_cmp);
    let p = |q: usize| intervals[(intervals.len() * q).div_ceil(100) - 1];
    println!(
        "reliable-v052: deferred={deferred} routes={ROUTES} total_rx={} jcap_bytes={} jcap_records={count} transport_ack={tx_count} peer_reads={} peer_p95_ms={:.3} peer_p99_ms={:.3} max_ms={:.3}",
        (ROUTES + if deferred { 1 } else { 0 }) * BURSTS * BURST_BYTES,
        state.received,
        times.len(),
        p(95),
        p(99),
        intervals.last().unwrap()
    );
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(root).unwrap();
}
