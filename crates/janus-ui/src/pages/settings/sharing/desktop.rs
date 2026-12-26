//! Local-only opt-in preview UI. The invitation never enters a text input,
//! accessibility value, clipboard, selection, log, or persistent settings.
use super::super::*;
use crate::mcp_desktop::{
    Desktop, INVITATION_CHARS, Invitation, NativeScope, Phase, invitation_char,
};
use std::time::Instant;

const GROUP_WIDTH: usize = 4;
const DIGITS_PER_ROW: usize = 16;
const CELL: f32 = space::MD;
const GROUP_GAP: f32 = space::XS;
const LINE: f32 = space::XL;
const INVITE_HEIGHT: f32 = 4. * LINE;

fn secret(host: Invitation, until: Instant, t: Tokens) -> impl Element {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let now = Instant::now();
            if now >= until || !window.is_window_active() {
                return;
            }
            let Ok(mut host) = host.try_lock() else {
                return;
            };
            let Some(host) = host.as_mut() else { return };
            let Ok(invitation) = host.direct_invitation(now) else {
                return;
            };
            let mut style = window.text_style();
            style.color = rgb(t.ink).into();
            for index in 0..INVITATION_CHARS {
                let Some(symbol) = invitation_char(invitation, index) else {
                    break;
                };
                let column = index % DIGITS_PER_ROW;
                let row = index / DIGITS_PER_ROW;
                let x = column as f32 * CELL + (column / GROUP_WIDTH) as f32 * GROUP_GAP;
                let origin = point(bounds.left() + px(x), bounds.top() + px(row as f32 * LINE));
                let line = window.text_system().shape_line(
                    symbol.to_string().into(),
                    px(control::INLINE_ICON),
                    &[style.to_run(symbol.len_utf8())],
                    None,
                );
                let _ = line.paint(
                    origin,
                    px(LINE),
                    TextAlign::Left,
                    Some(px(CELL)),
                    window,
                    cx,
                );
            }
        },
    )
    .w_full()
    .h(px(INVITE_HEIGHT))
}

fn row(action: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(space::SM))
        .flex_wrap()
        .child(action)
}

fn factory_controls(state: &Desktop, en: bool, cx: &mut Context<JanusApp>) -> Div {
    use janus_core::mcp_bridge::FactoryPhase;
    let l = |cn, english| super::word(en, cn, english);
    let generation = state.generation();
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(l("离线产测演练", "Offline Factory Rehearsal"));
    if let Some(status) = state.factory_status() {
        let caption = match status.phase() {
            FactoryPhase::NotOpen => l("未打开", "Not Open"),
            FactoryPhase::Ready => l("就绪", "Ready"),
            FactoryPhase::Running => l("运行中", "Running"),
            FactoryPhase::AwaitingEnvironment => {
                l("等待环境确认", "Awaiting Environment Confirmation")
            }
            FactoryPhase::Pass => l("通过", "Pass"),
            FactoryPhase::Fail => l("不通过", "Fail"),
            FactoryPhase::Error => l("错误", "Error"),
            FactoryPhase::Cancelled => l("已取消", "Cancelled"),
        };
        body = body.child(if status.total() == 0 {
            caption.to_string()
        } else {
            format!("{} · {}/{}", caption, status.completed(), status.total())
        });
        if status.phase() == FactoryPhase::AwaitingEnvironment {
            body = body.child(row(regular_button(Button::new("mcp-factory-environment"))
                .label(l("确认环境切换", "Confirm Environment Change"))
                .primary()
                .on_click(cx.listener(move |app, _, window, cx| {
                    if window.is_window_active()
                        && app.route == Route::Settings
                        && app.preferences.mcp_storage_visible()
                    {
                        app.preferences
                            .mcp_local
                            .confirm_factory_environment(generation, Instant::now());
                        cx.notify();
                    }
                }))));
        }
    }
    if let Some(ticket) = state.factory_pending() {
        let choice = |id, label, allow| {
            regular_button(Button::new(id))
                .label(label)
                .when(allow, |button| button.primary())
                .when(!allow, |button| button.neutral_outline())
                .on_click(cx.listener(move |app, _, window, cx| {
                    if window.is_window_active()
                        && app.route == Route::Settings
                        && app.preferences.mcp_storage_visible()
                    {
                        app.preferences.mcp_local.respond_factory(
                            generation,
                            ticket,
                            allow,
                            Instant::now(),
                        );
                        cx.notify();
                    }
                }))
        };
        body = body.child(row(div()
            .flex()
            .gap(px(space::SM))
            .flex_wrap()
            .child(choice("mcp-factory-deny", l("拒绝", "Deny"), false))
            .child(choice(
                "mcp-factory-approve",
                l("允许运行合成演练", "Approve Synthetic Rehearsal"),
                true,
            ))));
    }
    body
}

