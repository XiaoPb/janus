//! Runtime-only offline recording for one explicitly selected logical slot.
//! No app connection is synthesized. Disk reads and playback pacing belong to
//! one bounded worker; the UI only receives immutable display windows.
use super::*;
use gpui_kit::{
    App, RenderOnce, WeakEntity, base::input::InputState, component::button::ButtonVariants,
};
use janus_services::{
    csv_replay::PlaybackState,
    dashboard::{
        Feed, Group,
        replay::{Clock, Format, Recording},
    },
};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Long,
    Milliseconds,
    Seconds,
    SampleRate,
}
impl Mode {
    fn wide(self) -> bool {
        self != Self::Long
    }
    fn label(self, en: bool) -> &'static str {
        match self {
            Self::Long => word(en, "Janus 协议 CSV", "Janus protocol CSV"),
            Self::Milliseconds => word(en, "宽表 · 毫秒", "Wide · milliseconds"),
            Self::Seconds => word(en, "宽表 · 秒", "Wide · seconds"),
            Self::SampleRate => word(en, "宽表 · 采样率", "Wide · sample rate"),
        }
    }
}
#[derive(Clone)]
pub(super) struct Setup {
    id: Uuid,
    board: Uuid,
    revision: u64,
    slot: u32,
    mode: Mode,
    picking: bool,
    invalid: bool,
}
#[derive(Clone, Copy, Debug)]
enum Command {
    Play,
    Pause,
    Seek(u64),
    Speed(f64),
}
struct Snapshot {
    feed: Option<Feed>,
    state: PlaybackState,
    speed: f64,
    error: bool,
    ack: bool,
}

// Prevent stop/re-open races from creating an unbounded pool of file workers.
// Holding a permit never blocks the UI; a second open can be retried promptly.
static WORKER_ACTIVE: AtomicBool = AtomicBool::new(false);
struct Permit;
impl Permit {
    fn take() -> Option<Self> {
        WORKER_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        WORKER_ACTIVE.store(false, Ordering::Release);
    }
}

pub(super) struct Runtime {
    id: Uuid,
    pub slot: u32,
    mode: Mode,
    cancel: Arc<AtomicBool>,
    commands: flume::Sender<Command>,
    feed: Option<Feed>,
    state: PlaybackState,
    speed: f64,
    pending: bool,
    opening: bool,
    error: bool,
}
impl Drop for Runtime {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl Runtime {
    #[cfg(all(test, feature = "fixture-driver", debug_assertions))]
    pub(super) fn gesture_fixture(feed: Feed) -> Self {
        Self {
            id: Uuid::new_v4(),
            slot: 1,
            mode: Mode::Milliseconds,
            cancel: Default::default(),
            commands: flume::bounded(1).0,
            feed: Some(feed),
            state: PlaybackState::Completed,
            speed: 1.,
            pending: false,
            opening: false,
            error: false,
        }
    }

