//! Explicit loopback benchmark. The clock here must be wall time, not GPUI's test scheduler.
use super::*;
use std::{
    io::Write,
    thread,
    time::{Duration, Instant},
};

type Counter<T> = std::rc::Rc<std::cell::Cell<T>>;
struct Pair(
    Entity<JanusApp>,
    Counter<usize>,
    Counter<Option<[usize; 2]>>,
    Counter<[usize; 2]>,
    u32,
);
impl Render for Pair {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.1.set(self.1.get() + 1);
        self.0.update(cx, |app, cx| {
            if app.route == Route::Dashboard {
                let board = crate::pages::dashboard::render(app, win, Tokens::LIGHT, cx);
                if self.2.get().is_some() {
                    let seq = std::array::from_fn(|lane| {
                        app.dashboard.soak_feed(lane).watermark().0 as usize
                    });
                    self.2.set(Some(seq));
                    self.3.set(std::array::from_fn(|lane| {
                        if seq[lane] < 2 {
                            return 0;
                        }
                        app.dashboard
                            .soak_mixed_marks(lane, seq[lane], RATE, self.4)
                    }));
                }
                return board;
            }
            stack()
                .size_full()
                .children(app.protocol_panel.live.desk.tabs.iter().enumerate().map(
                    |(lane, tab)| {
                        render(app, tab, Tokens::LIGHT, cx)
                            .debug_selector(move || format!("board-{lane}"))
                    },
                ))
                .into_any_element()
        })
    }
}

const RATE: usize = 100;
const CHANNELS: usize = 32;
fn value(case: Case, lane: usize, frame: usize, channel: usize) -> f32 {
    if matches!(case, Case::Mixed | Case::Expanded) {
        // One calibrated gravity vector, opposite yaw rates, and distinct
        // bin-centred quadrature pairs for the XY and 128-sample FFT cards.
        match channel {
            0 | 1 | 3 | 4 => return 0.,
            2 => return 512.,
            5 => return if lane == 0 { 1440. } else { -1440. },
            6 | 7 => {
                let period = 16usize >> lane;
                let phase = std::f64::consts::TAU * (frame % period) as f64 / period as f64;
                return (3 + lane) as f32
                    * if channel == 6 {
                        phase.sin()
                    } else {
                        phase.cos()
                    } as f32;
            }
            12 if case == Case::Expanded => {
                return 30. + lane as f32 + (frame % 128) as f32 / 4096.;
            }
            13 if case == Case::Expanded => {
                return 110. + lane as f32 + (frame % 128) as f32 / 4096.;
            }
            14 if case == Case::Expanded => return (frame % 128) as f32 / 16.,
            15 if case == Case::Expanded => return (frame % 64) as f32 / 16.,
            16 if case == Case::Expanded => return lane as f32 + (frame % 32) as f32 / 16.,
            _ => {}
        }
    }
    let x = (frame * CHANNELS + channel + 1) as f32;
    if lane == 0 { x } else { -x }
}
fn due(n: usize) -> Duration {
    Duration::from_millis((n * 1000 / RATE) as u64)
}

fn percentile(samples: &mut [u64], rank: usize) -> u64 {
    samples.sort_unstable();
    samples[(samples.len() * rank).div_ceil(100) - 1]
}

#[gpui_kit::test]
#[ignore = "explicit 30 minute loopback soak; run with scripts/test-dashboard-soak.ps1"]
fn dual_dashboard_soak(cx: &mut TestAppContext) {
    run(cx, Case::Legacy)
}
#[gpui_kit::test]
#[ignore = "explicit software loopback only, scripts/test-dashboard-soak.ps1 -Workspace"]
fn dual_workspace_soak(cx: &mut TestAppContext) {
    run(cx, Case::Workspace)
}
#[gpui_kit::test]
#[ignore = "software loopback baseline with verification cursors only"]
fn dual_baseline_soak(cx: &mut TestAppContext) {
    run(cx, Case::Baseline)
}

#[gpui_kit::test]
#[ignore = "software loopback stress with twelve four-line plots"]
fn dual_four_line_soak(cx: &mut TestAppContext) {
    run(cx, Case::FourLine)
}

