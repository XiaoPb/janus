//! Offscreen GPUI component measurements and a deterministic UI event queue.
//! Actual TCP/UART transport performance is measured separately in janus-services.
//! Mock owns only this fixture's isolated in-memory preferences; no native window,
//! hardware discovery, installed application, or real configuration is touched.
#![cfg(all(test, feature = "fixture-driver"))]

use super::{DeviceTab, JanusApp, Route, pages};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, px, size,
};
use janus_services::{AppEvent, AppService, DeviceId, Direction, ServiceMode};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

const DEVICE: DeviceId = 971_052;
const LINES: usize = 1_536;

struct Probe {
    owner: Entity<JanusApp>,
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Real production plot renderer, with one common owner and three
        // independent offscreen window trees.
        let view = self.owner.update(cx, |app, cx| {
            app.with_page_context(|context| pages::plot::render(context, &app.plot_workspace, cx))
        });
        div().size_full().child(view)
    }
}

fn setup(cx: &mut TestAppContext) -> (Entity<JanusApp>, VisualTestContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, visual) = cx.add_window_view(|window, cx| {
        let owner = cx.new(|cx| {
            JanusApp::new(
                window,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                pages::settings::Preferences::fixture(),
            )
        });
        Probe { owner }
    });
    let (owner, handle) = visual.update(|window, cx| {
        let owner = probe.read(cx).owner.clone();
        owner.update(cx, |app, cx| {
            app.goto(Route::Plot);
            app.plot_workspace.open_example();
            app.devices.push(DeviceTab {
                device_id: DEVICE,
                port_name: "fixture-only".into(),
                connected: false,
            });
            cx.notify();
        });
        (owner, window.window_handle())
    });
    (owner, VisualTestContext::from_window(handle, &visual.cx))
}

fn another_window(cx: &mut TestAppContext, owner: Entity<JanusApp>) -> VisualTestContext {
    let (_, visual) = cx.add_window_view(move |_, _| Probe { owner });
    let handle = visual.update(|window, _| window.window_handle());
    VisualTestContext::from_window(handle, &visual.cx)
}

fn queue(tx: &mpsc::Sender<AppEvent>, from: usize, count: usize) {
    for i in from..from + count {
        tx.send(AppEvent::TextLine {
            device_id: DEVICE,
            direction: Direction::Rx,
            line: format!("fixture {i:08} 00000000000000000000000000000000"),
        })
        .unwrap();
    }
}

fn processed(app: &JanusApp) -> usize {
    app.terminal_log
        .get(&DEVICE)
        .map_or(0, |log| log.len() + usize::try_from(log.dropped()).unwrap())
}

fn marker(app: &JanusApp) -> bool {
    app.devices
        .iter()
        .find(|d| d.device_id == DEVICE)
        .unwrap()
        .connected
}

fn draw(visual: &mut VisualTestContext) -> Duration {
    visual.update(|window, cx| {
        window.refresh();
        let start = Instant::now();
        window.draw(cx).clear(cx);
        let elapsed = start.elapsed();
        assert!(!window.painted_quads().is_empty());
        elapsed
    })
}

/// The queue contains no transport readiness notification. A budgeted UI
/// consumer must yield even with nonempty FIFO, retain event order, and resume
/// without waiting for another L0 event or the unrelated 100-ms ticker.
#[gpui_kit::test]
fn ui_event_budget_yields_and_resumes_without_l0_wakeup(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    let (tx, rx) = mpsc::channel();
    queue(&tx, 0, LINES);
    tx.send(AppEvent::Connected {
        device_id: DEVICE,
        transport: janus_services::TransportType::Tcp,
    })
    .unwrap();

    visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            app.events = rx;
            app.drain_events(cx.background_executor().now()).publish(cx);
            let count = processed(app);
            assert!(count > 0 && count <= 512, "one slice processed {count}");
            assert!(!marker(app), "control overtook its preceding FIFO records");
        })
    });

    // Do not manually drain. The independent continuation must own progress.
    // Simulated advancement remains below the periodic 100-ms mock ticker.
    let mut complete = false;
    for _ in 0..64 {
        visual.run_until_parked();
        complete = visual.update(|_, cx| {
            let app = owner.read(cx);
            let count = processed(app);
            if marker(app) {
                assert_eq!(count, LINES, "control overtook data");
            }
            count == LINES && marker(app)
        });
        if complete {
            break;
        }
        visual.executor().advance_clock(Duration::from_millis(1));
    }
    assert!(complete, "UI backlog was stranded without another L0 wake");
    visual.update(|_, cx| {
        let app = owner.read(cx);
        let log = app.terminal_log.get(&DEVICE).unwrap();
        for (i, line) in log.lines().iter().enumerate() {
            let ordinal = usize::try_from(log.dropped()).unwrap() + i;
            assert!(line.text.starts_with(&format!("fixture {ordinal:08} ")));
        }
    });
}