    fn start(
        path: PathBuf,
        slot: u32,
        mode: Mode,
        format: Format,
        required: Vec<String>,
    ) -> Option<(Self, flume::Receiver<Snapshot>)> {
        let permit = Permit::take()?;
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let (commands, rx) = flume::bounded(1);
        let (tx, snapshots) = flume::bounded(1);
        std::thread::Builder::new()
            .name("janus-dashboard-replay".into())
            .spawn(move || {
                let _permit = permit;
                worker(path, format, required, stop, rx, tx);
            })
            .ok()?;
        Some((
            Self {
                id: Uuid::new_v4(),
                slot,
                mode,
                cancel,
                commands,
                feed: None,
                state: PlaybackState::Paused,
                speed: 1.,
                pending: true,
                opening: true,
                error: false,
            },
            snapshots,
        ))
    }
    fn send(&mut self, command: Command) {
        if self.pending || self.opening {
            return;
        }
        if self.commands.try_send(command).is_ok() {
            self.pending = true;
        }
    }
    fn publish(&mut self, update: Snapshot) -> bool {
        self.opening = false;
        self.pending &= !update.ack;
        self.state = update.state;
        self.speed = update.speed;
        self.error = update.error;
        let generation_changed = self
            .feed
            .as_ref()
            .zip(update.feed.as_ref())
            .is_none_or(|(a, b)| !a.same_origin(b));
        self.feed = update.feed;
        generation_changed
    }
    pub fn status(&self, en: bool) -> &'static str {
        if self.opening {
            return word(en, "打开录制文件", "Opening recording");
        }
        if self.error {
            return word(en, "回放失败", "Replay failed");
        }
        match self.state {
            PlaybackState::Playing => word(en, "回放中", "Playing recording"),
            PlaybackState::Paused => word(en, "回放暂停", "Replay paused"),
            PlaybackState::Completed => word(en, "回放完成", "Replay complete"),
            PlaybackState::Cancelled => word(en, "回放取消", "Replay cancelled"),
            PlaybackState::Failed => word(en, "回放失败", "Replay failed"),
        }
    }
    pub fn widget_status(&self, c: &Widget, en: bool) -> Option<&'static str> {
        if !c.uses(self.slot) {
            return None;
        }
        if c.panel.is_some()
            || c.terminal_slot.is_some()
            || c.series.iter().any(|l| l.slot != self.slot)
            || !self.mode.wide() && !supports_sparse(c.kind)
            || self.mode.wide()
                && c.series
                    .iter()
                    .any(|l| matches!(l.field, fields::Source::Text(_)))
        {
            return Some(word(en, "录制数据不支持", "Unavailable in recording"));
        }
        Some(self.status(en))
    }
    pub fn query(&self, line: &Line, kind: Kind) -> Option<(&Feed, Card)> {
        if line.slot != self.slot
            || line.group != Channel::Generic
            || !supported_field(&line.field)
            || (!self.mode.wide() && !supports_sparse(kind))
            || (self.mode.wide() && !matches!(line.field, fields::Source::Signal(_)))
        {
            return None;
        }
        Some((
            self.feed.as_ref()?,
            Card {
                group: Group::Generic,
                source: line.field.clone(),
                kind,
                span: 12,
            },
        ))
    }
}
fn supports_sparse(kind: Kind) -> bool {
    // The long CSV writer did not preserve frame boundary IDs. Scalar and
    // table/trace views can show exactly the sparse rows; synchronized vectors
    // and FFT require a wide recording with complete row identity.
    matches!(
        kind,
        Kind::Latest
            | Kind::Trend
            | Kind::Table
            | Kind::Stats
            | Kind::Gauge
            | Kind::FixedGauge
            | Kind::NumberRows
            | Kind::Histogram
            | Kind::Sparkline
    )
}
fn supported_field(field: &fields::Source) -> bool {
    matches!(field, fields::Source::Signal(_) | fields::Source::Text(_))
}
fn eligible(w: &Workspace, slot: u32) -> bool {
    if !w.doc.slots.iter().any(|s| s.id == slot) || !w.hub.slots.is_empty() {
        return false;
    }
    w.doc
        .widgets
        .iter()
        .flat_map(|w| &w.series)
        .any(|l| l.slot == slot && l.group == Channel::Generic && supported_field(&l.field))
}
fn send_snapshot(tx: &flume::Sender<Snapshot>, cancel: &AtomicBool, mut value: Snapshot) -> bool {
    loop {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        match tx.send_timeout(value, Duration::from_millis(25)) {
            Ok(()) => return true,
            Err(flume::SendTimeoutError::Timeout(v)) => value = v,
            Err(flume::SendTimeoutError::Disconnected(_)) => return false,
        }
    }
}
fn worker(
    path: PathBuf,
    format: Format,
    required: Vec<String>,
    stop: Arc<AtomicBool>,
    rx: flume::Receiver<Command>,
    tx: flume::Sender<Snapshot>,
) {
    let Ok(mut player) = Recording::open(&path, format, &stop) else {
        send_snapshot(
            &tx,
            &stop,
            Snapshot {
                feed: None,
                state: PlaybackState::Failed,
                speed: 1.,
                error: true,
                ack: true,
            },
        );
        return;
    };
    if let Some(fields) = player.wide_fields() {
        let fields = fields.collect::<HashSet<_>>();
        if required.iter().any(|name| !fields.contains(name.as_str())) {
            send_snapshot(
                &tx,
                &stop,
                Snapshot {
                    feed: None,
                    state: PlaybackState::Failed,
                    speed: 1.,
                    error: true,
                    ack: true,
                },
            );
            return;
        }
    }
    let emit = |player: &Recording<std::io::BufReader<std::fs::File>>, error: bool, ack: bool| {
        send_snapshot(
            &tx,
            &stop,
            Snapshot {
                feed: Some(player.feed().clone()),
                state: player.state(),
                speed: player.speed(),
                error,
                ack,
            },
        )
    };
    if !emit(&player, false, true) {
        return;
    }
    let mut last = Instant::now();
    let mut wait = Duration::from_millis(100);
    while !stop.load(Ordering::Acquire) {
        match rx.recv_timeout(wait) {
            Ok(command) => {
                let now = Instant::now();
                let mut error = false;
                if player.verify_source().is_err() {
                    send_snapshot(
                        &tx,
                        &stop,
                        Snapshot {
                            feed: None,
                            state: PlaybackState::Failed,
                            speed: player.speed(),
                            error: true,
                            ack: true,
                        },
                    );
                    break;
                }
                if matches!(command, Command::Pause | Command::Speed(_))
                    && player.state() == PlaybackState::Playing
                {
                    error |= player
                        .poll(now.saturating_duration_since(last), &stop)
                        .error
                        .is_some();
                }
                last = now;
                match command {
                    Command::Play => player.play(),
                    Command::Pause => player.pause(),
                    Command::Seek(row) => error |= player.seek(row, &stop).is_err(),
                    Command::Speed(speed) => error |= player.set_speed(speed).is_err(),
                }
                if player.verify_source().is_err() {
                    send_snapshot(
                        &tx,
                        &stop,
                        Snapshot {
                            feed: None,
                            state: PlaybackState::Failed,
                            speed: player.speed(),
                            error: true,
                            ack: true,
                        },
                    );
                    break;
                }
                if !emit(&player, error, true) {
                    break;
                }
                wait = if player.state() == PlaybackState::Playing {
                    Duration::ZERO
                } else {
                    Duration::from_millis(100)
                };
            }
            Err(flume::RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                if player.state() == PlaybackState::Playing {
                    if player.verify_source().is_err() {
                        send_snapshot(
                            &tx,
                            &stop,
                            Snapshot {
                                feed: None,
                                state: PlaybackState::Failed,
                                speed: player.speed(),
                                error: true,
                                ack: false,
                            },
                        );
                        break;
                    }
                    let result = player.poll(now.saturating_duration_since(last), &stop);
                    if player.verify_source().is_err() {
                        send_snapshot(
                            &tx,
                            &stop,
                            Snapshot {
                                feed: None,
                                state: PlaybackState::Failed,
                                speed: player.speed(),
                                error: true,
                                ack: false,
                            },
                        );
                        break;
                    }
                    if result.changed && !emit(&player, result.error.is_some(), false) {
                        break;
                    }
                    wait = result
                        .wake_after
                        .unwrap_or(Duration::from_millis(100))
                        .max(Duration::from_millis(16));
                }
                last = now;
            }
            Err(flume::RecvTimeoutError::Disconnected) => break,
        }
    }
}
impl Workspace {
    fn reset_recording_views(&mut self) {
        self.hub.filtered = Default::default();
        self.spectra.get_mut().clear();
        self.motion.get_mut().clear();
        // Trace points use the feed's clock. Creating a fresh UI clock at
        // delivery would shift every X coordinate by the worker queue delay.
        self.charts = self
            .recording
            .as_ref()
            .and_then(|r| r.feed.as_ref()?.host_time(0))
            .map(super::super::plot::board::Views::with_origin)
            .unwrap_or_default();
        self.trajectory_views.clear();
    }
    pub(super) fn stop_recording(&mut self) {
        self.recording_setup = None;
        if self.recording.take().is_some() {
            self.reset_recording_views();
            self.terminal_views.get_mut().clear();
            self.projections.clear();
            self.error = None;
        }
    }
    pub(super) fn display_source(&self, line: &Line, kind: Kind) -> Option<(&Feed, Card)> {
        match &self.recording {
            Some(r) => r.query(line, kind),
            None => self.hub.slots.get(&line.slot)?.query(line, kind),
        }
    }
}

