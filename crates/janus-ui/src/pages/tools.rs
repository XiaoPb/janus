//! Single-tab tools directory; mock jobs and replay never own transport handles.
mod jobs;
mod local;
mod simulation;
use super::PageContext;
use crate::{
    JanusApp,
    ui::{Tokens, card, kv_row},
};
use gpui_kit::{
    base::{
        Disableable,
        input::{InputEvent, InputState},
    },
    component::{
        button::{Button, ButtonVariants},
        input::Input,
    },
    *,
};
use jobs::{JobApi, MockJobs, Segment};
use local::{Operation, Operation::*, Stopwatch, calculate};
use std::time::{Duration, Instant};
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tool {
    #[default]
    Catalog,
    Hex,
    Crc,
    Rate,
    Timer,
    Codec,
    Record,
    Queue,
    Ota,
    Factory,
    Loopback,
    Batch,
}
use Tool::*;
const CATALOG: [(Tool, &str, &str); 11] = [
    (Hex, "HEX 转换", "UTF-8 文本与十六进制互转"),
    (Crc, "CRC 校验", "CRC-16/MODBUS · 低字节先发"),
    (Rate, "波特率计算", "时钟、有效分频与目标偏差"),
    (Timer, "计时器", "单调时钟 · 暂停不计时"),
    (Codec, "文本编解码", "UTF-8 与 Base64 互转"),
    (Record, "记录与回放", "会话记录入口 · 只读虚拟源"),
    (Queue, "任务队列", "模拟进度、日志与安全取消"),
    (Ota, "固件升级", "模拟预检 · 未接入"),
    (Factory, "产测", "分项结果示例 · 未接入"),
    (Loopback, "回环测试", "RTT 与丢包示例 · 未接入"),
    (Batch, "批量命令", "有限循环预览 · 未接入"),
];
impl Tool {
    fn modes(self) -> &'static [(Operation, &'static str, &'static str)] {
        match self {
            Hex => &[
                (TextToHex, "文本 → HEX", "Hi"),
                (HexToText, "HEX → 文本", "48 69"),
            ],
            Crc => &[
                (CrcAscii, "ASCII", "123456789"),
                (CrcHex, "HEX", "31 32 33 34 35 36 37 38 39"),
            ],
            Codec => &[
                (Base64, "文本 → Base64", "Hi"),
                (FromBase64, "Base64 → 文本", "SGk="),
            ],
            Rate => &[(Baud, "时钟 Hz   有效分频   目标波特率", "8000000 69 115200")],
            _ => &[],
        }
    }
}

