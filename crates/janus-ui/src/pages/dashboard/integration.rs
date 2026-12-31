use super::*;
use gpui_kit::{
    AppContext, Entity, MouseButton, Render, TestAppContext, VisualTestContext, point, size,
};
use janus_services::{AppService, ServiceMode};
use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

struct Probe(Entity<JanusApp>);
impl Workspace {
    pub(crate) fn soak_attach(
        &mut self,
        service: &AppService,
        b: janus_services::StreamBinding,
        cards: Vec<Card>,
        four_line: bool,
        mixed_rate: Option<usize>,
        expanded: bool,
    ) {
        self.initialized = true;
        self.section = 1;
        self.editing = true;
        self.attach(service, sources::Target::read(service, b).unwrap(), None);
        let slot = self.slot.unwrap();
        let mut d = self.doc.clone();
        for (i, mut card) in cards.into_iter().enumerate() {
            if let Some(rate) = mixed_rate {
                let (kind, first, count) = [
                    (Kind::Table, 7, 4),
                    (Kind::Xy, 7, 2),
                    (Kind::Spectrum, 7, 1),
                    (Kind::Motion6, 1, 6),
                    (Kind::Trend, 7, 4),
                    (Kind::NumberRows, 9, 4),
                ][i];
                card.kind = kind;
                let id = d.append(1, slot, &card);
                let widget = d.widget(id).unwrap();
                widget.series = (first..first + count)
                    .map(|n| Line {
                        slot,
                        group: Channel::Generic,
                        field: fields::Source::Signal(format!("CH{n}")),
                        axis: None,
                        unit: match n {
                            1..=3 => "512LSB/G",
                            4..=6 => "16LSB/(deg/s)",
                            _ => "V",
                        }
                        .into(),
                    })
                    .collect();
                if let Some(settings) = &mut widget.spectrum {
                    settings.rate_hz = rate.to_string();
                    settings.hann = false;
                    settings.samples = 128;
                }
                if kind == Kind::Motion6 {
                    widget.motion_rate_hz = rate.to_string();
                }
                if kind == Kind::NumberRows {
                    widget.number_labels = widget.series.iter().map(Line::label).collect();
                }
                continue;
            }
            if four_line {
                card.kind = Kind::Trend;
                card.source = fields::Source::Signal(format!("CH{}", 4 * i + 1));
            }
            let id = d.append(1, slot, &card);
            if four_line {
                for n in 2..=4 {
                    card.source = fields::Source::Signal(format!("CH{}", 4 * i + n));
                    d.widget(id).unwrap().series.push(Line::new(slot, &card));
                }
                assert_eq!(d.get(id).unwrap().series.len(), 4);
            }
        }
        if expanded {
            let rate = mixed_rate.expect("expanded workload uses spectrum cadence");
            for (kind, first, count, unit) in [
                (Kind::GpsTrack, 13, 2, "deg"),
                (Kind::Trajectory3d, 15, 3, "m"),
                (Kind::Waterfall, 7, 1, "V"),
            ] {
                let card = Card {
                    kind,
                    group: janus_services::dashboard::Group::Generic,
                    source: fields::Source::Signal(format!("CH{first}")),
                    span: 8,
                };
                let id = d.append(1, slot, &card);
                let widget = d.widget(id).unwrap();
                widget.series = (first..first + count)
                    .map(|n| Line {
                        slot,
                        group: Channel::Generic,
                        field: fields::Source::Signal(format!("CH{n}")),
                        axis: None,
                        unit: unit.into(),
                    })
                    .collect();
                if let Some(settings) = &mut widget.spectrum {
                    settings.rate_hz = rate.to_string();
                    settings.hann = false;
                    settings.samples = 128;
                }
            }
        }
        // Exercise every intended renderer, not an accidental tall layout
        // created by varying-height production insert/compact behavior. Each
        // benchmark card retains its real requested height and 8-track span.
        // Three fixed columns fit all 12 normal or 18 expanded cards in the
        // benchmark's declared viewport; normal layout still compacts them.
        let mut y = 0;
        for row in d.widgets.chunks_mut(3) {
            let row_height = row.iter().map(|widget| widget.rect.h).max().unwrap();
            for (column, widget) in row.iter_mut().enumerate() {
                assert_eq!(widget.rect.w, 8);
                assert!(widget.rect.h >= widget.min_rows());
                widget.rect.x = column as u32 * 8;
                widget.rect.y = y;
            }
            y += row_height;
        }
        assert!(self.commit(d));
        self.finish_edit();
    }
    pub(crate) fn soak_card_heights(&self) -> Vec<(u32, f32)> {
        self.doc
            .widgets
            .iter()
            .map(|widget| (widget.id, widget.rect.height()))
            .collect()
    }
    pub(crate) fn soak_feed(&self, lane: usize) -> &janus_services::dashboard::Feed {
        self.hub.slots[&(lane as u32 + 1)].shown().unwrap()
    }
    pub(crate) fn soak_binding(&self, lane: usize) -> janus_services::StreamBinding {
        self.hub.slots[&(lane as u32 + 1)].target.binding
    }
    // Inspect the normal render caches. A valid feed alone would not prove
    // that the estimator ran or a background transform ever completed.
    pub(crate) fn soak_mixed_marks(
        &self,
        lane: usize,
        seq: usize,
        rate: usize,
        stride: u32,
    ) -> usize {
        let base = stride * lane as u32;
        let (motion, angles) = self
            .motion
            .borrow()
            .test_angles(base + 4)
            .expect("six-axis estimate");
        assert_eq!(motion as usize, seq);
        assert!(angles.iter().all(|x| x.is_finite()));
        let Some((mark, peak)) = self.spectra.borrow().test_snapshot(base + 3) else {
            return 0;
        };
        let (hz, amp) = peak.expect("mixed workload tone");
        assert!((hz - rate as f64 / (16 >> lane) as f64).abs() < 1e-6);
        assert!((amp - (3 + lane) as f64).abs() < 1e-5);
        assert!(mark as usize <= seq);
        mark as usize
    }
    pub(crate) fn verify_mixed_fields(&self, stride: u32) {
        let query = query::Query::new(self, &self.doc.sections[0]);
        assert_eq!(self.doc.widgets.len(), 2 * stride as usize);
        for widget in &self.doc.widgets {
            for line in &widget.series {
                let (feed, card) = query.field(line, widget.kind).expect("bound mixed field");
                let latest = feed.points(card.group, card.source.key()).last().unwrap();
                assert_eq!(latest.seq, feed.watermark().0);
                assert!(fields::numeric(latest.value).is_some());
            }
        }
    }
}
impl Render for Probe {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |a, cx| {
            render(
                a,
                win,
                if a.language == Language::English {
                    Tokens::DARK
                } else {
                    Tokens::LIGHT
                },
                cx,
            )
        })
    }
}
fn draw(v: &mut VisualTestContext) {
    v.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

// Use the full shell so both Escape capture and the dashboard's bubble
// handler see the same event. Feed an actual read-only recording to the UI.
fn review_gesture_setup(a: &mut JanusApp, cx: &mut Context<JanusApp>) {
    use janus_services::dashboard::replay::{Clock, Format, Recording};
    use std::sync::atomic::AtomicBool;

    a.layout_probe = Some(crate::state::layout::LayoutProbe::new(1440., 900.));
    a.goto(crate::Route::Dashboard);
    let w = &mut a.dashboard;
    w.init_library(None, cx);
    w.doc.slots.push(Slot {
        id: 1,
        protocol: "justfloat".into(),
        protocol_version: Some(1),
        label: "XYZ".into(),
        max_age_ms: None,
    });
    let mut other = w.doc.sections[0].clone();
    other.id = 2;
    w.doc.sections.push(other);
    let mut card = Card {
        group: janus_services::dashboard::Group::Generic,
        source: fields::Source::Signal("X".into()),
        kind: Kind::Trajectory3d,
        span: 24,
    };
    let id = w.doc.append(1, 1, &card);
    assert_eq!(id, 1);
    for axis in ["Y", "Z"] {
        card.source = fields::Source::Signal(axis.into());
        w.doc.widget(id).unwrap().series.push(Line::new(1, &card));
    }
    assert!(w.doc.valid());
    let stop = AtomicBool::new(false);
    let mut player = Recording::new(
        std::io::Cursor::new("TimeMs,X,Y,Z\n0,1,2,3\n40,4,5,6\n"),
        Format::Wide {
            skip: 0,
            clock: Clock::Milliseconds("TimeMs".into()),
            fields: vec![],
        },
        &stop,
    )
    .unwrap();
    player.play();
    player.poll(Duration::from_secs(1), &stop);
    assert_eq!(player.feed().rows().count(), 2);
    w.recording = Some(replay::Runtime::gesture_fixture(player.feed().clone()));
    cx.notify();
}

fn gesture_click(v: &mut VisualTestContext, p: gpui_kit::Point<gpui_kit::Pixels>) {
    v.simulate_mouse_move(p, None, Default::default());
    v.simulate_mouse_down(p, MouseButton::Left, Default::default());
    v.simulate_mouse_up(p, MouseButton::Left, Default::default());
    draw(v);
}

#[gpui_kit::test]
fn review_gesture_replay_empty_section_cannot_enter_edit_mode(cx: &mut TestAppContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let (app, v) = cx.add_window_view(|win, cx| {
        JanusApp::new(
            win,
            cx,
            AppService::with_mode(ServiceMode::Mock),
            crate::pages::settings::Preferences::fixture(),
        )
    });
    v.simulate_resize(size(px(1440.), px(900.)));
    let original = v.update(|_, cx| {
        app.update(cx, review_gesture_setup);
        app.read(cx).dashboard.doc.clone()
    });
    draw(v);
    draw(v);
    let fold = |v: &mut VisualTestContext| {
        let row = v.debug_bounds("board-section-1").unwrap();
        gesture_click(v, point(row.left() + px(16.), row.center().y));
    };
    let add = |v: &mut VisualTestContext| {
        let p = v.debug_bounds("board-empty-2").unwrap().center();
        gesture_click(v, p);
    };
    fold(v);
    add(v);
    v.update(|_, cx| {
        app.update(cx, |a, cx| {
            let w = &mut a.dashboard;
            assert!(w.recording.is_some());
            assert_eq!(w.doc, original);
            assert!(w.undo.is_empty());
            assert!(!w.editing && !w.left, "replay cannot finish editing");
            w.stop_recording();
            cx.notify();
        });
    });
    draw(v);
    draw(v);
    // Positive controls: both clicks really hit their buttons after Stop.
    fold(v);
    v.update(|_, cx| assert!(app.read(cx).dashboard.doc.sections[0].collapsed));
    add(v);
    v.update(|_, cx| {
        let w = &app.read(cx).dashboard;
        assert!(w.editing && w.left && w.section == 2);
    });
}

#[gpui_kit::test]
fn review_gesture_escape_cancels_orbit_before_exiting_detail(cx: &mut TestAppContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let (app, v) = cx.add_window_view(|win, cx| {
        JanusApp::new(
            win,
            cx,
            AppService::with_mode(ServiceMode::Mock),
            crate::pages::settings::Preferences::fixture(),
        )
    });
    v.simulate_resize(size(px(1440.), px(900.)));
    v.update(|_, cx| app.update(cx, review_gesture_setup));
    draw(v);
    draw(v);
    let expand = v.debug_bounds("board-detail-1").unwrap().center();
    gesture_click(v, expand);
    draw(v);
    let center = v.update(|_, cx| {
        let w = &app.read(cx).dashboard;
        assert_eq!(w.enlarged, Some(1));
        w.detail_scroll.bounds().center()
    });
    let end = point(center.x + px(24.), center.y);
    let orbit = |v: &mut VisualTestContext| {
        v.simulate_mouse_move(center, None, Default::default());
        v.simulate_mouse_down(center, MouseButton::Left, Default::default());
        v.simulate_mouse_move(end, MouseButton::Left, Default::default());
        draw(v);
    };
    let escape = |v: &mut VisualTestContext| {
        v.update(|win, cx| {
            win.dispatch_keystroke(gpui_kit::Keystroke::parse("escape").unwrap(), cx)
        });
        draw(v);
    };
    orbit(v);
    v.update(|_, cx| assert!(app.update(cx, |a, _| a.dashboard.cancel_trajectory_drag())));
    v.simulate_mouse_up(end, MouseButton::Left, Default::default());
    orbit(v);
    escape(v);
    v.update(|_, cx| {
        app.update(cx, |a, _| {
            assert!(!a.dashboard.cancel_trajectory_drag());
            assert_eq!(a.dashboard.enlarged, Some(1));
        });
    });
    v.simulate_mouse_up(end, MouseButton::Left, Default::default());
    escape(v);
    v.update(|_, cx| assert_eq!(app.read(cx).dashboard.enlarged, None));
}

fn write(peer: &mut TcpStream, n: f32) {
    for value in [n, n * 2., n * 3., n * 4., f32::INFINITY] {
        peer.write_all(&value.to_le_bytes()).unwrap()
    }
}
fn receive(a: &mut JanusApp, count: u64) {
    let start = Instant::now();
    loop {
        a.service.pump();
        a.dashboard.refresh_sources(&a.service);
        if a.dashboard
            .hub
            .slots
            .values()
            .all(|s| !s.invalid && s.feed.watermark().0 >= count)
        {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(4), "loopback timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn setup(a: &mut JanusApp) -> Vec<TcpStream> {
    a.service = AppService::new();
    a.goto(crate::Route::Dashboard);
    a.dashboard.editing = true;
    a.dashboard.section = 1;
    a.dashboard.initialized = true;
    let mut peers = vec![];
    for sign in [1., -1.] {
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = a.service.connect_tcp(server.local_addr().unwrap()).unwrap();
        let (mut peer, _) = server.accept().unwrap();
        peer.set_nodelay(true).unwrap();
        let binding = a
            .service
            .bind_protocol(a.service.stream_binding(id).unwrap(), "justfloat", 1, None)
            .unwrap();
        let target = sources::Target::read(&a.service, binding).unwrap();
        a.dashboard.attach(&a.service, target, None);
        peer.write_all(&f32::INFINITY.to_le_bytes()).unwrap();
        write(&mut peer, sign);
        write(&mut peer, sign * 2.);
        peers.push(peer);
    }
    receive(a, 2);
    let w = &mut a.dashboard;
    assert_eq!(w.hub.slots.len(), 2);
    for (i, (slot, col)) in [(1, 0), (1, 1), (2, 0), (2, 1), (2, 2)]
        .into_iter()
        .enumerate()
    {
        let live = &w.hub.slots[&slot];
        let card = live.catalog[col].clone();
        let target = live.target.clone();
        w.add_field(slot, &target, &card, i != 0);
        if i == 0 {
            let mut d = w.doc.clone();
            let c = &mut d.widgets[0];
            c.kind = Kind::Trend;
            c.rect.w = 12;
            c.rect.h = 9;
            assert!(w.commit(d))
        }
    }
    assert_eq!(w.doc.widgets[0].series.len(), 4);
    w.undo.clear();
    w.slot = Some(1);
    peers
}
#[gpui_kit::test]
fn section_filter_preserves_gaps_and_reconnect_requires_explicit_target(cx: &mut TestAppContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let (app, v) = cx.add_window_view(|win, cx| {
        JanusApp::new(
            win,
            cx,
            AppService::with_mode(ServiceMode::Mock),
            crate::pages::settings::Preferences::fixture(),
        )
    });
    v.update(|_, cx| {
        app.update(cx, |a, _| {
            let mut peers = setup(a);
            write(&mut peers[0], 1.);
            write(&mut peers[1], -3.);
            receive(a, 3);
            let w = &mut a.dashboard;
            let signal = |slot| Line {
                slot,
                group: Channel::Generic,
                field: fields::Source::Signal("CH1".into()),
                axis: None,
                unit: String::new(),
            };
            let (first, second) = (signal(1), signal(2));
            let mut section = w.doc.sections[0].clone();
            section.rule = Some(Rule {
                key: first.clone(),
                op: Comparison::Eq,
                value: "1".into(),
            });
            let mut q = query::Query::new(w, &section);
            let masked = q.trace(&first);
            assert_eq!(masked.len(), 2);
            assert_eq!(masked[1].1, Some(1.));
            assert!(masked[1].2);
            assert_eq!(
                q.trace(&second).iter().map(|p| p.1).collect::<Vec<_>>(),
                [Some(-1.), Some(-2.), Some(-3.)]
            );
            let original = query::Query::new(w, &w.doc.sections[0]).trace(&first);
            assert_eq!(original.len(), 3);
            assert_eq!(original[1].1, Some(2.));
            let old = w.hub.slots[&1].target.clone();
            let other = w.hub.slots[&2].target.clone();
            a.service.disconnect(old.binding.device_id).unwrap();
            w.refresh_sources(&a.service);
            let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let id = a.service.connect_tcp(server.local_addr().unwrap()).unwrap();
            let (mut peer, _) = server.accept().unwrap();
            let binding = a
                .service
                .bind_protocol(a.service.stream_binding(id).unwrap(), "justfloat", 1, None)
                .unwrap();
            let next = sources::Target::read(&a.service, binding).unwrap();
            assert_ne!(next, old);
            peer.write_all(&f32::INFINITY.to_le_bytes()).unwrap();
            write(&mut peer, 19.);
            w.refresh_sources(&a.service);
            assert!(w.hub.slots[&1].invalid && w.hub.slots[&1].disconnected);
            assert_eq!(
                query::Query::new(w, &w.doc.sections[0]).trace(&first),
                original
            );
            w.attach(&a.service, other.clone(), Some(1));
            w.attach(&a.service, old, Some(1));
            assert!(w.hub.slots[&1].invalid && w.hub.slots[&1].disconnected);
            assert_eq!(
                query::Query::new(w, &w.doc.sections[0]).trace(&first),
                original
            );
            w.attach(&a.service, next.clone(), Some(1));
            receive(a, 1);
            let w = &a.dashboard;
            assert_eq!(w.hub.slots[&1].target, next);
            assert_eq!(w.hub.slots[&2].target, other);
            let mut q = query::Query::new(w, &w.doc.sections[0]);
            let current = q.trace(&first);
            assert_eq!(current.len(), 1);
            assert_eq!(current[0].1, Some(19.));
            assert_eq!(q.trace(&second).len(), 3);
        })
    });
}
#[gpui_kit::test]
fn cross_section_preview_commits_once_and_focus_does_not_edit(cx: &mut TestAppContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, v) = cx.add_window_view(|win, cx| {
        Probe(cx.new(|cx| {
            JanusApp::new(
                win,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        }))
    });
    let owner = v.update(|_, cx| probe.read(cx).0.clone());
    let (_peers, original) = v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let peers = setup(a);
            let w = &mut a.dashboard;
            w.focus = Some(cx.focus_handle());
            w.doc.sections.push(Section {
                id: 2,
                title: "B".into(),
                collapsed: false,
                filter: None,
                rule: None,
            });
            let mut second = w.doc.widgets[0].clone();
            second.id = 2;
            second.section = 2;
            w.doc.widgets.push(second);
            assert!(w.doc.valid());
            cx.notify();
            (peers, w.doc.clone())
        })
    });
    v.simulate_resize(size(px(1550.), px(1100.)));
    draw(v);
    draw(v);
    let bounds = |v: &mut VisualTestContext, id| v.debug_bounds(id).unwrap().center();
    let from = bounds(v, "board-move-1");
    let to = bounds(v, "board-move-2");
    let snapshot = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let w = &owner.read(cx).dashboard;
            (w.doc.clone(), w.undo.len(), w.enlarged)
        })
    };
    // Cancelling a genuine cross-section preview must leave both sections
    // and the undo stack unchanged, even when the button is released later.
    v.simulate_mouse_move(from, None, Default::default());
    v.simulate_mouse_down(from, MouseButton::Left, Default::default());
    v.simulate_mouse_move(to, MouseButton::Left, Default::default());
    draw(v);
    assert_eq!(snapshot(v), (original.clone(), 0, None));
    v.update(|win, cx| win.dispatch_keystroke(gpui_kit::Keystroke::parse("escape").unwrap(), cx));
    v.simulate_mouse_up(to, MouseButton::Left, Default::default());
    draw(v);
    assert_eq!(snapshot(v), (original.clone(), 0, None));
    v.simulate_mouse_move(from, None, Default::default());
    v.simulate_mouse_down(from, MouseButton::Left, Default::default());
    v.simulate_mouse_move(to, MouseButton::Left, Default::default());
    draw(v);
    assert_eq!(snapshot(v), (original.clone(), 0, None));
    v.simulate_mouse_up(to, MouseButton::Left, Default::default());
    draw(v);
    let (moved, n, _) = snapshot(v);
    assert_eq!(moved.get(1).unwrap().section, 2);
    assert!(moved.valid());
    assert_eq!(n, 1);
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let w = &mut a.dashboard;
            w.history(false);
            assert_eq!(w.doc, original);
            w.history(true);
            assert_eq!(w.doc, moved);
            w.history(false);
            w.finish_edit();
            cx.notify();
        })
    });
    v.simulate_resize(size(px(1550.), px(720.)));
    draw(v);
    draw(v);
    let (scroll, chart) = v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let w = &mut a.dashboard;
            assert!(w.board_scroll.max_offset().y > px(0.));
            w.board_scroll
                .set_offset(point(px(0.), -w.board_scroll.max_offset().y.min(px(80.))));
            w.charts.seed_dashboard_view_for_test(2);
            cx.notify();
            (
                w.board_scroll.offset(),
                w.charts.dashboard_view_for_test(2).unwrap(),
            )
        })
    });
    draw(v);
    let click = |v: &mut VisualTestContext, id| {
        let button = bounds(v, id);
        v.simulate_mouse_move(button, None, Default::default());
        v.simulate_mouse_down(button, MouseButton::Left, Default::default());
        v.simulate_mouse_up(button, MouseButton::Left, Default::default());
        draw(v);
    };
    for expected in [Some(2), None] {
        click(v, "board-detail-2");
        assert_eq!(snapshot(v), (original.clone(), 0, expected));
        assert_eq!(v.debug_bounds("board-move-1").is_none(), expected.is_some());
        v.update(|_, cx| {
            let w = &owner.read(cx).dashboard;
            assert_eq!(w.charts.dashboard_view_for_test(2), Some(chart));
            assert_eq!(w.board_scroll.offset(), scroll);
        });
    }
    click(v, "board-detail-2");
    v.simulate_resize(size(px(990.), px(670.)));
    draw(v);
    draw(v);
    assert_eq!(snapshot(v), (original.clone(), 0, Some(2)));
    assert!(v.debug_bounds("board-detail-2").is_some());
    assert!(v.debug_bounds("board-move-1").is_none());
    v.update(|win, cx| win.dispatch_keystroke(gpui_kit::Keystroke::parse("escape").unwrap(), cx));
    draw(v);
    assert_eq!(snapshot(v), (original.clone(), 0, None));
    v.update(|_, cx| {
        assert_eq!(
            owner.read(cx).dashboard.charts.dashboard_view_for_test(2),
            Some(chart)
        );
    });
}
#[gpui_kit::test]
fn online_board_pause_rebind_projection_and_pointer_ownership(cx: &mut TestAppContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, v) = cx.add_window_view(|win, cx| {
        Probe(cx.new(|cx| {
            JanusApp::new(
                win,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        }))
    });
    let owner = v.update(|_, cx| probe.read(cx).0.clone());
    let mut peers = v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let p = setup(a);
            cx.notify();
            p
        })
    });
    let snapshot = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let w = &owner.read(cx).dashboard;
            (w.doc.clone(), w.undo.len())
        })
    };
    let initial = snapshot(v);
    let resize = |v: &mut VisualTestContext, width| {
        v.simulate_resize(size(px(width), px(950.)));
        draw(v);
        draw(v)
    };
    resize(v, 1550.);
    for width in [1450., 760., 1450.] {
        v.update(|_, cx| {
            owner.update(cx, |a, cx| {
                a.dashboard.left = true;
                a.dashboard.right = true;
                a.language = Language::English;
                cx.notify()
            })
        });
        resize(v, width);
        assert_eq!(snapshot(v), initial);
    }
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            a.dashboard.finish_edit();
            a.dashboard.editing = true;
            a.language = Language::SimplifiedChinese;
            cx.notify()
        })
    });
    resize(v, 1550.);
    assert_eq!(snapshot(v), initial);
    let drag = |v: &mut VisualTestContext, name: &'static str, x: f32, y: f32| {
        let from = v
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .center();
        let to = point(from.x + px(x), from.y + px(y));
        let before = snapshot(v);
        v.simulate_mouse_move(from, None, Default::default());
        v.simulate_mouse_down(from, MouseButton::Left, Default::default());
        v.simulate_mouse_move(to, MouseButton::Left, Default::default());
        draw(v);
        assert_eq!(snapshot(v), before);
        v.simulate_mouse_up(to, MouseButton::Left, Default::default());
        draw(v);
    };
    drag(v, "board-plot-1", 45., 0.);
    assert_eq!(snapshot(v), initial);
    drag(v, "board-move-1", 110., 40.);
    assert_eq!(snapshot(v).1, 1);
    drag(v, "board-size-1", 90., 40.);
    assert_eq!(snapshot(v).1, 2);
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let w = &mut a.dashboard;
            w.history(false);
            w.history(false);
            assert_eq!(w.doc, initial.0);
            w.paused = true;
            w.hub.pause(true);
            for (peer, n) in peers.iter_mut().zip([7., -7.]) {
                write(peer, n)
            }
            receive(a, 3);
            let w = &mut a.dashboard;
            for (&id, s) in &w.hub.slots {
                assert_eq!(s.shown().unwrap().watermark().0, 2);
                assert_eq!(
                    s.feed.rows().last().unwrap().fields[0].1,
                    if id == 1 { 7. } else { -7. }
                );
            }
            w.paused = false;
            w.hub.pause(false);
            assert_eq!(w.hub.slots[&1].shown().unwrap().watermark().0, 3);
            let old = w.hub.slots[&1].target.clone();
            a.service.disconnect(old.binding.device_id).unwrap();
            w.refresh_sources(&a.service);
            assert!(w.hub.slots[&1].invalid && w.hub.slots[&1].disconnected);
            assert_eq!(w.hub.slots[&1].shown().unwrap().watermark().0, 3);
            assert!(w.hub.slots[&2].shown().is_some());
            assert!(sources::Target::read(&a.service, old.binding).is_none());
            cx.notify()
        })
    });
    draw(v);
}