fn capture_controls(state: &Desktop, en: bool, cx: &mut Context<JanusApp>) -> Div {
    let l = |cn, english| super::word(en, cn, english);
    let mut body = div().flex().flex_col().gap(px(space::SM));
    if let Some(value) = state.capture_status() {
        use janus_services::McpCaptureStatus::*;
        body = body.child(match value {
            Idle => l("未录制", "Not Recording"),
            Starting => l("正在开始录制", "Starting Recording"),
            Active => l("录制中", "Recording"),
            Draining => l("正在结束录制", "Finishing Recording"),
            Finished => l("录制已结束", "Recording Finished"),
            Failed => l("录制失败", "Recording Failed"),
        });
    }
    if let Some((serial, action)) = state.capture_prompt() {
        let generation = state.generation();
        let start = action == janus_services::McpCaptureAction::Start;
        let button = |id, label, allowed, cx: &mut Context<JanusApp>| {
            let button = regular_button(Button::new(id)).label(label);
            let button = if allowed {
                button.primary()
            } else {
                button.neutral_outline()
            };
            button.on_click(cx.listener(move |app, _, window, cx| {
                if !allowed || window.is_window_active() {
                    app.respond_local_mcp_capture(generation, serial, allowed);
                    cx.notify();
                }
            }))
        };
        if start {
            body = body.child(l(
                "原始收发数据保存在本地，最多 5 分钟或 32 MiB",
                "Raw RX and TX are stored locally, up to 5 minutes or 32 MiB",
            ));
        }
        body = body.child(row(div()
            .flex()
            .gap(px(space::SM))
            .child(button("mcp-capture-deny", l("拒绝", "Deny"), false, cx))
            .child(button(
                "mcp-capture-approve",
                if start {
                    l("批准开始录制", "Approve Recording Start")
                } else {
                    l("批准停止录制", "Approve Recording Stop")
                },
                true,
                cx,
            ))));
    }
    body
}

fn rehearsal_controls(state: &Desktop, en: bool, cx: &mut Context<JanusApp>) -> Div {
    use janus_services::automation::mcp_rehearsal::{RehearsalAction, RehearsalStatus::*};
    let l = |cn, english| super::word(en, cn, english);
    let mut body = div().flex().flex_col().gap(px(space::SM));
    if let Some(status) = state.rehearsal_status() {
        body = body.child(match status {
            Idle => l("未开始", "Not Started"),
            Running => l("运行中", "Running"),
            Paused => l("已暂停", "Paused"),
            Stopping => l("正在停止", "Stopping"),
            Completed => l("已完成", "Completed"),
            Stopped => l("已停止", "Stopped"),
            Failed => l("错误", "Error"),
        });
    }
    if let Some((serial, action)) = state.rehearsal_prompt() {
        let generation = state.generation();
        let button = |id, label, allow, cx: &mut Context<JanusApp>| {
            let button = regular_button(Button::new(id)).label(label);
            let button = if allow {
                button.primary()
            } else {
                button.neutral_outline()
            };
            button.on_click(cx.listener(move |app, _, window, cx| {
                if window.is_window_active() {
                    app.respond_local_mcp_rehearsal(generation, serial, allow);
                    cx.notify();
                }
            }))
        };
        let start = action == RehearsalAction::Start;
        if start {
            body = body.child(rehearsal_disclosure(en));
        }
        body = body.child(row(div()
            .flex()
            .gap(px(space::SM))
            .flex_wrap()
            .child(button("mcp-rehearsal-deny", l("拒绝", "Deny"), false, cx))
            .child(button(
                "mcp-rehearsal-approve",
                if start {
                    l("批准开始演练", "Approve Rehearsal Start")
                } else {
                    l("批准停止演练", "Approve Rehearsal Stop")
                },
                true,
                cx,
            ))));
    }
    body
}

