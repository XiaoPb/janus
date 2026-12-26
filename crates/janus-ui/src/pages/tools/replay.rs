//! Real, read-only capture replay. Never attaches a device or uses AppService.
use super::*;
use janus_services::{
    Boundary, Direction, Route as PacketRoute,
    capture_v2::{Reader, Status as V2Status},
    raw_replay::{LegacyStatus, RawReplay},
};
use std::{
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const VIEW_ROWS: usize = 128;
const PREVIEW_BYTES: usize = 256;
const BATCH: usize = 128;
// Enough room for a frame/time number or a short route filter; actual controls share FORM height.
const FRAME_POSITION_INPUT_WIDTH: f32 = 110.;
const ROUTE_FILTER_INPUT_WIDTH: f32 = 180.;
type Handle = Arc<Mutex<Cache>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Integrity {
    Complete,
    Legacy,
    Recovered,
}

#[derive(Clone)]
struct Summary {
    path: PathBuf,
    frames: u64,
    duration_us: u64,
    integrity: Integrity,
}

#[derive(Clone)]
struct Preview {
    ordinal: u64,
    elapsed_us: u64,
    direction: Direction,
    route: String,
    length: usize,
    hex: String,
    source_sequence: Option<u64>,
    boundary: Option<Boundary>,
    mqtt: Option<(u8, bool)>,
}
impl Preview {
    fn new(
        ordinal: u64,
        elapsed_us: u64,
        direction: Direction,
        route: String,
        bytes: &[u8],
    ) -> Self {
        let hex = bytes
            .iter()
            .take(PREVIEW_BYTES)
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            ordinal,
            elapsed_us,
            direction,
            route,
            length: bytes.len(),
            hex,
            source_sequence: None,
            boundary: None,
            mqtt: None,
        }
    }
}
fn route_text(route: &PacketRoute) -> String {
    match route {
        PacketRoute::Default => "—".into(),
        PacketRoute::RttUp(index) => format!("Up {index}"),
        PacketRoute::Gatt {
            service,
            characteristic,
        } => format!("{service:032x}/{characteristic:032x}"),
        PacketRoute::Topic(topic) => topic.clone(),
        PacketRoute::UdpPeer(peer) => peer.to_string(),
    }
}
enum Source {
    Modern(Reader),
    Legacy(RawReplay),
}
impl Source {
    fn open(path: &Path, cancel: &AtomicBool) -> io::Result<(Self, Summary)> {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let modern = path.file_name().and_then(|p| p.to_str()).is_some_and(|p| {
            p.to_ascii_lowercase().ends_with(".jcap")
                || p.to_ascii_lowercase().ends_with(".jcap.partial")
        });
        let (source, frames, duration_us, integrity) = if modern {
            let reader = Reader::open(path, cancel)?;
            let kind = match reader.status() {
                V2Status::Complete => Integrity::Complete,
                V2Status::RecoveredPrefix(_) => Integrity::Recovered,
            };
            let frames = reader.count();
            let duration = reader.duration_us();
            (Self::Modern(reader), frames, duration, kind)
        } else {
            let mut reader = RawReplay::open(path)?;
            let result = reader.validate_prefix(cancel)?;
            let kind = match result.status {
                LegacyStatus::LegacyUnverified => Integrity::Legacy,
                LegacyStatus::RecoveredPrefix { .. } => Integrity::Recovered,
                LegacyStatus::SourceChanged => {
                    return Err(io::Error::other("Capture source changed"));
                }
            };
            (
                Self::Legacy(reader),
                result.frames,
                result.duration_ms.saturating_mul(1000),
                kind,
            )
        };
        Ok((
            source,
            Summary {
                path: path.to_owned(),
                frames,
                duration_us,
                integrity,
            },
        ))
    }
    fn frame(&mut self, ordinal: u64, cancel: &AtomicBool) -> io::Result<Option<Preview>> {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match self {
            Self::Modern(r) => {
                if r.position() != ordinal {
                    r.seek_record_with_cancel(ordinal, cancel)?;
                }
                Ok(r.next_record()?.map(|f| {
                    let mut preview = Preview::new(
                        f.ordinal,
                        f.elapsed_us,
                        f.direction,
                        route_text(&f.route),
                        &f.bytes,
                    );
                    preview.source_sequence = Some(f.source_sequence);
                    preview.boundary = Some(f.boundary);
                    preview.mqtt = f.mqtt_qos.map(|q| (q as u8, f.retain));
                    preview
                }))
            }
            Self::Legacy(r) => {
                if r.position() != ordinal {
                    r.seek_frame_with_cancel(ordinal, cancel)?;
                }
                Ok(r.next_frame()?.map(|f| {
                    Preview::new(
                        ordinal,
                        f.elapsed_ms.saturating_mul(1000),
                        f.direction,
                        "—".into(),
                        &f.bytes,
                    )
                }))
            }
        }
    }
    fn check_source(&mut self) -> io::Result<()> {
        match self {
            Self::Modern(r) => r.seek_record(r.position()),
            Self::Legacy(r) => r.seek_frame(r.position()),
        }
    }
    fn at_time(&mut self, time_us: u64, cancel: &AtomicBool) -> io::Result<u64> {
        match self {
            Self::Modern(r) => {
                r.seek_time_with_cancel(time_us, cancel)?;
                Ok(r.position())
            }
            Self::Legacy(r) => {
                r.seek_time_ms(time_us / 1000, cancel)?;
                Ok(r.position())
            }
        }
    }
}

