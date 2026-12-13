//! Native transport workspace. Every callback captures its own session identity.
use super::device_mock::{Mock, Panel, Session, matches_query, should_send, targets};
use super::recording::Phase;
use crate::{JanusApp, ui::Tokens};
use gpui_kit::{
    AnyElement, AppContext, Context, Div, Entity, IntoElement, ParentElement, Styled,
    UniformListScrollHandle, Window,
    base::input::{InputEvent, InputState, TextareaState},
    component::{
        Disableable,
        button::{Button, ButtonVariant, ButtonVariants},
        input::{Input, Textarea},
        label::Label,
    },
    div, px, rgb, uniform_list,
};
use janus_services::{Language, ThemeMode};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

struct Fields {
    draft: Entity<TextareaState>,
    scroll: UniformListScrollHandle,
    config: Entity<InputState>,
    folder: Entity<InputState>,
}
struct MockDefaults {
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
    }
}
#[derive(Default)]
pub struct DeviceWorkspace {
    mock: Mock,
    searches: BTreeMap<&'static str, Entity<InputState>>,
    fields: BTreeMap<u64, Fields>,
    requests: BTreeMap<&'static str, (u64, Instant, MockDefaults)>,
    last: Option<Instant>,
}
impl DeviceWorkspace {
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
        {
            if s.panel.is_none() {
                s.panel = Some(Panel::Recorder)
            }
        }
    }
    pub fn status(&self, kind: &str) -> String {
        let Some(s) = self
            .active_tab(kind)
            .and_then(|id| self.mock.sessions.get(&id))
        else {
            return "Mock · 离线演示 · 未访问设备或网络".into();
        };
        format!(
            "Mock  ·  {}    RX {} B    TX {} B    {}",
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
            for s in self.mock.sessions.values_mut() {
                let before = (s.seq, s.recording.phase);
                s.tick(self.mock.time);
                if s.seq != before.0 && s.paused.is_none() {
                    if let Some(f) = self.fields.get(&s.id) {
                        follow(f)
                    }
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
        let Some(id) = self.mock.begin(k) else { return };
        let mut fixture = Session::new(id, k, self.mock.land[k].selected);
        defaults.apply(&mut fixture);
        let draft = cx.new(|cx| {
            TextareaState::new(w, cx)
                .rows(1)
                .submit_on_enter(true)
                .placeholder("输入发送内容")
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
                {
                    if let Some(s) = ui.mock.sessions.get(&id).filter(|s| {
                        s.panel.is_none()
                            && should_send(
                                s.expanded,
                                *secondary,
                                *shift,
                                input.read(cx).is_composing(),
                            )
                    }) {
                        ui.action(id, s.epoch, Action::Send, window, cx);
                        cx.notify()
                    }
                }
            },
        )
        .detach();
        self.fields.insert(
            id,
            Fields {
                draft,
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
        let Some(f) = self.fields.get(&id) else {
            return;
        };
        if epoch != s.epoch {
            return;
        }
        if s.panel.is_some()
            && !matches!(
                act,
                Action::Dismiss
                    | Action::Apply
                    | Action::Choose(_)
                    | Action::Record
                    | Action::Fault(_)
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
            Action::Expand => {
                s.expanded = !s.expanded;
                f.draft
                    .update(cx, |input, cx| input.set_submit_on_enter(!s.expanded, cx));
            }
            Action::Latest => f.scroll.scroll_to_bottom(),
            Action::Format => s.send_hex = !s.send_hex,
            Action::Eol => s.eol = (s.eol + 1) % 4,
            Action::Send => {
                let text = f.draft.read(cx).value().to_string();
                match s.send(epoch, &text, self.mock.time) {
                    Ok(()) => {
                        f.draft
                            .update(cx, |input, cx| input.set_value(String::new(), w, cx));
                        if s.paused.is_none() {
                            follow(f)
                        }
                    }
                    Err(e) => s.error = e,
                }
            }
            Action::History => {
                if let Some(entry) = s.history.back() {
                    f.draft
                        .update(cx, |input, cx| input.set_value(entry.clone(), w, cx));
                }
            }
            Action::Route => {
                s.route = s.route % 2 + 1;
                s.error = ""
            }
            Action::Notify => s.notify = !s.notify,
            Action::Qos => s.qos = (s.qos + 1) % 3,
            Action::Retain => s.retain = !s.retain,
            Action::Lost => s.lost(),
            Action::Connection => {
                if s.online {
                    s.disconnect()
                } else {
                    s.reconnect()
                }
            }
            Action::Config => {
                s.panel = Some(Panel::Config);
                s.config_epoch = s.epoch;
                s.discard = false;
                s.error = "";
                set(&f.config, s.applied.clone(), w, cx)
            }
            Action::Dismiss => {
                if s.panel == Some(Panel::Config)
                    && !s.discard
                    && f.config.read(cx).value().to_string() != s.applied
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
                if let Err(e) = s.apply(&f.config.read(cx).value().to_string()) {
                    s.error = e
                }
            }
            Action::Recorder => {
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
    Expand,
    Latest,
    Format,
    Eol,
    Send,
    History,
    Route,
    Notify,
    Qos,
    Retain,
    Lost,
    Connection,
    Config,
    Dismiss,
    Apply,
    Recorder,
    Choose(usize),
    Record,
    Fault(Option<usize>),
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
        .child(Label::new(v.into()))
}
fn pick(k: &'static str, n: usize, label: &str, disabled: bool, cx: &mut Cx<'_>) -> Button {
    Button::new(format!("discover-{k}-{n}"))
        .label(label.to_owned())
        .disabled(disabled)
        .on_click(cx.listener(move |app, _, window, cx| {
            let prefs = app.preferences.applied();
            let defaults = MockDefaults {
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
                        ui.fields.remove(&id);
                        land.message = "已取消"
                    }
                }
                102 => {
                    land.scan = !land.scan;
                    land.empty = false;
                    land.message = if k == "uart" { "已刷新" } else { "" };
                }
                103 => {
                    if let Some(e) = ui.searches.remove(k) {
                        land.query.clear();
                        drop(e)
                    } else {
                        let e = cx.new(|cx| {
                            InputState::new(window, cx).placeholder("搜索名称、端口或地址")
                        });
                        cx.subscribe(&e, move |app, entity, event: &InputEvent, cx| {
                            if !matches!(event, InputEvent::Change) {
                                return;
                            }
                            let l = app.devices_ui.mock.land.entry(k.into()).or_default();
                            l.query = entity.read(cx).value().to_string();
                            if !matches_query(&targets(k)[l.selected], &l.query) {
                                if let Some(i) =
                                    targets(k).iter().position(|t| matches_query(t, &l.query))
                                {
                                    l.selected = i
                                }
                            }
                            cx.notify()
                        })
                        .detach();
                        ui.searches.insert(k, e);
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
fn landing(ui: &DeviceWorkspace, k: &'static str, t: &Tokens, cx: &mut Cx<'_>) -> AnyElement {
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
    let mut bar = line().child(text(title, t.ink));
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
    bar = bar
        .child(pick(
            k,
            103,
            if ui.searches.contains_key(k) {
                "关闭搜索"
            } else {
                "搜索"
            },
            busy,
            cx,
        ))
        .child(pick(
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
    let mut page = col().child(bar);
    if let Some(e) = ui.searches.get(k) {
        page = page.child(
            Input::new(e)
                .aria_label("搜索名称、端口或地址")
                .cleanable(true),
        )
    }
    if l.empty || (!busy && !targets(k).iter().any(|t| matches_query(t, &l.query))) {
        return page
            .child(text("未发现匹配目标，请刷新或重置筛选。", t.ink_muted))
            .into_any_element();
    }
    for (i, target) in targets(k).iter().enumerate() {
        if !matches_query(target, &l.query) {
            continue;
        }
        page = page.child(
            line()
                .p_3()
                .rounded_md()
                .bg(rgb(if l.selected == i {
                    t.accent_soft
                } else {
                    t.surface
                }))
                .child(pick(k, i, target.name, busy, cx))
                .child(text(target.detail, t.ink))
                .child(div().flex_1())
                .child(text(if l.selected == i { "已选中" } else { "" }, t.accent)),
        )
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
            false,
            cx,
        )
        .with_variant(ButtonVariant::Primary)
    };
    page.child(
        line()
            .child(action)
            .child(text(msg, if busy { t.ink_muted } else { t.danger })),
    )
    .into_any_element()
}
fn action(s: &Session, a: Action, label: &str, disabled: bool, cx: &mut Cx<'_>) -> Button {
    let (id, epoch) = (s.id, s.epoch);
    Button::new(format!("terminal-{id}-{a:?}"))
        .label(label.to_owned())
        .disabled(disabled)
        .on_click(cx.listener(move |app, _, w, cx| {
            app.devices_ui.action(id, epoch, a, w, cx);
            cx.notify()
        }))
}
fn panel(s: &Session, f: &Fields, t: &Tokens, cx: &mut Cx<'_>) -> AnyElement {
    let mut content = col()
        .p_4()
        .bg(rgb(t.surface))
        .border_1()
        .border_color(rgb(t.line))
        .rounded_lg()
        .max_w(px(610.));
    let b = |act, n: &str, off, cx: &mut Cx<'_>| action(s, act, n, off, cx);
    if s.panel == Some(Panel::Config) {
        let (field, note) = match s.kind {
            "uart" => (
                "波特率 · 1–4000000",
                if s.target == 1 {
                    "数据位 8 · 偶校验 · 1 停止位 · 无流控"
                } else {
                    "数据位 8 · 无校验 · 1 停止位 · 无流控"
                },
            ),
            "ble" if s.native_ble() => (
                "连接超时 · 1–120 秒",
                "GATT · 读取 2A19 · 通知 FFF1 · 写入 FFF2 / FFF3",
            ),
            "ble" => ("控制串口波特率", "AT 命令 · CRLF · 异步事件独立显示"),
            "tcp" => ("端口 · 1–65535", "连接超时 5 s · 按行分帧 · 不自动补发"),
            _ => (
                "发布主题 · 不允许通配符",
                "TLS 证书与主机名校验 · 身份凭据 ••••••",
            ),
        };
        content = content
            .child(text(
                format!("参数  /  {}  ·  {}", s.kind.to_uppercase(), s.name()),
                t.ink,
            ))
            .child(text(targets(s.kind)[s.target].detail, t.ink_muted))
            .child(text(note, t.ink_muted))
            .child(text(format!("{field}    当前：{}", s.applied), t.ink))
            .child(Input::new(&f.config).aria_label(field))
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
            .child(text(format!("实时记录  /  {} · RX + TX", s.name()), t.ink))
            .child(text(
                "仅模拟，不写磁盘。原始数据和文本可能包含敏感内容。",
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
                    .child(b(
                        Action::Choose(i),
                        &format!("{}  {format}", if sink.selected { "[x]" } else { "[ ]" }),
                        r.locked(),
                        cx,
                    ))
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
        content = content.child(text("目标目录 · 运行时锁定", t.ink_muted));
        if r.locked() {
            content = content.child(text(r.folder.clone(), t.ink))
        } else {
            content = content.child(Input::new(&f.folder).aria_label("目标目录"))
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
    div()
        .w_full()
        .flex()
        .justify_center()
        .pt_3()
        .child(content)
        .into_any_element()
}

fn terminal(s: &Session, f: &Fields, t: &Tokens, cx: &mut Cx<'_>) -> AnyElement {
    if s.panel.is_some() {
        return panel(s, f, t, cx);
    }
    let b = |act, n: &str, off, cx: &mut Cx<'_>| action(s, act, n, off, cx);
    let mut bar = line()
        .child(text("收发记录", t.ink))
        .child(b(
            Action::Pause,
            if s.paused.is_some() {
                "继续显示"
            } else {
                "暂停显示"
            },
            false,
            cx,
        ))
        .child(b(Action::Clear, "清屏", false, cx))
        .child(b(Action::Latest, "最新", false, cx))
        .child(div().flex_1())
        .child(b(Action::Recorder, "记录", false, cx))
        .child(b(
            Action::Extra,
            if s.extras {
                "收起选项"
            } else {
                "显示选项"
            },
            false,
            cx,
        ))
        .child(b(Action::Config, "参数", false, cx));
    bar = bar.child(b(
        Action::Connection,
        if s.online { "断开" } else { "重连" },
        s.disconnect_after_flush,
        cx,
    ));
    let mut page = col().child(bar);
    if s.extras {
        page = page.child(
            line()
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
                    Action::Eol,
                    ["行尾：无", "行尾：LF", "行尾：CR", "行尾：CRLF"][s.eol],
                    s.send_hex,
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
            routes = routes.child(b(
                Action::Notify,
                if s.notify {
                    "取消通知"
                } else {
                    "订阅 Notify"
                },
                s.route == 0 || !s.online,
                cx,
            ))
        }
        page = page.child(routes);
    } else if s.kind == "mqtt" {
        let topic = if s.target == 1 {
            "qa/+/temp"
        } else {
            "lab/+/temp"
        };
        page = page.child(
            line()
                .child(b(
                    Action::Notify,
                    if s.notify { "取消订阅" } else { "订阅" },
                    !s.online,
                    cx,
                ))
                .child(text(
                    format!(
                        "{}  {}",
                        topic,
                        if s.notify {
                            "SUBACK · QoS 1"
                        } else {
                            "未订阅"
                        }
                    ),
                    t.ink_muted,
                ))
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
                .child(text(s.applied.clone(), t.ink)),
        );
    }
    let count = s.paused.as_ref().map_or(s.lines.len(), Vec::len);
    let id = s.id;
    let colors = *t;
    let log = div()
        .h(px(if s.expanded { 223. } else { 285. }))
        .w_full()
        .bg(rgb(t.surface))
        .rounded_md();
    let log = if count == 0 {
        log.p_3().child(text("等待模拟数据", t.ink_muted))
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
                            let row = match session.paused.as_ref() {
                                Some(v) => v.get(i),
                                None => session.lines.get(i),
                            }?;
                            let s = session;
                            let t = &colors;
                            let rendered = if s.display_hex {
                                row.data
                                    .iter()
                                    .take(32)
                                    .map(|n| format!("{n:02X}"))
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            } else {
                                String::from_utf8_lossy(&row.data)
                                    .replace('\r', "␍")
                                    .replace('\n', "␊")
                                    .chars()
                                    .take(76)
                                    .collect()
                            };
                            let prefix = if s.stamp {
                                format!(
                                    "{:02}:{:02}.{:03}",
                                    row.time / 60000,
                                    (row.time / 1000) % 60,
                                    row.time % 1000
                                )
                            } else {
                                String::new()
                            };
                            let tag = if row.tx { "TX · 模拟写入" } else { "RX" };
                            Some(
                                div()
                                    .flex()
                                    .items_center()
                                    .px_3()
                                    .gap_2()
                                    .h(px(31.))
                                    .overflow_hidden()
                                    .child(text(
                                        format!("{prefix}  #{:<4}  {tag}  {}", row.seq, row.route),
                                        if row.tx { t.accent } else { t.ok },
                                    ))
                                    .child(text(rendered, t.ink)),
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
    if s.dropped > 0 {
        page = page.child(text(format!("较早记录已淘汰 {} 行", s.dropped), t.warn))
    }
    if !s.online {
        page = page.child(text(
            "已断开 · 保留日志与发送草稿，重连不自动补发。",
            t.danger,
        ))
    }
    if !s.error.is_empty() {
        page = page.child(text(s.error, t.danger))
    }
    page.child(
        line()
            .p_2()
            .bg(rgb(t.surface))
            .rounded_md()
            .child(b(
                Action::Format,
                if s.send_hex { "HEX" } else { "文本" },
                false,
                cx,
            ))
            .child(
                div().flex_1().child(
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
            .child(b(Action::History, "上次", s.history.is_empty(), cx))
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
    .into_any_element()
}

pub fn render_workspace(
    ui: &DeviceWorkspace,
    kind: &str,
    theme: ThemeMode,
    _language: Language,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let t = Tokens::for_theme(theme);
    let k = match kind {
        "uart" => "uart",
        "ble" => "ble",
        "tcp" => "tcp",
        "mqtt" => "mqtt",
        _ => return text("未知介质", t.danger).into_any_element(),
    };
    if let Some(id) = ui.active_tab(k) {
        if let (Some(s), Some(fields)) = (ui.mock.sessions.get(&id), ui.fields.get(&id)) {
            return terminal(s, fields, &t, cx);
        }
    }
    landing(ui, k, &t, cx)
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
