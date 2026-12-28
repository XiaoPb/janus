//! Pinned tool catalog and independent, movable tool tabs.
use crate::ui::NeutralOutline as _;
mod automation;
mod baud;
const RESULT_TEXT: f32 = 15.;
mod catalog;
mod factory;
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub(crate) fn mcp_synthetic_factory() -> Option<janus_services::factory::Rehearsal> {
    factory::mcp_synthetic_factory()
}
mod jobs;
mod labels;
mod local;
mod measurements;
mod ota;
mod replay;
mod results;
mod simulation;
use super::PageContext;
use crate::ui::{
    design::{control, space},
    regular_button, regular_input,
};
use crate::{
    JanusApp,
    ui::{Tokens, card, kv_row},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    base::{
        Disableable,
        input::{InputEvent, InputState},
    },
    component::button::{Button, ButtonVariants},
    *,
};
use jobs::{JobApi, MockJobs, Segment};
use local::{Operation, Operation::*, Stopwatch, calculate};
use std::time::{Duration, Instant};
/// Publish a failure at the originating operation, never from a render pass.
fn operation_failure(
    app: &mut JanusApp,
    window: AnyWindowHandle,
    caption: (&'static str, &'static str),
    detail: impl Into<String>,
    incident: Option<janus_core::diagnostic::DiagnosticId>,
) {
    use crate::operation_notice::{Notice, NoticeKind, NoticeScope};
    let caption = if app.language == janus_services::Language::English {
        caption.1
    } else {
        caption.0
    };
    let mut notice =
        Notice::new(NoticeKind::Error, caption, detail).scope(NoticeScope::Window(window));
    if let Some(id) = incident {
        notice = notice.incident(id);
    }
    app.enqueue_notice(notice);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Tool {
    #[default]
    Catalog,
    DeviceCatalog,
    Hex,
    Crc,
    Rate,
    Timer,
    Codec,
    Record,
    Queue,
    Ota,
    Goodix,
    Factory,
    Loopback,
    Batch,
    Automation,
}
use Tool::*;
const CATALOG: [(Tool, &str, &str); 13] = [
    (Hex, "HEX 转换", "UTF-8 文本与十六进制互转"),
    (Crc, "CRC 校验", "CRC-16/MODBUS · 低字节先发"),
    (Rate, "波特率计算", "时钟、有效分频与目标偏差"),
    (Timer, "计时器", "单调时钟 · 暂停不计时"),
    (Codec, "文本编解码", "UTF-8 ↔ Base64 · HEX 与二进制预览"),
    (Record, "记录与回放", "会话记录入口 · 只读虚拟源"),
    (Queue, "任务队列", "模拟进度、日志与安全取消"),
    (Ota, "SMP / MCUmgr 升级", "SMP 固件包"),
    (Factory, "GH3220 离线产测", ""),
    (Loopback, "回环测试", "RTT 与丢包示例 · 未接入"),
    (Goodix, "Goodix 升级", "Goodix 双区固件"),
    (Batch, "批量命令", "有限循环预览 · 未接入"),
    (Automation, "自动化", ""),
];
impl Tool {
    fn modes(self) -> &'static [(Operation, &'static str, &'static str)] {
        match self {
            Hex => &[
                (HexToText, "HEX → 文本", "48 69"),
                (TextToHex, "文本 → HEX", "Hi"),
            ],
            Crc => &[
                (CrcAscii, "ASCII", "123456789"),
                (CrcHex, "HEX", "31 32 33 34 35 36 37 38 39"),
            ],
            Codec => &[
                (Base64, "文本 → Base64", "Hi"),
                (FromBase64, "Base64 → 文本", "SGk="),
            ],
            _ => &[],
        }
    }
}

#[derive(Default)]
pub struct Toolbox {
    active: Tool,
    mode: usize,
    open_tabs: Vec<Tool>,
    modes_by_tool: std::collections::HashMap<Tool, usize>,
    record_selecting: bool,
    inputs: std::collections::HashMap<(usize, usize), Entity<InputState>>,
    baud: Option<[Entity<InputState>; 4]>,
    clock: Stopwatch,
    tick: Option<Task<()>>,
    jobs: MockJobs,
    ota: ota::Pages,
    factory: factory::Workspace,
    automation: Option<automation::Workspace>,
    automation_boot_root: Option<std::path::PathBuf>,
    automation_drafts: std::collections::HashMap<Option<std::path::PathBuf>, automation::Workspace>,
    sim: simulation::Sim,
    segment: Option<Segment>,
    frame: Option<usize>,
    replay: replay::Workspace,
}
pub(crate) struct SearchTool {
    pub id: u64,
    pub names: [String; 2],
    pub alias: &'static str,
    pub icon: crate::components::app_icon::IconId,
}

