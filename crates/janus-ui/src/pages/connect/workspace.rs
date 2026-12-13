//! Native transport workspace. Every callback captures its own session identity.
use super::device_mock::{Mock, Panel, Session, matches_query, should_send, targets};
use super::presentation::{stamp, tr};
use super::profiles::{OptionKey, Profile};
use super::recording::Phase;
use crate::components::app_icon::{Icon, IconId};
use crate::{JanusApp, ui::Tokens};
use gpui_kit::{
    Anchor, AnyElement, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window,
    base::input::{InputEvent, InputState, TextareaState},
    component::{
        Disableable, Sizable,
        button::{Button, ButtonVariant, ButtonVariants},
        checkbox::Checkbox,
        input::{Input, Textarea},
        menu::{DropdownMenu, PopupMenuItem},
    },
    div, px, rgb, uniform_list,
};
use janus_services::{Language, ThemeMode};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[path = "scenes.rs"]
mod scenes;
struct Editor {
    opts: Profile,
    values: Vec<(&'static str, Entity<InputState>)>,
}
impl Editor {
    fn new(k: &str, target: usize, p: Profile, w: &mut Window, cx: &mut Cx<'_>) -> Self {
        let mut fields = vec![];
        let mut push = |title: &'static str, v: &String| {
            fields.push((
                title,
                cx.new(|cx| InputState::new(w, cx).default_value(v.clone())),
            ));
        };
        match (k, target) {
            ("uart", _) | ("ble", 3) => push("波特率", &p.baud),
            ("ble", _) => push("超时 (s)", &p.seconds),
            ("tcp", _) => {
                push(
                    if target == 1 {
                        "绑定地址"
                    } else {
                        "主机"
                    },
                    &p.host,
                );
                push("端口", &p.port);
                push("超时 (s)", &p.seconds)
            }
            _ => {
                push("代理", &p.host);
                push("端口", &p.port);
                push("客户端 ID", &p.client);
                push("心跳 (s)", &p.seconds)
            }
        }
        Self {
            opts: p,
            values: fields,
        }
    }
    fn snapshot(&self, cx: &Cx<'_>) -> Profile {
        let mut p = self.opts.clone();
        for (label, input) in &self.values {
            let value = input.read(cx).value().to_string();
            match *label {
                "波特率" => p.baud = value,
                "端口" => p.port = value,
                "客户端 ID" => p.client = value,
                "心跳 (s)" | "超时 (s)" => p.seconds = value,
                _ => p.host = value,
            }
        }
        p
    }
}

#[derive(Default)]
struct LogTools {
    editing: Option<usize>,
    advanced: bool,
    ack_pending: Option<u64>,
    ack_done: Option<u64>,
    read_battery: bool,
    command: bool,
    indicate: bool,
    history: bool,
    finding: bool,
    snapshot: Option<(usize, String)>,
}
struct Fields {
    selection: Option<Entity<TextareaState>>,
    tools: LogTools,
    query: Entity<InputState>,
    modal_focus: FocusHandle,
    draft: Entity<TextareaState>,
    filter: Entity<InputState>,
    scroll: UniformListScrollHandle,
    config: Entity<InputState>,
    folder: Entity<InputState>,
}
struct MockDefaults {
    profile: Option<Profile>,
    scroll: bool,
    wrap: bool,
    font: u8,
    lines: u32,
    mib: u32,
    folder: String,
    raw: bool,
    text: bool,
    stamp: bool,
    hex: bool,
    eol: usize,
}
impl MockDefaults {
    fn apply(&self, session: &mut Session) {
        // The settings default "Documents/Janus" is an alias. This simulated
        // Windows recorder uses its example drive until a concrete path is chosen.
        if self.folder.as_bytes().get(1) == Some(&b':') {
            session.recording.folder.clone_from(&self.folder);
        }
        session.recording.sinks[0].selected = self.raw;
        session.recording.sinks[1].selected = self.text;
        session.stamp = self.stamp;
        session.display_hex = self.hex;
        session.eol = self.eol;
        session.scroll = self.scroll;
        session.wrap = self.wrap;
        session.font = self.font;
        session.max_lines = self.lines.max(1) as usize;
        session.max_bytes = (self.mib.max(1) as usize).saturating_mul(1024 * 1024);
        if let Some(p) = &self.profile {
            session.configure(p.clone())
        }
    }
}
#[derive(Default)]
pub struct DeviceWorkspace {
    mock: Mock,
    editors: BTreeMap<(&'static str, usize), Editor>,
    wide_ports: bool,
    expanded_examples: BTreeMap<&'static str, bool>,
    searches: BTreeMap<&'static str, Entity<InputState>>,
    fields: BTreeMap<u64, Fields>,
    requests: BTreeMap<&'static str, (u64, Instant, MockDefaults)>,
    last: Option<Instant>,
}
impl DeviceWorkspace {
    pub fn ensure_searches(&mut self, window: &mut Window, cx: &mut Context<JanusApp>) {
        self.wide_ports = window.viewport_size().width >= px(1160.);
        for k in ["uart", "ble", "tcp", "mqtt"] {
            if self.searches.contains_key(k) {
                continue;
            }
            let e = cx.new(|cx| InputState::new(window, cx).placeholder("搜索名称、端口或地址"));
            cx.subscribe(&e, move |app, entity, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let l = app.devices_ui.mock.land.entry(k.into()).or_default();
                l.query = entity.read(cx).value().to_string();
                if !matches_query(&targets(k)[l.selected], &l.query)
                    && let Some(i) = targets(k).iter().position(|t| matches_query(t, &l.query))
                {
                    l.selected = i
                }
                cx.notify()
            })
            .detach();

            self.searches.insert(k, e);
        }
    }
    pub fn is_modal(&self, kind: &str) -> bool {
        self.active_tab(kind)
            .and_then(|id| self.mock.sessions.get(&id))
            .is_some_and(|s| s.panel.is_some())
    }
    pub fn escape_modal(
        &mut self,
        kind: &str,
        window: &mut Window,
        cx: &mut Context<JanusApp>,
    ) -> bool {
        let Some(id) = self.active_tab(kind) else {
            return false;
        };
        let Some(s) = self.mock.sessions.get(&id).filter(|s| s.panel.is_some()) else {
            return false;
        };
        self.action(id, s.epoch, Action::Dismiss, window, cx);
        cx.notify();
        true
    }
    pub fn prefill(&mut self, kind: &str, target: &str) -> bool {
        let Some(i) = targets(kind)
            .iter()
            .position(|t| t.name.eq_ignore_ascii_case(target.trim()))
        else {
            return false;
        };
        let l = self.mock.land.entry(kind.into()).or_default();
        if l.pending.is_some() {
            return false;
        }
        l.selected = i;
        l.active = None;
        l.message = "";
        l.empty = false;
        l.query.clear();
        self.searches.remove(kind);
        true
    }