#[gpui_kit::test]
#[ignore = "explicit software loopback with P1 widgets, scripts/test-dashboard-soak.ps1 -Mixed"]
fn dual_mixed_soak(cx: &mut TestAppContext) {
    run(cx, Case::Mixed)
}

#[gpui_kit::test]
#[ignore = "explicit software loopback with offline map, XYZ and waterfall, scripts/test-dashboard-soak.ps1 -Expanded"]
fn dual_expanded_soak(cx: &mut TestAppContext) {
    run(cx, Case::Expanded)
}

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Baseline,
    Legacy,
    Workspace,
    FourLine,
    Mixed,
    Expanded,
}
fn assert_workload_geometry(
    visual: &mut VisualTestContext,
    owner: &Entity<JanusApp>,
    case: Case,
    stride: u32,
    viewport_height: f32,
) {
    if case == Case::Baseline {
        return;
    }
    if case == Case::Legacy {
        let top = visual
            .debug_bounds("board-0")
            .expect("legacy board 0 visible");
        let bottom = visual
            .debug_bounds("board-1")
            .expect("legacy board 1 visible");
        assert!(
            top.size.height > px(0.)
                && bottom.size.height > px(0.)
                && top.bottom() <= bottom.top()
                && bottom.bottom() <= px(viewport_height)
        );
        return;
    }
    let selectors = [
        "board-move-1",
        "board-move-2",
        "board-move-3",
        "board-move-4",
        "board-move-5",
        "board-move-6",
        "board-move-7",
        "board-move-8",
        "board-move-9",
        "board-move-10",
        "board-move-11",
        "board-move-12",
        "board-move-13",
        "board-move-14",
        "board-move-15",
        "board-move-16",
        "board-move-17",
        "board-move-18",
    ];
    let cards = visual.update(|_, cx| owner.read(cx).dashboard.soak_card_heights());
    assert_eq!(cards.len(), (stride * 2) as usize);
    let mut bounds = Vec::with_capacity(cards.len());
    for ((id, height), selector) in cards.into_iter().zip(selectors) {
        assert_eq!(id as usize, bounds.len() + 1);
        let header = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("benchmark card {id} is not rendered"));
        assert!(
            header.size.width > px(0.)
                && header.size.height > px(0.)
                && header.top() >= px(0.)
                // Conservative full-card check: the actual tile starts
                // before its header due to the normal card inset.
                && header.top() + px(height) <= px(viewport_height),
            "benchmark card {id} not fully visible: header={header:?}, height={height}, viewport={viewport_height}"
        );
        bounds.push(header);
    }
    assert!(bounds.first().unwrap().bottom() <= bounds.last().unwrap().top());
}

