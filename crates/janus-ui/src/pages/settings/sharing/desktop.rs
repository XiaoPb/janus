//! Local-only opt-in preview UI. The invitation never enters a text input,
//! accessibility value, clipboard, selection, log, or persistent settings.
use super::super::*;
use crate::mcp_desktop::{Desktop, INVITATION_CHARS, Invitation, Phase, invitation_char};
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

pub(in crate::pages::settings) fn panel(
    t: &Tokens,
    state: &Desktop,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let l = |cn, english| super::word(en, cn, english);
    let generation = state.generation();
    let phase = state.phase();
    let mut body = div().flex().flex_col().gap(px(space::SM));
    match phase {
        Phase::Idle | Phase::Failed => {
            let selected = state.selected();
            let selected_trace = state.selected_trace();
            body = body.child(crate::pages::choice::choice(
                "mcp-local-view",
                l("波形", "Waveform"),
                selected,
                state.candidates().to_vec(),
                |app, target| app.preferences.mcp_local.select(target),
                cx,
            ));
            if let Some(target) = selected {
                let choices = std::iter::once((None, l("不共享统计", "No Statistics").to_string()))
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
                .disabled(selected.is_none())
                .on_click(cx.listener(move |app, _, window, cx| {
                    if window.is_window_active()
                        && app.preferences.mcp_local.selected_trace() == selected_trace
                        && let Some(target) = selected
                    {
                        app.start_local_mcp(target);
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
                .outline()
                .on_click(cx.listener(move |app, _, window, cx| {
                    if window.is_window_active() {
                        app.preferences.mcp_local.reveal(generation, Instant::now());
                        cx.notify();
                    }
                }))));
        }
        Phase::Confirm => {
            body = body.child(l("Janus MCP 配对请求", "Janus MCP pairing request"));
            if let Some((_, name)) = state
                .candidates()
                .iter()
                .find(|(target, _)| Some(*target) == state.selected())
            {
                body = body.child(div().truncate().child(name.clone()));
            }
            if let Some((_, name)) = state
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
            body = body.child(l("已连接", "Connected"));
            if let Some((_, name)) = state
                .candidates()
                .iter()
                .find(|(target, _)| Some(*target) == state.selected())
            {
                body = body.child(div().truncate().child(name.clone()));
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
                            .outline()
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

    if !matches!(phase, Phase::Idle | Phase::Failed) {
        body = body.child(row(regular_button(Button::new("mcp-local-stop"))
            .label(if phase == Phase::Connected {
                l("撤销授权", "Revoke Access")
            } else {
                l("取消配对", "Cancel Pairing")
            })
            .outline()
            .on_click(cx.listener(move |app, _, _, cx| {
                app.preferences.mcp_local.stop(generation);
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