/// Window-scoped selection; tool drafts stay in Toolbox across docking.
pub(crate) struct ToolCursor(Tool, usize);

impl Toolbox {
    #[cfg(windows)]
    pub(crate) fn busy_for_restart(&self, cx: &App) -> bool {
        self.record_selecting
            || self.replay.busy()
            || self.ota.busy(Ota)
            || self.ota.busy(Goodix)
            || self.factory.busy_for_restart()
            || self
                .automation
                .as_ref()
                .is_some_and(|ws| ws.busy_for_restart(cx))
            || self
                .automation_drafts
                .values()
                .any(|ws| ws.busy_for_restart(cx))
    }
    pub(crate) fn catalog_visible(&self, hardware: bool) -> bool {
        matches!(self.active, Catalog | DeviceCatalog)
            || (hardware
                && !matches!(
                    self.active,
                    Hex | Crc | Rate | Timer | Codec | Record | Ota | Goodix | Automation | Factory
                ))
    }

    fn searchable_catalog(hardware: bool) -> impl Iterator<Item = Tool> {
        let levels = [
            catalog::CatalogLevel::of(false, hardware),
            catalog::CatalogLevel::DemoJobs,
        ];
        levels
            .into_iter()
            .take(if hardware { 1 } else { 2 })
            .flat_map(|level| level.available().iter().copied())
            .filter_map(|i| CATALOG.get(i).map(|entry| entry.0))
    }

    pub(crate) fn search_catalog(hardware: bool) -> Vec<SearchTool> {
        Self::searchable_catalog(hardware)
            .filter_map(|tool| {
                let (_, title, _) = CATALOG.iter().find(|entry| entry.0 == tool)?;
                Some(SearchTool {
                    id: tool as u64,
                    names: [
                        labels::label(false, title).to_owned(),
                        labels::label(true, title).to_owned(),
                    ],
                    alias: catalog::stable_id(tool),
                    icon: catalog::glyph_id(tool),
                })
            })
            .collect()
    }

    pub(crate) fn open_search_tool(
        &mut self,
        id: u64,
        hardware: bool,
        window: &mut Window,
        cx: &mut Context<JanusApp>,
    ) {
        if let Some(tool) = Self::searchable_catalog(hardware).find(|tool| *tool as u64 == id) {
            self.open(tool, 0, window, cx);
        }
    }

    pub(crate) fn tabs(&self, en: bool) -> crate::state::navigation::Tabs {
        let items = self
            .open_tabs
            .iter()
            .filter_map(|&tool| {
                let name = CATALOG.iter().find(|entry| entry.0 == tool)?.1;
                Some((tool as u64, labels::label(en, name).to_owned()))
            })
            .collect();
        crate::state::navigation::Tabs::from_items(items, Some(self.active as u64))
    }

    pub(crate) fn tab_icon(&self, id: u64) -> crate::components::app_icon::IconId {
        self.open_tabs
            .iter()
            .copied()
            .find(|&tool| tool as u64 == id)
            .map_or(
                crate::components::app_icon::IconId::Tools,
                catalog::glyph_id,
            )
    }

    fn activate(&mut self, tool: Tool) {
        self.active = tool;
        self.mode = self.modes_by_tool.get(&tool).copied().unwrap_or(0);
    }

    fn remember_tab(&mut self, tool: Tool) {
        if !matches!(tool, Catalog | DeviceCatalog) && !self.open_tabs.contains(&tool) {
            self.open_tabs.push(tool);
        }
    }

    pub(crate) fn select_tab(&mut self, id: Option<u64>) {
        match id {
            None => self.activate(Catalog),
            Some(id) => {
                if let Some(tool) = self
                    .open_tabs
                    .iter()
                    .copied()
                    .find(|tool| *tool as u64 == id)
                {
                    self.activate(tool);
                }
            }
        }
    }