#[gpui_kit::test]
fn same_record_grid_columns_pause_and_missing_value(cx: &mut TestAppContext) {
    use janus_services::dashboard::{Field, Group, Value};
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, v) = cx.add_window_view(|win, cx| {
        Probe(cx.new(|cx| {
            JanusApp::new(
                win,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        }))
    });
    let owner = v.update(|_, cx| probe.read(cx).0.clone());
    let mut peers = v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let peers = setup(a);
            let w = &mut a.dashboard;
            let connect = |w: &Workspace, slot: u32, col: usize| {
                let live = &w.hub.slots[&slot];
                (live.target.clone(), live.catalog[col].clone())
            };
            let (target, _) = connect(w, 1, 0);
            // The catalog uses its default kinds. Create through the normal Add
            // path, then switch kind exactly as the property selector does.
            let (_, original) = connect(w, 1, 0);
            w.add_field(1, &target, &original, false);
            let id = w.selected.unwrap();
            let mut board = w.doc.clone();
            board.widget(id).unwrap().kind = Kind::Table;
            assert!(w.commit(board));
            let (target, second) = connect(w, 1, 1);
            w.add_field(1, &target, &second, true);
            let (other, other_card) = connect(w, 2, 2);
            w.add_field(2, &other, &other_card, true);
            w.add_field(1, &target, &second, true);
            assert_eq!(w.doc.get(id).unwrap().series.len(), 2);
            assert_eq!(w.doc.get(id).unwrap().series[0].slot, 1);
            assert_eq!(w.doc.get(id).unwrap().series[1].slot, 1);
            assert!(w.doc.valid());
            let (target, first) = connect(w, 1, 0);
            w.add_field(1, &target, &first, false);
            let xy = w.selected.unwrap();
            let mut board = w.doc.clone();
            board.widget(xy).unwrap().kind = Kind::Xy;
            let section = w.section;
            let rect = board.get(xy).unwrap().rect;
            assert!(board.arrange(xy, section, layout::Rect { h: 9, ..rect }));
            assert!(w.commit(board));
            w.add_field(1, &target, &second, true);
            w.add_field(2, &other, &other_card, true);
            assert_eq!(w.doc.get(xy).unwrap().series.len(), 2);
            assert!(w.doc.valid());
            cx.notify();
            peers
        })
    });
    // A legal short frame contains CH1 only: CH2 may not inherit its previous
    // sample, nor borrow any similarly timed observation from the other slot.
    peers[0].write_all(&7f32.to_le_bytes()).unwrap();
    peers[0].write_all(&f32::INFINITY.to_le_bytes()).unwrap();
    write(&mut peers[1], -7.);
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            receive(a, 3);
            let w = &a.dashboard;
            let fields = [Field::Signal("CH1"), Field::Signal("CH2")];
            let samples =
                w.hub.slots[&1]
                    .shown()
                    .unwrap()
                    .recent_samples(Group::Generic, &fields, 12);
            assert_eq!(samples.len(), 3);
            assert_eq!(
                samples[1].values,
                [Some(Value::Number(2.)), Some(Value::Number(4.))]
            );
            assert_eq!(samples[2].values, [Some(Value::Number(7.)), None]);
            a.dashboard.paused = true;
            a.dashboard.hub.pause(true);
            cx.notify();
        })
    });
    write(&mut peers[0], 8.);
    write(&mut peers[1], -8.);
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            receive(a, 4);
            let fields = [Field::Signal("CH1"), Field::Signal("CH2")];
            let rows = a.dashboard.hub.slots[&1].shown().unwrap().recent_samples(
                Group::Generic,
                &fields,
                12,
            );
            assert_eq!(rows.last().unwrap().values, [Some(Value::Number(7.)), None]);
            cx.notify();
        })
    });
    draw(v);
    v.simulate_resize(size(px(760.), px(720.)));
    draw(v);
}