    pub fn tabs(&self, kind: &str) -> Vec<(u64, String)> {
        self.mock
            .sessions
            .values()
            .filter(|s| s.kind == kind)
            .map(|s| (s.id, s.name().to_owned()))
            .collect()
    }
    pub fn active_tab(&self, kind: &str) -> Option<u64> {
        self.mock.land.get(kind)?.active
    }
    pub fn select_tab(&mut self, kind: &str, id: Option<u64>) {
        if id.is_none_or(|id| self.mock.sessions.get(&id).is_some_and(|s| s.kind == kind)) {
            self.mock.land.entry(kind.into()).or_default().active = id
        }
    }
    pub fn close_tab(&mut self, kind: &str, id: u64) {
        if self.mock.close(kind, id) {
            self.fields.remove(&id);
        }
    }
    pub(crate) fn smoke_open_session(
        &mut self,
        kind: &'static str,
        window: &mut Window,
        cx: &mut Context<JanusApp>,
    ) -> bool {
        if let Some((id, _)) = self.tabs(kind).first() {
            self.select_tab(kind, Some(*id));
            if let Some(s) = self.mock.sessions.get_mut(id) {
                s.panel = None;
            }
        } else {
            self.begin(
                kind,
                MockDefaults {
                    profile: None,
                    scroll: true,
                    wrap: true,
                    font: 14,
                    lines: 2000,
                    mib: 64,
                    folder: r"D:\Janus\Fixture".into(),
                    raw: true,
                    text: false,
                    stamp: true,
                    hex: false,
                    eol: 1,
                },
                window,
                cx,
            );
            let Some((id, _, defaults)) = self.requests.remove(kind) else {
                return false;
            };
            self.mock.complete(kind, id);
            if let Some(session) = self.mock.sessions.get_mut(&id) {
                defaults.apply(session);
            }
        }
        self.active_tab(kind).is_some()
    }
    pub fn open_record_panel(&mut self, kind: &str) {
        if let Some(s) = self
            .active_tab(kind)
            .and_then(|id| self.mock.sessions.get_mut(&id))
            && s.panel.is_none()
        {
            s.panel = Some(Panel::Recorder)
        }
    }
    pub fn status(&self, kind: &str) -> String {
        let Some(s) = self
            .active_tab(kind)
            .and_then(|id| self.mock.sessions.get(&id))
        else {
            return "离线演示 · 未访问设备或网络".into();
        };
        format!(
            "{} · {}    RX {} B    TX {} B    {}",
            s.name(),
            if !s.online {
                "已断开"
            } else if s.listener() {
                "监听中"
            } else {
                "已连接"
            },
            s.rx,
            s.tx,
            s.recording.summary()
        )
    }
    pub fn tick(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        self.requests.retain(|&kind, (id, due, defaults)| {
            if now < *due {
                return true;
            }
            self.mock.complete(kind, *id);
            if let Some(session) = self.mock.sessions.get_mut(id) {
                defaults.apply(session);
            } else {
                self.fields.remove(id);
            }
            changed = true;
            false
        });
        if self
            .last
            .is_none_or(|v| now.duration_since(v) >= Duration::from_millis(750))
        {
            self.last = Some(now);
            self.mock.time += 750;
            if let Some(land) = self.mock.land.get_mut("ble") {
                changed |= land.discovered(land.scan_gen)
            }
            for s in self.mock.sessions.values_mut() {
                let before = (s.seq, s.recording.phase);
                s.tick(self.mock.time);
                if s.seq != before.0
                    && s.paused.is_none()
                    && s.scroll
                    && let Some(f) = self.fields.get(&s.id)
                {
                    follow(f)
                }
                changed |= before != (s.seq, s.recording.phase)
            }
        }
        changed
    }
    fn begin(
        &mut self,
        k: &'static str,
        defaults: MockDefaults,
        w: &mut Window,
        cx: &mut Context<JanusApp>,
    ) {
        let idx = self.mock.land.get(k).map_or(0, |l| l.selected);
        let mut defaults = defaults;
        if let Some(editor) = self.editors.get(&(k, idx)) {
            defaults.profile = Some(editor.snapshot(cx))
        }
        let p = defaults
            .profile
            .clone()
            .unwrap_or_else(|| Profile::sample(k, idx));
        let Some(id) = self.mock.begin_profile(k, &p) else {
            return;
        };
        let mut fixture = Session::new(id, k, self.mock.land[k].selected);
        defaults.apply(&mut fixture);
        let draft = cx.new(|cx| {
            TextareaState::new(w, cx)
                .rows(1)
                .submit_on_enter(true)
                .placeholder("输入发送内容")
        });
        let filter = cx.new(|cx| {
            InputState::new(w, cx).default_value(if idx == 1 { "qa/+/temp" } else { "lab/+/temp" })
        });
        let config = cx.new(|cx| InputState::new(w, cx).default_value(fixture.applied));
        let folder = cx.new(|cx| InputState::new(w, cx).default_value(fixture.recording.folder));
        cx.subscribe_in(
            &draft,
            w,
            move |this, input, event: &InputEvent, window, cx| {
                let ui = &mut this.devices_ui;
                if let InputEvent::PressEnter { secondary, shift } = event
                    && ui.active_tab(k) == Some(id)
                    && let Some(s) = ui.mock.sessions.get(&id).filter(|s| {
                        s.panel.is_none()
                            && should_send(
                                s.expanded,
                                *secondary,
                                *shift,
                                input.read(cx).is_composing(),
                            )
                    })
                {
                    ui.action(id, s.epoch, Action::Send, window, cx);
                    cx.notify()
                }
            },
        )
        .detach();
        let query = cx.new(|cx| InputState::new(w, cx).placeholder("查找 · TX / RX / 文本 / HEX"));
        cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        self.fields.insert(
            id,
            Fields {
                query,
                tools: LogTools::default(),
                selection: None,
                modal_focus: cx.focus_handle(),
                draft,
                filter,
                config,
                folder,
                scroll: UniformListScrollHandle::new(),
            },
        );
        self.requests.insert(
            k,
            (id, Instant::now() + Duration::from_millis(550), defaults),
        );
    }
    fn action(
        &mut self,
        id: u64,
        epoch: u64,
        act: Action,
        w: &mut Window,
        cx: &mut Context<JanusApp>,
    ) {
        let Some(s) = self.mock.sessions.get_mut(&id) else {
            return;
        };
        let Some(f) = self.fields.get_mut(&id) else {
            return;
        };
        if epoch != s.epoch {
            return;
        }
        let panel_action = match s.panel {
            Some(Panel::Gatt) => matches!(
                act,
                Action::SetRx(_)
                    | Action::SetWrite(_)
                    | Action::Instance(_)
                    | Action::Read
                    | Action::Route
                    | Action::WriteMode
                    | Action::Indicate
                    | Action::Notify
            ),
            Some(Panel::Subscriptions) => matches!(
                act,
                Action::EditFilter(_)
                    | Action::ConfirmSub(_)
                    | Action::CancelEdit
                    | Action::Subscribe
                    | Action::Denied
                    | Action::Remove(_)
                    | Action::Qos
                    | Action::QueuePublish
                    | Action::Acknowledge
            ),
            Some(Panel::Config) => matches!(
                act,
                Action::Advanced | Action::StageCommand | Action::StageIndicate
            ),
            _ => false,
        };
        if s.panel.is_some()
            && !panel_action
            && !matches!(
                act,
                Action::Dismiss
                    | Action::Change(_)
                    | Action::Apply
                    | Action::Choose(_)
                    | Action::Record
                    | Action::Fault(_)
                    | Action::Preflight
                    | Action::SaveFail
            )
        {
            return;
        }
        let set = |field: &Entity<InputState>,
                   text: String,
                   w: &mut Window,
                   cx: &mut Context<JanusApp>| {
            field.update(cx, |input, cx| input.set_value(text, w, cx));
        };
        match act {
            Action::Pause => s.pause(),
            Action::Clear => s.clear(),
            Action::Extra => s.extras = !s.extras,
            Action::Display => s.display_hex = !s.display_hex,
            Action::Stamp => s.stamp = !s.stamp,
            Action::Wrap => s.wrap = !s.wrap,
            Action::Follow => {
                s.scroll = !s.scroll;
                if s.scroll {
                    f.scroll.scroll_to_bottom()
                }
            }
            Action::Change(key) => s.staged.change(key),
            Action::Expand => {
                s.expanded = !s.expanded;
                f.draft
                    .update(cx, |input, cx| input.set_submit_on_enter(!s.expanded, cx));
            }
            Action::Latest => f.scroll.scroll_to_bottom(),
            Action::Find => {
                f.tools.finding = !f.tools.finding;
                f.tools.snapshot = None;
            }
            Action::ClosePreview => f.tools.snapshot = None,
            Action::Preview => {
                f.tools.snapshot = if f.tools.snapshot.is_some() {
                    None
                } else {
                    let query = f.query.read(cx).value();
                    Some(export_sample(
                        s,
                        if f.tools.finding { query.as_ref() } else { "" },
                    ))
                };
            }
            Action::Format(hex) => {
                s.send_hex = hex;
                if !hex && s.error.starts_with("HEX") {
                    s.error = "";
                }
            }
            Action::Eol(n) => {
                if !s.send_hex && n < 4 {
                    s.eol = n;
                }
            }
            Action::Send => {
                let text = f.draft.read(cx).value().to_string();
                match s.send(epoch, &text, self.mock.time) {
                    Ok(()) => {
                        f.draft
                            .update(cx, |input, cx| input.set_value(String::new(), w, cx));
                        if s.paused.is_none() && s.scroll {
                            follow(f)
                        }
                    }
                    Err(e) => s.error = e,
                }
            }
            Action::HistoryList => f.tools.history = !f.tools.history,
            Action::Recall(i) => {
                if let Some(entry) = s.history.get(i).cloned() {
                    if s.history_idx.is_none() {
                        s.saved_draft = f.draft.read(cx).value().to_string();
                    }
                    s.history_idx = Some(i);
                    f.draft
                        .update(cx, |input, cx| input.set_value(entry, w, cx));
                    f.tools.history = false;
                }
            }
            Action::History | Action::Forward => {
                if let Some(entry) = s.recall(
                    matches!(act, Action::History),
                    f.draft.read(cx).value().to_string(),
                ) {
                    f.draft
                        .update(cx, |input, cx| input.set_value(entry, w, cx));
                }
            }
            Action::SetRx(indicate) => s.select_rx(indicate),
            Action::SetWrite(command) => s.select_write(s.route, command),
            Action::Instance(route) => s.select_write(route, s.command),
            Action::Indicate => {
                s.indicate = !s.indicate;
                s.notify = true
            }
            Action::WriteMode => s.command = !s.command,
            Action::Read => {
                f.tools.read_battery = true;
                // Reading battery level must not replace the active write target.
                s.ingest(
                    epoch,
                    false,
                    vec![87],
                    self.mock.time,
                    "180F / 2A19 · 87%".into(),
                )
            }
            Action::Timeout => s.simulate_timeout = !s.simulate_timeout,
            Action::PeerGone => {
                s.route = 0;
                s.error = "对端已关闭 · 监听仍在运行"
            }
            Action::EditFilter(i) => {
                if let Some(r) = s.subscriptions.get(i) {
                    f.tools.editing = Some(i);
                    s.qos = r.requested;
                    set(&f.filter, r.filter.clone(), w, cx);
                }
            }
            Action::CancelEdit => f.tools.editing = None,
            Action::ConfirmSub(i) => s.error = s.suback(i, self.mock.time).err().unwrap_or(""),
            Action::Subscribe => {
                let value = f.filter.read(cx).value();
                if s.panel == Some(Panel::Subscriptions) {
                    match s.request_filter(&value, f.tools.editing) {
                        Ok(_) => {
                            s.error = "";
                            f.tools.editing = None;
                        }
                        Err(e) => s.error = e,
                    }
                } else {
                    s.error = s
                        .subscribe_filter(&value, self.mock.time)
                        .err()
                        .unwrap_or("");
                }
            }
            Action::Denied => {
                s.error = s
                    .subscribe_filter("test/#", self.mock.time)
                    .err()
                    .unwrap_or("")
            }
            Action::Remove(i) => {
                if i < s.subscriptions.len() {
                    s.subscriptions.remove(i);
                    f.tools.editing = None;
                    s.notify = s.subscriptions.iter().any(|r| r.granted.is_some());
                    s.error = ""
                }
            }

            Action::Route => {
                s.route = if s.route == 1 { 2 } else { 1 };
                s.error = ""
            }
            Action::Notify => s.notify = !s.notify,
            Action::Qos => s.qos = (s.qos + 1) % 3,
            Action::Retain => s.retain = !s.retain,
            Action::Lost => {
                f.tools.ack_done = None;
                f.tools.ack_pending = None;
                f.tools.read_battery = false;
                s.lost()
            }
            Action::Connection => {
                if s.online {
                    f.tools.ack_done = None;
                    f.tools.ack_pending = None;
                    f.tools.read_battery = false;
                    s.disconnect()
                } else {
                    s.reconnect()
                }
            }
            Action::Advanced => f.tools.advanced = !f.tools.advanced,
            Action::StageCommand => f.tools.command = !f.tools.command,
            Action::StageIndicate => f.tools.indicate = !f.tools.indicate,
            Action::Gatt | Action::Subscriptions => {
                let handle = f.modal_focus.clone();
                w.on_next_frame(move |window, cx| window.focus(&handle, cx));
                s.panel = Some(if matches!(act, Action::Gatt) {
                    Panel::Gatt
                } else {
                    Panel::Subscriptions
                });
            }
            Action::QueuePublish => {
                if s.online && f.tools.ack_pending.is_none() {
                    s.ingest(
                        s.epoch,
                        true,
                        b"status".to_vec(),
                        self.mock.time,
                        format!("{} · QoS 1", s.applied),
                    );
                    f.tools.ack_pending = Some(s.seq);
                }
            }
            Action::Acknowledge => {
                if let Some(seq) = f.tools.ack_pending.take() {
                    f.tools.ack_done = Some(seq);
                    s.receipt = "代理已确认 · 非业务应答";
                }
            }
            Action::Config => {
                f.tools.advanced = false;
                f.tools.command = s.command;
                f.tools.indicate = s.indicate;
                let handle = f.modal_focus.clone();
                w.on_next_frame(move |window, cx| window.focus(&handle, cx));
                s.panel = Some(Panel::Config);
                s.config_epoch = s.epoch;
                s.staged = s.profile.clone();
                s.discard = false;
                s.error = "";
                set(&f.config, s.applied.clone(), w, cx)
            }
            Action::Dismiss => {
                f.tools.editing = None;
                if s.panel == Some(Panel::Config)
                    && !s.discard
                    && (f.config.read(cx).value() != s.applied
                        || s.staged != s.profile
                        || (s.native_ble()
                            && (f.tools.command != s.command || f.tools.indicate != s.indicate)))
                {
                    s.discard = true;
                    s.error = "放弃未应用的参数修改？";
                    return;
                }
                s.panel = None;
                s.error = "";
                s.recording.close_requested = false;
                set(&f.folder, s.recording.folder.clone(), w, cx)
            }
            Action::Apply => {
                let v = f.config.read(cx).value().to_string();
                let mut p = s.staged.clone();
                match s.kind {
                    "uart" => p.baud = v.clone(),
                    "tcp" => p.port = v.clone(),
                    "ble" if s.native_ble() => p.seconds = v.clone(),
                    "ble" => p.baud = v.clone(),
                    _ => {}
                }
                if let Err(e) = p.verify(s.kind, s.target).and_then(|()| s.apply(&v)) {
                    s.error = e
                } else {
                    if s.native_ble() {
                        s.command = f.tools.command;
                        s.indicate = f.tools.indicate;
                    }
                    s.configure(p)
                }
            }
            Action::Recorder => {
                let handle = f.modal_focus.clone();
                w.on_next_frame(move |window, cx| window.focus(&handle, cx));
                s.panel = Some(Panel::Recorder);
                s.error = ""
            }
            Action::Choose(i) => {
                if !s.recording.locked() {
                    let out = &mut s.recording.sinks[i];
                    out.selected = !out.selected
                }
            }
            Action::Record => {
                if s.recording.locked() {
                    s.recording.stop()
                } else {
                    let old = s.recording.folder.clone();
                    s.recording.folder = f.folder.read(cx).value().to_string();
                    if let Err(e) = s.recording.start(s.online) {
                        s.recording.folder = old;
                        s.error = e
                    } else {
                        s.error = ""
                    }
                }
            }
            Action::Fault(i) => s.recording.fail(
                i,
                match i {
                    Some(0) => "写入失败",
                    Some(_) => "队列过载",
                    None => "磁盘满",
                },
            ),
            Action::Preflight => {
                if !s.recording.locked() {
                    s.recording.preflight = (s.recording.preflight + 1) % 4;
                    s.error = ""
                }
            }
            Action::SaveFail => {
                s.recording.stop();
                s.recording.flush(false)
            }
        }
    }
}
#[derive(Clone, Copy, Debug)]
enum Action {
    Pause,
    Clear,
    Extra,
    Display,
    Stamp,
    Wrap,
    Follow,
    Change(OptionKey),
    Expand,
    Latest,
    Find,
    Preview,
    ClosePreview,
    Format(bool),
    Eol(usize),
    Send,
    History,
    HistoryList,
    Recall(usize),
    Forward,
    Indicate,
    SetRx(bool),
    SetWrite(bool),
    Instance(usize),
    WriteMode,
    Read,
    Timeout,
    PeerGone,
    Subscribe,
    EditFilter(usize),
    ConfirmSub(usize),
    CancelEdit,
    Denied,
    Remove(usize),
    Route,
    Notify,
    Qos,
    Retain,
    Lost,
    Connection,
    Config,
    Advanced,
    Gatt,
    Subscriptions,
    QueuePublish,
    Acknowledge,
    StageCommand,
    StageIndicate,
    Dismiss,
    Apply,
    Recorder,
    Choose(usize),
    Record,
    Fault(Option<usize>),
    Preflight,
    SaveFail,
}
type Cx<'a> = Context<'a, JanusApp>;
fn line() -> Div {
    div().flex().items_center().gap_2().flex_wrap()
}
fn col() -> Div {
    div().flex().flex_col().gap_2().w_full()
}
fn text(v: impl Into<String>, color: u32) -> Div {
    div()
        .text_sm()
        .text_color(rgb(color))
        .child(Into::<String>::into(v))
}
fn configured_profile(
    k: &str,
    selected: usize,
    preferences: &crate::pages::settings::Preferences,
) -> Profile {
    let prefs = preferences.applied();
    let mut profile = Profile::sample(k, selected);
    profile.baud = prefs.baud.to_string();
    profile.parity = prefs.frame.min(2);
    profile.flow = prefs.flow.min(2);
    profile.seconds = match k {
        "ble" => prefs.ble,
        "tcp" => prefs.tcp,
        _ => prefs.mqtt,
    }
    .to_string();

    profile
}
fn pick(k: &'static str, n: usize, label: &str, disabled: bool, cx: &mut Cx<'_>) -> Button {
    Button::new(format!("discover-{k}-{n}"))
        .label(label.to_owned())
        .disabled(disabled)
        .on_click(cx.listener(move |app, _, window, cx| {
            let prefs = app.preferences.applied();
            let selected = app.devices_ui.mock.land.get(k).map_or(0, |l| l.selected);
            let profile = configured_profile(k, selected, &app.preferences);
            let defaults = MockDefaults {
                profile: Some(profile),
                scroll: prefs.scroll,
                wrap: prefs.wrap,
                font: prefs.terminal_size,
                lines: prefs.lines,
                mib: prefs.mib,
                folder: prefs.path.clone(),
                raw: prefs.raw,
                text: prefs.text,
                stamp: prefs.timestamp,
                hex: prefs.hex,
                eol: [1, 3, 0].get(prefs.ending).copied().unwrap_or(1),
            };
            let ui = &mut app.devices_ui;
            let land = ui.mock.land.entry(k.into()).or_default();
            if land.pending.is_some() && n != 101 {
                return;
            }
            match n {
                100 => ui.begin(k, defaults, window, cx),
                101 => {
                    if let Some((id, _)) = land.pending.take() {
                        ui.requests.remove(k);
                        ui.mock.open_profiles.remove(&id);
                        ui.fields.remove(&id);
                        land.message = "已取消"
                    }
                }
                102 => {
                    if k == "ble" {
                        land.toggle_scan();
                        cx.notify();
                        return;
                    }
                    land.empty = false;
                    land.message = if k == "uart" { "已刷新" } else { "" };
                }
                103 => {
                    ui.expanded_examples
                        .insert(k, !ui.expanded_examples.get(k).copied().unwrap_or(false));
                }
                105 => {
                    let idx = land.selected;
                    if ui.editors.remove(&(k, idx)).is_none() {
                        ui.editors.insert(
                            (k, idx),
                            Editor::new(
                                k,
                                idx,
                                defaults.profile.expect("preflight defaults"),
                                window,
                                cx,
                            ),
                        );
                    }
                    if land.message.is_empty() || !land.empty && targets(k)[idx].failure.is_none() {
                        land.message = "";
                    }
                }
                106 => {
                    land.empty = true;
                    land.message = "扫描失败，请刷新端口并检查访问权限"
                }
                107 => {
                    land.message = "所选设备已消失，请重新枚举";
                    land.empty = true;
                }
                110..=114 => {
                    if let Some((idx, profile)) = land.recent.get(n - 110).cloned() {
                        land.selected = idx;
                        land.empty = false;
                        land.query.clear();
                        ui.searches.remove(k);
                        ui.editors
                            .insert((k, idx), Editor::new(k, idx, profile, window, cx));
                        land.message = "已回填，尚未连接"
                    }
                }
                120..=129 => {
                    if let Some(e) = ui.editors.get_mut(&(k, land.selected))
                        && let Some(op) = e.opts.options(k, land.selected).get(n - 120)
                    {
                        e.opts.change(*op)
                    }
                }
                104 => {
                    land.empty = !land.empty;
                    land.selected = 0;
                }
                _ => {
                    land.selected = n;
                    land.message = ""
                }
            }
            cx.notify()
        }))
}
fn landing(
    ui: &DeviceWorkspace,
    preferences: &crate::pages::settings::Preferences,
    k: &'static str,
    t: &Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let pick = |k: &'static str, n: usize, label: &str, disabled: bool, cx: &mut Cx<'_>| {
        pick(k, n, tr(en, label), disabled, cx)
    };
    let default = Default::default();
    let l = ui.mock.land.get(k).unwrap_or(&default);
    let busy = l.pending.is_some();
    let title = match k {
        "uart" => "连接串口",
        "ble" => "扫描与连接",
        "tcp" => "新建连接",
        "mqtt" => "连接代理",
        _ => "设备",
    };
    let (icon, list, summary) = match k {
        "uart" => (
            IconId::Uart,
            ["本机端口", "Local ports"],
            ["端口参数", "Port settings"],
        ),
        "ble" => (
            IconId::Ble,
            ["附近设备", "Nearby devices"],
            ["设备详情", "Device details"],
        ),
        "tcp" => (
            IconId::Tcp,
            ["连接配置", "Profiles"],
            ["端点设置", "Endpoint"],
        ),
        _ => (
            IconId::Mqtt,
            ["代理配置", "Broker profiles"],
            ["代理详情", "Broker details"],
        ),
    };
    let heading = |label: &str, icon| {
        line()
            .flex_shrink_0()
            .child(Icon::new(icon).size(px(17.)).text_color(rgb(t.accent)))
            .child(text(label, t.ink).font_weight(gpui_kit::FontWeight::SEMIBOLD))
    };
    let card = || {
        col()
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.surface))
            .rounded_lg()
            .gap_3()
            .p_3()
            .min_w_0()
    };
    let root = div()
        .id(format!("device-discovery-{k}"))
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .p_3()
        .child(heading(tr(en, title), icon).mb_3().flex_shrink_0());
    let mut bar = heading(list[en as usize], icon).child(div().flex_1());
    let wide_ports = k == "uart" && ui.wide_ports;
    if k == "uart" && !l.empty {
        bar = bar.child(text(if en { "Enumerated" } else { "已枚举" }, t.ok));
    }
    if matches!(k, "uart" | "ble") {
        bar = bar.child(pick(
            k,
            102,
            if k == "uart" {
                "刷新端口"
            } else if l.scan {
                "停止扫描"
            } else {
                "扫描设备"
            },
            busy,
            cx,
        ));
    }
    let more = ui.expanded_examples.get(k).copied().unwrap_or(false);
    let mut examples = line().child(pick(
        k,
        104,
        if l.empty {
            "恢复列表"
        } else {
            "模拟空列表"
        },
        busy,
        cx,
    ));
    if k == "uart" {
        examples = examples
            .child(pick(k, 106, "扫描错误", busy, cx))
            .child(pick(k, 107, "模拟移除", busy, cx));
    }
    let mut page = card().flex_1().min_w(px(332.)).child(bar);
    if k == "ble" && l.scan_gen > 0 {
        page = page.child(text(
            format!(
                "{} · 已发现 {} 项",
                if l.scan { "扫描中" } else { "已停止" },
                l.results
            ),
            t.ink_muted,
        ));
    }
    if let Some(e) = ui.searches.get(k) {
        page = page.child(
            Input::new(e)
                .aria_label("搜索名称、端口或地址")
                .cleanable(true),
        )
    }
    let visible = |i: usize| k != "ble" || l.scan_gen == 0 || i < l.results;
    let count = if l.empty {
        0
    } else {
        targets(k)
            .iter()
            .enumerate()
            .filter(|(i, t)| visible(*i) && matches_query(t, &l.query))
            .count()
    };
    let toggle = pick(
        k,
        103,
        match (more, en) {
            (true, true) => "Hide scenarios",
            (true, false) => "收起示例",
            (false, true) => "Scenarios",
            (false, false) => "模拟示例",
        },
        busy,
        cx,
    )
    .ghost()
    .small();
    let mut footer = line()
        .flex_shrink_0()
        .pt_2()
        .border_t_1()
        .border_color(rgb(t.line))
        .child(text(
            if en {
                format!("{count} results")
            } else {
                format!("{count} 项")
            },
            t.ink_muted,
        ))
        .child(div().flex_1())
        .child(toggle);
    if more || l.empty {
        footer = footer.child(examples);
    }
    if !busy && count == 0 {
        if k == "uart" && l.empty {
            page = page.child(pick(
                k,
                105,
                if ui.editors.contains_key(&(k, l.selected)) {
                    "重置参数"
                } else {
                    "默认参数"
                },
                false,
                cx,
            ));
            if let Some(editor) = ui.editors.get(&(k, l.selected)) {
                page = page.child(text("未选择串口 · 离线参数草稿 · 不建立连接", t.ink));
                for (caption, e) in &editor.values {
                    page = page
                        .child(text(*caption, t.ink_muted))
                        .child(Input::new(e).aria_label(*caption));
                }
                let mut opts = line();
                for (i, &key) in editor.opts.options(k, l.selected).iter().enumerate() {
                    opts = opts.child(pick(
                        k,
                        120 + i,
                        &editor.opts.caption(key),
                        key == OptionKey::Rts && editor.opts.flow == 1,
                        cx,
                    ));
                }
                page = page.child(opts);
            }
        }
        return root
            .child(
                page.w_full()
                    .child(footer)
                    .child(text(l.message, t.danger))
                    .child(text("未发现匹配目标，请刷新或重置筛选。", t.ink_muted)),
            )
            .into_any_element();
    }
    page = page.child(
        line()
            .bg(rgb(t.background))
            .rounded_md()
            .px_2()
            .py_1()
            .child(text(
                if en {
                    "Target / Device"
                } else {
                    "目标 / 设备"
                },
                t.ink_muted,
            ))
            .child(div().flex_1())
            .children(wide_ports.then(|| text("VID : PID", t.ink_muted).w(px(110.))))
            .child(text(if en { "Status" } else { "状态" }, t.ink_muted).w(px(70.))),
    );
    for (i, target) in targets(k).iter().enumerate() {
        if !visible(i) || !matches_query(target, &l.query) {
            continue;
        }
        let mut parts = target.detail.split(" · ");
        let device = parts.next().unwrap_or(target.detail);
        let vid_pid = parts.next().filter(|v| v.contains(':')).unwrap_or("—");
        page = page.child(
            line()
                .p_2()
                .rounded_md()
                .bg(rgb(if l.selected == i {
                    t.accent_soft
                } else {
                    t.surface
                }))
                .child(Icon::new(icon).size(px(16.)).text_color(rgb(t.accent)))
                .child(
                    col()
                        .gap_1()
                        .flex_1()
                        .items_start()
                        .child(pick(k, i, target.name, busy, cx).ghost())
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(t.ink_muted))
                                .child(if wide_ports { device } else { target.detail }),
                        ),
                )
                .children(wide_ports.then(|| text(vid_pid, t.ink).w(px(110.))))
                .child(
                    text(
                        if target.failure.is_some() {
                            ["状态未知", "Unknown"][en as usize]
                        } else {
                            ["可用", "Available"][en as usize]
                        },
                        if target.failure.is_some() {
                            t.warn
                        } else {
                            t.ok
                        },
                    )
                    .w(px(70.)),
                ),
        )
    }
    let target = &targets(k)[l.selected];
    let mut details = card()
        .w(px(340.))
        .flex_shrink_0()
        .child(
            heading(summary[en as usize], IconId::Settings)
                .pb_2()
                .border_b_1()
                .border_color(rgb(t.line)),
        )
        .child(
            div()
                .text_lg()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(rgb(t.ink))
                .child(target.name),
        )
        .child(text(
            if k == "uart" {
                target
                    .detail
                    .rsplit_once(" · ")
                    .filter(|(_, v)| v.contains(" / "))
                    .map_or(target.detail, |(v, _)| v)
            } else {
                target.detail
            },
            t.ink_muted,
        ));
    let editor = ui.editors.get(&(k, l.selected));
    if let Some(editor) = editor {
        let mut fields = line();
        for (label, e) in &editor.values {
            fields = fields.child(
                col()
                    .w(px(if matches!(*label, "端口" | "超时 (s)" | "心跳 (s)") {
                        92.
                    } else {
                        203.
                    }))
                    .child(text(*label, t.ink_muted))
                    .child(Input::new(e).aria_label(*label).disabled(busy)),
            );
        }
        details = details.child(fields);
        let mut switches = line();
        for (i, &opt) in editor.opts.options(k, l.selected).iter().enumerate() {
            switches = switches.child(pick(
                k,
                120 + i,
                &editor.opts.caption(opt),
                busy || (opt == OptionKey::Rts && editor.opts.flow == 1),
                cx,
            ));
        }
        details = details.child(switches);
    } else {
        let p = configured_profile(k, l.selected, preferences);
        let summary = match k {
            "uart" => vec![
                (["波特率", "Baud"], p.baud),
                (
                    ["数据 / 校验 / 停止", "Frame"],
                    format!(
                        "{}{}{}",
                        p.bits,
                        ["N", "E", "O"][p.parity],
                        ["1", "2", "1.5"][p.stop]
                    ),
                ),
                (
                    ["流控", "Flow control"],
                    [["无", "None"][en as usize], "RTS/CTS", "XON/XOFF"][p.flow].to_owned(),
                ),
                (
                    ["接收分帧", "RX framing"],
                    if p.line_rx {
                        ["按行 · LF", "Line · LF"][en as usize]
                    } else {
                        ["原始块", "Raw chunks"][en as usize]
                    }
                    .to_string(),
                ),
            ],
            "tcp" => vec![
                (
                    ["接收分帧", "RX framing"],
                    if p.line_rx {
                        ["按行 · LF", "Line · LF"][en as usize]
                    } else {
                        ["原始块", "Raw chunks"][en as usize]
                    }
                    .to_string(),
                ),
                (
                    ["模式", "Mode"],
                    if l.selected == 1 {
                        ["监听", "Listener"][en as usize]
                    } else {
                        ["客户端", "Client"][en as usize]
                    }
                    .to_string(),
                ),
                (["端口", "Port"], p.port),
                (["超时", "Timeout"], format!("{} s", p.seconds)),
            ],
            "mqtt" => vec![
                (["客户端标识", "Client ID"], p.client),
                (["端口", "Port"], p.port),
                (["心跳", "Keep alive"], format!("{} s", p.seconds)),
            ],
            _ => vec![
                (
                    ["连接方式", "Transport"],
                    if l.selected == 3 { "AT" } else { "GATT" }.to_string(),
                ),
                (["超时", "Timeout"], format!("{} s", p.seconds)),
            ],
        };
        for (label, value) in summary {
            details = details.child(
                line()
                    .py_1()
                    .child(text(label[en as usize], t.ink_muted))
                    .child(div().flex_1())
                    .child(text(value, t.ink)),
            );
        }
    }
    if !l.recent.is_empty() {
        let mut recent = line().child(text("最近 · 点击回填", t.ink_muted));
        for (i, (index, p)) in l.recent.iter().take(3).enumerate() {
            let brief = match k {
                "uart" => format!(
                    "{} · {} / {}{}",
                    targets(k)[*index].name,
                    p.baud,
                    p.bits,
                    ["N", "E", "O"][p.parity]
                ),
                "ble" => targets(k)[*index].name.to_owned(),
                _ => format!("{}:{}", p.host, p.port),
            };
            recent = recent.child(pick(k, 110 + i, &brief, false, cx));
        }
        page = page.child(recent)
    }
    let msg = if busy {
        "正在模拟连接…"
    } else {
        l.message
    };
    let action = if busy {
        pick(k, 101, "取消连接", false, cx)
    } else {
        pick(
            k,
            100,
            match (k, l.selected) {
                ("tcp", 1) => "模拟开始监听",
                ("uart", _) => "模拟打开串口",
                _ => "模拟连接",
            },
            !visible(l.selected) || !matches_query(target, &l.query),
            cx,
        )
        .with_variant(ButtonVariant::Primary)
    };
    details = details
        .child(line().child(pick(
            k,
            105,
            if editor.is_some() {
                "重置参数"
            } else if matches!(k, "tcp" | "mqtt") {
                "手动配置"
            } else {
                "连接参数"
            },
            busy,
            cx,
        )))
        .child(div().flex_1())
        .child(text(msg, if busy { t.ink_muted } else { t.danger }))
        .child(action.w_full());
    root.child(
        div()
            .flex_grow(1.)
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .gap_3()
            .w_full()
            .child(page.child(div().flex_1()).child(footer))
            .child(details),
    )
    .into_any_element()
}
fn action(s: &Session, a: Action, label: &str, disabled: bool, cx: &mut Cx<'_>) -> Button {
    let (id, epoch) = (s.id, s.epoch);
    let button = Button::new(format!("terminal-{id}-{a:?}")).small();
    let icon = match a {
        Action::Pause => Some(if s.paused.is_some() {
            IconId::Resume
        } else {
            IconId::Pause
        }),
        Action::Clear => Some(IconId::Clear),
        Action::Find => Some(IconId::Search),
        Action::Preview => Some(IconId::Export),
        Action::Config => Some(IconId::Settings),
        Action::Recorder => Some(IconId::Record),
        Action::Send => Some(IconId::Send),
        Action::HistoryList => Some(IconId::History),
        Action::Expand => Some(if s.expanded {
            IconId::WindowRestore
        } else {
            IconId::WindowMaximize
        }),
        Action::Extra => Some(IconId::More),
        Action::Connection if !s.online => Some(IconId::Retry),
        _ => None,
    };
    let button = match icon {
        Some(i) => {
            let b = button
                .accessibility_label(label.to_owned())
                .tooltip(label.to_owned())
                .child(Icon::new(i).size(px(15.)));
            if matches!(a, Action::HistoryList | Action::Expand) {
                b.ghost().w(px(30.))
            } else {
                b.child(label.to_owned())
            }
        }
        None => button.label(label.to_owned()),
    };
    button
        .disabled(disabled)
        .on_click(cx.listener(move |app, _, w, cx| {
            app.devices_ui.action(id, epoch, a, w, cx);
            cx.notify()
        }))
}
fn panel(s: &Session, f: &Fields, t: &Tokens, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    let mut content = col()
        .p_4()
        .bg(rgb(t.surface))
        .border_1()
        .border_color(rgb(t.line))
        .rounded_lg()
        .max_w(px(610.));
    let b = |act, n: &str, off, cx: &mut Cx<'_>| action(s, act, tr(en, n), off, cx);
    if s.panel == Some(Panel::Gatt) {
        let (service, rx, tx) = if s.target == 1 {
            ("FFE0", "FFE1", "FFE2")
        } else {
            ("FFF0", "FFF1", "FFF2")
        };
        let section = |title: String| {
            text(title, t.accent)
                .px_2()
                .py_1()
                .bg(rgb(t.accent_soft))
                .rounded_md()
        };
        let option = |a, label: &str, selected: bool, blocked: bool, cx: &mut Cx<'_>| {
            let button = b(a, label, !s.online || blocked, cx);
            if selected {
                button.with_variant(ButtonVariant::Primary)
            } else {
                button
            }
        };
        let writable = matches!(s.route, 1 | 2);
        content = content
            .child(text(
                format!("GATT · {} · MTU {} · 仅当前设备", s.name(), s.mtu()),
                t.ink,
            ))
            .child(section("180F   Battery Service".into()))
            .child(
                line()
                    .child(text("2A19   Battery Level · Read only", t.ink))
                    .child(div().flex_1())
                    .child(text(
                        if f.tools.read_battery {
                            "0x57 · 87%"
                        } else {
                            "未读取"
                        },
                        t.ok,
                    ))
                    .child(b(Action::Read, "读取", !s.online, cx)),
            )
            .child(section(format!("{service}   UART Service")))
            .child(
                line()
                    .child(text(format!("{rx}   RX"), t.ink))
                    .child(option(
                        Action::SetRx(false),
                        "Notify",
                        s.notify && !s.indicate,
                        false,
                        cx,
                    ))
                    .child(option(
                        Action::SetRx(true),
                        "Indicate",
                        s.notify && s.indicate,
                        false,
                        cx,
                    ))
                    .child(b(Action::Notify, "取消订阅", !s.online || !s.notify, cx)),
            )
            .child(
                line()
                    .child(text(format!("{tx}   TX"), t.ink))
                    .child(option(
                        Action::Instance(1),
                        "实例 #1",
                        s.route == 1,
                        false,
                        cx,
                    ))
                    .child(option(
                        Action::Instance(2),
                        "实例 #2",
                        s.route == 2,
                        false,
                        cx,
                    )),
            )
            .child(
                line()
                    .child(text("写入方式", t.ink_muted))
                    .child(option(
                        Action::SetWrite(false),
                        "Write Request",
                        writable && !s.command,
                        !writable,
                        cx,
                    ))
                    .child(option(
                        Action::SetWrite(true),
                        "Write Command",
                        writable && s.command,
                        !writable,
                        cx,
                    )),
            )
            .child(text(
                format!("{} · 单次最多 {} B", s.route_label(), s.mtu() - 3),
                t.accent,
            ))
            .child(text(
                "Indicate 确认不代表业务应答。切换实例不发送数据。",
                t.ink_muted,
            ))
            .child(b(Action::Dismiss, "返回收发", false, cx));
    } else if s.panel == Some(Panel::Subscriptions) {
        content = content
            .child(text(format!("订阅与确认 · {}", s.name()), t.ink))
            .child(Input::new(&f.filter).aria_label("订阅过滤器"))
            .child(
                line()
                    .child(b(Action::Qos, &format!("请求 QoS {}", s.qos), false, cx))
                    .child(b(
                        Action::Subscribe,
                        if f.tools.editing.is_some() {
                            "提交修改"
                        } else {
                            "订阅"
                        },
                        !s.online,
                        cx,
                    ))
                    .children(
                        f.tools
                            .editing
                            .map(|_| b(Action::CancelEdit, "取消修改", false, cx)),
                    )
                    .child(b(Action::Denied, "模拟未授权", !s.online, cx)),
            );
        content = content.child(text(
            "+ 独占一层，# 仅可独占末层；发布主题不能含 + 或 #。",
            t.ink_muted,
        ));
        let columns = |name: String, requested: String, granted: String, state: &str, color| {
            line()
                .child(div().w(px(152.)).truncate().text_sm().child(name))
                .child(text(requested, t.ink_muted).w(px(62.)))
                .child(text(granted, t.ink_muted).w(px(62.)))
                .child(text(state, color).w(px(98.)))
        };
        content = content.child(
            columns(
                "过滤器".into(),
                "请求".into(),
                "授予".into(),
                "SUBACK",
                t.ink_muted,
            )
            .bg(rgb(t.background)),
        );
        for (i, r) in s.subscriptions.iter().enumerate() {
            let row = columns(
                r.filter.clone(),
                format!("QoS {}", r.requested),
                r.granted.map_or("—".into(), |n| format!("QoS {n}")),
                r.status(),
                if r.pending {
                    t.warn
                } else if r.granted.is_some() {
                    t.ok
                } else {
                    t.danger
                },
            );
            content = content.child(if r.pending {
                row.child(b(Action::ConfirmSub(i), "模拟 SUBACK", !s.online, cx))
            } else {
                row.child(b(Action::EditFilter(i), "修改", !s.online, cx))
                    .child(b(
                        Action::Remove(i),
                        if r.granted.is_some() {
                            "退订"
                        } else {
                            "移除"
                        },
                        false,
                        cx,
                    ))
            });
        }
        content = content
            .child(text(s.error, t.danger))
            .child(text(format!("在途消息 · {} · QoS 1", s.applied), t.ink));
        if let Some(id) = f.tools.ack_done {
            content = content.child(text(format!("#{id} 已收到 PUBACK"), t.ok));
        }
        if let Some(id) = f.tools.ack_pending {
            content = content.child(text(format!("#{id} 等待 PUBACK"), t.warn));
        }
        content = content
            .child(
                line()
                    .child(b(
                        Action::QueuePublish,
                        "模拟发布 status",
                        !s.online || f.tools.ack_pending.is_some(),
                        cx,
                    ))
                    .child(b(
                        Action::Acknowledge,
                        "模拟 PUBACK",
                        f.tools.ack_pending.is_none(),
                        cx,
                    )),
            )
            .child(text(
                "代理确认不代表应用已处理。QoS 0 不等待 PUBACK。",
                t.ink_muted,
            ))
            .child(b(Action::Dismiss, "返回收发", false, cx));
    } else if s.panel == Some(Panel::Config) {
        let (field, note) = match s.kind {
            "uart" => (
                "波特率 · 1–4000000",
                "1.5 停止位仅支持 5 数据位 · 硬件流控接管 RTS",
            ),
            "ble" if s.native_ble() => (
                "连接超时 · 1–120 秒",
                "GATT · 按服务与特征实例选择读写，重连后重新发现",
            ),
            "ble" => ("控制串口波特率", "AT 命令 · CRLF · 异步事件独立显示"),
            "tcp" => ("端口 · 1–65535", "分帧仅影响接收显示 · 不自动补发"),
            _ => (
                "发布主题 · 不允许通配符",
                "TLS 证书与主机名校验 · 身份凭据 ••••••",
            ),
        };
        content = content.child(b(
            Action::Advanced,
            if f.tools.advanced {
                "返回基础参数"
            } else {
                "高级参数"
            },
            false,
            cx,
        ));
        if f.tools.advanced {
            content = match s.kind {
                "ble" if s.native_ble() => content
                    .child(text(
                        format!(
                            "写入与通知 · MTU {} · 单次上限 {} B · PHY 由系统管理",
                            s.mtu(),
                            s.mtu() - 3
                        ),
                        t.accent,
                    ))
                    .child(
                        line()
                            .child(b(
                                Action::StageCommand,
                                if f.tools.command {
                                    "Write Command"
                                } else {
                                    "Write Request"
                                },
                                !matches!(s.route, 1 | 2),
                                cx,
                            ))
                            .child(b(
                                Action::StageIndicate,
                                if f.tools.indicate {
                                    "Indicate"
                                } else {
                                    "Notify"
                                },
                                false,
                                cx,
                            )),
                    ),
                "mqtt" => content
                    .child(text(
                        "身份与 TLS · 系统凭据引用 · 不记录密码或私钥",
                        t.accent,
                    ))
                    .child(text(
                        if s.staged.tls {
                            "证书链与主机名校验 · 系统信任库"
                        } else {
                            "明文模式不可携带身份凭据"
                        },
                        t.warn,
                    )),
                "tcp" => content
                    .child(text(
                        "超时与分帧 · LF 最大 4096 B · 原始块保留读取边界",
                        t.accent,
                    ))
                    .child(text("TCP 读取边界不是消息边界，断线不补发。", t.ink_muted)),
                _ => content.child(text(
                    "流控与分帧 · LF 最大 4096 B · 切换分帧清除半帧",
                    t.accent,
                )),
            };
        }
        content = content
            .child(text(
                format!(
                    "{}  /  {}  ·  {}",
                    tr(en, "参数"),
                    s.kind.to_uppercase(),
                    s.name()
                ),
                t.ink,
            ))
            .child(text(
                if targets(s.kind)[s.target].failure.is_some() {
                    "配置草稿 · 未建立连接"
                } else {
                    targets(s.kind)[s.target].detail
                },
                t.ink_muted,
            ))
            .child(text(
                match s.kind {
                    "tcp" => format!(
                        "{}:{} · 超时 {} s · {}",
                        s.profile.host,
                        s.profile.port,
                        s.profile.seconds,
                        s.profile.caption(OptionKey::Keepalive)
                    ),
                    "mqtt" => format!(
                        "{}:{} · {} · 心跳 {} s · {}",
                        s.profile.host,
                        s.profile.port,
                        s.profile.client,
                        s.profile.seconds,
                        s.profile.caption(OptionKey::Tls)
                    ),
                    _ => note.to_owned(),
                },
                t.ink_muted,
            ))
            .child(text(format!("{field}    当前：{}", s.applied), t.ink))
            .child(Input::new(&f.config).aria_label(field))
            .child(
                s.staged
                    .options(s.kind, s.target)
                    .iter()
                    .filter(|&&key| {
                        f.tools.advanced
                            || matches!(key, OptionKey::Bits | OptionKey::Parity | OptionKey::Stop)
                    })
                    .fold(line(), |bar, &op| {
                        bar.child(b(
                            Action::Change(op),
                            &s.staged.caption(op),
                            op == OptionKey::Rts && s.staged.flow == 1,
                            cx,
                        ))
                    }),
            )
            .child(text(s.error, t.danger))
            .child(
                line()
                    .child(b(
                        Action::Dismiss,
                        if s.discard { "确认放弃" } else { "取消" },
                        false,
                        cx,
                    ))
                    .child(
                        b(Action::Apply, "应用模拟参数", !s.online, cx)
                            .with_variant(ButtonVariant::Primary),
                    ),
            );
    } else {
        let r = &s.recording;
        content = content
            .child(text(
                format!(
                    "{}  /  {} · RX + TX",
                    if en { "Live recording" } else { "实时记录" },
                    s.name()
                ),
                t.ink,
            ))
            .child(text(
                tr(en, "仅模拟，不写磁盘。原始数据和文本可能包含敏感内容。").to_owned(),
                t.warn,
            ));
        for (i, sink) in r.sinks.iter().enumerate() {
            let format = if i == 0 {
                "原始（二进制） .bin + .idx"
            } else {
                "字符串（UTF-8） .txt"
            };
            content = content.child(
                line()
                    .child({
                        let id = s.id;
                        let epoch = s.epoch;
                        Checkbox::new(format!("rec-{id}-{i}"))
                            .label(tr(en, format))
                            .checked(sink.selected)
                            .disabled(r.locked())
                            .on_change(cx.listener(move |app, _, w, cx| {
                                app.devices_ui.action(id, epoch, Action::Choose(i), w, cx);
                                cx.notify();
                            }))
                    })
                    .child(text(
                        format!(
                            "{:.2} KiB · 段 {} · 确认 #{}",
                            sink.bytes as f64 / 1024.,
                            sink.segment,
                            sink.synced
                        ),
                        t.ink_muted,
                    )),
            );
            if let Some(err) = sink.failure {
                content = content.child(text(format!("{format}：{err}，存在缺口"), t.danger))
            }
        }
        content = content.child(text(
            tr(en, "目标目录 · 运行时锁定").to_owned(),
            t.ink_muted,
        ));
        if r.locked() {
            content = content.child(text(r.folder.clone(), t.ink))
        } else {
            content = content.child(Input::new(&f.folder).aria_label("目标目录"))
        }
        if !r.locked() {
            content = content.child(
                line()
                    .child(b(Action::Preflight, r.preflight_label(), false, cx))
                    .child(text(
                        if r.preflight > 0 {
                            "未创建任何输出"
                        } else {
                            "仅模拟预检"
                        },
                        t.ink_muted,
                    )),
            );
        }
        if r.phase == Phase::Live {
            content = content.child(
                line()
                    .child(b(
                        Action::Fault(Some(0)),
                        "BIN 故障",
                        !r.sinks[0].selected,
                        cx,
                    ))
                    .child(b(
                        Action::Fault(Some(1)),
                        "TXT 过载",
                        !r.sinks[1].selected,
                        cx,
                    ))
                    .child(b(Action::Fault(None), "磁盘满", false, cx))
                    .child(b(Action::SaveFail, "同步失败", false, cx)),
            )
        }
        if r.close_requested {
            content = content.child(text(
                "停止并完成收尾后，请再次关闭会话。取消不会停止记录。",
                t.warn,
            ))
        }
        content = content
            .child(text(
                r.summary(),
                if r.sync_fault { t.danger } else { t.ink },
            ))
            .child(text(s.error, t.danger))
            .child(
                line()
                    .child(b(
                        Action::Dismiss,
                        if r.close_requested {
                            "取消关闭"
                        } else {
                            "返回会话"
                        },
                        false,
                        cx,
                    ))
                    .child(
                        b(
                            Action::Record,
                            if r.sync_fault {
                                "重试同步"
                            } else if r.locked() {
                                "停止记录"
                            } else {
                                "开始记录"
                            },
                            r.phase == Phase::Draining
                                || (!r.locked()
                                    && (!s.online || !r.sinks.iter().any(|o| o.selected))),
                            cx,
                        )
                        .with_variant(ButtonVariant::Primary),
                    ),
            );
    }
    let modal = f.modal_focus.clone();
    div()
        .track_focus(&f.modal_focus)
        .tab_group()
        .capture_key_down(move |e, window, cx| {
            if e.keystroke.key == "tab" {
                cx.stop_propagation();
                for _ in 0..96 {
                    if e.keystroke.modifiers.shift {
                        window.focus_prev(cx)
                    } else {
                        window.focus_next(cx)
                    }
                    if modal.contains_focused(window, cx) {
                        return;
                    }
                }
                window.focus(&modal, cx)
            }
        })
        .w_full()
        .flex()
        .justify_center()
        .pt_3()
        .child(content)
        .into_any_element()
}