struct Cache {
    source: Source,
    lookahead: Option<Preview>,
}
impl Cache {
    fn frame(&mut self, ordinal: u64, cancel: &AtomicBool) -> io::Result<Option<Preview>> {
        if self
            .lookahead
            .as_ref()
            .is_some_and(|row| row.ordinal == ordinal)
        {
            self.source.check_source()?;
            return Ok(self.lookahead.take());
        }
        self.lookahead = None;
        self.source.frame(ordinal, cancel)
    }
    fn at_time(&mut self, time_us: u64, cancel: &AtomicBool) -> io::Result<u64> {
        self.lookahead = None;
        self.source.at_time(time_us, cancel)
    }
    fn due(
        &mut self,
        start: u64,
        count: u64,
        time_us: u64,
        cancel: &AtomicBool,
    ) -> io::Result<Vec<Preview>> {
        let mut rows = Vec::new();
        for i in start..count.min(start.saturating_add(BATCH as u64)) {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let frame = self
                .frame(i, cancel)?
                .ok_or_else(|| io::Error::other("Capture ended unexpectedly"))?;
            if frame.elapsed_us > time_us {
                self.lookahead = Some(frame);
                break;
            }
            rows.push(frame);
        }
        Ok(rows)
    }
}

#[derive(Clone, Copy)]
struct PlayClock {
    base_us: u64,
    started: Instant,
    rate: f64,
}
impl PlayClock {
    fn at(self, now: Instant, duration_us: u64) -> u64 {
        self.base_us
            .saturating_add(
                (now.saturating_duration_since(self.started).as_micros() as f64 * self.rate) as u64,
            )
            .min(duration_us)
    }
}
pub(super) struct Workspace {
    summary: Option<Summary>,
    source: Option<Handle>,
    rows: VecDeque<Preview>,
    next: u64,
    current_us: u64,
    playhead_us: u64,
    clock: Option<PlayClock>,
    accepted: bool,
    busy: bool,
    playing: bool,
    generation: u64,
    play_generation: u64,
    cancel: Arc<AtomicBool>,
    play_cancel: Arc<AtomicBool>,
    speed: usize,
    direction: usize,
    mark: Vec<u64>,
    error: Option<String>,
    notice: bool,
    seek: Option<Entity<InputState>>,
    channel: Option<Entity<InputState>>,
}
impl Default for Workspace {
    fn default() -> Self {
        Self {
            summary: None,
            source: None,
            rows: VecDeque::new(),
            next: 0,
            current_us: 0,
            playhead_us: 0,
            clock: None,
            accepted: false,
            busy: false,
            playing: false,
            generation: 0,
            play_generation: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            play_cancel: Arc::new(AtomicBool::new(false)),
            speed: 2,
            direction: 0,
            mark: Vec::new(),
            error: None,
            notice: false,
            seek: None,
            channel: None,
        }
    }
}
impl Workspace {
    pub(super) fn init(&mut self, window: &mut Window, cx: &mut Context<JanusApp>) {
        self.seek
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx)));
        if self.channel.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx));
            cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
            self.channel = Some(input);
        }
    }
    pub(super) fn busy(&self) -> bool {
        self.busy || self.playing
    }
    fn ready(&self) -> bool {
        self.summary
            .as_ref()
            .is_some_and(|s| self.accepted && s.frames > 0)
            && !self.busy
    }
    fn playhead(&self, now: Instant) -> u64 {
        self.clock.map_or(self.playhead_us, |clock| {
            clock.at(now, self.summary.as_ref().map_or(0, |s| s.duration_us))
        })
    }
    fn paused(&mut self) {
        self.playhead_us = self.playhead(Instant::now());
        self.clock = None;
        self.playing = false;
        self.play_generation = self.play_generation.wrapping_add(1);
        self.play_cancel.store(true, Ordering::Relaxed);
    }
    fn cancel_work(&mut self) {
        self.paused();
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.generation = self.generation.wrapping_add(1);
        self.busy = false;
    }
    fn cancel_pending(&mut self) {
        self.paused();
        self.cancel.store(true, Ordering::Relaxed);
    }
    fn finish_pending(&mut self) -> bool {
        let cancelled = self.cancel.load(Ordering::Relaxed);
        self.busy = false;
        self.cancel = Arc::new(AtomicBool::new(false));
        cancelled
    }
    pub(super) fn close(&mut self) {
        self.cancel_work();
        let generation = self.generation;
        let play_generation = self.play_generation;
        *self = Self::default();
        self.generation = generation;
        self.play_generation = play_generation;
    }
    fn append(&mut self, rows: Vec<Preview>) {
        for row in rows {
            self.next = row.ordinal + 1;
            self.current_us = row.elapsed_us;
            self.rows.push_back(row);
            if self.rows.len() > VIEW_ROWS {
                self.rows.pop_front();
            }
        }
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.play_cancel.store(true, Ordering::Relaxed);
    }
}
fn open_picker(app: &mut JanusApp, window: &mut Window, cx: &mut Context<JanusApp>) {
    let origin = window.window_handle();
    let state = &mut app.toolbox.replay;
    if state.busy {
        return;
    }
    state.init(window, cx);
    state.cancel_work();
    state.busy = true;
    state.error = None;
    state.notice = false;
    let generation = state.generation;
    let cancel = state.cancel.clone();
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.spawn(async move |this, cx| {
        let result = match picker.await {
            Ok(Ok(Some(paths))) => {
                if cancel.load(Ordering::Relaxed) {
                    None
                } else if let Some(path) = paths.into_iter().next() {
                    Some(
                        cx.background_spawn(async move { Source::open(&path, &cancel) })
                            .await,
                    )
                } else {
                    None
                }
            }
            Ok(Ok(None)) => None,
            _ => Some(Err(io::Error::other("Could not select capture file"))),
        };
        let _ = this.update(cx, move |app, cx| {
            let state = &mut app.toolbox.replay;
            if state.generation != generation {
                return;
            }
            if state.finish_pending() {
                cx.notify();
                return;
            }
            if let Some(result) = result {
                match result {
                    Ok((source, summary)) => {
                        state.accepted = summary.integrity != Integrity::Recovered;
                        state.source = Some(Arc::new(Mutex::new(Cache {
                            source,
                            lookahead: None,
                        })));
                        state.summary = Some(summary);
                        state.rows.clear();
                        state.mark.clear();
                        state.next = 0;
                        state.current_us = 0;
                        state.playhead_us = 0;
                    }
                    Err(e) => report_error(app, origin, e.to_string()),
                }
            }
            cx.notify();
        });
    })
    .detach();
}
#[derive(Clone, Copy)]
enum Seek {
    Frame(u64),
    Time(u64),
}
fn seek_target(value: u64, time: bool) -> Option<Seek> {
    if time {
        value.checked_mul(1000).map(Seek::Time)
    } else {
        value.checked_sub(1).map(Seek::Frame)
    }
}
fn seek(app: &mut JanusApp, target: Seek, origin: AnyWindowHandle, cx: &mut Context<JanusApp>) {
    let state = &mut app.toolbox.replay;
    if !state.ready() {
        return;
    }
    state.paused();
    state.busy = true;
    state.error = None;
    let Some(handle) = state.source.clone() else {
        state.busy = false;
        return;
    };
    let count = state.summary.as_ref().unwrap().frames;
    let token = state.generation;
    let cancel = state.cancel.clone();
    cx.spawn(async move |this, cx| {
        let result = cx
            .background_spawn(async move {
                if cancel.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let mut source = handle
                    .lock()
                    .map_err(|_| io::Error::other("Replay unavailable"))?;
                let index = match target {
                    Seek::Frame(n) => n,
                    Seek::Time(us) => source.at_time(us, &cancel)?,
                };
                if index >= count {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Position beyond recording",
                    ));
                }
                source
                    .frame(index, &cancel)?
                    .ok_or_else(|| io::Error::other("Frame missing"))
            })
            .await;
        let _ = this.update(cx, move |app, cx| {
            let state = &mut app.toolbox.replay;
            if state.generation != token {
                return;
            }
            if state.finish_pending() {
                cx.notify();
                return;
            }
            match result {
                Ok(frame) => {
                    if !matches!(target,Seek::Frame(n) if n==state.next) {
                        state.rows.clear();
                    }
                    state.playhead_us = frame.elapsed_us;
                    state.append(vec![frame]);
                }
                Err(e) => report_error(app, origin, e.to_string()),
            }
            cx.notify();
        });
    })
    .detach();
}
fn play(app: &mut JanusApp, origin: AnyWindowHandle, cx: &mut Context<JanusApp>) {
    let state = &mut app.toolbox.replay;
    if state.playing {
        state.paused();
        cx.notify();
        return;
    }
    if !state.ready() {
        return;
    }
    let summary = state.summary.as_ref().unwrap();
    if state.next >= summary.frames {
        state.rows.clear();
        state.next = 0;
        state.current_us = 0;
        state.playhead_us = 0;
    }
    state.play_cancel = Arc::new(AtomicBool::new(false));
    state.playing = true;
    state.error = None;
    let cancel = state.play_cancel.clone();
    let token = state.play_generation;
    let generation = state.generation;
    let base = state.playhead_us.max(state.current_us);
    let instant = Instant::now();
    let rate = [0.25, 0.5, 1.0, 2.0, 4.0][state.speed.min(4)];
    state.clock = Some(PlayClock {
        base_us: base,
        started: instant,
        rate,
    });
    let handle = state.source.as_ref().unwrap().clone();
    let count = summary.frames;
    cx.spawn(async move |this, cx| {
        let mut tick = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let Ok(Some(next)) = this.update(cx, |app, _| {
                let s = &app.toolbox.replay;
                (s.playing && s.generation == generation && s.play_generation == token)
                    .then_some(s.next)
            }) else {
                break;
            };
            let target = base.saturating_add((instant.elapsed().as_micros() as f64 * rate) as u64);
            let h = handle.clone();
            let c = cancel.clone();
            let result = cx
                .background_spawn(async move {
                    if c.load(Ordering::Relaxed) {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    h.lock()
                        .map_err(|_| io::Error::other("Replay unavailable"))?
                        .due(next, count, target, &c)
                })
                .await;
            let full = result.as_ref().is_ok_and(|rows| rows.len() == BATCH);
            tick = tick.wrapping_add(1);
            let Ok(go) = this.update(cx, move |app, cx| {
                let state = &mut app.toolbox.replay;
                if !state.playing
                    || state.generation != generation
                    || state.play_generation != token
                {
                    return false;
                }
                match result {
                    Ok(rows) => {
                        if !rows.is_empty() {
                            state.append(rows);
                            cx.notify();
                        } else if tick % 10 == 0 {
                            cx.notify();
                        }
                        if state.next >= count {
                            state.paused();
                            cx.notify();
                            return false;
                        }
                        true
                    }
                    Err(e) => {
                        state.paused();
                        report_error(app, origin, e.to_string());
                        cx.notify();
                        false
                    }
                }
            }) else {
                break;
            };
            if !go {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(if full { 1 } else { 25 }))
                .await;
        }
    })
    .detach();
    cx.notify();
}
fn export(
    app: &mut JanusApp,
    format: janus_services::capture_export::ExportFormat,
    origin: AnyWindowHandle,
    cx: &mut Context<JanusApp>,
) {
    let state = &mut app.toolbox.replay;
    if state.busy || !state.accepted || state.summary.is_none() {
        return;
    }
    let source = state.summary.as_ref().unwrap().path.clone();
    let allow = state
        .summary
        .as_ref()
        .is_some_and(|v| v.integrity == Integrity::Recovered)
        && state.accepted;
    let Some(handle) = state.source.clone() else {
        return;
    };
    state.paused();
    state.busy = true;
    state.notice = false;
    state.error = None;
    let generation = state.generation;
    let cancel = state.cancel.clone();
    let dir = source
        .parent()
        .map(Path::to_owned)
        .unwrap_or_else(|| PathBuf::from("."));
    let name = match format {
        janus_services::capture_export::ExportFormat::Csv => "capture-export.csv",
        janus_services::capture_export::ExportFormat::JsonLines => "capture-export.jsonl",
    };
    let picker = cx.prompt_for_new_path(&dir, Some(name));
    cx.spawn(async move |this, cx| {
        let result = match picker.await {
            Ok(Ok(Some(path))) if !cancel.load(Ordering::Relaxed) => Some(
                cx.background_spawn(async move {
                    let mut source = handle
                        .lock()
                        .map_err(|_| io::Error::other("Replay unavailable"))?;
                    source.lookahead = None;
                    match &mut source.source {
                        Source::Modern(reader) => janus_services::capture_export::export_v2(
                            reader, &path, format, allow, &cancel,
                        ),
                        Source::Legacy(reader) => janus_services::capture_export::export_v1(
                            reader, &path, format, allow, &cancel,
                        ),
                    }
                })
                .await,
            ),
            Ok(Ok(_)) => None,
            _ => Some(Err(io::Error::other("Could not select export path"))),
        };
        let _ = this.update(cx, move |app, cx| {
            let state = &mut app.toolbox.replay;
            if state.generation != generation {
                return;
            }
            let cancelled = state.finish_pending();
            if let Some(result) = result {
                match result {
                    Ok(_) => state.notice = true,
                    Err(_) if cancelled => {}
                    Err(e) => report_error(app, origin, e.to_string()),
                }
            }
            cx.notify();
        });
    })
    .detach();
}
fn report_error(app: &mut JanusApp, origin: AnyWindowHandle, detail: String) {
    app.toolbox.replay.error = Some(detail.clone());
    super::operation_failure(
        app,
        origin,
        ("回放操作失败", "Replay operation failed"),
        detail,
        None,
    );
}
fn short_display(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let mut out = chars.by_ref().take(max).collect::<String>();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}
fn word(en: bool, zh: &'static str, eng: &'static str) -> &'static str {
    if en { eng } else { zh }
}