/// Visual refresh is delayed but ingestion is not. The independent timer
/// presents the final sample after a quiet interval, and control handling
/// neither waits for nor erases the pending sample deadline.
#[gpui_kit::test]
fn ui_last_sample_refreshes_without_another_transport_wake(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    let (tx, rx) = mpsc::channel();
    queue(&tx, 0, 1);
    let deadline = visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            app.events = rx;
            let now = cx.background_executor().now();
            assert!(matches!(app.drain_events(now), super::EventRefresh::None));
            assert_eq!(processed(app), 1);
            app.event_refresh.next_deadline().expect("pending display")
        })
    });
    tx.send(AppEvent::Connected {
        device_id: DEVICE,
        transport: janus_services::TransportType::Tcp,
    })
    .unwrap();
    visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            assert!(matches!(
                app.drain_events(cx.background_executor().now()),
                super::EventRefresh::General
            ));
            assert!(marker(app));
            assert_eq!(app.event_refresh.next_deadline(), Some(deadline));
        })
    });
    visual.run_until_parked();
    visual.executor().advance_clock(Duration::from_millis(15));
    visual.run_until_parked();
    visual.update(|_, cx| {
        assert_eq!(owner.read(cx).event_refresh.next_deadline(), Some(deadline));
    });
    visual.executor().advance_clock(Duration::from_millis(2));
    visual.run_until_parked();
    visual.update(|_, cx| {
        let app = owner.read(cx);
        assert_eq!(app.event_refresh.next_deadline(), None);
        assert_eq!(processed(app), 1);
        assert!(marker(app));
    });
}

