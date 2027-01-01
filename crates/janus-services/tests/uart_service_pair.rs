use janus_services::{AppEvent, AppService, ConnectParams, Direction, EventFilter, ServiceMode};
use std::time::{Duration, Instant};

/// Opt-in only: takes exclusive ownership of the authorized virtual pair.
#[test]
#[ignore = "requires JANUS_TEST_PAIR=COM9:COM10 and exclusive access"]
fn uart_service_pair() {
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let mut app = AppService::with_mode(ServiceMode::Hardware);
    let rx = app.subscribe(EventFilter::all());
    let params = |port: &str| ConnectParams {
        port_name: port.into(),
        ..Default::default()
    };
    let a = app.connect(params("COM9")).unwrap();
    let b = app.connect(params("COM10")).unwrap();
    let ga = app.bind_plot_key(a, "temp").unwrap();
    let gb = app.bind_plot_key(b, "humidity").unwrap();
    let to_a = b"temp=23.5\r\nhumidity=40\r\n";
    let to_b = b"humidity=41\r\ntemp=99\r\n";
    app.send(a, to_b).unwrap();
    app.send(b, to_a).unwrap();
    let mut sent = [Vec::new(), Vec::new()];
    let mut raw = [Vec::new(), Vec::new()];
    let mut lines = [Vec::new(), Vec::new()];
    let mut points = [Vec::new(), Vec::new()];
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        app.pump();
        for evt in rx.try_iter() {
            match evt {
                AppEvent::FrameReceived { device_id, frame }
                    if frame.direction == Direction::Rx =>
                {
                    raw[usize::from(device_id == b)].extend(frame.raw)
                }
                AppEvent::FrameReceived { device_id, frame }
                    if frame.direction == Direction::Tx =>
                {
                    assert!(device_id == a || device_id == b);
                    sent[usize::from(device_id == b)].extend(frame.raw)
                }
                AppEvent::TextLine {
                    device_id,
                    direction: Direction::Rx,
                    line,
                } => lines[usize::from(device_id == b)].push(line),
                AppEvent::PlotPoint {
                    device_id,
                    channel,
                    generation,
                    value,
                    ..
                } => points[usize::from(device_id == b)].push((channel, generation, value)),
                AppEvent::Error { error, .. } => panic!("{error:?}"),
                _ => {}
            }
        }
        if raw[0].len() >= to_a.len()
            && raw[1].len() >= to_b.len()
            && sent[0].len() >= to_b.len()
            && sent[1].len() >= to_a.len()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    app.disconnect(a).unwrap();
    app.disconnect(b).unwrap();
    assert_eq!(sent[0], to_b);
    assert_eq!(sent[1], to_a);
    assert_eq!(raw[0], to_a);
    assert_eq!(raw[1], to_b);
    assert_eq!(lines[0], ["temp=23.5", "humidity=40"]);
    assert_eq!(lines[1], ["humidity=41", "temp=99"]);
    assert_eq!(points[0], [("temp".to_owned(), ga, 23.5)]);
    assert_eq!(points[1], [("humidity".to_owned(), gb, 41.)]);
}

