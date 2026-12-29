//! Explicit loopback benchmark. The clock here must be wall time, not GPUI's test scheduler.
use super::*;
use std::{
    io::Write,
    thread,
    time::{Duration, Instant},
};

struct Pair(Entity<JanusApp>);
impl Render for Pair {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |app, cx| {
            stack()
                .size_full()
                .children(app.protocol_panel.live.desk.tabs.iter().enumerate().map(
                    |(lane, tab)| {
                        render(app, tab, Tokens::LIGHT, cx)
                            .debug_selector(move || format!("board-{lane}"))
                    },
                ))
        })
    }
}

const RATE: usize = 100;
const CHANNELS: usize = 32;
fn value(lane: usize, frame: usize, channel: usize) -> f32 {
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
    let (probe, visual) = cx.add_window_view(|win, cx| {
        Pair(cx.new(|cx| {
            JanusApp::new(
                win,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        }))
    });
    let owner = visual.update(|_, cx| probe.read(cx).0.clone());
    let mut peers = Vec::new();
    visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            app.service = AppService::new();
            app.goto(Route::Protocols);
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
                let lease = Lease::read(app, b).unwrap();
                let desk = &mut app.protocol_panel.live.desk;
                desk.open(lease, None);
                let board = &mut desk.lookup(desk.current().unwrap().id).unwrap().board;
                board.feed = Feed::attach(&app.service, b);
                board.layout.cards = [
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
            }
            cx.notify();
        })
    });
    visual.simulate_resize(size(px(1920.), px(1600.)));
    draw(visual);
    draw(visual);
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
                        bytes[k * 4..k * 4 + 4].copy_from_slice(&value(lane, i, k).to_le_bytes());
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
    let mut next_log = 0;
    let mut coalesced = [0; 2];
    thread::sleep(start.saturating_duration_since(Instant::now()));
    while start.elapsed() < due(frames) || checked != [frames; 2] {
        let before = Instant::now();
        assert!(
            before.duration_since(start) < due(frames) + Duration::from_secs(10),
            "drain timeout: {checked:?}"
        );
        let old = checked;
        visual.update(|_, cx| {
            owner.update(cx, |app, cx| {
                app.service.pump();
                for (lane, tab) in app.protocol_panel.live.desk.tabs.iter_mut().enumerate() {
                    tab.board.refresh(&app.service);
                    let feed = tab.board.feed.as_ref().unwrap();
                    assert!(!feed.closed());
                    assert_eq!(feed.lost(), 0);
                    let count = feed.rows().next_back().map_or(0, |r| r.seq as usize);
                    for r in feed.rows().rev().take(count - checked[lane]) {
                        let i = r.seq as usize - 1;
                        assert_eq!(r.fields.len(), CHANNELS);
                        for (k, (key, n)) in r.fields.iter().enumerate() {
                            assert_eq!(*key, format!("CH{}", k + 1));
                            assert_eq!(*n, value(lane, i, k) as f64);
                        }
                    }
                    checked[lane] = count;
                }
                cx.notify();
            })
        });
        draw(visual);
        draws += 1;
        let elapsed = start.elapsed();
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
    let top = visual.debug_bounds("board-0").unwrap();
    let bottom = visual.debug_bounds("board-1").unwrap();
    assert!(
        top.size.height > px(0.)
            && bottom.size.height > px(0.)
            && top.bottom() <= bottom.top()
            && bottom.bottom() <= px(1600.)
    );
    let mut result = create("result.csv");
    writeln!(result,"lane,elapsed_ms,frames,fields,draws,coalesced,p50_us,p95_us,p99_us,max_us,send_p95_us,history_evictions,errors").unwrap();
    let mut pass = true;
    for (lane, sender) in senders.into_iter().enumerate() {
        let (_peer, mut jitter) = sender.join().unwrap();
        let summary = visual.update(|_, cx| {
            let app = owner.read(cx);
            app.service
                .protocol_summary(app.protocol_panel.live.desk.tabs[lane].lease.binding)
                .unwrap()
        });
        assert_eq!(summary.records, frames as u64);
        assert_eq!(summary.numeric_fields, (frames * CHANNELS) as u64);
        assert_eq!(summary.errors, 0);
        let l = &mut latency[lane];
        let p95 = percentile(l, 95);
        pass &= p95 <= 200_000;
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
    assert!(pass, "presentation P95 exceeded 200 ms");
}