    pub(crate) fn close_tab(&mut self, id: u64) {
        let Some(index) = self.open_tabs.iter().position(|&tool| tool as u64 == id) else {
            return;
        };
        let closed = self.open_tabs.remove(index);
        if closed == Record {
            self.replay.close();
        }
        if closed == Factory {
            self.factory.close();
        }
        if self.active == closed {
            let next = self
                .open_tabs
                .get(index)
                .or_else(|| index.checked_sub(1).and_then(|i| self.open_tabs.get(i)))
                .copied();
            self.activate(next.unwrap_or(Catalog));
        }
    }

    pub(crate) fn scope_tab(&mut self, id: u64) -> ToolCursor {
        let saved = ToolCursor(self.active, self.mode);
        self.select_tab(Some(id));
        saved
    }

    pub(crate) fn restore_tab(&mut self, cursor: ToolCursor) {
        let ToolCursor(tool, mode) = cursor;
        self.active = tool;
        self.mode = self.modes_by_tool.get(&tool).copied().unwrap_or(mode);
    }

    pub(crate) fn automation_open(&self) -> bool {
        self.active == Automation
    }

    pub(crate) fn record_picker_open(&self) -> bool {
        self.active == Record && self.record_selecting
    }

    pub(crate) fn open_record_picker(&mut self, cx: &mut Context<JanusApp>) {
        self.record_selecting = true;
        self.remember_tab(Record);
        self.activate(Record);
        cx.notify();
    }

    pub(crate) fn tab_status(&self, en: bool, mock: bool) -> String {
        if matches!(self.active, Catalog | DeviceCatalog)
            || (!mock
                && !matches!(
                    self.active,
                    Hex | Crc | Rate | Timer | Codec | Record | Ota | Goodix | Automation | Factory
                ))
        {
            return if en {
                "Local tools".into()
            } else {
                "本地工具".into()
            };
        }
        if self.active == Factory {
            return self.factory.status(en);
        }
        let name = CATALOG
            .iter()
            .find(|v| v.0 == self.active)
            .map(|v| labels::label(en, v.1))
            .unwrap_or(if en { "Device tools" } else { "设备工具" });
        match self.active.modes().get(self.mode) {
            Some((_, mode, _)) => format!("{name} · {}", labels::label(en, mode)),
            None => name.to_owned(),
        }
    }
    fn select_sample(&mut self, segment: Segment) {
        if self.segment != Some(segment) {
            self.segment = Some(segment);
            self.frame = None;
        }
    }

    /// Navigate to a real tool; do not enqueue or simulate a successful job.
    pub fn stage_scene(
        &mut self,
        scene: &str,
        window: &mut Window,
        cx: &mut Context<JanusApp>,
    ) -> bool {
        let tool = match scene {
            "tools" => Catalog,
            "tools-device" => DeviceCatalog,
            "tools-hex" => Hex,
            "tools-crc" => Crc,
            "tools-baud" => Rate,
            "tools-timer" => Timer,
            "tools-codec" => Codec,
            "tools-record" => Record,
            "tools-queue" => Queue,
            "tools-ota" | "tools-ota-smp" => Ota,
            "tools-ota-goodix" => Goodix,
            "tools-factory" => Factory,
            "tools-loopback" => Loopback,
            "tools-batch" => Batch,
            _ => return false,
        };
        self.open(tool, 0, window, cx);
        true
    }
    pub(crate) fn smoke_select_tool(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<JanusApp>,
    ) -> bool {
        let Some(&(tool, _, _)) = CATALOG.get(index) else {
            return false;
        };
        self.open(tool, 0, window, cx);
        if tool == Factory {
            self.factory.use_bundled();
        }
        true
    }