fn current_row(s: &Session, i: usize) -> Option<&super::device_mock::Line> {
    match &s.paused {
        Some(v) => v.get(i),
        None => s.lines.get(i),
    }
}
fn log_filter(s: &Session, query: &str) -> Option<Vec<usize>> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    let count = s.paused.as_ref().map_or(s.lines.len(), Vec::len);
    let compact = q.replace(' ', "");
    let bytes = if compact.len() >= 2
        && compact.len().is_multiple_of(2)
        && compact.bytes().all(|b| b.is_ascii_hexdigit())
    {
        (0..compact.len())
            .step_by(2)
            .filter_map(|i| u8::from_str_radix(&compact[i..i + 2], 16).ok())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    Some(
        (0..count)
            .filter(|&i| {
                current_row(s, i).is_some_and(|r| {
                    (q == "tx" && r.tx)
                        || (q == "rx" && !r.tx)
                        || r.route.to_ascii_lowercase().contains(&q)
                        || r.data
                            .windows(q.len())
                            .any(|chunk| chunk.eq_ignore_ascii_case(q.as_bytes()))
                        || (!bytes.is_empty()
                            && r.data.windows(bytes.len()).any(|chunk| chunk == bytes))
                })
            })
            .collect(),
    )
}
// Only a bounded preview is retained: no file picker, disk writes or clipboard.
fn export_sample(s: &Session, query: &str) -> (usize, String) {
    let rows = log_filter(s, query);
    let count = rows.as_ref().map_or_else(
        || s.paused.as_ref().map_or(s.lines.len(), Vec::len),
        Vec::len,
    );
    let sample = if count == 0 {
        String::new()
    } else {
        let index = rows.as_ref().map_or(0, |rows| rows[0]);
        current_row(s, index)
            .map(|row| {
                let hex = row
                    .data
                    .iter()
                    .take(12)
                    .map(|v| format!("{v:02X}"))
                    .collect::<String>();
                format!(
                    "seq,ms,dir,hex  ·  {},{},{},{}{}",
                    row.seq,
                    row.time,
                    if row.tx { "TX" } else { "RX" },
                    hex,
                    if row.data.len() > 12 { "…" } else { "" }
                )
            })
            .unwrap_or_default()
    };
    (count, sample)
}
/// Use the same session and epoch guard as toolbar actions.
fn send_selector(s: &Session, endings: bool, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    let (id, epoch) = (s.id, s.epoch);
    let (key, label, values, current) = if endings {
        (
            "ending",
            if en {
                "Send line ending"
            } else {
                "发送行尾"
            },
            vec![if en { "None" } else { "无" }, "LF", "CR", "CRLF"],
            s.eol,
        )
    } else {
        (
            "format",
            if en { "Send format" } else { "发送格式" },
            vec![if en { "Text" } else { "文本" }, "HEX"],
            usize::from(s.send_hex),
        )
    };
    let button = Button::new(format!("terminal-{id}-{key}")).small();
    if endings && s.send_hex {
        let hint = if en {
            "HEX sends exact bytes without a line ending"
        } else {
            "HEX 按字节发送，不追加行尾"
        };
        return button
            .disabled(true)
            .label(values[0])
            .accessibility_label(hint)
            .tooltip(hint)
            .into_any_element();
    }
    let view = cx.entity().downgrade();
    button
        .label(values[current])
        .child(Icon::new(IconId::Expand).size(px(14.)))
        .accessibility_label(format!("{label}: {}", values[current]))
        .tooltip(label)
        .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
            for (i, &name) in values.iter().enumerate() {
                let view = view.clone();
                menu = menu.item(PopupMenuItem::new(name).checked(current == i).on_click(
                    move |_, w, cx| {
                        let _ = view.update(cx, |app, cx| {
                            app.devices_ui.action(
                                id,
                                epoch,
                                if endings {
                                    Action::Eol(i)
                                } else {
                                    Action::Format(i == 1)
                                },
                                w,
                                cx,
                            );
                            cx.notify()
                        });
                    },
                ));
            }
            menu
        })
        .into_any_element()
}
fn log_text(s: &Session, query: &str, clock: impl Fn(u64) -> String) -> String {
    use std::fmt::Write;
    let matches = log_filter(s, query);
    let n = matches.as_ref().map_or_else(
        || s.paused.as_ref().map_or(s.lines.len(), Vec::len),
        Vec::len,
    );
    let mut out = String::new();
    for i in 0..n {
        let idx = matches.as_ref().map_or(i, |m| m[i]);
        let Some(row) = current_row(s, idx) else {
            continue;
        };
        if i != 0 {
            out.push('\n');
        }
        if s.stamp {
            out.push_str(&clock(row.time));
            out.push('\t');
        }
        out.push_str(if row.tx { "TX\t" } else { "RX\t" });
        if s.extras {
            let _ = write!(out, "#{}\t", row.seq);
        }
        if s.extras || matches!(s.kind, "ble" | "mqtt") {
            out.push_str(&row.route);
            out.push('\t');
        }
        if s.display_hex {
            for (j, b) in row.data.iter().enumerate() {
                if j != 0 {
                    out.push(' ');
                }
                let _ = write!(out, "{b:02X}");
            }
        } else {
            out.push_str(String::from_utf8_lossy(&row.data).trim_end_matches(['\r', '\n']));
        }
    }
    out
}
fn selection_button(s: &Session, selected: bool, en: bool, cx: &mut Cx<'_>) -> Button {
    let id = s.id;
    let label = match (selected, en) {
        (true, true) => "Exit selection",
        (true, false) => "退出选择",
        (false, true) => "Select text",
        _ => "文本选择",
    };
    Button::new(format!("select-log-{id}"))
        .small()
        .ghost()
        .label(label)
        .tooltip(if en {
            "Select across rows · Ctrl+A / Ctrl+C"
        } else {
            "跨行选择 · Ctrl+A 全选 · Ctrl+C 复制"
        })
        .on_click(cx.listener(move |app, _, window, cx| {
            let Some(s) = app.devices_ui.mock.sessions.get(&id) else {
                return;
            };
            let Some(f) = app.devices_ui.fields.get_mut(&id) else {
                return;
            };
            if f.selection.take().is_none() {
                let p = app.preferences.applied();
                let q = f.query.read(cx).value();
                let snapshot = log_text(s, if f.tools.finding { q.as_ref() } else { "" }, |time| {
                    stamp(time, p.utc, p.slash, p.twelve, p.millis)
                });
                let editor = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .rows(8)
                        .default_value(snapshot)
                });
                editor.update(cx, |state, cx| state.focus(window, cx));
                f.selection = Some(editor);
            }
            cx.notify();
        }))
}
fn terminal(s: &Session, f: &Fields, t: &Tokens, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    let b = |act, n: &str, off, cx: &mut Cx<'_>| action(s, act, tr(en, n), off, cx);
    let mut bar = line()
        .gap_1()
        .px_3()
        .py_2()
        .flex_shrink_0()
        .child(
            Icon::new(IconId::Terminal)
                .size(px(16.))
                .text_color(rgb(t.accent)),
        )
        .child(
            text(tr(en, "收发记录").to_owned(), t.ink).font_weight(gpui_kit::FontWeight::SEMIBOLD),
        )
        .child(div().flex_1())
        .child(selection_button(s, f.selection.is_some(), en, cx))
        .child(b(Action::Recorder, "记录", false, cx))
        .child(
            b(
                Action::Pause,
                if s.paused.is_some() {
                    "继续显示"
                } else {
                    "暂停显示"
                },
                f.selection.is_some(),
                cx,
            )
            .ghost(),
        )
        .child(b(Action::Clear, "清屏", f.selection.is_some(), cx).ghost())
        .child(
            b(
                Action::Find,
                match (en, f.tools.finding) {
                    (true, false) => "Find",
                    (true, true) => "Close find",
                    (false, true) => "收起查找",
                    _ => "查找",
                },
                f.selection.is_some(),
                cx,
            )
            .ghost(),
        )
        .child(
            b(
                Action::Preview,
                if en { "Export" } else { "导出" },
                f.selection.is_some(),
                cx,
            )
            .ghost(),
        )
        .child(
            b(
                Action::Extra,
                if s.extras {
                    "收起选项"
                } else {
                    "显示选项"
                },
                f.selection.is_some(),
                cx,
            )
            .ghost(),
        )
        .child(b(Action::Config, "参数", false, cx));
    bar = bar.child(b(
        Action::Connection,
        if s.online { "断开" } else { "重连" },
        s.disconnect_after_flush,
        cx,
    ));
    let card = || {
        col()
            .gap_0()
            .rounded_lg()
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.surface))
    };
    let mut page = card().flex_1().min_h(px(180.)).overflow_hidden().child(bar);
    let query = f.query.read(cx).value();
    let matches = if f.tools.finding && f.selection.is_none() {
        log_filter(s, query.as_ref())
    } else {
        None
    };
    let count = matches.as_ref().map_or_else(
        || s.paused.as_ref().map_or(s.lines.len(), Vec::len),
        Vec::len,
    );
    if f.tools.finding && f.selection.is_none() {
        page = page.child(
            line()
                .px_3()
                .pb_2()
                .flex_shrink_0()
                .child(
                    div().flex_1().child(
                        Input::new(&f.query)
                            .aria_label("查找收发记录")
                            .cleanable(true),
                    ),
                )
                .child(text(
                    if en {
                        format!("{count} results")
                    } else {
                        format!("{count} 条匹配")
                    },
                    t.ink_muted,
                )),
        );
    }
    if let Some((n, sample)) = &f.tools.snapshot {
        page = page.child(
            line()
                .px_3()
                .pb_2()
                .flex_shrink_0()
                .child(text(
                    if en {
                        format!("CSV preview · {n} rows · No file written")
                    } else {
                        format!("CSV 快照预览 · {n} 条 · 未写文件")
                    },
                    t.accent,
                ))
                .child(div().flex_1().text_xs().truncate().child(sample.clone()))
                .child(
                    b(
                        Action::ClosePreview,
                        if en { "Close" } else { "关闭" },
                        false,
                        cx,
                    )
                    .ghost(),
                ),
        );
    }
    if s.extras && f.selection.is_none() {
        page = page.child(
            line()
                .child(b(Action::Latest, "最新", false, cx).ghost())
                .child(b(
                    Action::Display,
                    if s.display_hex {
                        "显示 HEX"
                    } else {
                        "显示文本"
                    },
                    false,
                    cx,
                ))
                .child(b(
                    Action::Stamp,
                    if s.stamp {
                        "隐藏时间"
                    } else {
                        "显示时间"
                    },
                    false,
                    cx,
                ))
                .child(b(
                    Action::Wrap,
                    if s.wrap {
                        "换行：开"
                    } else {
                        "换行：关"
                    },
                    false,
                    cx,
                ))
                .child(b(
                    Action::Follow,
                    if s.scroll {
                        "跟随：开"
                    } else {
                        "跟随：关"
                    },
                    false,
                    cx,
                ))
                .child(b(
                    Action::Timeout,
                    if s.simulate_timeout {
                        "取消模拟超时"
                    } else {
                        "模拟发送超时"
                    },
                    !s.online,
                    cx,
                ))
                .child(b(Action::Lost, "模拟掉线", !s.online, cx)),
        );
    }
    if s.native_ble() || s.listener() {
        let mut routes = line().child(text(s.route_label(), t.ink)).child(b(
            Action::Route,
            if s.listener() {
                "接入 / 切换对端"
            } else if s.route == 0 {
                "发现 GATT 服务"
            } else {
                "切换写入特征"
            },
            !s.online,
            cx,
        ));
        if s.native_ble() {
            let unready = s.route == 0 || !s.online;
            routes = routes
                .child(b(Action::Gatt, "GATT", !s.online, cx))
                .child(b(Action::Read, "读 2A19", unready, cx))
                .child(b(
                    Action::WriteMode,
                    if s.command { "Command" } else { "Request" },
                    unready || s.route == 3,
                    cx,
                ))
                .child(b(
                    Action::Notify,
                    if s.notify {
                        "取消订阅"
                    } else {
                        "订阅通知"
                    },
                    unready,
                    cx,
                ))
                .child(b(
                    Action::Indicate,
                    if s.indicate { "Indicate" } else { "Notify" },
                    unready,
                    cx,
                ))
                .child(text(format!("MTU {} · PHY 未知", s.mtu()), t.ink_muted));
        } else {
            routes = routes.child(b(
                Action::PeerGone,
                "对端关闭",
                s.route == 0 || !s.online,
                cx,
            ))
        }
        page = page.child(routes);
    } else if s.kind == "mqtt" {
        page = page.child(
            line()
                .child(text("过滤器", t.ink_muted))
                .child(
                    div().w(px(190.)).children(
                        s.panel
                            .is_none()
                            .then(|| Input::new(&f.filter).aria_label("订阅过滤器")),
                    ),
                )
                .child(b(Action::Subscriptions, "订阅与确认", !s.online, cx))
                .child(b(Action::Subscribe, "订阅", !s.online, cx))
                .child(b(Action::Denied, "拒绝示例", !s.online, cx))
                .child(b(Action::Qos, &format!("QoS {}", s.qos), false, cx))
                .child(b(
                    Action::Retain,
                    if s.retain {
                        "保留：开"
                    } else {
                        "保留：关"
                    },
                    false,
                    cx,
                ))
                .child(text(format!("发布：{}", s.applied), t.ink)),
        );
        let mut results = line();
        for (i, r) in s.subscriptions.iter().enumerate() {
            let filter = &r.filter;
            let state = r.status();
            results = results.child(b(
                Action::Remove(i),
                &format!(
                    "{} · SUBACK {} ×",
                    filter.chars().take(20).collect::<String>(),
                    state
                ),
                false,
                cx,
            ));
        }
        if !s.subscriptions.is_empty() {
            page = page.child(results)
        }
    }

    let id = s.id;
    let colors = *t;
    let epoch = s.epoch;
    let keyboard = cx.listener(move |app, e: &KeyDownEvent, window, cx| {
        let key = e.keystroke.key.as_str();
        if e.is_held && key == "enter" {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        if !matches!(key, "up" | "down") || e.keystroke.modifiers != Default::default() || e.is_held
        {
            return;
        }
        let ui = &mut app.devices_ui;
        let Some(fields) = ui.fields.get(&id) else {
            return;
        };
        let draft = fields.draft.read(cx);
        if draft.is_composing()
            || !draft.selected_range().is_empty()
            || !draft.has_selection_focus(window, cx)
        {
            return;
        }
        let line = draft.cursor_position().line as usize;
        let Some(s) = ui.mock.sessions.get(&id) else {
            return;
        };
        if !history_boundary(key, line, &draft.value())
            || s.history.is_empty()
            || (key == "down" && s.history_idx.is_none())
        {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        ui.action(
            id,
            epoch,
            if key == "up" {
                Action::History
            } else {
                Action::Forward
            },
            window,
            cx,
        );
        cx.notify();
    });

    if let Some(editor) = &f.selection {
        page = page
            .child(
                text(
                    if en {
                        "Frozen selection · Ctrl+A / Ctrl+C · I/O and recording continue"
                    } else {
                        "当前选区快照已锁定 · Ctrl+A 全选 / Ctrl+C 复制 · 不影响收发和记录"
                    },
                    t.ink_muted,
                )
                .px_3(),
            )
            .child(
                div().flex_1().min_h_0().w_full().child(
                    Textarea::new(editor)
                        .readonly(true)
                        .aria_label("收发日志只读快照")
                        .h(gpui_kit::relative(1.0)),
                ),
            );
    } else {
        let time_width = px(132.);
        let dir_width = px(68.);
        let mut header = line()
            .h(px(30.))
            .flex_shrink_0()
            .px_3()
            .bg(rgb(t.background));
        if s.stamp {
            header =
                header.child(text(if en { "Time" } else { "时间" }, t.ink_muted).w(time_width));
        }
        page = page.child(
            header
                .child(text(if en { "Direction" } else { "方向" }, t.ink_muted).w(dir_width))
                .child(text(if en { "Data" } else { "数据" }, t.ink_muted)),
        );
        let log = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(rgb(t.surface))
            .rounded_md();
        let log = if count == 0 {
            log.p_3().child(text(
                if matches.is_some() {
                    if en { "No matches" } else { "无匹配记录" }
                } else {
                    tr(en, "等待模拟数据")
                }
                .to_owned(),
                t.ink_muted,
            ))
        } else {
            log.child(
                uniform_list(
                    format!("session-lines-{id}"),
                    count,
                    cx.processor(move |app, range: std::ops::Range<usize>, _, _| {
                        let Some(session) = app.devices_ui.mock.sessions.get(&id) else {
                            return Vec::new();
                        };
                        range
                            .filter_map(|i| {
                                let index = match &matches {
                                    Some(rows) => *rows.get(i)?,
                                    None => i,
                                };
                                let row = current_row(session, index)?;
                                let s = session;
                                let t = &colors;
                                let rendered: String = if s.display_hex {
                                    row.data
                                        .iter()
                                        .take(if s.wrap { 64 } else { 32 })
                                        .map(|n| format!("{n:02X}"))
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                } else {
                                    String::from_utf8_lossy(&row.data)
                                        .replace('\r', "␍")
                                        .replace('\n', "␊")
                                        .chars()
                                        .take(if s.wrap { 152 } else { 76 })
                                        .collect()
                                };
                                let rendered = if !s.extras && matches!(s.kind, "ble" | "mqtt") {
                                    format!("{}   {rendered}", row.route)
                                } else {
                                    rendered
                                };
                                let prefix = if s.stamp {
                                    {
                                        let p = app.preferences.applied();
                                        let full =
                                            stamp(row.time, p.utc, p.slash, p.twelve, p.millis);
                                        full.split_once(' ')
                                            .and_then(|(_, time)| time.rsplit_once(' '))
                                            .map(|(clock, _)| clock.to_string())
                                            .unwrap_or(full)
                                    }
                                } else {
                                    String::new()
                                };
                                let tag = if row.tx { "↑ TX" } else { "↓ RX" };
                                let color = if row.tx { t.accent } else { t.ok };
                                Some(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .px_3()
                                        .gap_2()
                                        .h(px(if s.wrap {
                                            (s.font as f32) * 2.7 + 6.
                                        } else {
                                            (s.font as f32) * 1.6 + 6.
                                        }))
                                        .overflow_hidden()
                                        .bg(rgb(if i % 2 == 0 {
                                            t.surface_hover
                                        } else {
                                            t.surface
                                        }))
                                        .children(s.stamp.then(|| {
                                            div()
                                                .text_xs()
                                                .text_color(rgb(t.ink_muted))
                                                .w(time_width)
                                                .flex_shrink_0()
                                                .child(prefix)
                                        }))
                                        .child(text(tag, color).w(dir_width).flex_shrink_0())
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(s.font as f32))
                                                .text_color(rgb(color))
                                                .child(rendered),
                                        )
                                        .children(s.extras.then(|| {
                                            div()
                                                .max_w(px(170.))
                                                .truncate()
                                                .text_xs()
                                                .text_color(rgb(t.ink_muted))
                                                .child(format!("#{}  {}", row.seq, row.route))
                                        })),
                                )
                            })
                            .collect()
                    }),
                )
                .track_scroll(&f.scroll)
                .size_full(),
            )
        };
        page = page.child(log);
    }
    if s.dropped > 0 {
        page = page.child(text(format!("较早记录已淘汰 {} 行", s.dropped), t.warn))
    }
    if !s.online {
        page = page.child(text(
            tr(en, "已断开 · 保留日志与发送草稿，重连不自动补发。").to_owned(),
            t.danger,
        ))
    }
    if !s.receipt.is_empty() {
        page = page.child(text(
            s.receipt,
            if s.receipt.contains("超时") {
                t.warn
            } else {
                t.ink_muted
            },
        ))
    }
    if !s.error.is_empty() {
        page = page.child(text(s.error, t.danger))
    }
    let mut container = div()
        .id("session-workspace")
        .size_full()
        .p_2()
        .flex()
        .flex_col()
        .gap_2()
        .overflow_y_scroll()
        .child(page);
    if f.tools.history {
        let mut menu = card().p_2().flex_shrink_0().gap_1().child(text(
            if en { "Send history" } else { "发送历史" },
            t.ink_muted,
        ));
        for (i, value) in s.history.iter().enumerate().rev().take(5) {
            menu = menu.child(
                line()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .child(value.chars().take(100).collect::<String>()),
                    )
                    .child(
                        b(
                            Action::Recall(i),
                            if en { "Recall" } else { "回填" },
                            false,
                            cx,
                        )
                        .ghost(),
                    ),
            );
        }
        container = container.child(menu);
    }
    let terminal = container
        .child(
            line()
                .flex_shrink_0()
                .p_2()
                .bg(rgb(t.surface))
                .border_1()
                .border_color(rgb(t.line))
                .rounded_lg()
                .child(send_selector(s, false, en, cx))
                .child(send_selector(s, true, en, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(126.))
                        .capture_key_down(keyboard)
                        .child(
                            Textarea::new(&f.draft)
                                .h(px(if s.expanded { 96. } else { 34. }))
                                .aria_label("发送草稿"),
                        ),
                )
                .child(b(
                    Action::Expand,
                    if s.expanded { "收起" } else { "多行" },
                    false,
                    cx,
                ))
                .child(b(
                    Action::HistoryList,
                    if en { "Send history" } else { "发送历史" },
                    s.history.is_empty(),
                    cx,
                ))
                .children(s.history_idx.map(|_| b(Action::Forward, "下条", false, cx)))
                .child(
                    b(
                        Action::Send,
                        if s.kind == "mqtt" {
                            "模拟发布"
                        } else {
                            "模拟发送"
                        },
                        !s.can_send(),
                        cx,
                    )
                    .with_variant(ButtonVariant::Primary),
                ),
        )
        .into_any_element();
    let mut root = div().relative().size_full().child(terminal);
    if s.panel.is_some() {
        root = root.child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui_kit::rgba(0x13243b66))
                .child(
                    div()
                        .id("device-panel")
                        .size_full()
                        .overflow_y_scroll()
                        .p_3()
                        .child(div().flex().justify_center().child(panel(s, f, t, en, cx))),
                ),
        );
    }
    root.into_any_element()
}