pub(super) fn launch_button(app: &JanusApp, slot: u32, cx: &Context<JanusApp>) -> Button {
    let en = app.language == Language::English;
    let w = &app.dashboard;
    ui::regular_button(Button::new("board-replay-choose"))
        .label(word(en, "回放 CSV", "Replay CSV"))
        .tooltip(word(
            en,
            "为未绑定的数据源回放本地 CSV 文件",
            "Replay a local CSV in an unbound source slot",
        ))
        .disabled(w.busy || w.paused || w.recording.is_some() || !eligible(w, slot))
        .on_click(cx.listener(move |app, _, _, cx| {
            let w = &mut app.dashboard;
            if w.busy || w.paused || w.recording.is_some() || !eligible(w, slot) {
                return;
            }
            w.recording_setup = Some(Setup {
                id: Uuid::new_v4(),
                board: w.doc.board_id,
                revision: w.revision,
                slot,
                mode: Mode::Long,
                picking: false,
                invalid: false,
            });
            cx.notify();
        }))
}
fn choose(app: &mut JanusApp, setup_id: Uuid, format: Format, cx: &mut Context<JanusApp>) {
    let w = &mut app.dashboard;
    let Some(setup) = w
        .recording_setup
        .as_ref()
        .filter(|s| s.id == setup_id && !s.picking)
    else {
        return;
    };
    let owner = setup.board;
    let revision = setup.revision;
    if w.doc.board_id != owner
        || w.revision != revision
        || !eligible(w, setup.slot)
        || w.busy
        || w.paused
        || w.recording.is_some()
    {
        return;
    }
    let setup = w.recording_setup.as_mut().unwrap();
    setup.picking = true;
    setup.invalid = false;
    let slot = setup.slot;
    let mode = setup.mode;
    let picker = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.spawn(async move |this, cx| {
        let selected = match picker.await {
            Ok(Ok(Some(mut paths))) if paths.len() == 1 => Some(paths.remove(0)),
            _ => None,
        };
        let result = this.update(cx, |app, cx| {
            let w = &mut app.dashboard;
            if w.doc.board_id != owner
                || w.revision != revision
                || w.recording_setup
                    .as_ref()
                    .is_none_or(|s| s.id != setup_id || !s.picking)
            {
                return None;
            }
            let s = w.recording_setup.as_mut().unwrap();
            s.picking = false;
            if app.route != crate::Route::Dashboard {
                w.recording_setup = None;
                return None;
            }
            let Some(path) = selected else {
                cx.notify();
                return None;
            };
            if !eligible(w, slot) || w.recording.is_some() || w.busy || w.paused {
                return None;
            }
            let required = w
                .doc
                .widgets
                .iter()
                .flat_map(|w| &w.series)
                .chain(
                    w.doc
                        .sections
                        .iter()
                        .filter_map(|s| s.rule.as_ref().map(|r| &r.key)),
                )
                .filter_map(|l| match &l.field {
                    fields::Source::Signal(name)
                        if l.slot == slot && l.group == Channel::Generic =>
                    {
                        Some(name.clone())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            let Some((runtime, rx)) = Runtime::start(path, slot, mode, format, required) else {
                w.error = Some(Problem::Unavailable);
                cx.notify();
                return None;
            };
            let id = runtime.id;
            w.recording_setup = None;
            w.stop_acquisition();
            w.recording = Some(runtime);
            w.hub.filtered = Default::default();
            w.projections.clear();
            w.error = None;
            cx.notify();
            Some((id, rx))
        });
        let Ok(Some((id, rx))) = result else {
            return;
        };
        while let Ok(snapshot) = rx.recv_async().await {
            let Ok(keep) = this.update(cx, |app, cx| {
                let w = &mut app.dashboard;
                let Some(runtime) = w
                    .recording
                    .as_mut()
                    .filter(|r| r.id == id && w.doc.board_id == owner)
                else {
                    return false;
                };
                let first = runtime.opening;
                let generation_changed = runtime.publish(snapshot);
                let ready = runtime.feed.is_some();
                let failed_without_source = runtime.error && runtime.feed.is_none();
                if generation_changed {
                    w.reset_recording_views();
                }
                if first && ready {
                    w.finish_edit();
                }
                if let Some(runtime) = &w.recording {
                    w.hub.filtered.refresh_recording(&w.doc, runtime);
                }
                if failed_without_source {
                    w.stop_recording();
                    w.error = Some(if first {
                        Problem::Recording
                    } else {
                        Problem::RecordingChanged
                    });
                    cx.notify();
                    return false;
                }
                if app.route == crate::Route::Dashboard {
                    cx.notify();
                }
                true
            }) else {
                break;
            };
            if !keep {
                break;
            }
        }
        // An unexpectedly terminated worker must not leave Play or an
        // outstanding command displayed forever. Stop/switch already removed
        // the old runtime, so this fence cannot affect a new board.
        let _ = this.update(cx, |app, cx| {
            if let Some(runtime) = app.dashboard.recording.as_mut().filter(|r| r.id == id) {
                runtime.pending = false;
                runtime.opening = false;
                runtime.error = true;
                runtime.state = PlaybackState::Failed;
                cx.notify();
            }
        });
    })
    .detach();
}

#[derive(IntoElement)]
struct SetupInputs {
    view: WeakEntity<JanusApp>,
    state: Setup,
    en: bool,
}
impl RenderOnce for SetupInputs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.state.id;
        let mode = self.state.mode;
        let picking = self.state.picking;
        let en = self.en;
        let clock =
            window.use_keyed_state(format!("recording-clock-{id}-{mode:?}"), cx, |win, cx| {
                InputState::new(win, cx).default_value(match mode {
                    Mode::Milliseconds => "TimeMs",
                    Mode::Seconds => "Time",
                    Mode::SampleRate => "25",
                    Mode::Long => "",
                })
            });
        let skip = window.use_keyed_state(format!("recording-skip-{id}"), cx, |win, cx| {
            InputState::new(win, cx).default_value("0")
        });
        let view = self.view.clone();
        row()
            .flex_wrap()
            .when(mode.wide(), |r| {
                r.child(word(
                    en,
                    if mode == Mode::SampleRate {
                        "采样率 Hz"
                    } else {
                        "时间列"
                    },
                    if mode == Mode::SampleRate {
                        "Sample rate Hz"
                    } else {
                        "Time column"
                    },
                ))
                .child(
                    div()
                        .w(px(control::FORM * 4.))
                        .child(ui::regular_input(&clock)),
                )
                .child(word(en, "跳过行", "Skip rows"))
                .child(
                    div()
                        .w(px(control::FORM * 2.))
                        .child(ui::regular_input(&skip)),
                )
            })
            .child(
                ui::regular_button(Button::new("board-recording-open"))
                    .primary()
                    .label(word(en, "选择 CSV", "Select CSV"))
                    .disabled(picking)
                    .when(self.state.invalid, |b| b.danger())
                    .on_click(move |_, _, cx| {
                        let text = clock.read(cx).value().trim().to_owned();
                        let rows = skip.read(cx).value().trim().parse::<usize>().ok();
                        let format = match mode {
                            Mode::Long => Some(Format::JanusLong),
                            Mode::Milliseconds | Mode::Seconds if !text.is_empty() => {
                                rows.map(|skip| Format::Wide {
                                    skip,
                                    clock: if mode == Mode::Milliseconds {
                                        Clock::Milliseconds(text)
                                    } else {
                                        Clock::Seconds(text)
                                    },
                                    fields: vec![],
                                })
                            }
                            Mode::SampleRate => rows
                                .zip(
                                    text.parse::<f64>()
                                        .ok()
                                        .filter(|r| r.is_finite() && *r > 0.),
                                )
                                .map(|(skip, hz)| Format::Wide {
                                    skip,
                                    clock: Clock::SampleRateHz(hz),
                                    fields: vec![],
                                }),
                            _ => None,
                        };
                        let _ = view.update(cx, |app, cx| {
                            if let Some(format) = format {
                                choose(app, id, format, cx);
                            } else if let Some(s) = app
                                .dashboard
                                .recording_setup
                                .as_mut()
                                .filter(|s| s.id == id)
                            {
                                s.invalid = true;
                                cx.notify();
                            }
                        });
                    }),
            )
    }
}
#[derive(IntoElement)]
struct SeekInput {
    view: WeakEntity<JanusApp>,
    id: Uuid,
    en: bool,
    pending: bool,
}
impl RenderOnce for SeekInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let input = window.use_keyed_state(
            format!("board-recording-seek-{}", self.id),
            cx,
            |win, cx| InputState::new(win, cx).default_value("1"),
        );
        let id = self.id;
        let view = self.view;
        let en = self.en;
        row()
            .child(
                div()
                    .w(px(control::FORM * 3.))
                    .child(ui::regular_input(&input)),
            )
            .child(
                ui::regular_button(Button::new("board-recording-seek"))
                    .label(word(en, "定位行", "Seek row"))
                    .disabled(self.pending)
                    .on_click(move |_, _, cx| {
                        let target = input
                            .read(cx)
                            .value()
                            .trim()
                            .parse::<u64>()
                            .ok()
                            .and_then(|i| i.checked_sub(1));
                        let _ = view.update(cx, |a, cx| {
                            if let Some(r) = a.dashboard.recording.as_mut().filter(|r| r.id == id) {
                                if let Some(target) = target {
                                    r.send(Command::Seek(target));
                                    a.dashboard.error = None;
                                } else {
                                    a.dashboard.error = Some(Problem::Invalid);
                                }
                                cx.notify();
                            }
                        });
                    }),
            )
    }
}
pub(super) fn toolbar(app: &JanusApp, cx: &mut Context<JanusApp>) -> Option<Div> {
    let w = &app.dashboard;
    let en = app.language == Language::English;
    if let Some(setup) = w
        .recording_setup
        .as_ref()
        .filter(|s| s.board == w.doc.board_id && s.revision == w.revision)
    {
        let id = setup.id;
        let slot = w.doc.slots.iter().find(|s| s.id == setup.slot)?;
        return Some(
            row()
                .flex_wrap()
                .child(slot.label.clone())
                .child(
                    div()
                        .w(px(control::FORM * 6.))
                        .child(super::super::choice::select(
                            "board-recording-format",
                            word(en, "格式", "Format"),
                            "",
                            Some(setup.mode),
                            [
                                Mode::Long,
                                Mode::Milliseconds,
                                Mode::Seconds,
                                Mode::SampleRate,
                            ]
                            .into_iter()
                            .map(|m| (m, m.label(en).into()))
                            .collect(),
                            move |a, m, _, cx| {
                                if let Some(s) = a
                                    .dashboard
                                    .recording_setup
                                    .as_mut()
                                    .filter(|s| s.id == id && !s.picking)
                                {
                                    s.mode = m;
                                    s.invalid = false;
                                    cx.notify();
                                }
                            },
                            cx,
                        )),
                )
                .child(SetupInputs {
                    view: cx.weak_entity(),
                    state: setup.clone(),
                    en,
                })
                .child(action(
                    "recording-cancel",
                    word(en, "取消", "Cancel"),
                    cx,
                    |w| w.recording_setup = None,
                )),
        );
    }
    let r = w.recording.as_ref()?;
    let id = r.id;
    let playing = r.state == PlaybackState::Playing;
    let slot = w.doc.slots.iter().find(|s| s.id == r.slot)?;
    let pos = r.feed.as_ref().map_or(0, |f| f.watermark().0);
    let speed_index = [0.25, 0.5, 1., 2., 4.].iter().position(|s| *s == r.speed);
    Some(
        row()
            .flex_wrap()
            .child(format!("{} · {} · {pos}", slot.label, r.status(en)))
            .child(
                ui::regular_button(Button::new("board-recording-play"))
                    .label(if playing {
                        word(en, "暂停", "Pause")
                    } else {
                        word(en, "播放", "Play")
                    })
                    .disabled(
                        r.pending
                            || !matches!(r.state, PlaybackState::Playing | PlaybackState::Paused),
                    )
                    .on_click(cx.listener(move |a, _, _, cx| {
                        if let Some(r) = a.dashboard.recording.as_mut().filter(|r| r.id == id) {
                            r.send(if playing {
                                Command::Pause
                            } else {
                                Command::Play
                            });
                            cx.notify();
                        }
                    })),
            )
            .child(SeekInput {
                view: cx.weak_entity(),
                id,
                en,
                pending: r.pending,
            })
            .child(
                div()
                    .w(px(control::FORM * 3.))
                    .child(super::super::choice::select(
                        "board-recording-speed",
                        word(en, "速度", "Speed"),
                        "",
                        speed_index,
                        [0.25, 0.5, 1., 2., 4.]
                            .into_iter()
                            .enumerate()
                            .map(|(i, s)| (i, format!("{s}×")))
                            .collect(),
                        move |a, i, _, cx| {
                            if let Some(r) = a.dashboard.recording.as_mut().filter(|r| r.id == id) {
                                r.send(Command::Speed([0.25, 0.5, 1., 2., 4.][i]));
                                cx.notify();
                            }
                        },
                        cx,
                    )),
            )
            .child(action(
                "recording-stop",
                word(en, "停止回放", "Stop replay"),
                cx,
                Workspace::stop_recording,
            )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_recording_chart_uses_file_zero_across_delayed_open_and_seek() {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut player = Recording::new(
            std::io::Cursor::new("TimeMs,CH1\n1000,7\n1040,9"),
            Format::Wide {
                skip: 0,
                clock: Clock::Milliseconds("TimeMs".into()),
                fields: vec![],
            },
            &cancel,
        )
        .unwrap();
        let mut w = Workspace::default();
        let (commands, _) = flume::bounded(1);
        w.recording = Some(Runtime {
            id: Uuid::new_v4(),
            slot: 1,
            mode: Mode::Milliseconds,
            cancel: cancel.clone(),
            commands,
            feed: None,
            state: PlaybackState::Paused,
            speed: 1.,
            pending: true,
            opening: true,
            error: false,
        });
        let line = Line::new(
            1,
            &Card {
                group: Group::Generic,
                source: fields::Source::Signal("CH1".into()),
                kind: Kind::Trend,
                span: 12,
            },
        );
        for skip in 0..=1 {
            if skip == 1 {
                player.seek(1, &cancel).unwrap();
            }
            let publish = |w: &mut Workspace, feed: &Feed, state| {
                w.recording.as_mut().unwrap().publish(Snapshot {
                    feed: Some(feed.clone()),
                    state,
                    speed: 1.,
                    error: false,
                    ack: true,
                })
            };
            // Model a delayed handoff. The exact X values must be independent
            // of how long the empty, paused snapshot spends in the queue.
            std::thread::sleep(Duration::from_millis(2));
            assert!(publish(&mut w, player.feed(), player.state()));
            w.reset_recording_views();
            player.play();
            player.poll(Duration::from_millis(40), &cancel);
            assert!(!publish(&mut w, player.feed(), player.state()));
            let mut q = query::Query::new(&w, &w.doc.sections[0]);
            let x = w.charts.dashboard_time_x_for_test(q.trace(&line));
            assert_eq!(x, &[0, 40_000_000][skip..]);
        }
    }
    #[test]
    fn real_csv_worker_pause_seek_and_stop_are_read_only() {
        use janus_services::dashboard::{Field, Value};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recording.csv");
        let bytes = b"TimeMs,CH1,CH2\n100,10,20\n100,11,21\n10000,12,22\n20000,13,23\n";
        std::fs::write(&path, bytes).unwrap();
        let (cmd, rx) = flume::bounded(1);
        let (tx, snapshots) = flume::bounded(1);
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let stop = stop.clone();
            let path = path.clone();
            move || {
                worker(
                    path,
                    Format::Wide {
                        skip: 0,
                        clock: Clock::Milliseconds("TimeMs".into()),
                        fields: vec![],
                    },
                    vec!["CH1".into(), "CH2".into()],
                    stop,
                    rx,
                    tx,
                )
            }
        });
        let timeout = Duration::from_secs(5);
        let wait = || snapshots.recv_timeout(timeout).unwrap();
        let opened = wait();
        assert!(opened.ack && !opened.error && opened.state == PlaybackState::Paused);
        let first_origin = opened.feed.unwrap();
        cmd.send(Command::Play).unwrap();
        assert_eq!(wait().state, PlaybackState::Playing);
        let loaded = wait().feed.unwrap();
        assert_eq!(loaded.watermark().0, 2);
        let rows = loaded.recent_samples(
            Group::Generic,
            &[Field::Signal("CH1"), Field::Signal("CH2")],
            128,
        );
        assert_eq!(
            rows[0].values,
            vec![Some(Value::Number(10.)), Some(Value::Number(20.))]
        );
        assert_eq!(
            rows[1].values,
            vec![Some(Value::Number(11.)), Some(Value::Number(21.))]
        );
        cmd.send(Command::Pause).unwrap();
        let paused = wait();
        assert_eq!(paused.state, PlaybackState::Paused);
        assert_eq!(paused.feed.as_ref().unwrap().watermark().0, 2);
        cmd.send(Command::Seek(2)).unwrap();
        let seek = wait();
        assert!(seek.ack && seek.state == PlaybackState::Paused && !seek.error);
        assert!(!first_origin.same_origin(seek.feed.as_ref().unwrap()));
        assert_eq!(seek.feed.as_ref().unwrap().rows().count(), 0);
        cmd.send(Command::Play).unwrap();
        assert_eq!(wait().state, PlaybackState::Playing);
        let after = wait().feed.unwrap();
        assert_eq!(after.rows().next_back().unwrap().seq, 3);
        assert_eq!(after.rows().next_back().unwrap().fields[0].1, 12.);
        stop.store(true, Ordering::Release);
        drop(cmd);
        drop(snapshots);
        thread.join().unwrap();
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    #[test]
    fn replay_filters_and_board_switch_never_mutate_portable_layout_or_cross_generation() {
        use janus_services::dashboard::{Field, Value};
        let mut w = Workspace::default();
        w.doc.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "Source".into(),
            max_age_ms: None,
        });
        let card = Card {
            group: Group::Generic,
            source: fields::Source::Signal("CH1".into()),
            kind: Kind::Latest,
            span: 12,
        };
        let widget = w.doc.append(1, 1, &card);
        w.doc.widget(widget).unwrap().invalid.card = RuleSet {
            enabled: true,
            expression: "0".into(),
        };
        let line = w.doc.get(widget).unwrap().series[0].clone();
        let mut player = Recording::new(
            std::io::Cursor::new("TimeMs,CH1\n0,1\n1,0\n2,3\n3,0"),
            Format::Wide {
                skip: 0,
                clock: Clock::Milliseconds("TimeMs".into()),
                fields: vec![],
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        player.play();
        player.poll(Duration::from_secs(1), &AtomicBool::new(false));
        let (commands, _) = flume::bounded(1);
        let cancel = Arc::new(AtomicBool::new(false));
        w.recording = Some(Runtime {
            id: Uuid::new_v4(),
            slot: 1,
            mode: Mode::Milliseconds,
            cancel: cancel.clone(),
            commands,
            feed: Some(player.feed().clone()),
            state: PlaybackState::Completed,
            speed: 1.,
            pending: false,
            opening: false,
            error: false,
        });
        let original = serde_json::to_vec(&w.doc).unwrap();
        w.hub
            .filtered
            .refresh_recording(&w.doc, w.recording.as_ref().unwrap());
        let mut q = query::Query::new(&w, &w.doc.sections[0]);
        q.select(w.doc.get(widget).unwrap());
        let (visible, _) = q.field(&line, Kind::Latest).unwrap();
        assert_eq!(
            visible
                .recent_samples(Group::Generic, &[Field::Signal("CH1")], 128)
                .last()
                .unwrap()
                .values[0],
            Some(Value::Number(3.))
        );
        assert_eq!(
            player
                .feed()
                .recent_samples(Group::Generic, &[Field::Signal("CH1")], 128)
                .last()
                .unwrap()
                .values[0],
            Some(Value::Number(0.))
        );
        drop(q);
        assert_eq!(serde_json::to_vec(&w.doc).unwrap(), original);
        assert!(!w.open(Board::default()));
        assert!(!cancel.load(Ordering::Acquire));
        assert!(w.recording.is_some());
        w.stop_recording();
        assert!(w.open(Board::default()));
        assert!(cancel.load(Ordering::Acquire));
        assert!(w.recording.is_none());
        assert_eq!(serde_json::to_vec(&w.others[0]).unwrap(), original);
    }
    #[test]
    fn recording_slot_rejects_group_specific_and_sparse_vector_queries() {
        let mut w = Workspace::default();
        w.doc.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "Source".into(),
            max_age_ms: None,
        });
        let card = Card {
            group: Group::Generic,
            source: fields::Source::Signal("CH1".into()),
            kind: Kind::Latest,
            span: 12,
        };
        w.doc.append(1, 1, &card);
        assert!(eligible(&w, 1));
        let (commands, _) = flume::bounded(1);
        let source = Recording::new(
            std::io::Cursor::new("TimeMs,Field,Value,Text\n0,CH1,42,"),
            Format::JanusLong,
            &AtomicBool::new(false),
        )
        .unwrap();
        let mut runtime = Runtime {
            id: Uuid::new_v4(),
            slot: 1,
            mode: Mode::Long,
            cancel: Default::default(),
            commands,
            feed: Some(source.feed().clone()),
            state: PlaybackState::Paused,
            speed: 1.,
            pending: false,
            opening: false,
            error: false,
        };
        let line = Line::new(1, &card);
        assert!(runtime.query(&line, Kind::Latest).is_some());
        assert!(runtime.query(&line, Kind::Spectrum).is_none());
        let mut other = line.clone();
        other.group = Channel::Rpc(Some(1));
        assert!(runtime.query(&other, Kind::Latest).is_none());
        runtime.mode = Mode::Milliseconds;
        assert!(runtime.query(&line, Kind::Spectrum).is_some());
        let before = serde_json::to_vec(&w.doc).unwrap();
        w.recording = Some(runtime);
        assert!(w.display_source(&line, Kind::Latest).is_some());
        w.stop_recording();
        assert!(w.display_source(&line, Kind::Latest).is_none());
        assert_eq!(serde_json::to_vec(&w.doc).unwrap(), before);
    }
}