#[gpui_kit::test]
fn background_spectrum_uses_explicit_rate_and_frozen_exact_source(cx: &mut TestAppContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, v) = cx.add_window_view(|win, cx| {
        Probe(cx.new(|cx| {
            JanusApp::new(
                win,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        }))
    });
    let owner = v.update(|_, cx| probe.read(cx).0.clone());
    let (mut peers, id) = v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let peers = setup(a);
            let w = &mut a.dashboard;
            let live = &w.hub.slots[&1];
            let target = live.target.clone();
            let card = live
                .catalog
                .iter()
                .find(|c| matches!(&c.source, fields::Source::Signal(s) if s=="CH1"))
                .unwrap()
                .clone();
            w.add_field(1, &target, &card, false);
            let id = w.selected.unwrap();
            let mut d = w.doc.clone();
            let card = d.widget(id).unwrap();
            card.kind = Kind::Spectrum;
            card.spectrum = Some(widgets::SpectrumSettings {
                rate_hz: "32".into(),
                samples: 16,
                hann: true,
                density: false,
            });
            let rect = d.get(id).unwrap().rect;
            assert!(d.arrange(id, w.section, layout::Rect { h: 9, ..rect }));
            assert!(w.commit(d));
            // Keep this spectrum visible in the viewport and exercise the normal renderer.
            let mut d = w.doc.clone();
            d.widgets.retain(|c| c.id == id);
            assert!(d.arrange(
                id,
                w.section,
                layout::Rect {
                    x: 0,
                    y: 0,
                    w: 24,
                    h: 9
                }
            ));
            assert!(w.commit(d));
            w.finish_edit();
            cx.notify();
            (peers, id)
        })
    });
    for i in 0..16 {
        let x = 3. * (std::f64::consts::TAU * 2. * i as f64 / 16.).sin() as f32;
        write(&mut peers[0], x);
        write(&mut peers[1], 999.);
    }
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            receive(a, 18);
            cx.notify();
        })
    });
    draw(v);
    v.run_until_parked();
    draw(v);
    let snapshot = |v: &mut VisualTestContext| {
        v.update(|_, cx| owner.read(cx).dashboard.spectra.borrow().test_snapshot(id))
    };
    let start = Instant::now();
    let (seq, peak) = loop {
        if let Some((seq, Some(peak))) = snapshot(v) {
            break (seq, Some(peak));
        }
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "background spectrum completed"
        );
        std::thread::sleep(Duration::from_millis(20));
        v.executor().advance_clock(Duration::from_millis(20));
        v.run_until_parked();
        draw(v);
    };
    let (hz, amp) = peak.expect("nonconstant tone peak");
    assert!((hz - 4.).abs() < 1e-9);
    assert!((amp - 3.).abs() < 1e-5);
    v.update(|_, cx| {
        owner.update(cx, |a, _| {
            a.dashboard.paused = true;
            a.dashboard.hub.pause(true);
        })
    });
    write(&mut peers[0], 77.);
    write(&mut peers[1], 88.);
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            receive(a, 19);
            cx.notify();
        })
    });
    draw(v);
    v.run_until_parked();
    assert_eq!(snapshot(v), Some((seq, Some((hz, amp)))));
}