pub fn render_workspace(
    ui: &DeviceWorkspace,
    kind: &str,
    theme: ThemeMode,
    language: Language,
    cx: &mut Cx<'_>,
) -> AnyElement {
    render_workspace_with_tokens(
        ui,
        kind,
        Tokens::for_theme(theme),
        language,
        &crate::pages::settings::Preferences::default(),
        cx,
    )
}
pub fn render_workspace_with_tokens(
    ui: &DeviceWorkspace,
    kind: &str,
    t: Tokens,
    language: Language,
    preferences: &crate::pages::settings::Preferences,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let k = match kind {
        "uart" => "uart",
        "ble" => "ble",
        "tcp" => "tcp",
        "mqtt" => "mqtt",
        _ => return text("未知介质", t.danger).into_any_element(),
    };
    if let Some(id) = ui.active_tab(k)
        && let (Some(s), Some(fields)) = (ui.mock.sessions.get(&id), ui.fields.get(&id))
    {
        return terminal(s, fields, &t, language == Language::English, cx);
    }
    landing(ui, preferences, k, &t, language == Language::English, cx)
}

fn history_boundary(key: &str, line: usize, text: &str) -> bool {
    match key {
        "up" => line == 0,
        "down" => line == text.bytes().filter(|&b| b == b'\n').count(),
        _ => false,
    }
}
fn follow(f: &Fields) {
    let pinned = {
        let state = f.scroll.0.borrow();
        let h = &state.base_handle;
        h.max_offset().y + h.offset().y <= px(2.)
    };
    if pinned {
        f.scroll.scroll_to_bottom()
    }
}