/// Real Windows virtual loopback. Never run alongside another owner of COM9/10.
#[cfg(windows)]
#[test]
#[ignore = "requires JANUS_TEST_PAIR=COM9:COM10 and exclusive access"]
fn uart_timer_virtual_benchmark() {
    use janus_services::ServiceMode::Hardware;
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let mut app = AppService::with_mode(Hardware);
    let params = |port: &str| ConnectParams {
        port_name: port.into(),
        baud_rate: 115_200,
        ..Default::default()
    };
    // Ordinary serial opens are exclusive. If either fails, do not retry or
    // try a different endpoint. Dropping AppService releases our own first port.
    let a = app.connect(params("COM9")).expect("exclusive COM9");
    let b = app.connect(params("COM10")).expect("exclusive COM10");
    let tx_key = app.session_key(a).unwrap();
    let rx_key = app.session_key(b).unwrap();
    let events = app.subscribe(EventFilter::all());
    let hardware = app.wakeups();
    let timers = app.take_automation_timer_wake().unwrap();
    for (ms, samples, record) in [(100, 120, *b"j100\n"), (10, 500, *b"j010\n")] {
        measure_uart_timer(
            &mut app, tx_key, rx_key, &events, &hardware, &timers, ms, samples, record,
        );
    }
    app.disconnect(a).unwrap();
    app.disconnect(b).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while app.session_key(a).is_some() || app.session_key(b).is_some() {
        assert!(Instant::now() < until, "fixture COM9/10 did not release");
        app.dispatch_ready();
        let _ = hardware.recv_timeout(Duration::from_millis(20));
    }
    println!("COM9 and COM10 closed; both session keys retired");
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn measure_uart_timer(
    app: &mut AppService,
    tx_key: janus_services::SessionKey,
    rx_key: janus_services::SessionKey,
    events: &std::sync::mpsc::Receiver<AppEvent>,
    hardware: &flume::Receiver<()>,
    timers: &flume::Receiver<()>,
    ms: u64,
    samples: usize,
    record: [u8; 5],
) {
    use janus_services::{SendRequest, TransportEvent, automation::AutomationState};
    const WARMUP: usize = 10;
    let count = WARMUP + samples;
    let period = Duration::from_millis(ms);
    let start = Instant::now();
    let stop_at = start + period * (count as u32 * 3) + Duration::from_secs(55);
    let id = app
        .automation_start(
            tx_key,
            SendRequest::bytes(record),
            period,
            Some(count as u64),
            false,
            start,
        )
        .unwrap();
    let mut admitted = Vec::with_capacity(count);
    let mut tx = Vec::with_capacity(count);
    let mut rx = Vec::with_capacity(count);
    let mut partial = Vec::with_capacity(record.len());
    let mut previous_id = None;
    let mut last_rx: Option<Instant> = None;
    loop {
        app.dispatch_ready();
        for event in events.try_iter() {
            match event {
                AppEvent::Transport {
                    session,
                    event: TransportEvent::Data { packet, request_id },
                    ..
                } if session == tx_key && packet.direction == Direction::Tx => {
                    let request = request_id.expect("TX without request identity");
                    assert!(previous_id.is_none_or(|previous| request > previous));
                    previous_id = Some(request);
                    assert_eq!(&*packet.payload, &record);
                    tx.push(packet.timestamp);
                }
                AppEvent::Transport {
                    session,
                    event: TransportEvent::Data { packet, .. },
                    ..
                } if session == rx_key && packet.direction == Direction::Rx => {
                    for &byte in packet.payload.iter() {
                        partial.push(byte);
                        assert!(partial.len() <= record.len(), "unexpected record length");
                        if byte == b'\n' {
                            assert_eq!(partial, record);
                            rx.push(packet.timestamp);
                            last_rx = Some(Instant::now());
                            partial.clear();
                        }
                    }
                }
                AppEvent::Error { error, .. } => panic!("timer fixture error: {error:?}"),
                _ => {}
            }
        }
        assert!(
            tx.len() <= count && rx.len() <= count,
            "unexpected duplicate records"
        );
        let now = Instant::now();
        assert!(
            now < stop_at,
            "period {ms}ms: stalled (submitted/tx/rx={}/{}/{})",
            admitted.len(),
            tx.len(),
            rx.len()
        );
        app.automation_tick_timers(now);
        let state = app.automation_snapshot(tx_key).unwrap();
        assert_eq!(state.id, id);
        assert!(state.submitted - state.written <= 1);
        if state.submitted as usize > admitted.len() {
            assert_eq!(
                state.submitted as usize,
                admitted.len() + 1,
                "catch-up burst"
            );
            admitted.push(now);
        }
        assert!(
            matches!(
                state.state,
                AutomationState::Running | AutomationState::Completed
            ),
            "{state:?}"
        );
        let finish = last_rx
            .filter(|_| rx.len() == count)
            .map(|t| t + period * 2);
        if state.state == AutomationState::Completed
            && tx.len() == count
            && finish.is_some_and(|t| now >= t)
        {
            break;
        }
        let deadline = app
            .automation_timer_next_wake()
            .into_iter()
            .chain(finish.filter(|t| *t > now))
            .fold(stop_at, Instant::min);
        let _ = flume::Selector::new()
            .recv(hardware, |_| ())
            .recv(timers, |_| ())
            .wait_timeout(deadline.saturating_duration_since(Instant::now()));
    }
    assert_eq!((admitted.len(), tx.len(), rx.len()), (count, count, count));
    assert!(partial.is_empty());
    // Constant payload means content/length/count are exact; TX is additionally
    // correlated by monotonic request IDs; repeated peer records are not uniquely
    // numbered. Records in a coalesced read share that chunk's timestamp.
    // Skips are inferred from the original grid, not a transport counter.
    let inferred_slots =
        admitted.last().unwrap().duration_since(start).as_nanos() / period.as_nanos();
    let inferred_skipped = inferred_slots.saturating_sub(count as u128);
    println!(
        "{ms}ms target; warmup={WARMUP}, sample={samples}, submitted={count}, completed_tx={count}, peer_rx={count}, inferred_skipped_grid_slots={inferred_skipped}"
    );
    for (label, items) in [
        ("admission", &admitted),
        ("tx_complete", &tx),
        ("peer_receive", &rx),
    ] {
        let intervals: Vec<_> = items[WARMUP..]
            .windows(2)
            .map(|pair| pair[1].duration_since(pair[0]).as_secs_f64() * 1000.0)
            .collect();
        let jitter: Vec<_> = intervals.iter().map(|v| (v - ms as f64).abs()).collect();
        print_timing(label, intervals);
        print_timing("  absolute_deviation", jitter);
    }
    let delta_ms = |left: Instant, right: Instant| {
        if right >= left {
            right.duration_since(left).as_secs_f64() * 1000.0
        } else {
            -left.duration_since(right).as_secs_f64() * 1000.0
        }
    };
    print_timing(
        "admission_to_tx_complete",
        admitted[WARMUP..]
            .iter()
            .zip(&tx[WARMUP..])
            .map(|(&a, &t)| delta_ms(a, t))
            .collect(),
    );
    // Peer may read data before write-side FlushFileBuffers completes.
    print_timing(
        "tx_complete_to_peer_receive_signed",
        tx[WARMUP..]
            .iter()
            .zip(&rx[WARMUP..])
            .map(|(&t, &r)| delta_ms(t, r))
            .collect(),
    );
}

#[cfg(windows)]
fn print_timing(label: &str, mut values: Vec<f64>) {
    values.sort_by(f64::total_cmp);
    let pct = |p: usize| values[(values.len() * p).div_ceil(100) - 1];
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    println!(
        "  {label}: mean={mean:.3} min={:.3} p50={:.3} p95={:.3} p99={:.3} max={:.3} ms",
        values[0],
        pct(50),
        pct(95),
        pct(99),
        values.last().unwrap()
    );
}

/// Tests the ordered, session-keyed control path, not the direct UART driver.
#[cfg(windows)]
#[test]
#[ignore = "requires JANUS_TEST_PAIR=COM9:COM10 and exclusive access"]
fn uart_session_line_control() {
    use janus_services::{Control, SerialLineControl, TransportEvent};
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let mut app = AppService::with_mode(ServiceMode::Hardware);
    let rx = app.subscribe(EventFilter::all());
    let [a, b] = ["COM9", "COM10"].map(|port| {
        let id = app
            .connect(ConnectParams {
                port_name: port.into(),
                ..Default::default()
            })
            .unwrap();
        app.session_key(id).unwrap()
    });
    let run = |app: &mut AppService, key, cmd| {
        let request = app.execute(key, cmd).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut read = None;
        loop {
            app.pump();
            for message in rx.try_iter() {
                if let AppEvent::Transport { session, event, .. } = message
                    && session == key
                {
                    match event {
                        TransportEvent::SerialLinesRead { request_id, status }
                            if request_id == request =>
                        {
                            assert!(read.replace(status).is_none());
                        }
                        TransportEvent::CommandCompleted { request_id, result }
                            if request_id == request =>
                        {
                            result.unwrap();
                            return read;
                        }
                        _ => {}
                    }
                }
            }
            assert!(Instant::now() < deadline, "no matching line-control result");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    for level in [false, true, false] {
        assert!(
            run(
                &mut app,
                a,
                Control::SetSerialLine(SerialLineControl::Dtr(level))
            )
            .is_none()
        );
        assert!(
            run(
                &mut app,
                a,
                Control::SetSerialLine(SerialLineControl::Rts(level))
            )
            .is_none()
        );
        let status = run(&mut app, b, Control::ReadSerialLines).expect("status before completion");
        assert_eq!((status.cts, status.dsr, status.dcd), (level, level, level));
    }
    app.disconnect(a.session_id).unwrap();
    assert!(app.execute(a, Control::ReadSerialLines).is_err());
    app.disconnect(b.session_id).unwrap();
}

/// Actual Windows virtual pair; confirms driver acceptance/readback and exact
/// session command results, not electrical handshake/backpressure timing.
#[cfg(windows)]
#[test]
#[ignore = "requires JANUS_TEST_PAIR=COM9:COM10 and exclusive access"]
fn uart_flow_modes_configure_and_legacy_framing_preserves_mode() {
    use janus_services::{Control, SerialFlowControl as Flow, SerialLineControl, TransportEvent};
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let mut app = AppService::with_mode(ServiceMode::Hardware);
    let rx = app.subscribe(EventFilter::all());
    let config = |port: &str, flow| ConnectParams {
        port_name: port.into(),
        flow_control: flow,
        ..Default::default()
    };
    let b = app.connect(config("COM10", Flow::None)).unwrap();
    let b = app.session_key(b).unwrap();
    let command = |app: &mut AppService, key, cmd| {
        let request = app.execute(key, cmd).expect("exact live command accepted");
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            app.pump();
            for message in rx.try_iter() {
                if let AppEvent::Transport {
                    session,
                    event: TransportEvent::CommandCompleted { request_id, result },
                    ..
                } = message
                    && session == key
                    && request_id == request
                {
                    return result;
                }
            }
            assert!(Instant::now() < until, "missing exact command completion");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    command(
        &mut app,
        b,
        Control::SetSerialLine(SerialLineControl::Rts(true)),
    )
    .unwrap();
    for mode in [Flow::None, Flow::XonXoff, Flow::RtsCts] {
        let a = app
            .connect(config("COM9", mode))
            .expect("driver must accept exact requested opening mode");
        let a = app.session_key(a).unwrap();
        let hw = mode == Flow::RtsCts;
        let try_rts = |app: &mut AppService, level| {
            command(
                app,
                a,
                Control::SetSerialLine(SerialLineControl::Rts(level)),
            )
        };
        assert_eq!(
            try_rts(&mut app, false).is_err(),
            hw,
            "manual RTS exclusivity after open {mode:?}"
        );
        if !hw {
            try_rts(&mut app, true).unwrap();
            try_rts(&mut app, false).unwrap();
        }
        // Legacy four-field API must preserve hardware flow even though its
        // internal placeholder has default flow None. Explicit None below is
        // a different command and restores manual RTS.
        let mut framing = config("COM9", Flow::None);
        framing.baud_rate = 57_600;
        command(
            &mut app,
            a,
            Control::ConfigureSerialFraming(framing.clone()),
        )
        .unwrap();
        assert_eq!(
            try_rts(&mut app, true).is_err(),
            hw,
            "legacy framing changed flow mode"
        );
        command(
            &mut app,
            a,
            Control::ConfigureSerial(config("COM9", Flow::None)),
        )
        .unwrap();
        try_rts(&mut app, true).unwrap();
        try_rts(&mut app, false).unwrap();
        command(&mut app, a, Control::ConfigureSerial(config("COM9", mode))).unwrap();
        assert_eq!(
            try_rts(&mut app, true).is_err(),
            hw,
            "manual RTS exclusivity after live configure"
        );
        let payload = format!("FLOW-{mode:?}\n");
        app.send(a.session_id, payload.as_bytes()).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        let mut got = Vec::new();
        while got.len() < payload.len() {
            app.pump();
            for msg in rx.try_iter() {
                if let AppEvent::FrameReceived { device_id, frame } = msg
                    && device_id == b.session_id
                    && frame.direction == Direction::Rx
                {
                    got.extend(frame.raw);
                }
            }
            assert!(
                Instant::now() < until,
                "virtual pair did not deliver configured payload {mode:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(got, payload.as_bytes());
        command(
            &mut app,
            a,
            Control::ConfigureSerial(config("COM9", Flow::None)),
        )
        .unwrap();
        app.disconnect(a.session_id).unwrap();
        assert!(app.session_key(a.session_id).is_none());
        println!(
            "virtual flow mode {mode:?}: exact open/reconfigure/legacy-preservation/RTS arbitration and peer payload PASS"
        );
    }
    command(
        &mut app,
        b,
        Control::SetSerialLine(SerialLineControl::Rts(false)),
    )
    .unwrap();
    app.disconnect(b.session_id).unwrap();
    assert!(app.session_key(b.session_id).is_none());
}
#[cfg(windows)]
#[test]
#[ignore = "requires JANUS_TEST_PAIR=COM9:COM10 and exclusive access"]
fn uart_dashboard_active_acquisition_pair() {
    use janus_services::{
        TransportEvent, TransportState,
        acquisition::{Action, Definition, Scheduler, Source, State},
    };
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let mut app = AppService::with_mode(ServiceMode::Hardware);
    let events = app.subscribe(EventFilter::all());
    let params = |port: &str| ConnectParams {
        port_name: port.into(),
        baud_rate: 115_200,
        ..Default::default()
    };
    let a = app.connect(params("COM9")).unwrap();
    let b = app.connect(params("COM10")).unwrap();
    let key = app.session_key(a).unwrap();
    let peer = app.session_key(b).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while [key, peer].iter().any(|k| {
        !app.live_session(*k)
            .is_some_and(|l| l.state == TransportState::Open)
    }) {
        app.pump();
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut scheduler = Scheduler::default();
    let source = Source {
        session: key,
        binding: app.stream_binding(a).unwrap(),
    };
    let command = b"janus-acq\r\n";
    let def = Definition {
        id: 1,
        slot: 1,
        interval_ms: 200,
        action: Action::RawText {
            payload: String::from_utf8(command.to_vec()).unwrap(),
        },
    };
    assert!(scheduler.start(def, source, Instant::now()));
    let mut received = Vec::new();
    let mut stopping = None;
    let end = Instant::now() + Duration::from_secs(6);
    while Instant::now() < end {
        app.pump();
        for event in events.try_iter() {
            if let AppEvent::Transport { session, event, .. } = event {
                if let TransportEvent::Data { packet, .. } = &event {
                    if session == peer && packet.direction == Direction::Rx {
                        received.extend_from_slice(&packet.payload);
                    }
                }
                scheduler.observe(session, &event, Instant::now());
            }
        }
        if stopping.is_none() && received.len() >= command.len() * 3 {
            scheduler.stop(1);
            stopping = Some(Instant::now());
        }
        scheduler.tick(&mut app, Instant::now(), |_, _| true);
        assert_ne!(scheduler.state(1), Some(State::Failed));
        if stopping.is_some_and(|t| t.elapsed() > Duration::from_millis(650)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(scheduler.state(1), Some(State::Stopped));
    assert_eq!(received, command.repeat(3));
    app.disconnect(a).unwrap();
    app.disconnect(b).unwrap();
    println!("COM9 -> COM10 scheduler 3 exact TX/RX cycles, no late send after stop");
}