    fn open(&mut self, tool: Tool, mode: usize, window: &mut Window, cx: &mut Context<JanusApp>) {
        self.remember_tab(tool);
        self.modes_by_tool.entry(tool).or_insert(mode);
        self.activate(tool);
        if tool == Record {
            self.replay.init(window, cx);
        }
        if tool == Goodix {
            self.ota.init_address(window, cx);
        }
        let mode = self.mode;
        if tool == Rate {
            self.baud.get_or_insert_with(|| baud::fields(window, cx));
        }
        if tool.modes().get(mode).is_some() {
            self.inputs.entry((tool as usize, mode)).or_insert_with(|| {
                let e = cx.new(|cx| InputState::new(window, cx));
                cx.subscribe_in(&e, window, |_, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify()
                    }
                })
                .detach();
                e
            });
        }
        cx.notify();
    }
    fn toggle(&mut self, cx: &mut Context<JanusApp>) {
        self.clock.toggle(Instant::now());
        self.tick = self.clock.running().then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    if this
                        .update(cx, |this, cx| {
                            if this.toolbox.open_tabs.contains(&Timer) {
                                cx.notify()
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        cx.notify();
    }
}
fn go(
    id: &'static str,
    i: usize,
    tool: Tool,
    label: &'static str,
    cx: &mut Context<JanusApp>,
) -> Button {
    regular_button(Button::new((id, i)))
        .label(label)
        .neutral_outline()
        .on_click(cx.listener(move |this, _, window, cx| this.toolbox.open(tool, 0, window, cx)))
}
#[inline(never)]
pub(crate) fn render_record_picker(
    app: &JanusApp,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let en = app.language == janus_services::Language::English;
    let word = |zh, en_text| if en { en_text } else { zh };
    let mut sessions = div().flex().flex_col().gap(px(space::SM));
    let mut count = 0;
    for route in crate::Route::ALL
        .into_iter()
        .filter(|route| route.is_device())
    {
        let tabs = if !app.is_mock() && route == crate::Route::Uart {
            app.live_configs
                .iter()
                .map(|(&id, choice)| (id, choice.port_name.clone()))
                .collect()
        } else {
            app.devices_ui.recordable_tabs(route.key(), app.language)
        };
        for (id, label) in tabs {
            count += 1;
            sessions = sessions.child(
                regular_button(Button::new(format!("record-session-{}-{id}", route.key())))
                    .label(format!("{} · {label}", route.title(app.language)))
                    .neutral_outline()
                    .on_click(JanusApp::window_listener(cx, move |this, _, _, cx| {
                        this.goto(route);
                        this.select_tab(Some(id));
                        if !this.devices_ui.open_record_target(route.key(), id)
                            && !this.is_mock()
                            && route == crate::Route::Uart
                        {
                            this.devices_ui.open_record_panel(route.key());
                        }
                        cx.notify();
                    })),
            );
        }
    }
    if count == 0 {
        let mut links = div().flex().flex_wrap().gap(px(space::SM));
        for route in crate::Route::ALL
            .into_iter()
            .filter(|route| route.is_device())
        {
            links = links.child(
                regular_button(Button::new(("record-connect", route as usize)))
                    .label(route.title(app.language))
                    .ghost()
                    .on_click(JanusApp::window_listener(cx, move |this, _, _, cx| {
                        this.goto(route);
                        cx.notify();
                    })),
            );
        }
        sessions = sessions.child(links);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(space::MD))
        .child(card(
            &t,
            Some(word("选择记录会话", "Choose a recording session").into()),
            sessions.into_any_element(),
        ))
        .into_any_element()
}
fn record_picker(en: bool, cx: &mut Context<JanusApp>) -> Div {
    div().flex().child(
        regular_button(Button::new("record-target"))
            .neutral_outline()
            .label(labels::label(en, "前往会话记录"))
            .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                app.open_record_panel(cx)
            })),
    )
}
#[inline(never)]
fn simulation_controls(en: bool, tb: &Toolbox, t: &Tokens, cx: &mut Context<JanusApp>) -> Div {
    let tr = |s| labels::label(en, s);
    let tool = tb.active;
    let mut panel = div().flex().flex_col().gap(px(space::SM)).child(note(
        t,
        tr("独立模拟 · 仅在此窗口推演，不发送命令或生成文件。"),
    ));
    if tool == Batch {
        panel = panel.child(super::choice::choice(
            "rounds",
            if en {
                "Simulated rounds"
            } else {
                "模拟轮数"
            },
            Some(tb.sim.rounds),
            (0..3).map(|i| (i, (i + 1).to_string())).collect(),
            |app, i| {
                app.toolbox.sim.rounds = i;
                app.toolbox.sim.status = None;
            },
            cx,
        ));
    }
    if let Some(msg) = tb.sim.status {
        panel = panel.child(note(t, tr(msg)));
    }
    panel.child(
        div()
            .flex()
            .gap(px(space::SM))
            .child(
                regular_button(Button::new("run-demo"))
                    .label(tr("创建模拟任务"))
                    .primary()
                    .disabled(!tb.sim.eligible(tool))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let tb = &mut app.toolbox;
                        match tb.sim.stage(tool, &mut tb.jobs) {
                            Ok(()) => {
                                tb.active = Queue;
                                tb.sim.status = None
                            }
                            Err(e) => tb.sim.status = Some(e),
                        }
                        cx.notify();
                    })),
            )
            .child(go("job-list", 0, Queue, tr("查看模拟队列"), cx)),
    )
}
#[inline(never)]
fn progress(en: bool, i: usize, cx: &mut Context<JanusApp>) -> Div {
    let tr = |s| labels::label(en, s);
    let mut row = div().flex().flex_wrap().gap(px(space::XS));
    for (action, label) in [tr("下一步"), tr("模拟故障"), tr("模拟断线")]
        .into_iter()
        .enumerate()
    {
        row = row.child(
            regular_button(Button::new(("job-action", i * 3 + action)))
                .label(label)
                .neutral_outline()
                .on_click(cx.listener(move |app, _, _, cx| {
                    let tb = &mut app.toolbox;
                    let result = if action == 0 {
                        tb.jobs.advance(i)
                    } else {
                        tb.jobs.interrupt(i, action == 1)
                    };
                    tb.sim.status = result.err();
                    cx.notify()
                })),
        );
    }
    row
}
fn note(t: &Tokens, msg: &'static str) -> Div {
    div().text_sm().text_color(rgb(t.ink_muted)).child(msg)
}
pub fn render(context: &PageContext<'_>, area: f32, cx: &mut Context<JanusApp>) -> AnyElement {
    let en = context.language == janus_services::Language::English;
    let tr = |s| labels::label(en, s);
    let appearance = context.preferences.applied();
    let t = &context
        .tokens
        .with_appearance(appearance.accent_rgb(), appearance.contrast);
    let tb = context.toolbox;
    let mut page = div().flex().flex_col().gap(px(space::MD));
    let hardware = context.service.mode() == janus_services::ServiceMode::Hardware;
    if tb.catalog_visible(hardware) {
        return catalog::directory(
            catalog::CatalogLevel::of(tb.active == DeviceCatalog, hardware),
            en,
            *t,
            area,
            context.service.settings().font_size(),
            &context.preferences.applied().toolbox_order,
            context.preferences.glass_style(crate::Route::Tools, *t),
            cx,
        );
    }
    let Some(&(_, title, _)) = CATALOG.iter().find(|entry| entry.0 == tb.active) else {
        return page.into_any_element();
    };
    page = page.child(div().text_xl().child(tr(title)));
    let mut body = div().flex().flex_col().gap(px(space::MD));
    match tb.active {
        Rate => {
            if let Some(fields) = &tb.baud {
                body = baud::view(fields, t, en, cx);
            }
        }
        Hex | Crc | Codec => {
            let modes = tb.active.modes();
            let tool = tb.active;
            let mut actions = div().flex().flex_wrap().gap(px(space::SM));
            for (i, &(_, label, _)) in modes.iter().enumerate() {
                let b = regular_button(Button::new(("conversion", i)))
                    .label(tr(label))
                    .on_click(JanusApp::window_listener(cx, move |this, _, window, cx| {
                        this.toolbox.modes_by_tool.insert(tool, i);
                        this.toolbox.open(tool, i, window, cx);
                    }));
                actions = actions.child(if i == tb.mode {
                    b.primary()
                } else {
                    b.neutral_outline()
                });
            }
            body = body.child(actions);
            if let Some(input) = tb.inputs.get(&(tool as usize, tb.mode)) {
                body = body.child(regular_input(input).aria_label(tr("本地工具输入")));
                let value = input.read(cx).value().to_string();
                if !value.is_empty() {
                    body = body.child(results::view(modes[tb.mode].0, &value, *t, en));
                }
            }
        }
        Timer => {
            let ms = tb.clock.elapsed(Instant::now()).as_millis();
            body = body
                .child(div().text_2xl().child(format!(
                    "{:02}:{:02}:{:02}.{:03}",
                    ms / 3600000,
                    ms / 60000 % 60,
                    ms / 1000 % 60,
                    ms % 1000
                )))
                .child(
                    regular_button(Button::new("clock-start"))
                        .label(if tb.clock.running() {
                            tr("暂停")
                        } else if ms == 0 {
                            tr("开始")
                        } else {
                            tr("继续")
                        })
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| this.toolbox.toggle(cx))),
                )
                .child(
                    regular_button(Button::new("clock-reset"))
                        .label(tr("归零"))
                        .neutral_outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toolbox.tick = None;
                            this.toolbox.clock = Stopwatch::default();
                            cx.notify()
                        })),
                );
        }
        Queue => {
            body = body.child(note(
                t,
                tr("模拟队列 · 写任务独占目标。仅安全点可取消，中断后不自动重发。"),
            ));
            if let Some(msg) = tb.sim.status {
                body = body.child(note(t, tr(msg)));
            }
            body = body.gap(px(space::XS));
            for (i, j) in tb.jobs.jobs().iter().enumerate().rev() {
                use jobs::Phase::*;
                let color = match j.state {
                    Running => t.accent,
                    Completed => t.ok,
                    Failed => t.danger,
                    Interrupted => t.warn,
                    Queued | Cancelled => t.ink_muted,
                };
                let mut heading = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(space::SM))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(j.target)))
                    .child(tr(j.name))
                    .child(div().flex_1())
                    .child(div().text_sm().text_color(rgb(color)).child(tr(j.status())));
                if matches!(j.state, Queued | Running) {
                    heading = heading.child(
                        regular_button(Button::new(("cancel-job", i)))
                            .label(tr("模拟取消"))
                            .neutral_outline()
                            .disabled(!j.cancellable())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toolbox.sim.status = this.toolbox.jobs.cancel(i).err();
                                cx.notify()
                            })),
                    );
                }
                // Show the latest real mock result, never a fabricated event history.
                let mut entry = div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(rgb(t.line))
                    .pt(px(space::XS))
                    .child(heading)
                    .child(note(t, tr(j.log)));
                if j.state == Running && j.step != jobs::Step::Idle {
                    entry = entry.child(progress(en, i, cx))
                }
                body = body.child(entry);
            }
            // Let the workspace own scrolling, including the final result at capacity.
            return page
                .flex_shrink_0()
                .pb(px(space::MD))
                .child(
                    card(t, None, body.flex_shrink_0().into_any_element())
                        .p(px(space::SM))
                        .flex_shrink_0(),
                )
                .into_any_element();
        }
        Record if hardware => {
            body = body
                .child(record_picker(en, cx))
                .child(replay::view(&tb.replay, t, en, cx));
        }
        Record => {
            body = body
                .child(record_picker(en, cx))
                .child(note(
                    t,
                    tr("只打开目标记录面板或选择目标，不自动启动录制。"),
                ))
                .child(div().text_lg().child(tr("离线回放 · 固定测试段")))
                .child(note(
                    t,
                    tr("虚拟源只读，不发送历史 TX；数值样本仍须经协议解码。真实文件校验未接入。"),
                ));
            let samples = [
                (Segment::VerifiedFixture, tr("原始 · 校验通过")),
                (Segment::TextOnly, tr("文本")),
                (Segment::Incomplete, tr("缺索引")),
                (Segment::OrphanIndex, tr("仅索引")),
                (Segment::Corrupt, tr("尾部损坏")),
                (Segment::UnknownVersion, tr("未知版本")),
            ]
            .into_iter()
            .map(|(seg, label)| (seg, label.to_owned()))
            .collect();
            body = body.child(super::choice::choice_with_placeholder(
                "fixture",
                tr("回放样本"),
                tr("选择样本"),
                tb.segment,
                samples,
                |app, seg| app.toolbox.select_sample(seg),
                cx,
            ));
            if let Some(seg) = tb.segment {
                match seg.replay() {
                    Err(err) => body = body.child(note(t, tr(err))),
                    Ok(source) => {
                        if source.partial() {
                            body = body.child(note(
                                t,
                                tr("第 3 条索引越界，仅保留前 2 条可信记录。原段未改动。"),
                            ));
                        }
                        if let Some(n) = tb.frame
                            && let Some(bytes) = source.frame(n)
                        {
                            body = body.child(kv_row(t, tr("帧"), bytes));
                        }
                        let next = tb.frame.map_or(0, |i| i + 1);
                        let done = source.frame(next).is_none();
                        body = body.child(
                            regular_button(Button::new("step"))
                                .label(if done {
                                    tr("重新查看")
                                } else if next == 0 {
                                    tr("只读回放")
                                } else {
                                    tr("下一帧")
                                })
                                .neutral_outline()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toolbox.frame = Some(if done { 0 } else { next });
                                    cx.notify()
                                })),
                        );
                    }
                }
            }
        }
        Factory => {
            return page
                .child(factory::view(&tb.factory, area, *t, en, cx))
                .when(factory::history_available(hardware), |page| {
                    page.child(factory::history_view(
                        &tb.factory,
                        context.service,
                        *t,
                        en,
                        context.preferences.applied().utc,
                        cx,
                    ))
                })
                .into_any_element();
        }
        Loopback => {
            body = measurements::loopback(t, en).child(simulation_controls(en, tb, t, cx));
        }
        Batch => {
            body = measurements::batch(t, en).child(simulation_controls(en, tb, t, cx));
        }
        Automation => return automation::view(context, area, *t, en, cx).into_any_element(),
        Ota | Goodix => {
            return page
                .child(ota::view(context, area, *t, cx))
                .into_any_element();
        }
        Catalog | DeviceCatalog => {}
    }
    page.min_w_0()
        .flex_1()
        .child(card(t, None, body.into_any_element()))
        .into_any_element()
}