#[gpui_kit::test]
fn multi_spectrum_reads_one_exact_record_and_freezes_all_channels(cx: &mut TestAppContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, v) = cx.add_window_view(|win, cx| {
        Probe(cx.new(|cx| {
            JanusApp::new(
                win,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        }))
    });
    let owner = v.update(|_, cx| probe.read(cx).0.clone());
    let (mut peers, id) = v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let peers = setup(a);
            let w = &mut a.dashboard;
            let live = &w.hub.slots[&1];
            let target = live.target.clone();
            let channels = ["CH1", "CH2"].map(|key| {
                live.catalog
                    .iter()
                    .find(|c| matches!(&c.source, fields::Source::Signal(s) if s == key))
                    .unwrap()
                    .clone()
            });
            w.add_field(1, &target, &channels[0], false);
            let id = w.selected.unwrap();
            let mut doc = w.doc.clone();
            let card = doc.widget(id).unwrap();
            card.reset_kind(Kind::Spectrum);
            card.spectrum = Some(widgets::SpectrumSettings {
                rate_hz: "32".into(),
                samples: 16,
                hann: false,
                density: false,
            });
            card.series[0].unit = "V".into();
            let mut second = Line::new(1, &channels[1]);
            second.unit = "mA".into();
            assert!(families::append(card, second));
            assert_eq!(card.series.len(), 2);
            let h = card.min_rows();
            doc.widgets.retain(|c| c.id == id);
            assert!(doc.arrange(
                id,
                w.section,
                layout::Rect {
                    x: 0,
                    y: 0,
                    w: 24,
                    h
                }
            ));
            assert!(w.commit(doc));
            w.finish_edit();
            cx.notify();
            (peers, id)
        })
    });
    for i in 0..16 {
        let x = 3. * (std::f64::consts::TAU * 2. * i as f64 / 16.).sin() as f32;
        let y = 7. * (std::f64::consts::TAU * 4. * i as f64 / 16.).sin() as f32;
        for value in [x, y, 0., 0., f32::INFINITY] {
            peers[0].write_all(&value.to_le_bytes()).unwrap();
        }
        write(&mut peers[1], 999.);
    }
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            receive(a, 18);
            cx.notify();
        })
    });
    draw(v);
    v.run_until_parked();
    draw(v);
    let snapshot = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            owner
                .read(cx)
                .dashboard
                .spectra
                .borrow()
                .test_multi_snapshot(id)
        })
    };
    let start = Instant::now();
    let final_snapshot = loop {
        if let Some((seq, peaks)) = snapshot(v)
            && peaks.len() == 2
            && peaks.iter().all(Option::is_some)
        {
            break (seq, peaks);
        }
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "multi-spectrum background job completed"
        );
        std::thread::sleep(Duration::from_millis(20));
        v.executor().advance_clock(Duration::from_millis(20));
        v.run_until_parked();
        draw(v);
    };
    for (peak, expected) in final_snapshot.1.iter().zip([(4., 3.), (8., 7.)]) {
        let (hz, amp) = peak.unwrap();
        assert!((hz - expected.0).abs() < 1e-9);
        assert!((amp - expected.1).abs() < 1e-5);
    }
    v.update(|_, cx| {
        owner.update(cx, |a, _| {
            a.dashboard.paused = true;
            a.dashboard.hub.pause(true);
        })
    });
    write(&mut peers[0], 77.);
    write(&mut peers[1], 88.);
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            receive(a, 19);
            cx.notify();
        })
    });
    draw(v);
    v.run_until_parked();
    assert_eq!(snapshot(v), Some(final_snapshot));
}