fn rehearsal_disclosure(en: bool) -> &'static str {
    super::word(
        en,
        "固定等待两次，每次 10 秒；不收发数据，不运行脚本",
        "Two fixed 10-second waits; no data exchange or scripts",
    )
}

fn gh_link_controls(state: &Desktop, en: bool, cx: &mut Context<JanusApp>) -> Option<Div> {
    let serial = state.gh_link_prompt()?;
    let generation = state.generation();
    let l = |cn, english| super::word(en, cn, english);
    Some(row(div()
        .flex()
        .gap(px(space::SM))
        .child(
            regular_button(Button::new("mcp-gh-link-deny"))
                .label(l("拒绝", "Deny"))
                .neutral_outline()
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.respond_local_mcp_gh_link(generation, serial, false);
                    cx.notify();
                })),
        )
        .child(
            regular_button(Button::new("mcp-gh-link-allow"))
                .label(l("批准发送 LinkStatus 查询", "Approve LinkStatus Query"))
                .primary()
                .on_click(cx.listener(move |app, _, window, cx| {
                    if window.is_window_active() {
                        app.respond_local_mcp_gh_link(generation, serial, true);
                        cx.notify();
                    }
                })),
        )))
}

pub(in crate::pages::settings) fn panel(
    t: &Tokens,
    state: &Desktop,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let l = |cn, english| super::word(en, cn, english);
    let generation = state.generation();
    let phase = state.phase();
    let factory_scope = state.factory_scope();
    let capture_scope = state.capture_scope();
    let gh_link_scope = state.gh_link_scope();
    let scope = state.scope();
    let uart_close_scope = scope == NativeScope::UartIdleClose;
    let uart_open_scope = scope == NativeScope::UartDraftOpen;
    let rehearsal_scope = scope == NativeScope::UartWaitOnlyRehearsal;
    let mut body = div().flex().flex_col().gap(px(space::SM));
    match phase {
        Phase::Idle | Phase::Failed => {
            let selected = state.selected();
            let selected_trace = state.selected_trace();
            let close_selected = state.uart_close_selected();
            let open_selected = state.uart_open_selected();
            body = body.child(crate::pages::choice::choice(
                "mcp-local-scope",
                l("共享范围", "Sharing Scope"),
                Some(scope),
                vec![
                    (NativeScope::Chart, l("波形", "Waveform").into()),
                    (
                        NativeScope::Factory,
                        l("离线产测演练", "Offline Factory Rehearsal").into(),
                    ),
                    (
                        NativeScope::UartCapture,
                        l("串口本地录制", "Local UART Recording").into(),
                    ),
                    (
                        NativeScope::GhRpcLinkStatus,
                        l("GH-RPC LinkStatus 查询", "GH-RPC LinkStatus Query").into(),
                    ),
                    (
                        NativeScope::UartIdleClose,
                        l("断开串口", "UART Disconnect").into(),
                    ),
                    (
                        NativeScope::UartDraftOpen,
                        l("打开串口", "Open UART").into(),
                    ),
                    (
                        NativeScope::UartWaitOnlyRehearsal,
                        l("串口等待演练", "UART Wait-Only Rehearsal").into(),
                    ),
                ],
                |app, scope| app.preferences.mcp_local.select_scope(scope),
                cx,
            ));
            if uart_close_scope {
                body = body.child(crate::pages::choice::choice(
                    "mcp-close-target",
                    l("已连接串口", "Connected UART"),
                    close_selected,
                    state.uart_close_candidates().to_vec(),
                    |app, target| app.preferences.mcp_local.select_uart_close(target),
                    cx,
                ));
            } else if uart_open_scope {
                body = body.child(crate::pages::choice::choice(
                    "mcp-open-draft",
                    l(
                        "本次运行已用的串口配置",
                        "Prior UART Configuration (This Run)",
                    ),
                    open_selected,
                    state.uart_open_options(),
                    |app, choice| app.preferences.mcp_local.select_uart_open(choice),
                    cx,
                ));
            } else if !factory_scope {
                body = body.child(crate::pages::choice::choice(
                    "mcp-local-view",
                    if gh_link_scope {
                        l("已打开的 GH-RPC 串口波形", "Open GH-RPC UART Waveform")
                    } else if capture_scope || rehearsal_scope {
                        l("已打开的串口波形", "Open UART Waveform")
                    } else {
                        l("波形", "Waveform")
                    },
                    selected,
                    state
                        .candidates()
                        .iter()
                        .filter(|(target, _)| {
                            !(capture_scope || rehearsal_scope)
                                || target.binding.transport == janus_services::TransportType::Serial
                        })
                        .cloned()
                        .collect(),
                    |app, target| app.preferences.mcp_local.select(target),
                    cx,
                ));
                if !capture_scope
                    && !rehearsal_scope
                    && !gh_link_scope
                    && let Some(target) = selected
                {
                    let choices =
                        std::iter::once((None, l("不共享统计", "No Statistics").to_string()))
                            .chain(
                                state
                                    .traces()
                                    .iter()
                                    .map(|(trace, label)| (Some(*trace), label.clone())),
                            )
                            .collect();
                    body = body.child(crate::pages::choice::choice(
                        "mcp-local-statistics-trace",
                        l("冻结视口统计", "Frozen Viewport Statistics"),
                        Some(state.selected_trace()),
                        choices,
                        move |app, trace| app.preferences.mcp_local.select_trace(target, trace),
                        cx,
                    ));
                }
            }
            if phase == Phase::Failed {
                body = body.child(
                    div()
                        .text_color(rgb(t.danger))
                        .child(l("本地 MCP 不可用", "Local MCP unavailable")),
                );
            }
            body = body.child(row(regular_button(Button::new("mcp-local-start"))
                .label(l("开始配对", "Start Pairing"))
                .primary()
                .disabled(if uart_close_scope {
                    close_selected.is_none()
                } else if uart_open_scope {
                    open_selected.is_none()
                } else {
                    !factory_scope && selected.is_none()
                })
                .on_click(cx.listener(move |app, _, window, cx| {
                    if window.is_window_active()
                        && app.route == Route::Settings
                        && app.preferences.mcp_storage_visible()
                        && app.preferences.mcp_local.scope() == scope
                        && (factory_scope
                            || capture_scope
                            || gh_link_scope
                            || uart_close_scope
                            || uart_open_scope
                            || app.preferences.mcp_local.selected_trace() == selected_trace)
                    {
                        if factory_scope {
                            app.preferences.mcp_local.start_factory(Instant::now());
                        } else if uart_close_scope {
                            if let Some(target) = close_selected {
                                app.start_local_mcp_uart_close(target);
                            }
                        } else if uart_open_scope {
                            if let Some(choice) = open_selected {
                                app.start_local_mcp_uart_open(choice, window, cx);
                            }
                        } else if let Some(target) = selected {
                            app.start_local_mcp(target);
                        }
                        cx.notify();
                    }
                }))));
        }
        Phase::Starting | Phase::Pairing => {
            body = body.child(l("配对中", "Pairing"));
        }
        Phase::Invite => {
            let shown = state.shown_invitation();
            if let Some((host, until)) = shown.as_ref() {
                body = body.child(secret(host.clone(), *until, *t));
            }
            body = body.child(row(regular_button(Button::new("mcp-local-reveal"))
                .label(if shown.is_some() {
                    l("隐藏邀请码", "Hide Invitation")
                } else {
                    l("显示邀请码", "Show Invitation")
                })
                .neutral_outline()
                .on_click(cx.listener(move |app, _, window, cx| {
                    if window.is_window_active() {
                        app.preferences.mcp_local.reveal(generation, Instant::now());
                        cx.notify();
                    }
                }))));
        }
        Phase::Confirm => {
            body = body.child(l("Janus MCP 配对请求", "Janus MCP pairing request"));
            if factory_scope {
                body = body.child(l(
                    "离线产测演练 · 允许取消本次演练",
                    "Offline Factory Rehearsal · Allow Cancelling This Rehearsal",
                ));
            } else if uart_open_scope {
                body = body.child(l("打开串口", "Open UART"));
                if let Some(label) = state.uart_open_label() {
                    body = body.child(div().truncate().child(label));
                }
            } else if uart_close_scope {
                body = body.child(l("断开串口", "UART Disconnect"));
                if let Some((_, name)) = state
                    .uart_close_candidates()
                    .iter()
                    .find(|(target, _)| Some(*target) == state.uart_close_selected())
                {
                    body = body.child(div().truncate().child(name.clone()));
                }
            } else if let Some((_, name)) = state
                .candidates()
                .iter()
                .find(|(target, _)| Some(*target) == state.selected())
            {
                body = body.child(div().truncate().child(name.clone()));
            }
            if capture_scope {
                body = body
                    .child(l("串口本地录制", "Local UART Recording"))
                    .child(l(
                        "关闭所选波形会撤销录制授权",
                        "Closing the selected waveform revokes recording access",
                    ))
                    .child(l(
                        "原始收发数据保存在本地，最多 5 分钟或 32 MiB",
                        "Raw RX and TX are stored locally, up to 5 minutes or 32 MiB",
                    ));
            }
            if gh_link_scope {
                body = body.child(l(
                    "只读查询；仅报告是否已入队",
                    "Read-only query; reports queue admission only",
                ));
            }
            if rehearsal_scope {
                body = body
                    .child(l("串口等待演练", "UART Wait-Only Rehearsal"))
                    .child(rehearsal_disclosure(en));
            }
            if !factory_scope
                && !rehearsal_scope
                && !capture_scope
                && !gh_link_scope
                && !uart_close_scope
                && !uart_open_scope
                && let Some((_, name)) = state
                    .traces()
                    .iter()
                    .find(|(trace, _)| Some(*trace) == state.selected_trace())
            {
                body = body.child(div().truncate().child(format!(
                    "{}: {}",
                    l("冻结视口统计", "Frozen Viewport Statistics"),
                    name
                )));
            }
            body = body.child(row(regular_button(Button::new("mcp-local-pair"))
                .label(l("确认配对", "Confirm Pairing"))
                .primary()
                .on_click(cx.listener(move |app, _, window, cx| {
                    if window.is_window_active()
                        && app.route == Route::Settings
                        && app.preferences.mcp_storage_visible()
                    {
                        app.preferences.mcp_local.confirm(generation);
                        cx.notify();
                    }
                }))));
        }
        Phase::Connected => {
            if !state.uart_close_replying() {
                body = body.child(l("已连接", "Connected"));
            }
            if uart_close_scope {
                if let Some((_, name)) = state
                    .uart_close_candidates()
                    .iter()
                    .find(|(target, _)| Some(*target) == state.uart_close_selected())
                {
                    body = body.child(div().truncate().child(name.clone()));
                }
                if state.uart_close_waiting() {
                    body = body.child(l(
                        "断开所选串口设备？",
                        "Disconnect the selected UART device?",
                    ));
                    let buttons = div()
                        .flex()
                        .gap(px(space::SM))
                        .flex_wrap()
                        .child(
                            regular_button(Button::new("mcp-close-deny"))
                                .label(l("拒绝", "Deny"))
                                .neutral_outline()
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    if window.is_window_active() {
                                        app.respond_local_mcp_uart_close(generation, false);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            regular_button(Button::new("mcp-close-approve"))
                                .label(l("断开", "Disconnect"))
                                .danger()
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    if window.is_window_active() {
                                        app.respond_local_mcp_uart_close(generation, true);
                                        cx.notify();
                                    }
                                })),
                        );
                    body = body.child(row(buttons));
                }
            } else if uart_open_scope {
                use janus_core::mcp_bridge::UartOpenStatus;
                if let Some(label) = state.uart_open_label() {
                    body = body.child(div().truncate().child(label));
                }
                if state.uart_open_waiting() {
                    body = body.child(l(
                        "打开串口可能改变设备状态。是否打开所选串口？",
                        "Opening a UART may change device state. Open the selected UART?",
                    ));
                    let buttons = div()
                        .flex()
                        .flex_wrap()
                        .gap(px(space::SM))
                        .child(
                            regular_button(Button::new("mcp-open-deny"))
                                .label(l("拒绝", "Deny"))
                                .neutral_outline()
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.respond_local_mcp_uart_open(generation, false, window);
                                    cx.notify();
                                })),
                        )
                        .child(
                            regular_button(Button::new("mcp-open-approve"))
                                .label(l("打开串口", "Open UART"))
                                .primary()
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.respond_local_mcp_uart_open(generation, true, window);
                                    cx.notify();
                                })),
                        );
                    body = body.child(row(buttons));
                } else if let Some(status) = match state.uart_open_status() {
                    UartOpenStatus::Idle => None,
                    UartOpenStatus::Opening => Some(l("正在打开串口", "Opening UART")),
                    UartOpenStatus::Opened => Some(l("串口已打开", "UART Opened")),
                    UartOpenStatus::Failed => Some(l("串口打开失败", "UART Open Failed")),
                    UartOpenStatus::Cancelled => Some(l("已取消", "Cancelled")),
                    UartOpenStatus::TimedOut => Some(l("超时", "Timed Out")),
                } {
                    body = body.child(status);
                }
            } else if factory_scope {
                body = body.child(factory_controls(state, en, cx));
            } else if let Some((_, name)) = state
                .candidates()
                .iter()
                .find(|(target, _)| Some(*target) == state.selected())
            {
                body = body.child(div().truncate().child(name.clone()));
            }
            if capture_scope {
                body = body.child(capture_controls(state, en, cx));
            }
            if rehearsal_scope {
                body = body.child(rehearsal_controls(state, en, cx));
            }
            if gh_link_scope && let Some(controls) = gh_link_controls(state, en, cx) {
                body = body.child(controls);
            }
            if let Some(ticket) = state.waiting() {
                let buttons = div()
                    .flex()
                    .gap(px(space::SM))
                    .items_center()
                    .flex_wrap()
                    .child(
                        regular_button(Button::new("mcp-local-dismiss"))
                            .label(l("拒绝", "Deny"))
                            .neutral_outline()
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.respond_local_mcp(generation, ticket, false);
                                cx.notify();
                            })),
                    )
                    .child(
                        regular_button(Button::new("mcp-local-pause"))
                            .label(l("允许暂停波形", "Approve Waveform Pause"))
                            .primary()
                            .on_click(cx.listener(move |app, _, window, cx| {
                                if window.is_window_active() {
                                    app.respond_local_mcp(generation, ticket, true);
                                    cx.notify();
                                }
                            })),
                    );
                body = body.child(row(buttons));
            }
        }
    }

    if !state.uart_close_replying() && !matches!(phase, Phase::Idle | Phase::Failed) {
        body = body.child(row(regular_button(Button::new("mcp-local-stop"))
            .label(if phase == Phase::Connected {
                l("撤销授权", "Revoke Access")
            } else {
                l("取消配对", "Cancel Pairing")
            })
            .neutral_outline()
            .on_click(cx.listener(move |app, _, _, cx| {
                app.stop_local_mcp(generation);
                cx.notify();
            }))));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(l("本地 MCP（开发预览）", "Local MCP (Development Preview)")),
        )
        .child(body)
}