#[cfg(test)]
mod defaults_tests {
    use super::*;

    #[test]
    fn find_and_preview_follow_the_frozen_session_without_writing() {
        let mut s = Session::new(1, "uart", 0);
        s.lines.clear();
        s.ingest(s.epoch, false, b"TeMp".to_vec(), 12, "flow".into());
        s.ingest(s.epoch, true, vec![0xff, 0x41], 14, "test".into());
        assert_eq!(log_filter(&s, "temp"), Some(vec![0]));
        assert_eq!(log_filter(&s, "FF 41"), Some(vec![1]));
        assert_eq!(log_filter(&s, "tx"), Some(vec![1]));
        assert_eq!(log_filter(&s, " "), None);
        let old = export_sample(&s, "rx");
        assert!(old.1.contains("54654D70"));
        s.paused = Some(s.lines.iter().cloned().collect());
        s.lines.clear();
        assert_eq!(export_sample(&s, "rx"), old);
        assert_eq!(export_sample(&s, "none"), (0, String::new()));
        s.paused = None;
        assert_eq!(export_sample(&s, "rx").0, 0);
    }
    #[test]
    fn snapshot_selection_spans_rows_and_keeps_full_payload() {
        let mut s = Session::new(1, "uart", 0);
        s.stamp = false;
        s.ingest(1, false, b"first\r\n".to_vec(), 0, "stream".into());
        s.ingest(1, true, b"second".to_vec(), 1, "stream".into());
        let frozen = log_text(&s, "", |_| String::new());
        let mut copy_sink = String::new();
        copy_sink.push_str(&frozen[4..14]);
        assert_eq!(copy_sink, "irst\nTX\tse");
        s.clear();
        assert_eq!(frozen, "RX\tfirst\nTX\tsecond");
        s.display_hex = true;
        s.ingest(1, false, vec![0xab; 256], 2, "stream".into());
        assert_eq!(
            log_text(&s, "rx", |_| String::new()).matches("AB").count(),
            256
        );
    }
    #[test]
    fn only_boundary_arrows_recall_history() {
        let body = "α\nβ\nγ";
        assert!(history_boundary("up", 0, body));
        assert!(!history_boundary("down", 0, body));
        assert!(!history_boundary("up", 1, body));
        assert!(!history_boundary("down", 1, body));
        assert!(history_boundary("down", 2, body));
        assert!(history_boundary("down", 1, "trailing\n"));
    }
    #[test]
    fn recent_link_only_prefills_a_valid_target() {
        let mut ui = DeviceWorkspace::default();
        assert!(ui.prefill("uart", "com7"));
        assert_eq!(ui.mock.land["uart"].selected, 1);
        assert!(!ui.prefill("uart", "missing"));
        assert!(ui.tabs("uart").is_empty());
        assert!(!ui.is_modal("uart"));
        assert!(ui.requests.is_empty());
    }
    #[test]
    fn new_mock_session_copies_recording_and_display_defaults_without_touching_other_sessions() {
        let existing = Session::new(1, "uart", 0);
        let mut next = Session::new(2, "uart", 1);
        MockDefaults {
            profile: None,
            scroll: true,
            wrap: true,
            font: 14,
            lines: 2000,
            mib: 64,
            folder: r"E:\Janus\Fixtures".into(),
            raw: false,
            text: true,
            stamp: false,
            hex: true,
            eol: 3,
        }
        .apply(&mut next);
        assert!(existing.recording.sinks[0].selected);
        assert!(!existing.recording.sinks[1].selected);
        assert!(existing.stamp && !existing.display_hex);
        assert_eq!(next.recording.folder, r"E:\Janus\Fixtures");
        assert!(!next.recording.sinks[0].selected && next.recording.sinks[1].selected);
        assert!(!next.stamp && next.display_hex);
        assert_eq!(next.eol, 3);
    }
}