fn run(cx: &mut TestAppContext, case: Case) {
    let workspace = matches!(
        case,
        Case::Workspace | Case::FourLine | Case::Mixed | Case::Expanded
    );
    let mixed = matches!(case, Case::Mixed | Case::Expanded);
    let expanded = case == Case::Expanded;
    let stride = if expanded { 9 } else { 6 };
    let mut verification = Vec::new();
    let smoke = std::env::var_os("JANUS_DASHBOARD_SOAK_SMOKE").is_some();
    let seconds = if smoke { 8 } else { 1800 };
    let frames = seconds * RATE;
    let output = std::path::PathBuf::from(
        std::env::var_os("JANUS_DASHBOARD_SOAK_DIR").expect("use the soak script"),
    );
    let create = |name: &str| std::fs::File::create_new(output.join(name)).unwrap();
    writeln!(create("pid"), "{}", std::process::id()).unwrap();
    let mut log = create("progress.csv");
    writeln!(log, "elapsed_ms,draws,a,b,last_a_us,last_b_us").unwrap();
    cx.update(|cx| gpui_kit::init(cx));
    let renders = std::rc::Rc::new(std::cell::Cell::new(0));
    let displayed = Counter::new(std::cell::Cell::new(None));
    let fft_displayed = Counter::new(std::cell::Cell::new([0; 2]));
    let (probe, visual) = cx.add_window_view(|win, cx| {
        Pair(
            cx.new(|cx| {
                JanusApp::new(
                    win,
                    cx,
                    AppService::with_mode(ServiceMode::Mock),
                    crate::pages::settings::Preferences::fixture(),
                )
            }),
            renders.clone(),
            displayed.clone(),
            fft_displayed.clone(),
            stride,
        )
    });
    let owner = visual.update(|_, cx| probe.read(cx).0.clone());
    let mut peers = Vec::new();
    visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            app.service = AppService::new();
            if workspace {
                app.events = app.service.subscribe(janus_services::EventFilter::all())
            }
            app.goto(if workspace {
                Route::Dashboard
            } else {
                Route::Protocols
            });
            for _ in 0..2 {
                let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
                let id = app
                    .service
                    .connect_tcp(listener.local_addr().unwrap())
                    .unwrap();
                let (mut peer, _) = listener.accept().unwrap();
                peer.set_nodelay(true).unwrap();
                peer.set_write_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let b = app
                    .service
                    .bind_protocol(
                        app.service.stream_binding(id).unwrap(),
                        "justfloat",
                        1,
                        None,
                    )
                    .unwrap();
                peer.write_all(&f32::INFINITY.to_le_bytes()).unwrap();
                peers.push(peer);
                let cards = [
                    Kind::Latest,
                    Kind::Trend,
                    Kind::Stats,
                    Kind::Table,
                    Kind::Gauge,
                    Kind::Trend,
                ]
                .into_iter()
                .zip([1, 2, 8, 16, 24, 32])
                .map(|(kind, n)| Card {
                    source: Source::Signal(format!("CH{n}")),
                    group: Group::Generic,
                    kind,
                    span: 8,
                })
                .collect();
                if workspace {
                    app.dashboard.soak_attach(
                        &app.service,
                        b,
                        cards,
                        case == Case::FourLine,
                        mixed.then_some(RATE),
                        expanded,
                    );
                } else if case == Case::Baseline {
                    verification.push((b, Feed::attach(&app.service, b).unwrap()));
                } else {
                    let lease = Lease::read(app, b).unwrap();
                    let desk = &mut app.protocol_panel.live.desk;
                    desk.open(lease, None);
                    let board = &mut desk.lookup(desk.current().unwrap().id).unwrap().board;
                    board.feed = Feed::attach(&app.service, b);
                    board.layout.cards = cards;
                }
            }
            cx.notify();
        })
    });
    // Two 12-row motion cards require six additional 40px grid steps.
    let viewport_height = if expanded {
        3000.
    } else if mixed {
        1840.
    } else {
        1600.
    };
    visual.simulate_resize(size(px(1920.), px(viewport_height)));
    draw(visual);
    draw(visual);
    // Fail before the timed run if virtualization removes any requested
    // renderer; never benchmark a silently smaller set of cards.
    assert_workload_geometry(visual, &owner, case, stride, viewport_height);
    let start = Instant::now() + Duration::from_millis(200);
    let senders: Vec<_> = peers
        .into_iter()
        .enumerate()
        .map(|(lane, mut peer)| {
            thread::spawn(move || {
                let mut jitter = Vec::with_capacity(frames);
                for i in 0..frames {
                    let deadline = start + due(i);
                    thread::sleep(deadline.saturating_duration_since(Instant::now()));
                    let mut bytes = [0u8; 132];
                    for k in 0..CHANNELS {
                        bytes[k * 4..k * 4 + 4]
                            .copy_from_slice(&value(case, lane, i, k).to_le_bytes());
                    }
                    bytes[128..].copy_from_slice(&f32::INFINITY.to_le_bytes());
                    peer.write_all(&bytes).unwrap();
                    jitter.push(deadline.elapsed().as_micros() as u64);
                }
                (peer, jitter)
            })
        })
        .collect();
    let mut checked = [0usize; 2];
    let mut latency = [Vec::with_capacity(frames), Vec::with_capacity(frames)];
    let mut draws = 0;
    let initial_renders = renders.get();
    let mut next_log = 0;
    let mut next_tick = start;
    let mut coalesced = [0; 2];
    let mut last_fft = [0; 2];
    let mut updates = [0; 2];
    let mut max_lag = [0; 2];
    let mut clock = start;
    if mixed {
        displayed.set(Some([0; 2]));
    }
    thread::sleep(start.saturating_duration_since(Instant::now()));
    while start.elapsed() < due(frames) || checked != [frames; 2] {
        let before = Instant::now();
        assert!(
            before.duration_since(start) < due(frames) + Duration::from_secs(10),
            "drain timeout: {checked:?}"
        );
        let old = checked;
        let rendered_before = renders.get();
        if mixed {
            // Drive the test executor by elapsed wall time only. The actual
            // FFT completion may notify and render in addition to our draw.
            visual
                .executor()
                .advance_clock(before.saturating_duration_since(clock));
            clock = before;
            visual.run_until_parked();
        }
        visual.update(|_, cx| {
            owner.update(cx, |app, cx| {
                app.service.pump();
                if workspace {
                    let now = Instant::now();
                    // Active executor callbacks schedule against GPUI's clock.
                    // Wall-clock fixture setup time must not shift deadlines.
                    let refresh = if mixed {
                        cx.background_executor().now()
                    } else {
                        now
                    };
                    let _ = app.drain_event_slice(now, refresh);
                    if !mixed && now >= next_tick {
                        app.poll_board(cx);
                        next_tick = now + Duration::from_millis(100)
                    }
                }
                for lane in 0..2 {
                    let feed = if workspace {
                        app.dashboard.soak_feed(lane)
                    } else if case == Case::Baseline {
                        let feed = &mut verification[lane].1;
                        assert!(feed.refresh(&app.service));
                        &*feed
                    } else {
                        let tab = &mut app.protocol_panel.live.desk.tabs[lane];
                        tab.board.refresh(&app.service);
                        tab.board.feed.as_ref().unwrap()
                    };
                    assert!(!feed.closed());
                    assert_eq!(feed.lost(), 0);
                    let count = feed.rows().next_back().map_or(0, |r| r.seq as usize);
                    for r in feed.rows().rev().take(count - checked[lane]) {
                        let i = r.seq as usize - 1;
                        assert_eq!(r.fields.len(), CHANNELS);
                        for (k, (key, n)) in r.fields.iter().enumerate() {
                            assert_eq!(*key, format!("CH{}", k + 1));
                            assert_eq!(*n, value(case, lane, i, k) as f64);
                        }
                    }
                    checked[lane] = count;
                }
            })
        });
        // An executor wake can itself have drawn the entire board. Count
        // that draw only if both exact watermarks match this sample.
        if renders.get() == rendered_before || displayed.get() != Some(checked) {
            draw(visual);
        }
        if mixed {
            assert_eq!(displayed.get(), Some(checked));
        }
        draws += 1;
        let elapsed = start.elapsed();
        if mixed {
            for (lane, mark) in fft_displayed.get().into_iter().enumerate() {
                assert!(mark >= last_fft[lane], "regressing FFT sequence");
                if mark > last_fft[lane] {
                    last_fft[lane] = mark;
                    updates[lane] += 1;
                }
                if mark > 0 {
                    max_lag[lane] = max_lag[lane].max(checked[lane] - mark)
                }
            }
        }
        for lane in 0..2 {
            coalesced[lane] += (checked[lane] - old[lane]).saturating_sub(1);
            for i in old[lane]..checked[lane] {
                latency[lane].push((elapsed - due(i)).as_micros() as u64);
            }
        }
        if elapsed.as_secs() >= next_log {
            writeln!(
                log,
                "{},{draws},{},{},{},{}",
                elapsed.as_millis(),
                checked[0],
                checked[1],
                latency[0].last().unwrap_or(&0),
                latency[1].last().unwrap_or(&0)
            )
            .unwrap();
            next_log += 5;
        }
        thread::sleep(Duration::from_millis(16).saturating_sub(before.elapsed()));
    }
    let duration = start.elapsed();
    eprintln!(
        "draw calls={draws}, root renders={}",
        renders.get() - initial_renders
    );
    if mixed {
        assert!(renders.get() - initial_renders >= draws);
        const HEADERS: [&str; 18] = [
            "board-move-1",
            "board-move-2",
            "board-move-3",
            "board-move-4",
            "board-move-5",
            "board-move-6",
            "board-move-7",
            "board-move-8",
            "board-move-9",
            "board-move-10",
            "board-move-11",
            "board-move-12",
            "board-move-13",
            "board-move-14",
            "board-move-15",
            "board-move-16",
            "board-move-17",
            "board-move-18",
        ];
        for &name in &HEADERS[..2 * stride as usize] {
            let header = visual.debug_bounds(name).expect("visible mixed card");
            assert!(
                header.size.height > px(0.)
                    && header.top() >= px(0.)
                    && header.bottom() <= px(viewport_height),
                "{name}: {header:?}"
            );
        }
        visual.update(|_, cx| owner.read(cx).dashboard.verify_mixed_fields(stride));
        assert!(
            updates.iter().all(|n| *n >= 2),
            "FFT did not refresh during the run"
        );
        // Benchmarked latency is raw feed -> draw, never FFT publication.
        // Require a rendered final answer after the separate 250ms throttle.
        let drain = Instant::now();
        let final_fft = loop {
            assert!(
                drain.elapsed() < Duration::from_secs(3),
                "final FFT did not settle: displayed {:?}, expected {frames}",
                fft_displayed.get()
            );
            let now = Instant::now();
            visual
                .executor()
                .advance_clock(now.saturating_duration_since(clock));
            clock = now;
            visual.run_until_parked();
            // No more input or forced redraws. The worker/timer must wake
            // the normal event loop to publish the final transform.
            let marks = fft_displayed.get();
            if marks == [frames; 2] {
                break marks;
            }
            thread::sleep(Duration::from_millis(8));
        };
        let mut stats = create("spectra.csv");
        writeln!(stats,"lane,updates_during_run,last_seq_during_run,max_lag_after_first_fft_frames,final_seq,drain_ms").unwrap();
        for lane in 0..2 {
            writeln!(
                stats,
                "{lane},{},{},{},{},{}",
                updates[lane],
                last_fft[lane],
                max_lag[lane],
                final_fft[lane],
                drain.elapsed().as_millis()
            )
            .unwrap();
        }
    } else {
        assert_eq!(
            renders.get() - initial_renders,
            draws,
            "expected one full root render per sample"
        );
    }
    assert_workload_geometry(visual, &owner, case, stride, viewport_height);
    let mut result = create("result.csv");
    writeln!(result,"lane,elapsed_ms,frames,fields,draws,coalesced,p50_us,p95_us,p99_us,max_us,send_p95_us,history_evictions,errors").unwrap();
    let mut pass = true;
    for (lane, sender) in senders.into_iter().enumerate() {
        let (_peer, mut jitter) = sender.join().unwrap();
        let summary = visual.update(|_, cx| {
            let app = owner.read(cx);
            app.service
                .protocol_summary(if workspace {
                    app.dashboard.soak_binding(lane)
                } else if case == Case::Baseline {
                    verification[lane].0
                } else {
                    app.protocol_panel.live.desk.tabs[lane].lease.binding
                })
                .unwrap()
        });
        assert_eq!(summary.records, frames as u64);
        assert_eq!(summary.numeric_fields, (frames * CHANNELS) as u64);
        assert_eq!(summary.errors, 0);
        let l = &mut latency[lane];
        let p95 = percentile(l, 95);
        pass &= if workspace {
            p95 <= 50_000 && percentile(l, 99) <= 100_000
        } else {
            p95 <= 200_000
        };
        writeln!(
            result,
            "{lane},{},{},{},{draws},{},{},{p95},{},{},{},{},{}",
            duration.as_millis(),
            summary.records,
            summary.numeric_fields,
            coalesced[lane],
            percentile(l, 50),
            percentile(l, 99),
            l.last().unwrap(),
            percentile(&mut jitter, 95),
            summary.dropped,
            summary.errors
        )
        .unwrap();
    }
    assert!(
        pass,
        "presentation latency exceeded the selected dashboard budget"
    );
}