/// A real local transport completes an admitted timer write. Its ACK is
/// queued in bounded L0 before the simulated timeout, while GUI events remain.
/// A timer must see the admitted completion, not fail because display is busy.
#[gpui_kit::test]
fn ui_timer_settles_queued_ack_before_timeout_with_fifo_backlog(cx: &mut TestAppContext) {
    use janus_services::{
        AppEventKind, EventFilter, SendRequest, SessionKey, TransportEvent, TransportState,
        automation::AutomationState,
    };
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut service = AppService::new();
    let ready = service.wakeups();
    let observed = service.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let wait_open = |service: &mut AppService, key: SessionKey| {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            service.dispatch_ready();
            if observed.try_iter().any(|event| {
                matches!(event,
                    AppEvent::Transport { session, event: TransportEvent::Opened, .. }
                    if session == key
                )
            }) {
                break;
            }
            ready.recv_deadline(until).expect("fixture Opened event");
        }
        assert_eq!(
            service.live_session(key).unwrap().state,
            TransportState::Open
        );
        assert_eq!(service.fixture_queued_l0_events(key), Some(0));
    };
    let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let key = service.session_key(id).unwrap();
    wait_open(&mut service, key);
    let other_listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let other_id = service
        .connect_tcp(other_listener.local_addr().unwrap())
        .unwrap();
    let (mut other_peer, _) = other_listener.accept().unwrap();
    let other_key = service.session_key(other_id).unwrap();
    wait_open(&mut service, other_key);
    // Opened state/counters can precede enqueue and capacity-one wakeups are
    // shared. Do not mistake a wake from another epoch for an admitted RX.
    while ready.try_recv().is_ok() {}
    let wait_queued = |service: &AppService, key: SessionKey, expected: usize, until: Instant| {
        loop {
            let count = service.fixture_queued_l0_events(key).expect("live epoch");
            assert!(count <= expected, "unexpected L0 events: {count}");
            if count == expected {
                break;
            }
            ready
                .recv_deadline(until)
                .expect("fixture L0 event watermark");
        }
    };
    // Deterministically demonstrate the old wake-based barrier is invalid.
    // Ordinary RX is independently admitted, yet the timer epoch has no RX.
    other_peer.write_all(b"o").unwrap();
    let until = Instant::now() + Duration::from_secs(2);
    ready.recv_deadline(until).expect("shared wake");
    wait_queued(&service, other_key, 1, until);
    assert_eq!(service.live_session(other_key).unwrap().rx_bytes, 1);
    assert_eq!(service.fixture_queued_l0_events(key), Some(0));
    // Queue the actual RX before submitting the timer write. No normal drain
    // is permitted between the observed prefix and the simulated deadline.
    peer.write_all(b"p").unwrap();
    wait_queued(&service, key, 1, Instant::now() + Duration::from_secs(2));
    assert_eq!(service.live_session(key).unwrap().rx_bytes, 1);
    let now = Instant::now();
    let run = service
        .automation_start(
            key,
            SendRequest::bytes(*b"ACK fixture"),
            Duration::from_millis(10),
            Some(1),
            true,
            now,
        )
        .unwrap();
    service.automation_tick_timers(now);
    let (_, deadline) = service
        .automation_snapshot(key)
        .unwrap()
        .pending
        .expect("admitted write");
    let mut received = [0; 11];
    peer.read_exact(&mut received).unwrap();
    assert_eq!(&received, b"ACK fixture");
    wait_queued(&service, key, 2, deadline);
    assert!(
        Instant::now() < deadline,
        "fixture completion missed real deadline"
    );
    assert_eq!(service.live_session(key).unwrap().tx_bytes, 11);
    assert_eq!(service.fixture_queued_l0_events(other_key), Some(1));

    let (owner, mut visual) = setup(cx);
    visual.update(|_, cx| {
        owner.update(cx, |app, _| {
            app.service = service;
            // Deliberately simulate the proven case: old reliable GUI FIFO still
            // needs continuation, so a generic L0 dispatch would be deferred.
            app.event_drain_pending = true;
            app.dispatch_ui_timer_ready();
            app.service.automation_tick_timers(deadline);
            let result = app.service.automation_snapshot(key).unwrap();
            assert_eq!(result.id, run);
            assert_eq!(result.state, AutomationState::Completed, "{result:?}");
            assert_eq!((result.submitted, result.written), (1, 1));
            let priority: Vec<_> = observed
                .try_iter()
                .filter_map(|event| match event {
                    AppEvent::Transport {
                        session,
                        sequence,
                        event: TransportEvent::Data { packet, .. },
                    } => Some((session, sequence, packet.direction, packet.payload.to_vec())),
                    _ => None,
                })
                .collect();
            assert_eq!(priority.len(), 2, "ordinary session must stay queued");
            assert_eq!(priority[0].0, key);
            assert_eq!(priority[0].2, Direction::Rx);
            assert_eq!(priority[0].3, b"p");
            assert_eq!(priority[1].0, key);
            assert_eq!(priority[1].1, priority[0].1 + 1);
            assert_eq!(priority[1].2, Direction::Tx);
            assert_eq!(priority[1].3, b"ACK fixture");
            assert!(app.event_dispatch_deferred);
            // With no pending timer, another priority call does not take
            // ordinary data; its deferred normal wake still owns delivery.
            app.dispatch_ui_timer_ready();
            assert!(observed.try_recv().is_err());
            app.event_drain_pending = false;
            app.dispatch_ui_ready();
            assert!(!app.event_dispatch_deferred);
            assert!(observed.try_iter().any(|event| matches!(event,
                AppEvent::Transport { session, event: TransportEvent::Data { packet, .. }, .. }
                if session == other_key && packet.payload.as_ref() == b"o"
            )));
        })
    });
}

/// A GUI FIFO deliberately stays nonempty across several cooperative
/// slices. Even without a timer or a new wake, each other ready L0 session
/// must make sparse progress instead of waiting for an empty display queue.
#[gpui_kit::test]
fn ui_ordinary_sessions_make_progress_during_sustained_fifo_backlog(cx: &mut TestAppContext) {
    use janus_services::{AppEventKind, EventFilter, TransportEvent, TransportState};
    use std::{io::Write, net::TcpListener};
    let mut service = AppService::new();
    let ready = service.wakeups();
    let mut keys = Vec::new();
    let mut peers = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    for _ in 0..2 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        let key = service.session_key(id).unwrap();
        while !service
            .live_session(key)
            .is_some_and(|s| s.state == TransportState::Open)
        {
            service.dispatch_ready();
            assert!(Instant::now() < deadline);
            let _ = ready.recv_timeout(Duration::from_millis(2));
        }
        keys.push(key);
        peers.push(peer);
    }
    service.dispatch_ready();
    while ready.try_recv().is_ok() {
        service.dispatch_ready();
    }
    let observed = service.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    for (i, peer) in peers.iter_mut().enumerate() {
        peer.write_all(&[i as u8]).unwrap();
        ready
            .recv_timeout(Duration::from_secs(2))
            .expect("ordinary L0 readiness");
    }
    let (owner, mut visual) = setup(cx);
    let (tx, rx) = mpsc::channel();
    queue(&tx, 0, 20_000);
    visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            app.service = service;
            app.events = rx;
            app.event_drain_pending = true;
            let mut found = Vec::new();
            for round in 0..18 {
                app.dispatch_ui_ready();
                let _ = app.drain_events(cx.background_executor().now());
                assert!(
                    app.event_drain_pending,
                    "fixture unexpectedly exhausted backlog"
                );
                for event in observed.try_iter() {
                    if let AppEvent::Transport {
                        session,
                        event: TransportEvent::Data { packet, .. },
                        ..
                    } = event
                    {
                        found.push((session, packet.payload.to_vec()));
                    }
                }
                if round == 7 {
                    assert!(
                        found.is_empty(),
                        "ordinary allowance occurred before eight completed slices"
                    );
                }
                if round == 8 {
                    assert_eq!(
                        found,
                        [(keys[0], vec![0])],
                        "first ordinary turn missing or drained more than one"
                    );
                }
            }
            assert_eq!(found, [(keys[0], vec![0]), (keys[1], vec![1])]);
        })
    });
}