#[gpui_kit::test]
fn six_axis_motion_uses_nominal_interval_and_pause_gap_reset(cx: &mut TestAppContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, v) = cx.add_window_view(|win, cx| {
        Probe(cx.new(|cx| {
            JanusApp::new(
                win,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        }))
    });
    let owner = v.update(|_, cx| probe.read(cx).0.clone());
    let mut peers = v.update(|_, cx| owner.update(cx, |a, _| setup(a)));
    let send = |peer: &mut TcpStream, values: &[f32]| {
        for n in values.iter().copied().chain([f32::INFINITY]) {
            peer.write_all(&n.to_le_bytes()).unwrap();
        }
    };
    for _ in 0..26 {
        send(&mut peers[0], &[0., 0., 512., 0., 0., 1440.]);
        write(&mut peers[1], 999.);
    }
    let id = v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            receive(a, 28);
            let w = &mut a.dashboard;
            let l = &w.hub.slots[&1];
            let target = l.target.clone();
            let first = l
                .catalog
                .iter()
                .find(|c| matches!(&c.source,fields::Source::Signal(s) if s=="CH1"))
                .unwrap()
                .clone();
            w.add_field(1, &target, &first, false);
            let id = w.selected.unwrap();
            let mut d = w.doc.clone();
            let c = d.widget(id).unwrap();
            c.kind = Kind::Motion6;
            c.motion_rate_hz = "25".into();
            c.series = (1..=6)
                .map(|i| Line {
                    slot: 1,
                    group: Channel::Generic,
                    field: fields::Source::Signal(format!("CH{i}")),
                    axis: None,
                    unit: if i <= 3 { "512LSB/G" } else { "16LSB/(deg/s)" }.into(),
                })
                .collect();
            d.widgets.retain(|c| c.id == id);
            assert!(d.arrange(
                id,
                w.section,
                layout::Rect {
                    x: 0,
                    y: 0,
                    w: 24,
                    h: 12
                }
            ));
            assert!(w.commit(d));
            w.finish_edit();
            cx.notify();
            id
        })
    });
    draw(v);
    let snapshot = |v: &mut VisualTestContext| {
        v.update(|_, cx| owner.read(cx).dashboard.motion.borrow().test_angles(id))
    };
    let (seq, rpy) = snapshot(v).expect("valid calibrated six-axis estimate");
    assert!(rpy[0].abs() < 1e-6 && rpy[1].abs() < 1e-6);
    assert!((rpy[2] - 90.).abs() < 1e-5);
    v.update(|_, cx| {
        owner.update(cx, |a, _| {
            a.dashboard.paused = true;
            a.dashboard.hub.pause(true);
        })
    });
    send(&mut peers[0], &[0., 0., 512., 0., 0., 2880.]);
    write(&mut peers[1], 1000.);
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            receive(a, 29);
            cx.notify();
        })
    });
    draw(v);
    assert_eq!(snapshot(v), Some((seq, rpy)));
    v.update(|_, cx| {
        owner.update(cx, |a, _| {
            a.dashboard.paused = false;
            a.dashboard.hub.pause(false);
        })
    });
    send(&mut peers[0], &[0., 0., 512., 0., 0.]); // latest original record misses GZ
    write(&mut peers[1], 1001.);
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            receive(a, 30);
            cx.notify();
        })
    });
    draw(v);
    assert!(snapshot(v).is_none());
    send(&mut peers[0], &[0., 0., 512., 0., 0., 1440.]);
    write(&mut peers[1], 1002.);
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            receive(a, 31);
            cx.notify();
        })
    });
    draw(v);
    assert!(snapshot(v).unwrap().1[2].abs() < 1e-6); // no fabricated yaw across gap
}