#[derive(Default)]
pub struct Toolbox {
    active: Tool,
    mode: usize,
    inputs: std::collections::HashMap<(usize, usize), Entity<InputState>>,
    clock: Stopwatch,
    tick: Option<Task<()>>,
    jobs: MockJobs,
    sim: simulation::Sim,
    record_targets: Vec<(crate::Route, u64, String)>,
    segment: Option<Segment>,
    frame: Option<usize>,
}
impl Toolbox {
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
        true
    }

    fn open(&mut self, tool: Tool, mode: usize, window: &mut Window, cx: &mut Context<JanusApp>) {
        self.active = tool;
        self.mode = mode;
        if let Some((_, _, sample)) = tool.modes().get(mode) {
            self.inputs.entry((tool as usize, mode)).or_insert_with(|| {
                let e = cx.new(|cx| InputState::new(window, cx).default_value(*sample));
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
                            if this.toolbox.active == Timer && this.route == crate::Route::Tools {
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
    Button::new((id, i))
        .label(label)
        .outline()
        .on_click(cx.listener(move |this, _, window, cx| this.toolbox.open(tool, 0, window, cx)))
}
#[inline(never)]
fn record_picker(tb: &Toolbox, cx: &mut Context<JanusApp>) -> Div {
    let mut row = div().flex().gap_2().flex_wrap().child(
        Button::new("record-target")
            .primary()
            .label("前往会话记录")
            .on_click(cx.listener(|app, _, _, cx| {
                app.toolbox.record_targets = crate::Route::ALL
                    .into_iter()
                    .filter(|r| r.is_device())
                    .flat_map(|route| {
                        app.devices_ui
                            .tabs(route.key())
                            .into_iter()
                            .map(move |(id, label)| (route, id, label))
                    })
                    .collect();
                if app.toolbox.record_targets.is_empty() {
                    app.open_record_panel(cx);
                }
                cx.notify();
            })),
    );
    for (i, (route, id, label)) in tb.record_targets.iter().enumerate() {
        let route = *route;
        let id = *id;
        row = row.child(
            Button::new(("record-session", i))
                .label(format!("{} · {label} · #{id}", route.key()))
                .outline()
                .on_click(cx.listener(move |app, _, _, cx| {
                    let kind = route.key();
                    let valid = app.devices_ui.tabs(kind).iter().any(|t| t.0 == id);
                    app.toolbox.record_targets.clear();
                    if valid {
                        app.goto(route);
                        app.devices_ui.select_tab(kind, Some(id));
                        app.devices_ui.open_record_panel(kind);
                    } else {
                        app.open_record_panel(cx);
                    }
                    cx.notify();
                })),
        );
    }
    row
}
#[inline(never)]
fn simulation_controls(tb: &Toolbox, t: &Tokens, cx: &mut Context<JanusApp>) -> Div {
    let tool = tb.active;
    let mut panel = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(note(t, "独立模拟 · 仅在此窗口推演，不发送命令或生成文件。"));
    if tool == Ota {
        let mut checks = div().flex().flex_wrap().gap_2();
        for (i, title) in [
            "文件有效",
            "型号匹配",
            "协议支持",
            "供电正常",
            "MTU 达标",
            "可恢复",
        ]
        .into_iter()
        .enumerate()
        {
            let b = Button::new(("preflight", i))
                .label(format!(
                    "{} {title}",
                    if tb.sim.checks[i] { "✓" } else { "○" }
                ))
                .on_click(cx.listener(move |app, _, _, cx| {
                    let sim = &mut app.toolbox.sim;
                    sim.checks[i] = !sim.checks[i];
                    sim.status = None;
                    cx.notify();
                }));
            checks = checks.child(if tb.sim.checks[i] {
                b.primary()
            } else {
                b.outline()
            });
        }
        panel = panel.child(checks);
    }
    if tool == Batch {
        panel = panel.child(
            Button::new("rounds")
                .label(format!("模拟循环 {} 轮 ›", tb.sim.rounds + 1))
                .outline()
                .on_click(cx.listener(|app, _, _, cx| {
                    app.toolbox.sim.rounds = (app.toolbox.sim.rounds + 1) % 3;
                    cx.notify()
                })),
        );
    }
    if let Some(msg) = tb.sim.status {
        panel = panel.child(note(t, msg));
    }
    panel.child(
        div()
            .flex()
            .gap_2()
            .child(
                Button::new("run-demo")
                    .label("创建模拟任务")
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
            .child(go("job-list", 0, Queue, "查看模拟队列", cx)),
    )
}
#[inline(never)]
fn progress(i: usize, cx: &mut Context<JanusApp>) -> Div {
    let mut row = div().flex().gap_1();
    for (action, label) in ["下一步", "模拟故障", "模拟断线"].into_iter().enumerate() {
        row = row.child(
            Button::new(("job-action", i * 3 + action))
                .label(label)
                .outline()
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
pub fn render(context: &PageContext<'_>, cx: &mut Context<JanusApp>) -> AnyElement {
    let t = &Tokens::for_theme(context.theme);
    let tb = context.toolbox;
    let mut page = div().flex().flex_col().gap_3();
    if tb.active == Catalog {
        page = page.child(div().text_xl().child("工具箱")).child(note(
            t,
            "本地工具离线计算。所有任务均为示例，不访问设备或记录文件。",
        ));
        for (i, chunk) in CATALOG.chunks(2).enumerate() {
            let mut pair = div().flex().gap_3();
            for (j, &(tool, title, desc)) in chunk.iter().enumerate() {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(go("tool", 2 * i + j, tool, title, cx))
                    .child(note(t, desc));
                pair = pair.child(card(t, None, body.into_any_element()).flex_1());
            }
            if chunk.len() == 1 {
                pair = pair.child(div().flex_1())
            }
            page = page.child(pair);
        }
        return page.into_any_element();
    }
    let Some(&(_, title, desc)) = CATALOG.iter().find(|entry| entry.0 == tb.active) else {
        return page.into_any_element();
    };
    page = page
        .child(
            div()
                .flex()
                .gap_3()
                .items_center()
                .child(go("back-tools", 0, Catalog, "‹ 工具目录", cx))
                .child(div().text_xl().child(title)),
        )
        .child(note(t, desc));
    let mut body = div().flex().flex_col().gap_3();
    match tb.active {
        Hex | Crc | Codec | Rate => {
            let modes = tb.active.modes();
            let tool = tb.active;
            let mut actions = div().flex().gap_2();
            for (i, &(_, label, _)) in modes.iter().enumerate() {
                let b =
                    Button::new(("conversion", i))
                        .label(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toolbox.open(tool, i, window, cx)
                        }));
                actions = actions.child(if i == tb.mode {
                    b.primary()
                } else {
                    b.outline()
                });
            }
            body = body.child(actions);
            if let Some(input) = tb.inputs.get(&(tool as usize, tb.mode)) {
                body = body.child(Input::new(input).aria_label("本地工具输入"));
                let value = input.read(cx).value().to_string();
                let result = calculate(modes[tb.mode].0, &value);
                body = body
                    .child(note(
                        t,
                        if result.is_ok() {
                            "结果"
                        } else {
                            "无法转换"
                        },
                    ))
                    .child(div().text_lg().child(result.unwrap_or_else(str::to_string)));
            }
            if tool == Crc {
                body = body.child(note(
                    t,
                    "CRC-16/MODBUS · 初值 FFFF · 反射多项式 A001 · 异或输出 0000",
                ));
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
                    Button::new("clock-start")
                        .label(if tb.clock.running() {
                            "暂停"
                        } else if ms == 0 {
                            "开始"
                        } else {
                            "继续"
                        })
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| this.toolbox.toggle(cx))),
                )
                .child(
                    Button::new("clock-reset")
                        .label("归零")
                        .outline()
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
                "模拟队列 · 写任务独占目标。仅安全点可取消，中断后不自动重发。",
            ));
            if let Some(msg) = tb.sim.status {
                body = body.child(note(t, msg));
            }
            for (i, j) in tb.jobs.jobs().iter().enumerate().rev() {
                body = body
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(format!("{}   {}   ·   {}", j.target, j.name, j.status()))
                            .child(
                                Button::new(("cancel-job", i))
                                    .label("模拟取消")
                                    .outline()
                                    .disabled(!j.cancellable())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toolbox.sim.status = this.toolbox.jobs.cancel(i).err();
                                        cx.notify()
                                    })),
                            ),
                    )
                    .child(note(t, j.log));
                if j.state == jobs::Phase::Running && j.step != jobs::Step::Idle {
                    body = body.child(progress(i, cx))
                }
            }
        }
        Record => {
            body = body
                .child(record_picker(tb, cx))
                .child(note(t, "只打开目标记录面板或选择目标，不自动启动录制。"))
                .child(div().text_lg().child("离线回放 · 固定测试段"))
                .child(note(
                    t,
                    "虚拟源只读，不发送历史 TX；数值样本仍须经协议解码。真实文件校验未接入。",
                ));
            let mut options = div().flex().flex_wrap().gap_2();
            for (i, (segment, label)) in [
                (Segment::VerifiedFixture, "原始 · 校验通过"),
                (Segment::TextOnly, "文本"),
                (Segment::Incomplete, "缺索引"),
                (Segment::Corrupt, "尾部损坏"),
                (Segment::UnknownVersion, "未知版本"),
            ]
            .into_iter()
            .enumerate()
            {
                let b = Button::new(("fixture", i))
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toolbox.segment = Some(segment);
                        this.toolbox.frame = None;
                        cx.notify()
                    }));
                options = options.child(if tb.segment == Some(segment) {
                    b.primary()
                } else {
                    b.outline()
                });
            }
            body = body.child(options);
            if let Some(seg) = tb.segment {
                match seg.replay() {
                    Err(err) => body = body.child(note(t, err)),
                    Ok(source) => {
                        if source.partial() {
                            body = body.child(note(
                                t,
                                "第 3 条索引越界，仅保留前 2 条可信记录。原段未改动。",
                            ));
                        }
                        if let Some(n) = tb.frame
                            && let Some(bytes) = source.frame(n)
                        {
                            body = body.child(kv_row(t, "帧", bytes));
                        }
                        let next = tb.frame.map_or(0, |i| i + 1);
                        let done = source.frame(next).is_none();
                        body = body.child(
                            Button::new("step")
                                .label(if done {
                                    "重新查看"
                                } else if next == 0 {
                                    "只读回放"
                                } else {
                                    "下一帧"
                                })
                                .outline()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toolbox.frame = Some(if done { 0 } else { next });
                                    cx.notify()
                                })),
                        );
                    }
                }
            }
        }
        Ota | Factory | Loopback | Batch => {
            let entries: &[(&str, &str)] = match tb.active {
                Ota => &[
                    ("目标", "模拟板 01"),
                    ("样本固件", "demo.bin · 测试板 A"),
                    ("模拟协议 / MTU", "示例通道 · 247"),
                    ("模拟供电 / 恢复", "USB · 支持回退"),
                    (
                        "预检",
                        if tb.sim.eligible(Ota) {
                            "通过 · 仅允许模拟"
                        } else {
                            "请逐项确认下方条件"
                        },
                    ),
                ],
                Factory => &[
                    ("目标", "模拟板 01"),
                    ("计划", "bench.ini · 目录未选择"),
                    ("噪声 ≤ 10", "7 · 通过"),
                    ("偏差 ≤ 5", "8 · 失败"),
                    ("复测 / CSV", "未测 · 未导出"),
                ],
                Loopback => &[
                    ("目标", "回环端 02"),
                    ("序号 / 包长", "1–100 · 64 B"),
                    ("吞吐 / 超时", "6.4 kB/s · 0 次"),
                    ("丢包", "0 / 100"),
                    ("RTT", "8 ms · 单程 4 ms 为估算"),
                ],
                _ => &[
                    ("目标", "消息端 03"),
                    ("脚本", "test.yaml · 3 轮上限"),
                    ("参数", "timeout = 1000 ms"),
                    ("步骤 1", "查询状态"),
                    ("步骤 2", "断言响应 · 失败即停止"),
                ],
            };
            for &(k, v) in entries {
                body = body.child(kv_row(t, k, v));
            }
            body = body.child(simulation_controls(tb, t, cx));
        }
        Catalog => {}
    }
    page.child(card(t, None, body.into_any_element()))
        .into_any_element()
}