fn stats(label: &str, values: &mut [f64]) {
    values.sort_by(f64::total_cmp);
    let p = |q: usize| values[(values.len() * q).div_ceil(100) - 1];
    eprintln!(
        "v052-ui-offscreen {label}: n={} p50_ms={:.3} p95_ms={:.3} p99_ms={:.3} max_ms={:.3}",
        values.len(),
        p(50),
        p(95),
        p(99),
        values.last().unwrap(),
    );
}

/// Deliberately fixed number of iterations for comparable A/B measurements.
/// The injected display lines exercise the actual FIFO/drain and terminal
/// history, while the real plot renderer draws all three component trees.
/// Draw timing is synchronous CPU elapsed time, NOT native display FPS.
#[gpui_kit::test]
#[ignore = "opt-in isolated offscreen GPUI CPU benchmark"]
fn ui_three_windows_resize_and_drain_baseline(cx: &mut TestAppContext) {
    const ITERATIONS: usize = 90;
    const BATCH: usize = 512;
    let (owner, mut primary) = setup(cx);
    let mut secondary = another_window(cx, owner.clone());
    let mut tertiary = another_window(cx, owner.clone());
    let (tx, rx) = mpsc::channel();
    primary.update(|_, cx| owner.update(cx, |app, _| app.events = rx));

    let mut drain_ms = Vec::new();
    let mut iteration_ms = Vec::new();
    let mut frame_ms = [Vec::new(), Vec::new(), Vec::new()];
    let mut maximum_backlog = 0;
    let mut sent = 0;
    for step in 0..ITERATIONS {
        let start = Instant::now();
        queue(&tx, sent, BATCH);
        sent += BATCH;
        let drain = Instant::now();
        let count = primary.update(|_, cx| {
            owner.update(cx, |app, cx| {
                app.drain_events(cx.background_executor().now()).publish(cx);
                processed(app)
            })
        });
        drain_ms.push(drain.elapsed().as_secs_f64() * 1000.);
        maximum_backlog = maximum_backlog.max(sent - count);

        for (which, visual) in [&mut primary, &mut secondary, &mut tertiary]
            .into_iter()
            .enumerate()
        {
            // A test-window resize changes actual component viewport geometry,
            // not presentation timing or a native OS drag.
            visual.simulate_resize(size(
                px(880. + ((step + which * 7) % 13) as f32 * 12.),
                px(620. + ((step + which * 3) % 9) as f32 * 8.),
            ));
            frame_ms[which].push(draw(visual).as_secs_f64() * 1000.);
        }
        primary.run_until_parked();
        primary.executor().advance_clock(Duration::from_millis(16));
        iteration_ms.push(start.elapsed().as_secs_f64() * 1000.);
    }

    // Drain all remaining admitted input for a like-for-like completeness
    // comparison, even if the new scheduler requires more than one slice.
    let tail = Instant::now();
    for _ in 0..sent {
        let count = primary.update(|_, cx| {
            owner.update(cx, |app, cx| {
                app.drain_events(cx.background_executor().now()).publish(cx);
                processed(app)
            })
        });
        if count == sent {
            break;
        }
    }
    primary.update(|_, cx| {
        let app = owner.read(cx);
        assert_eq!(processed(app), sent);
        let log = app.terminal_log.get(&DEVICE).unwrap();
        assert_eq!(
            log.lines().back().unwrap().text.split_whitespace().nth(1),
            Some(format!("{:08}", sent - 1).as_str())
        );
        eprintln!(
            "v052-ui-offscreen events={sent} pending_after_slice_peak={maximum_backlog} retained={} explicit_history_dropped={} tail_ms={:.3}",
            log.len(),
            log.dropped(),
            tail.elapsed().as_secs_f64() * 1000.
        );
    });
    stats("drain", &mut drain_ms);
    stats("resize-and-three-draws", &mut iteration_ms);
    for (window, values) in frame_ms.iter_mut().enumerate() {
        stats(&format!("window-{window}-draw"), values);
    }
}
