//! FFT card presentation. The analysis cache/job owner must provide a checked
//! snapshot and explicit nominal sample rate; do not compute per GPUI paint.
use super::*;
use gpui_kit::{
    AppContext, Bounds, Pixels, canvas, component::tooltip::Tooltip, fill, point, size,
};
use std::{cell::Cell, rc::Rc};

#[path = "spectrum_math.rs"]
pub(super) mod math;
use math::{Bin, Error, Mode, Spectrum};

// The portable board stores explicit user input, never a guessed host receive
// rate. 128 is the current bounded display window (Feed::recent_samples).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub rate_hz: String,
    pub samples: u16,
    pub hann: bool,
    pub density: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            rate_hz: String::new(),
            samples: 128,
            hann: true,
            density: false,
        }
    }
}
impl Settings {
    pub fn rate(&self) -> Option<f64> {
        self.rate_hz
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n > 0. && *n / f64::from(self.samples) > 0.)
    }
    pub fn valid(&self) -> bool {
        [16, 32, 64, 128].contains(&self.samples)
            && self.rate_hz.len() <= 32
            && (self.rate_hz.is_empty() || self.rate().is_some())
    }
    pub fn window(&self) -> math::Window {
        if self.hann {
            math::Window::Hann
        } else {
            math::Window::Rectangular
        }
    }
    pub fn mode(&self) -> Mode {
        if self.density {
            Mode::PowerDensity
        } else {
            Mode::Amplitude
        }
    }
}
#[test]
fn rate_settings_are_explicit_and_bounded() {
    let mut s = Settings::default();
    assert!(s.valid());
    assert!(s.rate().is_none());
    s.rate_hz = "25".into();
    assert_eq!(s.rate(), Some(25.));
    for bad in ["0", "-1", "nan", "inf", "nonnumeric"] {
        s.rate_hz = bad.into();
        assert!(!s.valid());
    }
    s.rate_hz = "25".into();
    s.samples = 256;
    assert!(!s.valid());
}
// All analysis work uses owned numeric data and runs off the UI thread. The
// card's cache is bounded by the board's 64-widget limit and keyed by exact
// board revision, stream identity, group, field and settings.
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
type Watermark = (u64, u64, u64);
type Answer = Arc<[Result<Spectrum, Error>]>;
pub(super) const CADENCE: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    owner: uuid::Uuid,
    revision: u64,
    origin: janus_services::dashboard::FeedOrigin,
    group: janus_services::dashboard::Group,
    error_epoch: (u64, u64),
    lines: Vec<Line>,
    settings: Settings,
    waterfall: bool,
}
struct Completed {
    mark: Watermark,
    seq: Option<u64>,
    result: Answer,
}
struct Entry {
    identity: Identity,
    next: Instant,
    pending: Option<Watermark>,
    wake: bool,
    result: Option<Completed>,
    waterfall: super::waterfall::History,
}
impl Entry {
    // The waterfall worker is driven by visible dashboard renders. A source
    // may advance while another page is open, and a final FFT on returning
    // after disconnection would age the whole previously observed waterfall
    // out of its fixed horizon. Retain that exact observed history instead.
    // Error counters may have advanced while hidden; source, schema, settings
    // and board revision still must match. Never retain across a rebind.
    fn retain_disconnected(&mut self, identity: &Identity, disconnected: bool) -> bool {
        if !disconnected || !identity.waterfall || !self.waterfall.has_valid_snapshot() {
            return false;
        }
        let mut previous = self.identity.clone();
        previous.error_epoch = identity.error_epoch;
        if &previous != identity {
            return false;
        }
        self.pending = None; // retire an in-flight snapshot, if any
        self.wake = false;
        true
    }
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: HashMap<u32, Entry>,
    redraw: bool,
}
impl Cache {
    // Several workers and their timers can finish together. Wake the existing
    // UI event loop once and let it present the whole board at its deadline.
    fn request_redraw(&mut self, wake: &flume::Sender<()>) {
        if !std::mem::replace(&mut self.redraw, true) {
            let _ = wake.try_send(());
        }
    }
    pub(crate) fn redraw_pending(&self) -> bool {
        self.redraw
    }
    pub(crate) fn take_redraw(&mut self) -> bool {
        std::mem::take(&mut self.redraw)
    }
    #[cfg(test)]
    pub fn test_snapshot(&self, id: u32) -> Option<(u64, Option<(f64, f64)>)> {
        let r = self.entries.get(&id)?.result.as_ref()?;
        Some((
            r.seq?,
            r.result
                .first()?
                .as_ref()
                .ok()?
                .peak
                .map(|p| (p.hz, p.value)),
        ))
    }
    #[cfg(all(test, feature = "fixture-driver", debug_assertions))]
    pub fn test_multi_snapshot(&self, id: u32) -> Option<(u64, Vec<Option<(f64, f64)>>)> {
        let r = self.entries.get(&id)?.result.as_ref()?;
        Some((
            r.seq?,
            r.result
                .iter()
                .map(|result| result.as_ref().ok()?.peak.map(|p| (p.hz, p.value)))
                .collect(),
        ))
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.redraw = false;
    }
    pub fn forget(&mut self, id: u32) {
        self.entries.remove(&id);
    }
    fn complete(
        &mut self,
        id: u32,
        identity: &Identity,
        mark: Watermark,
        seq: Option<u64>,
        time_ms: Option<u64>,
        result: Vec<Result<Spectrum, Error>>,
    ) -> bool {
        if result.len() != identity.lines.len()
            || result.is_empty()
            || identity.waterfall && result.len() != 1
        {
            return false;
        }
        let Some(e) = self
            .entries
            .get_mut(&id)
            .filter(|e| &e.identity == identity && e.pending == Some(mark))
        else {
            return false;
        };
        e.pending = None;
        if identity.waterfall {
            e.waterfall.push(seq, time_ms, &result[0]);
        }
        e.result = Some(Completed {
            mark,
            seq,
            result: Arc::from(result),
        });
        true
    }
    pub fn view(
        &mut self,
        w: &Workspace,
        widget: &Widget,
        line: &Line,
        feed: &Feed,
        card: &Card,
        t: Tokens,
        en: bool,
        height: f32,
        cx: &mut Context<JanusApp>,
    ) -> Div {
        let id = widget.id;
        let settings = widget.spectrum.clone().unwrap_or_default();
        let Some(rate) = settings.rate().filter(|_| settings.valid()) else {
            self.forget(id);
            return render(
                Err(Error::InvalidConfig),
                settings.mode(),
                &line.unit,
                t,
                en,
                height,
            );
        };
        // Recording origins intentionally have no live target/session.
        // A real live feed still requires its concrete logical slot; the
        // caller's exact query selected from that slot or a typed recording.
        let disconnected = if feed.is_recording() {
            false
        } else if let Some(live) = w.hub.slots.get(&line.slot) {
            live.disconnected
        } else {
            self.forget(id);
            return empty(t, en);
        };
        if !current(feed, card) {
            self.forget(id);
            return empty(t, en);
        }
        let mark = feed.watermark();
        let identity = Identity {
            owner: w.doc.board_id,
            revision: w.revision,
            origin: feed.origin().clone(),
            group: card.group,
            error_epoch: (mark.1, mark.2),
            lines: widget.series.clone(),
            settings: settings.clone(),
            waterfall: widget.kind == Kind::Waterfall,
        };
        let now = Instant::now();
        // A removed/rebound card will never receive the previous job result.
        // A newly mounted id may have the same board id but not the revision.
        let e = self.entries.entry(id).or_insert_with(|| Entry {
            identity: identity.clone(),
            next: now,
            pending: None,
            wake: false,
            result: None,
            waterfall: Default::default(),
        });
        let retained = e.retain_disconnected(&identity, disconnected);
        if !retained && e.identity != identity {
            *e = Entry {
                identity: identity.clone(),
                next: now,
                pending: None,
                wake: false,
                result: None,
                waterfall: Default::default(),
            };
        }
        if !retained && e.pending.is_none() && !e.result.as_ref().is_some_and(|r| r.mark == mark) {
            if now >= e.next {
                let n = usize::from(settings.samples);
                // One exact same-record read for all series; independently
                // evaluate each numeric window without pairing or zero filling
                // absent channels. The existing 128×4 bound limits worker work.
                let keys = widget
                    .series
                    .iter()
                    .map(|l| l.field.key())
                    .collect::<Vec<_>>();
                let rows = feed.recent_samples(card.group, &keys, n);
                let seq = rows.last().map(|r| r.seq);
                let time_ms = rows.last().map(|r| r.time_ms);
                let samples = channel_windows(&rows, keys.len());
                let mode = settings.mode();
                let window = settings.window();
                e.next = now + CADENCE;
                e.pending = Some(mark);
                let key = identity.clone();
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            compute_channels(&samples, n, rate, window, mode)
                        })
                        .await;
                    let _ = this.update(cx, |app, _| {
                        let cache = app.dashboard.spectra.get_mut();
                        if cache.complete(id, &key, mark, seq, time_ms, result)
                            && app.route == crate::Route::Dashboard
                        {
                            cache.request_redraw(&app.event_continue);
                        }
                    });
                })
                .detach();
            } else if !e.wake {
                // If a stream stops during throttling, the final unread
                // watermark still gets processed; only one timer per card.
                e.wake = true;
                let delay = e.next.saturating_duration_since(now);
                let key = identity.clone();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update(cx, |app, _| {
                        let cache = app.dashboard.spectra.get_mut();
                        if let Some(e) = cache.entries.get_mut(&id).filter(|e| e.identity == key) {
                            e.wake = false;
                            if e.pending.is_none() && app.route == crate::Route::Dashboard {
                                cache.request_redraw(&app.event_continue);
                            }
                        }
                    });
                })
                .detach();
            }
        }
        let Some(last) = e.result.as_ref() else {
            return stack()
                .size_full()
                .items_center()
                .justify_center()
                .child(hint(word(en, "频谱计算中", "Computing spectrum"), t));
        };
        // Keep the explicit sequence marker even when a newer request is
        // processing. Never imply a previous snapshot contains new frames.
        let label = match last.seq {
            Some(n) => format!("{} #{n}", word(en, "频谱快照", "Spectrum snapshot")),
            None => word(en, "频谱快照", "Spectrum snapshot").to_owned(),
        };
        let status = if retained {
            format!(
                "{label} · {}",
                word(en, "已断开 · 保留", "Disconnected · retained")
            )
        } else if disconnected {
            format!("{label} · {}", word(en, "已断开", "Disconnected"))
        } else if last.mark != mark {
            format!("{label} · {}", word(en, "更新中", "Updating"))
        } else {
            label
        };
        let plot_height = (height - LABEL_H - space::XS).max(0.);
        stack()
            .w_full()
            .gap(px(space::XS))
            .child(
                hint(status, t)
                    .h(px(LABEL_H))
                    .line_height(px(LABEL_H))
                    .flex_none()
                    .truncate(),
            )
            .child(if identity.waterfall {
                super::waterfall::render(
                    &e.waterfall,
                    settings.mode(),
                    &line.unit,
                    t,
                    en,
                    plot_height,
                )
            } else if widget.series.len() == 1 {
                render(
                    last.result[0].as_ref().map_err(|e| *e),
                    settings.mode(),
                    &line.unit,
                    t,
                    en,
                    plot_height,
                )
            } else {
                render_channels(
                    &last.result,
                    &widget.series,
                    settings.mode(),
                    t,
                    en,
                    plot_height,
                )
            })
    }
}
// All channels share the actual record times but keep their own amplitude
// units and missing-window outcome. Never shift later values into a missing
// field's position or fill missing samples with zero.
fn channel_windows(
    rows: &[janus_services::dashboard::SampleRow<'_>],
    count: usize,
) -> Vec<Vec<math::Sample>> {
    (0..count)
        .map(|i| {
            rows.iter()
                .map(|r| math::Sample {
                    value: fields::numeric(r.values.get(i).copied().flatten()),
                    gap_before: r.gap_before,
                })
                .collect()
        })
        .collect()
}

fn compute_channels(
    samples: &[Vec<math::Sample>],
    n: usize,
    rate: f64,
    window: math::Window,
    mode: Mode,
) -> Vec<Result<Spectrum, Error>> {
    samples
        .iter()
        .map(|channel| math::compute(channel, n, rate, window, mode))
        .collect()
}

// The snapshot, scale, X labels and peak must all use the same line budget.
const LABEL_H: f32 = 20.;
const MIN_PLOT_H: f32 = 64.;

fn plot_height(height: f32) -> f32 {
    (height - 3. * LABEL_H - 3. * space::XS).max(MIN_PLOT_H)
}

#[test]
fn concurrent_transforms_share_one_wake_and_publish_even_without_more_rx() {
    let (tx, rx) = flume::bounded(1);
    let mut w = Workspace::default();
    let service = janus_services::AppService::with_mode(janus_services::ServiceMode::Mock);
    let now = Instant::now();
    w.spectra.get_mut().request_redraw(&tx);
    rx.try_recv().unwrap();
    w.spectra.get_mut().request_redraw(&tx);
    assert!(rx.is_empty());
    assert!(w.present(&service, now, false));
    assert!(!w.present(&service, now, false));
    let step = crate::event_budget::SAMPLE_REFRESH_INTERVAL;
    w.spectra.get_mut().request_redraw(&tx);
    rx.try_recv().unwrap();
    assert!(!w.present(&service, now + step / 2, false));
    assert_eq!(w.deadline(), Some(now + step));
    assert!(w.present(&service, now + step, false));
    assert!(w.deadline().is_none());
    assert!(!w.present(&service, now + step * 2, false));
}

#[test]
fn spectrum_card_reserves_axis_and_status_rows() {
    assert_eq!(plot_height(0.), MIN_PLOT_H);
    for rows in 6..=12 {
        let (_, body) = content_size(
            440.,
            rows as f32 * crate::pages::dashboard::layout::STEP - space::SM,
        );
        let line = LABEL_H + space::XS;
        let graph = plot_height(body - line);
        assert!(graph >= MIN_PLOT_H && graph + 4. * line <= body);
    }
}

#[test]
fn same_record_multi_channel_fft_retains_independent_units_peaks_and_missing() {
    use janus_services::dashboard::{SampleRow, Value};
    let rows = (0..16)
        .map(|i| SampleRow {
            seq: i,
            time_ms: i * 31,
            gap_before: false,
            values: vec![
                Some(Value::Number(
                    3. * (std::f64::consts::TAU * 2. * i as f64 / 16.).sin(),
                )),
                Some(Value::Number(
                    7. * (std::f64::consts::TAU * 4. * i as f64 / 16.).sin(),
                )),
                (i != 6).then_some(Value::Number(2.)),
                Some(Value::Number(f64::NAN)),
            ],
        })
        .collect::<Vec<_>>();
    let windows = channel_windows(&rows, 4);
    let fft = compute_channels(
        &windows,
        16,
        32.,
        math::Window::Rectangular,
        Mode::Amplitude,
    );
    assert_eq!(fft.len(), 4);
    for (i, (hz, amp)) in [(4., 3.), (8., 7.)].into_iter().enumerate() {
        let actual = fft[i].as_ref().unwrap().peak.unwrap();
        assert!((actual.hz - hz).abs() < 1e-9);
        assert!((actual.value - amp).abs() < 1e-9);
    }
    assert_eq!(fft[2].as_ref().unwrap_err(), &Error::Missing);
    assert_eq!(fft[3].as_ref().unwrap_err(), &Error::Missing);
    let mut interrupted = windows;
    interrupted[0][8].gap_before = true;
    interrupted[1][8].gap_before = true;
    let fft = compute_channels(
        &interrupted,
        16,
        32.,
        math::Window::Rectangular,
        Mode::Amplitude,
    );
    assert_eq!(fft[0].as_ref().unwrap_err(), &Error::Gap);
    assert_eq!(fft[1].as_ref().unwrap_err(), &Error::Gap);
    for count in 2..=4 {
        // The layout's 1 + 5*N rows leave room for separate caption,
        // scale, peak, graph, frequency axis and one shared snapshot row.
        let rows = 1 + 5 * count;
        let (_, body) = content_size(
            440.,
            rows as f32 * crate::pages::dashboard::layout::STEP - space::SM,
        );
        let line = LABEL_H + space::XS;
        let pane = channel_pane_height(body - line, count);
        let graph = plot_height(pane - line);
        assert!(graph >= MIN_PLOT_H && graph + 4. * line <= pane);
        assert!(pane * count as f32 + space::SM * (count - 1) as f32 + line <= body + 0.001);
    }
}

#[test]
fn disconnected_waterfall_retains_observed_history_and_retires_pending_job() {
    use janus_services::{ProtocolDescriptor, SessionKey, StreamBinding, TransportType};
    let identity = Identity {
        owner: uuid::Uuid::nil(),
        revision: 1,
        origin: janus_services::dashboard::FeedOrigin::Live {
            binding: StreamBinding {
                device_id: 1,
                transport: TransportType::Tcp,
                generation: 1,
                protocol: ProtocolDescriptor {
                    id: "test",
                    name: "Test",
                    version: 1,
                    max_frame_bytes: 128,
                },
            },
            session: SessionKey {
                session_id: 1,
                epoch: 1,
            },
            route: "test".into(),
        },
        group: janus_services::dashboard::Group::Generic,
        error_epoch: (0, 0),
        lines: vec![Line {
            slot: 1,
            group: Channel::Generic,
            field: fields::Source::Signal("CH1".into()),
            axis: None,
            unit: "V".into(),
        }],
        settings: Settings {
            rate_hz: "25".into(),
            samples: 16,
            hann: false,
            density: false,
        },
        waterfall: true,
    };
    let mut cache = Cache::default();
    cache.entries.insert(
        1,
        Entry {
            identity: identity.clone(),
            next: Instant::now(),
            pending: None,
            wake: false,
            result: None,
            waterfall: Default::default(),
        },
    );
    let fft = || {
        math::compute(
            &[math::Sample {
                value: Some(1.),
                gap_before: false,
            }; 16],
            16,
            25.,
            math::Window::Rectangular,
            Mode::Amplitude,
        )
    };
    for seq in 1..=64 {
        let mark = (seq, 0, 0);
        cache.entries.get_mut(&1).unwrap().pending = Some(mark);
        assert!(cache.complete(1, &identity, mark, Some(seq), Some(seq * 250), vec![fft()]));
    }
    let pending = (1000, 0, 0);
    let e = cache.entries.get_mut(&1).unwrap();
    e.pending = Some(pending);
    e.wake = true;
    assert!(!e.retain_disconnected(&identity, false)); // live navigation continues normally
    let mut disconnected = identity.clone();
    disconnected.error_epoch = (2, 1); // while dashboard wasn't visible
    assert!(e.retain_disconnected(&disconnected, true));
    assert!(e.pending.is_none() && !e.wake);
    assert_eq!(e.waterfall.test_cursor(), Some((64, 64)));
    assert_eq!(e.result.as_ref().unwrap().seq, Some(64));
    assert!(!cache.complete(
        1,
        &identity,
        pending,
        Some(1000),
        Some(120_000),
        vec![fft()]
    ));
    let e = cache.entries.get_mut(&1).unwrap();
    assert_eq!(e.waterfall.test_cursor(), Some((64, 64)));
    let mut changed = disconnected.clone();
    changed.settings.rate_hz = "50".into();
    assert!(!e.retain_disconnected(&changed, true));
    let mut rebound = disconnected;
    if let janus_services::dashboard::FeedOrigin::Live { session, .. } = &mut rebound.origin {
        session.epoch += 1;
    } else {
        unreachable!("fixture has a live source");
    }
    assert!(!e.retain_disconnected(&rebound, true));

    // A new multi-channel configuration can reuse card id and watermark,
    // but neither an old waterfall completion nor a stale source revision
    // may publish into it. A partial answer cannot retire the current job.
    let mut multi = identity.clone();
    multi.waterfall = false;
    multi.revision += 1;
    if let janus_services::dashboard::FeedOrigin::Live { session, .. } = &mut multi.origin {
        session.epoch += 1;
    } else {
        unreachable!("fixture has a live source");
    }
    let mut second = multi.lines[0].clone();
    second.field = fields::Source::Signal("CH2".into());
    multi.lines.push(second);
    let mark = (1001, 0, 0);
    *cache.entries.get_mut(&1).unwrap() = Entry {
        identity: multi.clone(),
        next: Instant::now(),
        pending: Some(mark),
        wake: false,
        result: None,
        waterfall: Default::default(),
    };
    assert!(!cache.complete(1, &identity, mark, Some(1001), Some(121_000), vec![fft()]));
    assert!(!cache.complete(1, &multi, mark, Some(1001), Some(121_000), vec![fft()]));
    let mut stale = multi.clone();
    stale.lines.swap(0, 1);
    assert!(!cache.complete(
        1,
        &stale,
        mark,
        Some(1001),
        Some(121_000),
        vec![fft(), fft()]
    ));
    assert!(cache.complete(
        1,
        &multi,
        mark,
        Some(1001),
        Some(121_000),
        vec![fft(), Err(Error::Missing)]
    ));
    let e = &cache.entries[&1];
    let completed = e.result.as_ref().unwrap();
    assert_eq!(completed.seq, Some(1001));
    assert!(completed.result[0].is_ok());
    assert_eq!(completed.result[1].as_ref().unwrap_err(), &Error::Missing);
    assert!(e.pending.is_none());
    assert!(!e.waterfall.has_valid_snapshot());

    // Reopening the exact same bytes and seeking to the same cursor each
    // produce a new recording generation. Names, slot, board revision and
    // sequence alone are not sufficient to accept an asynchronous completion.
    use janus_services::dashboard::replay::{Clock, Format, Recording};
    use std::{io::Cursor, sync::atomic::AtomicBool};
    let cancel = AtomicBool::new(false);
    let open = || {
        Recording::new(
            Cursor::new(b"TimeMs,CH1,CH2\n0,1,2\n".as_slice()),
            Format::Wide {
                skip: 0,
                clock: Clock::Milliseconds("TimeMs".into()),
                fields: vec![],
            },
            &cancel,
        )
        .unwrap()
    };
    let first_recording = open();
    let mut reopened = open();
    let mut old = multi.clone();
    old.origin = first_recording.feed().origin().clone();
    let mut new = multi;
    new.origin = reopened.feed().origin().clone();
    let mark = first_recording.feed().watermark();
    assert_eq!(mark, reopened.feed().watermark());
    assert_ne!(old.origin, new.origin);
    let pending = |identity: Identity| Entry {
        identity,
        next: Instant::now(),
        pending: Some(mark),
        wake: false,
        result: None,
        waterfall: Default::default(),
    };
    cache.entries.insert(1, pending(new.clone()));
    let no_samples = || vec![Err(Error::Insufficient), Err(Error::Insufficient)];
    assert!(!cache.complete(1, &old, mark, None, None, no_samples()));
    let before_seek = new.clone();
    reopened.seek(0, &cancel).unwrap();
    new.origin = reopened.feed().origin().clone();
    assert_eq!(mark, reopened.feed().watermark());
    assert_ne!(before_seek.origin, new.origin);
    cache.entries.insert(1, pending(new.clone()));
    assert!(!cache.complete(1, &before_seek, mark, None, None, no_samples()));
    cache.forget(1);
    assert!(!cache.complete(1, &new, mark, None, None, no_samples()));
}

pub(super) fn render(
    result: Result<&Spectrum, Error>,
    mode: Mode,
    unit: &str,
    t: Tokens,
    en: bool,
    height: f32,
) -> Div {
    render_series(result, mode, unit, t.accent, 0, t, en, height)
}

fn channel_pane_height(height: f32, count: usize) -> f32 {
    (height - space::SM * count.saturating_sub(1) as f32).max(0.) / count.max(1) as f32
}

fn render_channels(
    results: &[Result<Spectrum, Error>],
    lines: &[Line],
    mode: Mode,
    t: Tokens,
    en: bool,
    height: f32,
) -> Div {
    // Small multiples share the same explicit frequency rate/window but
    // never compare mismatched amplitude units on one unlabeled scale.
    let pane_height = channel_pane_height(height, lines.len());
    // Use the same separated channel order as the four-trace palette
    // convention (blue, amber, green, rose), from the current theme tokens.
    let colors = [0, 2, 1, 4];
    let mut panes = stack().w_full().gap(px(space::SM));
    for (i, (line, result)) in lines.iter().zip(results).enumerate() {
        let color = crate::pages::plot::channel_color(&t, colors[i]);
        panes = panes.child(
            stack()
                .w_full()
                .h(px(pane_height))
                .flex_none()
                .gap(px(space::XS))
                .child(
                    hint(line.caption(), t)
                        .h(px(LABEL_H))
                        .line_height(px(LABEL_H))
                        .flex_none()
                        .text_color(rgb(color))
                        .truncate(),
                )
                .child(
                    render_series(
                        result.as_ref().map_err(|e| *e),
                        mode,
                        &line.unit,
                        color,
                        i,
                        t,
                        en,
                        (pane_height - LABEL_H - space::XS).max(0.),
                    )
                    .flex_1(),
                ),
        );
    }
    panes
}

#[allow(clippy::too_many_arguments)]
fn render_series(
    result: Result<&Spectrum, Error>,
    mode: Mode,
    unit: &str,
    color: u32,
    index: usize,
    t: Tokens,
    en: bool,
    height: f32,
) -> Div {
    let spectrum = match result {
        Ok(s) => s,
        Err(e) => {
            let message = match e {
                Error::InvalidConfig => word(en, "请设置有效采样率/窗口", "Set sample rate/window"),
                Error::Insufficient => word(en, "等待足够样本", "Waiting for samples"),
                Error::Missing => word(en, "窗口内有缺测", "Missing in window"),
                Error::Gap => word(en, "窗口内有断点", "Gap in window"),
                Error::Overflow => word(en, "频谱超出数值范围", "Spectrum overflow"),
            };
            return stack()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(space::SM))
                .child(
                    div()
                        .text_size(px(crate::theme::typography::FONT_SIZE_2XL))
                        .text_color(rgb(t.ink_muted))
                        .child("—"),
                )
                .child(hint(message, t));
        }
    };
    // Immutable analysis snapshot: all plotted points and their hover values
    // originate in the same calculation, no interpolation or fabricated bins.
    let bins: Rc<[Bin]> = Rc::from(spectrum.bins.clone());
    let max = bins.iter().map(|b| b.value).fold(0., f64::max);
    let top = if max > 0. { max } else { 1. };
    let plot_height = plot_height(height);
    let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let pre = bounds.clone();
    let hover_bounds = bounds.clone();
    let paint_bins = bins.clone();
    let hover_bins = bins;
    let suffix = match mode {
        Mode::Amplitude => unit.to_owned(),
        Mode::PowerDensity if unit.is_empty() => word(en, "数值²/Hz", "value²/Hz").to_string(),
        Mode::PowerDensity => format!("{unit}²/Hz"),
    };
    let hover_unit = suffix.clone();
    let graph = canvas(
        move |b, _, _| pre.set(Some(b)),
        move |b, _, win, _| {
            if paint_bins.is_empty() || b.size.width <= px(0.) || b.size.height <= px(0.) {
                return;
            }
            // Four horizontal level marks and the baseline remain readable in
            // all materials. Bars use the theme accent; no PASS/FAIL semantics.
            for level in 0..=4 {
                let y = b.origin.y + (b.size.height - px(space::HAIRLINE)) * (level as f32 / 4.);
                win.paint_quad(fill(
                    Bounds {
                        origin: point(b.origin.x, y),
                        size: size(b.size.width, px(space::HAIRLINE)),
                    },
                    rgb(t.line),
                ));
            }
            let dx = b.size.width / paint_bins.len() as f32;
            for (i, f) in paint_bins.iter().enumerate() {
                let h = b.size.height * (f.value / top).clamp(0., 1.) as f32;
                // A zero bin is zero, not an unlabelled one-pixel magnitude.
                if h <= px(0.) {
                    continue;
                }
                win.paint_quad(fill(
                    Bounds {
                        origin: point(b.origin.x + dx * i as f32, b.origin.y + b.size.height - h),
                        size: size((dx - px(0.5)).max(px(0.1)).min(dx), h),
                    },
                    rgb(color),
                ));
            }
        },
    )
    .w_full()
    .h(px(plot_height))
    .flex_none();
    let tooltip = move |win: &mut Window, cx: &mut gpui_kit::App| {
        let text = hover_bounds
            .get()
            .and_then(|b| {
                let cursor = win.mouse_position();
                if !b.contains(&cursor) || b.size.width <= px(0.) {
                    return None;
                }
                let fraction = f32::from(cursor.x - b.origin.x) / f32::from(b.size.width);
                let k = ((fraction * hover_bins.len() as f32).floor() as usize)
                    .min(hover_bins.len().saturating_sub(1));
                let bin = hover_bins.get(k)?;
                Some(format!(
                    "{} · {} Hz · {} {}",
                    word(en, "频点", "Bin"),
                    bin.hz,
                    bin.value,
                    hover_unit
                ))
            })
            .unwrap_or_else(|| word(en, "频谱", "Spectrum").to_owned());
        Tooltip::new(text).build(win, cx)
    };
    let mode_label = match mode {
        Mode::Amplitude => word(en, "幅值", "Amplitude"),
        Mode::PowerDensity => word(en, "功率谱密度", "PSD"),
    };
    let peak = spectrum.peak.map_or_else(
        || word(en, "峰值 —", "Peak —").to_owned(),
        |p| {
            format!(
                "{} {} Hz · {} {}",
                word(en, "峰值", "Peak"),
                format::compact(p.hz),
                format::compact(p.value),
                suffix
            )
        },
    );
    stack()
        .w_full()
        .gap(px(space::XS))
        .line_height(px(LABEL_H))
        .child(
            row()
                .h(px(LABEL_H))
                .flex_none()
                .gap(px(space::SM))
                .justify_between()
                .child(
                    hint(
                        format!(
                            "{} · N={} · Fs={} Hz",
                            mode_label,
                            spectrum.samples,
                            format::compact(spectrum.rate_hz)
                        ),
                        t,
                    )
                    .truncate(),
                )
                .child(hint(format!("{} {}", format::compact(max), suffix), t).truncate()),
        )
        .child(
            div()
                .id(("dashboard-spectrum-plot", index))
                .w_full()
                .child(graph)
                .tooltip(tooltip),
        )
        .child(
            row()
                .h(px(LABEL_H))
                .flex_none()
                .justify_between()
                .child(hint("0 Hz", t))
                .child(hint(
                    format!("{} Hz", format::compact(spectrum.rate_hz / 2.)),
                    t,
                )),
        )
        .child(hint(peak, t).h(px(LABEL_H)).flex_none().truncate())
}