pub(super) fn view(s: &Workspace, t: &Tokens, en: bool, cx: &mut Context<JanusApp>) -> Div {
    let w = |zh, eng| word(en, zh, eng);
    let mut header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(space::SM))
        .child(
            regular_button(Button::new("replay-open"))
                .label(w("打开录制文件", "Open capture"))
                .primary()
                .disabled(s.busy)
                .on_click(JanusApp::window_listener(cx, |app, _, win, cx| {
                    open_picker(app, win, cx)
                })),
        )
        .child(
            regular_button(Button::new("replay-close"))
                .label(w("关闭", "Close"))
                .neutral_outline()
                .disabled(s.summary.is_none() && !s.busy)
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    app.toolbox.replay.close();
                    cx.notify();
                })),
        );
    if s.busy {
        header = header.child(
            regular_button(Button::new("replay-cancel"))
                .label(w("取消", "Cancel"))
                .neutral_outline()
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    app.toolbox.replay.cancel_pending();
                    cx.notify();
                })),
        );
    }
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(header)
        .child(note(
            t,
            w(
                "只读回放，本地文件的数据不会发送到设备。",
                "Read-only replay. Capture data is never sent to devices.",
            ),
        ));
    if s.notice {
        body = body.child(note(t, w("导出完成", "Exported")));
    }
    if s.busy {
        body = body.child(note(
            t,
            if s.cancel.load(Ordering::Relaxed) {
                w("正在取消…", "Cancelling…")
            } else {
                w("正在读取或导出…", "Reading or exporting…")
            },
        ));
    }
    let Some(summary) = &s.summary else {
        return body;
    };
    let name = summary
        .path
        .file_name()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    body = body
        .child(div().text_sm().child(short_display(&name, 96)))
        .child(note(
            t,
            match summary.integrity {
                Integrity::Complete => w("完整录制（已校验）", "Complete capture (verified)"),
                Integrity::Legacy => w(
                    "旧版格式：无法证明录制完整性",
                    "Legacy format: completeness unverified",
                ),
                Integrity::Recovered => w(
                    "录制未完成或损坏，仅可读取有效前缀",
                    "Incomplete or damaged capture; valid prefix only",
                ),
            },
        ))
        .child(div().text_sm().child(format!(
            "{} / {}    {:.3} / {:.3} s",
            s.next,
            summary.frames,
            s.playhead(Instant::now()).max(s.current_us) as f64 / 1e6,
            summary.duration_us as f64 / 1e6
        )));
    if !s.accepted {
        return body.child(
            regular_button(Button::new("replay-prefix"))
                .label(w("仅查看可恢复前缀", "View recoverable prefix"))
                .neutral_outline()
                .disabled(s.busy)
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    app.toolbox.replay.accepted = true;
                    cx.notify();
                })),
        );
    }
    let ready = s.ready();
    let mut controls = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(space::SM))
        .child(
            regular_button(Button::new("replay-play"))
                .label(if s.playing {
                    w("暂停", "Pause")
                } else {
                    w("播放", "Play")
                })
                .primary()
                .disabled(!ready && !s.playing)
                .on_click(JanusApp::window_listener(cx, |app, _, w, cx| {
                    play(app, w.window_handle(), cx)
                })),
        )
        .child(
            regular_button(Button::new("replay-step"))
                .label(w("下一帧", "Next frame"))
                .neutral_outline()
                .disabled(!ready || s.playing || s.next >= summary.frames)
                .on_click(JanusApp::window_listener(cx, |app, _, w, cx| {
                    let i = app.toolbox.replay.next;
                    seek(app, Seek::Frame(i), w.window_handle(), cx);
                })),
        )
        .child(
            regular_button(Button::new("replay-rewind"))
                .label(w("回到开头", "Rewind"))
                .neutral_outline()
                .disabled(!ready || s.playing)
                .on_click(JanusApp::window_listener(cx, |app, _, w, cx| {
                    seek(app, Seek::Frame(0), w.window_handle(), cx)
                })),
        );
    for (i, label) in ["0.25×", "0.5×", "1×", "2×", "4×"].iter().enumerate() {
        let b = regular_button(Button::new(("replay-speed", i)))
            .label(*label)
            .disabled(s.busy || s.playing)
            .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                app.toolbox.replay.speed = i;
                cx.notify();
            }));
        controls = controls.child(if i == s.speed {
            b.primary()
        } else {
            b.neutral_outline()
        });
    }
    body = body.child(controls);
    if let Some(input) = &s.seek {
        let mut tools =
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(space::SM))
                .child(div().w(px(FRAME_POSITION_INPUT_WIDTH)).child(
                    regular_input(input).aria_label(w("帧号或毫秒", "Frame or milliseconds")),
                ));
        for (time, label) in [
            (false, w("跳到帧", "Go to frame")),
            (true, w("跳到毫秒", "Go to ms")),
        ] {
            tools = tools.child(
                regular_button(Button::new(("replay-seek", usize::from(time))))
                    .label(label)
                    .neutral_outline()
                    .disabled(!ready || s.playing)
                    .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                        let value = app
                            .toolbox
                            .replay
                            .seek
                            .as_ref()
                            .and_then(|f| f.read(cx).value().trim().parse::<u64>().ok());
                        if let Some(target)=value.and_then(|v|seek_target(v,time)) {
                            seek(app,target,w.window_handle(),cx)
                        } else {
                            report_error(app,w.window_handle(),word(en,"请输入有效帧号（从 1 开始）或非负毫秒数","Enter a valid frame (starting at 1) or non-negative milliseconds").into());
                            cx.notify();
                        }
                    })),
            );
        }
        tools = tools.child(
            regular_button(Button::new("replay-mark"))
                .label(w("添加书签", "Bookmark"))
                .neutral_outline()
                .disabled(s.next == 0 || s.busy || s.mark.len() >= 32)
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    let r = &mut app.toolbox.replay;
                    let n = r.next.saturating_sub(1);
                    if !r.mark.contains(&n) {
                        r.mark.push(n);
                    }
                    cx.notify();
                })),
        );
        body = body.child(tools);
    }
    if !s.mark.is_empty() {
        let mut marks = div().flex().flex_wrap().gap(px(space::SM));
        for &n in &s.mark {
            marks = marks.child(
                regular_button(Button::new(("replay-mark-jump", n as usize)))
                    .label(format!("#{}", n + 1))
                    .neutral_outline()
                    .disabled(!ready || s.playing)
                    .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                        seek(app, Seek::Frame(n), w.window_handle(), cx)
                    })),
            );
        }
        body = body.child(marks);
    }
    let mut filters = div().flex().flex_wrap().items_center().gap(px(space::SM));
    for (i, label) in [w("全部", "All"), "RX", "TX"].into_iter().enumerate() {
        let b = regular_button(Button::new(("replay-filter", i)))
            .label(label)
            .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                app.toolbox.replay.direction = i;
                cx.notify();
            }));
        filters = filters.child(if i == s.direction {
            b.primary()
        } else {
            b.neutral_outline()
        });
    }
    if let Some(channel) = &s.channel {
        filters = filters.child(div().text_sm().child(w("通道", "Channel")));
        filters = filters.child(
            div()
                .w(px(ROUTE_FILTER_INPUT_WIDTH))
                .child(regular_input(channel).aria_label(w("通道过滤", "Channel filter"))),
        );
    }
    for (format, label) in [
        (janus_services::capture_export::ExportFormat::Csv, "CSV"),
        (
            janus_services::capture_export::ExportFormat::JsonLines,
            "JSONL",
        ),
    ] {
        filters = filters.child(
            regular_button(Button::new(if label == "CSV" {
                "replay-export-csv"
            } else {
                "replay-export-jsonl"
            }))
            .label(format!("{} {label}", w("导出", "Export")))
            .neutral_outline()
            .disabled(s.busy || !s.accepted || s.playing)
            .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                export(app, format, w.window_handle(), cx)
            })),
        );
    }
    body = body.child(filters).child(note(
        t,
        w(
            "保留最近 128 帧；长数据仅预览前 256 字节，完整数据可导出。",
            "Recent 128 frames; long payload previews show 256 bytes. Export preserves full data.",
        ),
    ));
    let filter = s
        .channel
        .as_ref()
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default();
    for row in &s.rows {
        if (s.direction == 1 && row.direction != Direction::Rx)
            || (s.direction == 2 && row.direction != Direction::Tx)
            || (!filter.is_empty() && !row.route.contains(&filter))
        {
            continue;
        }
        body = body.child(
            div()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(rgb(t.line))
                .pt(px(space::XS))
                .child(div().text_sm().child(format!(
                    "#{}   {:.3} ms   {}   {}   {} B",
                    row.ordinal + 1,
                    row.elapsed_us as f64 / 1000.,
                    if row.direction == Direction::Rx {
                        "RX"
                    } else {
                        "TX"
                    },
                    short_display(&row.route.escape_debug().to_string(), 256),
                    row.length
                )))
                .when_some(row.source_sequence, |el, seq| {
                    let boundary = match row.boundary {
                        Some(Boundary::Stream) => w("字节流", "Stream"),
                        Some(Boundary::Notification) => w("通知", "Notification"),
                        Some(Boundary::Message) => w("消息", "Message"),
                        Some(Boundary::Datagram) => w("数据报", "Datagram"),
                        _ => "—",
                    };
                    let mqtt = row
                        .mqtt
                        .map(|(qos, retain)| {
                            format!(
                                "   QoS {qos} · {} {}",
                                w("保留", "Retain"),
                                if retain {
                                    w("是", "Yes")
                                } else {
                                    w("否", "No")
                                }
                            )
                        })
                        .unwrap_or_default();
                    el.child(div().text_sm().text_color(rgb(t.ink_muted)).child(format!(
                        "{} {seq} · {boundary}{mqtt}",
                        w("源序号", "Source sequence")
                    )))
                })
                .child(div().text_sm().child(row.hex.clone())),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::{
        Direction, Duration, Instant, Integrity, Ordering, PREVIEW_BYTES, PathBuf, PlayClock,
        Preview, Seek, Summary, VIEW_ROWS, Workspace, seek_target,
    };
    #[test]
    fn bounded_preview_keeps_full_length_and_exact_order() {
        let mut state = Workspace::default();
        for i in 0..200 {
            state.append(vec![Preview::new(
                i,
                i * 1000,
                Direction::Rx,
                "Up 2".into(),
                &vec![0xAB; 1024],
            )]);
        }
        assert_eq!(state.next, 200);
        assert_eq!(state.rows.len(), VIEW_ROWS);
        assert_eq!(state.rows.front().unwrap().ordinal, 72);
        let end = state.rows.back().unwrap();
        assert_eq!(end.length, 1024);
        assert_eq!(end.hex.split_whitespace().count(), PREVIEW_BYTES);
        state.close();
        assert!(state.rows.is_empty());
        assert!(!state.busy());
    }
    #[test]
    fn cancellation_does_not_reset_current_replay() {
        let mut s = Workspace::default();
        s.append(vec![Preview::new(4, 42, Direction::Tx, "—".into(), b"abc")]);
        let old = s.cancel.clone();
        s.cancel_work();
        assert!(old.load(Ordering::Relaxed));
        assert_eq!(s.next, 5);
        assert_eq!(s.current_us, 42);
        assert!(!s.busy());
    }
    #[test]
    fn sparse_playhead_pause_and_seek_bounds() {
        let mut state = Workspace::default();
        state.summary = Some(Summary {
            path: PathBuf::from("fixture.jcap"),
            frames: 2,
            duration_us: 5_000_000,
            integrity: Integrity::Complete,
        });
        state.clock = Some(PlayClock {
            base_us: 0,
            started: Instant::now() - Duration::from_secs(4),
            rate: 1.0,
        });
        state.playing = true;
        state.paused();
        assert_eq!(state.current_us, 0);
        assert!(state.playhead_us >= 4_000_000 && state.playhead_us < 4_500_000);
        assert!(state.clock.is_none());
        assert!(seek_target(0, false).is_none());
        assert!(seek_target(u64::MAX, true).is_none());
        assert!(matches!(seek_target(1, false), Some(Seek::Frame(0))));
        assert!(matches!(seek_target(0, true), Some(Seek::Time(0))));
        state.busy = true;
        state.cancel_pending();
        assert!(state.busy);
        assert!(state.finish_pending());
        assert!(!state.busy);
    }
    fn actual_source_fixture() -> (PathBuf, PathBuf) {
        use janus_services::{
            Boundary, Route, SessionKey, TransportType,
            capture_v2::{Header, Record, Writer},
        };
        use std::{
            fs,
            sync::Arc,
            time::{SystemTime, UNIX_EPOCH},
        };
        let dir = std::env::temp_dir().join(format!(
            "janus-replay-ui-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("fixture.jcap");
        let mut writer = Writer::create(
            &path,
            Header {
                transport: TransportType::Rtt,
                session: SessionKey {
                    session_id: 1,
                    epoch: 2,
                },
                started_unix_ms: 123,
            },
        )
        .unwrap();
        for (ordinal, time) in [(0, 0), (1, 5_000_000)] {
            writer
                .append(&Record {
                    ordinal,
                    source_sequence: ordinal + 3,
                    elapsed_us: time,
                    direction: Direction::Rx,
                    boundary: Boundary::Stream,
                    route: Route::RttUp(2),
                    retain: false,
                    mqtt_qos: None,
                    bytes: Arc::from([0_u8, 255, ordinal as u8]),
                })
                .unwrap();
        }
        writer.finish().unwrap();
        (dir, path)
    }
    #[test]
    fn real_capture_lookahead_seek_and_bytes_are_read_only() {
        use super::{Cache, Source};
        use std::{fs, sync::atomic::AtomicBool};
        let (dir, path) = actual_source_fixture();
        let original = fs::read(&path).unwrap();
        let cancel = AtomicBool::new(false);
        let (source, summary) = Source::open(&path, &cancel).unwrap();
        assert_eq!(summary.frames, 2);
        assert!(summary.integrity == Integrity::Complete);
        let mut cache = Cache {
            source,
            lookahead: None,
        };
        let rows = cache.due(0, 2, 4_000_000, &cancel).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].hex, "00 FF 00");
        assert_eq!(rows[0].source_sequence, Some(3));
        assert_eq!(rows[0].route, "Up 2");
        assert_eq!(cache.lookahead.as_ref().unwrap().ordinal, 1);
        assert!(cache.due(1, 2, 4_500_000, &cancel).unwrap().is_empty());
        let rows = cache.due(1, 2, 5_000_000, &cancel).unwrap();
        assert_eq!(rows[0].hex, "00 FF 01");
        assert_eq!(cache.at_time(0, &cancel).unwrap(), 0);
        assert_eq!(cache.frame(0, &cancel).unwrap().unwrap().hex, "00 FF 00");
        drop(cache);
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[cfg(feature = "fixture-driver")]
    #[gpui_kit::test]
    fn real_capture_view_draws_in_both_languages_and_themes(cx: &mut gpui_kit::TestAppContext) {
        use super::{Cache, Source, view};
        use crate::JanusApp;
        use gpui_kit::{
            AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
            div,
        };
        use janus_services::{AppService, Language, ServiceMode, ThemeMode};
        use std::{
            fs,
            sync::{Arc, Mutex, atomic::AtomicBool},
        };
        struct Probe {
            app: Entity<JanusApp>,
        }
        impl Render for Probe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let el = self.app.update(cx, |app, cx| {
                    view(
                        &app.toolbox.replay,
                        &app.ui_tokens(),
                        app.language == Language::English,
                        cx,
                    )
                });
                div().size_full().child(el)
            }
        }
        let (dir, path) = actual_source_fixture();
        let original = fs::read(&path).unwrap();
        let cancel = AtomicBool::new(false);
        let (source, summary) = Source::open(&path, &cancel).unwrap();
        let mut cache = Cache {
            source,
            lookahead: None,
        };
        let rows = cache.due(0, 2, 5_000_000, &cancel).unwrap();
        assert_eq!(rows.len(), 2);
        cx.update(|cx| gpui_kit::init(cx));
        let (probe, cx) = cx.add_window_view(move |window, cx| {
            let app = cx.new(|cx| {
                JanusApp::new(
                    window,
                    cx,
                    AppService::with_mode(ServiceMode::Mock),
                    crate::pages::settings::Preferences::fixture(),
                )
            });
            app.update(cx, move |app, cx| {
                let replay = &mut app.toolbox.replay;
                replay.init(window, cx);
                replay.source = Some(Arc::new(Mutex::new(cache)));
                replay.summary = Some(summary);
                replay.accepted = true;
                replay.append(rows);
            });
            Probe { app }
        });
        for language in [Language::English, Language::SimplifiedChinese] {
            for theme in [ThemeMode::Light, ThemeMode::Dark] {
                probe.update(cx, |p, cx| {
                    p.app.update(cx, |app, cx| {
                        app.set_language_choice(language, cx);
                        app.set_theme_mode(theme, cx);
                        assert_eq!(app.toolbox.replay.next, 2);
                        cx.notify();
                    })
                });
                cx.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    assert!(!window.painted_quads().is_empty());
                });
            }
        }
        probe.update(cx, |p, cx| {
            p.app.update(cx, |app, _| app.toolbox.replay.close())
        });
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