#[cfg(test)]
mod selection_tests {
    use super::{Segment, Tool::*, Toolbox};

    #[test]
    fn tool_tabs_reuse_ids_keep_modes_and_close_without_removing_catalog() {
        let mut tb = Toolbox::default();
        assert!(tb.tabs(true).items.is_empty());
        for tool in [Hex, Ota, Goodix, Hex, DeviceCatalog] {
            tb.remember_tab(tool);
        }
        assert_eq!(
            tb.tabs(true).items.iter().map(|x| x.0).collect::<Vec<_>>(),
            [Hex as u64, Ota as u64, Goodix as u64]
        );
        tb.modes_by_tool.insert(Hex, 1);
        tb.select_tab(Some(Hex as u64));
        assert_eq!(tb.mode, 1);
        let prior = tb.scope_tab(Ota as u64);
        assert_eq!(tb.active, Ota);
        tb.restore_tab(prior);
        assert_eq!((tb.active, tb.mode), (Hex, 1));
        tb.select_tab(None);
        assert_eq!(tb.active, Catalog);
        tb.select_tab(Some(Ota as u64));
        tb.close_tab(Ota as u64);
        assert_eq!(tb.active, Goodix);
        assert_eq!(tb.tabs(true).items.len(), 2);
    }

    #[test]
    fn replay_starts_unselected_and_requires_explicit_playback() {
        let mut tb = Toolbox::default();
        assert_eq!(tb.segment, None);
        assert_eq!(tb.frame, None);
        assert_eq!(super::labels::label(true, "选择样本"), "Select sample");
        assert_eq!(super::labels::label(false, "选择样本"), "选择样本");
        for (sample, hint) in [
            (Segment::Incomplete, ".idx"),
            (Segment::OrphanIndex, ".bin"),
            (Segment::UnknownVersion, "1"),
        ] {
            tb.select_sample(sample);
            let message = sample.replay().unwrap_err();
            assert_ne!(super::labels::label(true, message), message);
            for en in [false, true] {
                assert!(super::labels::label(en, message).contains(hint));
            }
            assert_eq!(tb.frame, None);
        }
        tb.select_sample(Segment::VerifiedFixture);
        assert_eq!(tb.frame, None);
    }

    #[test]
    fn changing_sample_discards_frame_but_reselection_does_not() {
        let mut tb = Toolbox {
            segment: Some(Segment::VerifiedFixture),
            frame: Some(1),
            ..Default::default()
        };
        tb.select_sample(Segment::VerifiedFixture);
        assert_eq!(tb.frame, Some(1));
        for sample in [
            Segment::TextOnly,
            Segment::Incomplete,
            Segment::OrphanIndex,
            Segment::Corrupt,
            Segment::UnknownVersion,
            Segment::VerifiedFixture,
        ] {
            tb.frame = Some(1);
            tb.select_sample(sample);
            assert_eq!(tb.segment, Some(sample));
            assert_eq!(tb.frame, None);
        }
    }
}