// Real socket bytes enter the normal service and dashboard feed; every new
// card uses that same source. The separate raw connection has no decoder.
#[gpui_kit::test]
fn new_dashboard_cards_retain_exact_disconnect_snapshot_and_portable_layout(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, v) = cx.add_window_view(|win, cx| {
        Probe(cx.new(|cx| {
            JanusApp::new(
                win,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        }))
    });
    let owner = v.update(|_, cx| probe.read(cx).0.clone());
    let (mut peers, waterfall_id, raw_slot) = v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let mut peers = setup(a);
            for i in 0..16 {
                // Positive, varying values across all four independent fields.
                let n = 12. + 3. * (std::f64::consts::TAU * 2. * i as f64 / 16.).sin() as f32;
                write(&mut peers[0], n);
                write(&mut peers[1], -n);
            }
            receive(a, 18);

            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let raw_id = a
                .service
                .connect_tcp(listener.local_addr().unwrap())
                .unwrap();
            let (mut raw_peer, _) = listener.accept().unwrap();
            let raw_binding = a
                .service
                .unbind_protocol(a.service.stream_binding(raw_id).unwrap())
                .unwrap();
            let target = sources::Target::read(&a.service, raw_binding).unwrap();
            a.dashboard.attach(&a.service, target, None);
            let raw_slot = a.dashboard.slot.unwrap();
            raw_peer.write_all(b"janus-raw-retention\0\xff\n").unwrap();
            let until = Instant::now() + Duration::from_secs(3);
            loop {
                a.service.pump();
                a.dashboard.refresh_sources(&a.service);
                let bytes = a.dashboard.hub.slots[&raw_slot]
                    .terminal_feed()
                    .unwrap()
                    .raw_rows()
                    .flat_map(|r| r.bytes().iter().copied())
                    .collect::<Vec<_>>();
                if bytes.as_slice() == b"janus-raw-retention\0\xff\n" {
                    break;
                }
                assert!(b"janus-raw-retention\0\xff\n".starts_with(&bytes));
                assert!(Instant::now() < until, "raw loopback deadline");
                std::thread::sleep(Duration::from_millis(2));
            }
            peers.push(raw_peer);
            let w = &mut a.dashboard;
            let mut board = w.doc.clone();
            board.widgets.clear();
            let kinds = [
                Kind::Sparkline,
                Kind::FixedGauge,
                Kind::Bar,
                Kind::Histogram,
                Kind::Radar,
                Kind::LedPanel,
                Kind::Waterfall,
                Kind::GpsTrack,
                Kind::Trajectory3d,
            ];
            let mut waterfall = 0;
            for kind in kinds {
                let mut card = Card {
                    group: janus_services::dashboard::Group::Generic,
                    source: fields::Source::Signal("CH1".into()),
                    kind: Kind::Latest,
                    span: 12,
                };
                let id = board.append(1, 1, &card);
                let widget = board.widget(id).unwrap();
                widget.reset_kind(kind);
                widget.rect.h = Widget::height(kind);
                if matches!(kind, Kind::Bar | Kind::Radar | Kind::LedPanel) {
                    for n in 2..=4 {
                        card.source = fields::Source::Signal(format!("CH{n}"));
                        widget.push_line(Line::new(1, &card));
                    }
                    assert_eq!(widget.series.len(), 4);
                }
                if matches!(kind, Kind::GpsTrack | Kind::Trajectory3d) {
                    let (n, unit) = if kind == Kind::GpsTrack {
                        (2, "deg")
                    } else {
                        (3, "m")
                    };
                    widget.series[0].unit = unit.into();
                    for i in 2..=n {
                        card.source = fields::Source::Signal(format!("CH{i}"));
                        let mut line = Line::new(1, &card);
                        line.unit = unit.into();
                        assert!(widget.accepts_line(&line));
                        widget.push_line(line);
                    }
                }
                if kind == Kind::Waterfall {
                    widget.spectrum = Some(widgets::SpectrumSettings {
                        rate_hz: "32".into(),
                        samples: 16,
                        hann: false,
                        density: false,
                    });
                    waterfall = id;
                }
            }
            board.append_terminal(1, raw_slot);
            board.compact_layout();
            assert!(board.valid());
            assert_eq!(board.widgets.len(), 10);
            let serialized = serde_json::to_vec(&board).unwrap();
            assert!(
                !serialized
                    .windows(b"janus-raw-retention".len())
                    .any(|v| v == b"janus-raw-retention")
            );
            let portable: Board = serde_json::from_slice(&serialized).unwrap();
            assert!(portable.valid());
            assert_eq!(portable, board);
            // Restoring the portable layout validates options but cannot reconnect
            // or manufacture runtime bindings/snapshots.
            let mut restored = Workspace::default();
            restored.open(portable.clone());
            assert_eq!(restored.doc, portable);
            assert!(restored.hub.slots.is_empty());
            assert!(w.commit(board));
            w.finish_edit();
            cx.notify();
            (peers, waterfall, raw_slot)
        })
    });
    v.simulate_resize(size(px(1600.), px(1800.)));
    draw(v);
    v.run_until_parked();
    let estimate = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            owner
                .read(cx)
                .dashboard
                .spectra
                .borrow()
                .test_snapshot(waterfall_id)
        })
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    let spectrum = loop {
        draw(v);
        v.run_until_parked();
        if let Some((seq, Some(peak))) = estimate(v) {
            break (seq, Some(peak));
        }
        assert!(Instant::now() < deadline, "waterfall worker not rendered");
        std::thread::sleep(Duration::from_millis(20));
        v.executor().advance_clock(Duration::from_millis(20));
    };
    assert_eq!(spectrum.0, 18);
    let snapshot = |w: &Workspace| {
        let query = query::Query::new(w, &w.doc.sections[0]);
        w.doc
            .widgets
            .iter()
            .filter(|c| c.kind != Kind::Terminal)
            .map(|c| {
                (
                    c.id,
                    c.series
                        .iter()
                        .map(|line| {
                            let (feed, card) =
                                query.field(line, c.kind).expect("exact retained field");
                            let points = feed
                                .points(card.group, card.source.key())
                                .map(|p| (p.seq, p.time_ms, fields::numeric(p.value), p.gap_before))
                                .collect::<Vec<_>>();
                            assert_eq!(points.len(), 18);
                            assert_eq!(points.last().unwrap().0, 18);
                            points
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = v.update(|_, cx| snapshot(&owner.read(cx).dashboard));
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let numeric = a.dashboard.hub.slots[&1].target.clone();
            let raw = a.dashboard.hub.slots[&raw_slot].target.clone();
            let raw_before = a.dashboard.hub.slots[&raw_slot]
                .terminal_feed()
                .unwrap()
                .raw_watermark();
            a.service.disconnect(numeric.binding.device_id).unwrap();
            a.service.disconnect(raw.binding.device_id).unwrap();
            a.dashboard.refresh_sources(&a.service);
            let w = &a.dashboard;
            assert_eq!(snapshot(w), before);
            for slot in [1, raw_slot] {
                assert!(w.hub.slots[&slot].invalid && w.hub.slots[&slot].disconnected);
                assert_eq!(w.hub.slots[&slot].warning(true), Some("Disconnected"));
            }
            let log = &w.hub.slots[&raw_slot];
            assert_eq!(
                log.terminal_status(false),
                widgets::TerminalStatus::Disconnected
            );
            assert_eq!(log.terminal_feed().unwrap().raw_watermark(), raw_before);
            assert_eq!(
                log.terminal_feed()
                    .unwrap()
                    .raw_rows()
                    .flat_map(|r| r.bytes().iter().copied())
                    .collect::<Vec<_>>(),
                b"janus-raw-retention\0\xff\n".to_vec()
            );
            assert!(sources::Target::read(&a.service, numeric.binding).is_none());
            assert!(sources::Target::read(&a.service, raw.binding).is_none());
            cx.notify();
        })
    });
    // Activity on the independent live connection must not change any old slot.
    write(&mut peers[1], 12345.);
    v.update(|_, cx| {
        owner.update(cx, |a, cx| {
            let other = a.dashboard.hub.slots[&2].target.binding;
            let until = Instant::now() + Duration::from_secs(3);
            while a.service.protocol_summary(other).unwrap().records < 19 {
                a.service.pump();
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(2));
            }
            a.dashboard.refresh_sources(&a.service);
            assert_eq!(snapshot(&a.dashboard), before);
            cx.notify();
        })
    });
    draw(v);
    v.run_until_parked();
    assert_eq!(estimate(v), Some(spectrum));
}
