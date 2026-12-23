//! 连接页：端口列表、连接参数、最近连接、当前连接与错误提示。
//!
//! 页面只读取 [`PageContext`]，所有状态写入都通过 `cx.listener` 回到
//! `JanusApp`（选端口 / 连接 / 断开 / 重扫 / 改串口参数）。纯逻辑放在
//! [`models`]，串口参数控件放在 [`form`]，两者都不碰窗口状态，可直接单测。

mod device_mock;
#[cfg(test)]
mod mock_tests;
mod presentation;
pub(crate) use presentation::{hardware_clock, wire_time};
mod profiles;
mod recording;
mod workspace;
#[allow(unused_imports)]
pub(crate) use workspace::McpBleCandidate;
pub(crate) use workspace::TerminalEncoding;
pub use workspace::{DeviceWorkspace, render_workspace, render_workspace_with_tokens};
mod form;
mod models;
pub(super) use models::BAUD_RATES;

use gpui_kit::{
    AnyElement, InteractiveElement, IntoElement, ParentElement, Styled, component::button::Button,
    component::label::Label, div, rgb,
};
use janus_services::{ConnectParams, SerialPortInfo};
use rust_i18n::t;

use super::PageContext;
use crate::JanusApp;
use crate::ui::{
    BadgeTone, Tokens, badge, card, divider, empty_state, kv_row, page_header, section_label,
};
use form::Labels;
use models::{
    PortStatus, apply_recent, frame_shorthand, frame_summary, port_status_label, port_subtitle,
};

/// One port row's display inputs, kept apart from the element tree so the
/// callback wiring stays short.
struct PortRow<'a> {
    port: &'a SerialPortInfo,
    status: PortStatus,
    selected: bool,
}

/// Renders the connect page.
pub fn render(context: &PageContext<'_>, cx: &mut gpui_kit::Context<JanusApp>) -> AnyElement {
    let tokens = context.tokens;
    let locale = context.locale();
    let mock = context.mock();

    let backend = if mock {
        t!("backend_mock", locale = locale).to_string()
    } else {
        t!("backend_hardware", locale = locale).to_string()
    };
    let subtitle = format!(
        "{} · {}",
        t!("backend_name", locale = locale, mode = backend),
        t!("serial_mode_hint", locale = locale)
    );

    let mut page = div()
        .flex()
        .flex_col()
        .gap(crate::ui::design::text_space::LG)
        .child(page_header(
            t!("connect_title", locale = locale).to_string(),
            Some(subtitle.into()),
            &tokens,
        ))
        .child(port_card(context, &tokens, cx));

    if models::shows_frame_form(mock) {
        page = page.child(card(
            &tokens,
            Some(t!("serial_form_title", locale = locale).to_string().into()),
            frame_body(context.serial_params, &tokens, locale, cx),
        ));
    }

    page = page.child(recent_card(context, &tokens, cx));
    if mock {
        page = page.child(status_card(context, &tokens, cx));
    } else if let Some(error) = context.last_error {
        page = page.child(div().text_color(rgb(tokens.danger)).child(error.to_owned()));
    }
    page.into_any_element()
}

/// Port list card: one row per port, with scan state in the header.
fn port_card(
    context: &PageContext<'_>,
    tokens: &Tokens,
    cx: &mut gpui_kit::Context<JanusApp>,
) -> AnyElement {
    let locale = context.locale();
    let mock = context.mock();
    let ports = context.available_ports;

    let title = if mock {
        t!("mock_serial_devices", locale = locale).to_string()
    } else {
        t!("serial_devices", locale = locale).to_string()
    };
    let mut head = div()
        .flex()
        .items_center()
        .gap(crate::ui::design::text_space::SM)
        .child(
            div()
                .text_sm()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(Label::new(title)),
        );
    if context.scan_error.is_some() {
        head = head.child(badge(
            tokens,
            BadgeTone::Danger,
            t!("port_scan_failed_badge", locale = locale).to_string(),
        ));
    }
    head = head.child(div().flex_1()).child(
        Button::new("connect-rescan")
            .label(t!("rescan_ports", locale = locale).to_string())
            .compact()
            .on_click(cx.listener(|this, _, _, cx| {
                this.rescan_ports();
                cx.notify();
            })),
    );

    let body = if ports.is_empty() && context.scan_error.is_none() {
        empty_state(
            tokens,
            t!("port_empty_title", locale = locale).to_string(),
            t!("port_empty_description", locale = locale).to_string(),
            Some(
                Button::new("connect-rescan-empty")
                    .label(t!("rescan_ports", locale = locale).to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.rescan_ports();
                        cx.notify();
                    })),
            ),
        )
        .into_any_element()
    } else {
        let mut rows = div()
            .flex()
            .flex_col()
            .gap(crate::ui::design::text_space::SM);
        for port in ports {
            let status = PortStatus::resolve(
                &port.port_name,
                &context.active.port_name,
                context.connected_ports,
            );
            rows = rows.child(port_row(
                PortRow {
                    port,
                    status,
                    selected: port.port_name == context.active.port_name,
                },
                tokens,
                locale,
                cx,
            ));
        }
        rows.child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(
                    t!("port_select_hint", locale = locale).to_string(),
                )),
        )
        .into_any_element()
    };

    let mut body = div()
        .flex()
        .flex_col()
        .gap(crate::ui::design::text_space::SM)
        .child(body);
    if let Some(error) = context.scan_error {
        body = body.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.danger))
                .child(Label::new(
                    t!("serial_scan_failed", locale = locale, message = error).to_string(),
                )),
        );
    }

    card(
        tokens,
        None,
        div()
            .flex()
            .flex_col()
            .gap(crate::ui::design::text_space::MD)
            .child(head)
            .child(body)
            .into_any_element(),
    )
    .into_any_element()
}

/// One selectable port row: name, USB subtitle, status badge, action button.
fn port_row(
    row: PortRow<'_>,
    tokens: &Tokens,
    locale: &str,
    cx: &mut gpui_kit::Context<JanusApp>,
) -> AnyElement {
    let port_name = row.port.port_name.clone();
    let status = row.status;
    let tone = match status {
        PortStatus::ActiveConnected => BadgeTone::Ok,
        PortStatus::InUse => BadgeTone::Warn,
        PortStatus::Available => BadgeTone::Neutral,
    };
    let subtitle = port_subtitle(
        row.port.manufacturer.as_deref(),
        row.port.product.as_deref(),
        locale,
    );
    let action_label = if status.disconnect_action() {
        t!("disconnect_device", locale = locale).to_string()
    } else {
        t!("connect_device", locale = locale).to_string()
    };
    let action_port = port_name.clone();
    let action = Button::new(format!("connect-action-{port_name}"))
        .label(action_label)
        .compact()
        .on_click(cx.listener(move |this, _, _, cx| {
            // 已连接：断开（先切到该端口）；未连接：先选中再按表单参数连接。
            let result = if this.is_port_connected(&action_port) {
                if this.active_device().port_name != action_port {
                    this.select_port(action_port.clone());
                }
                this.toggle_active_connection()
            } else {
                this.select_port(action_port.clone());
                this.connect_port(action_port.clone())
            };
            if let Err(error) = result {
                this.set_last_error(error.to_string());
            }
            cx.notify();
        }));

    // `Div` 在 gpui 0.3.15 里没有 `.id()`/`.on_click()`（只有 `StatefulInteractiveElement`
    // 的 `InteractiveElement` 实现才有，而它要求带 id 的元素），所以「点击整行选中」
    // 用这一行右侧的「连接」按钮承担：按钮先 `select_port` 再 `connect_port`，
    // 效果等价于选中该端口并连接。选中态由左侧强调色描边与底色表示。
    div()
        .id(format!("live-uart-port-{port_name}"))
        .flex()
        .items_center()
        .gap(crate::ui::design::text_space::MD)
        .px(crate::ui::design::text_space::MD)
        .py(crate::ui::design::text_space::SM)
        .rounded(crate::ui::design::corner::MD)
        .border_1()
        .border_color(rgb(if row.selected {
            tokens.accent
        } else {
            tokens.line
        }))
        .bg(crate::theme::glass::fill(
            *tokens,
            if row.selected {
                tokens.surface_hover
            } else {
                tokens.surface
            },
            if row.selected {
                crate::theme::glass::Layer::Input
            } else {
                crate::theme::glass::Layer::Preview
            },
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(crate::ui::design::text_space::XS)
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(Label::new(port_name)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(tokens.ink_muted))
                        .child(Label::new(subtitle)),
                ),
        )
        .child(badge(tokens, tone, port_status_label(status, locale)))
        .child(action)
        .into_any_element()
}
/// Frame settings controls plus the resulting shorthand.
fn frame_body(
    params: &ConnectParams,
    tokens: &Tokens,
    locale: &str,
    cx: &mut gpui_kit::Context<JanusApp>,
) -> AnyElement {
    let labels = Labels {
        baud_rate: t!("baud_rate", locale = locale).to_string(),
        data_bits: t!("data_bits", locale = locale).to_string(),
        parity: t!("parity", locale = locale).to_string(),
        stop_bits: t!("stop_bits", locale = locale).to_string(),
        flow_control: if locale == "en" {
            "Flow control".into()
        } else {
            "流控".into()
        },
    };
    let rows = form::frame_rows(params, &labels, locale, tokens, |field| {
        use form::FrameField;
        Box::new(cx.listener(move |this: &mut JanusApp, _, _, cx| {
            match field {
                FrameField::BaudRate(rate) => this.set_baud_rate(rate),
                FrameField::DataBits(bits) => this.set_data_bits(bits),
                FrameField::Parity(parity) => this.set_parity(parity),
                FrameField::StopBits(bits) => this.set_stop_bits(bits),
                FrameField::FlowControl(flow) => this.serial_params.flow_control = flow,
            }
            cx.notify();
        }))
    });

    div()
        .flex()
        .flex_col()
        .gap(crate::ui::design::text_space::SM)
        .children(rows)
        .child(divider(tokens))
        .child(kv_row(
            tokens,
            t!("current_frame", locale = locale).to_string(),
            frame_summary(params, locale),
        ))
        .into_any_element()
}

/// Remembered connections; one click copies a frame back onto the form.
fn recent_card(
    context: &PageContext<'_>,
    tokens: &Tokens,
    cx: &mut gpui_kit::Context<JanusApp>,
) -> AnyElement {
    let locale = context.locale();
    let recent = context.service.settings().recent_connections().to_vec();
    let current = context.serial_params.clone();

    let mut list = div()
        .flex()
        .flex_col()
        .gap(crate::ui::design::text_space::SM);
    if recent.is_empty() {
        list = list.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(
                    t!("recent_connections_empty", locale = locale).to_string(),
                )),
        );
    }
    for (index, entry) in recent.into_iter().enumerate() {
        let summary = frame_summary(&entry, locale);
        let target = apply_recent(&current, &entry);
        list = list.child(
            div()
                .id(("live-uart-recent", index))
                .flex()
                .items_center()
                .justify_between()
                .gap(crate::ui::design::text_space::MD)
                .px(crate::ui::design::text_space::MD)
                .py(crate::ui::design::text_space::SM)
                .rounded(crate::ui::design::corner::MD)
                .bg(crate::theme::glass::fill(
                    *tokens,
                    tokens.background,
                    crate::theme::glass::Layer::Preview,
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(crate::ui::design::text_space::XS)
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child(Label::new(entry.port_name.clone())),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(tokens.ink_muted))
                                .child(Label::new(summary)),
                        ),
                )
                .child(
                    Button::new(format!("connect-recent-apply-{index}"))
                        .label(t!("recent_apply", locale = locale).to_string())
                        .compact()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_serial_params(target.clone());
                            cx.notify();
                        })),
                ),
        );
    }

    card(
        tokens,
        Some(
            t!("recent_connections_title", locale = locale)
                .to_string()
                .into(),
        ),
        list.into_any_element(),
    )
    .into_any_element()
}

/// Current connection details and the most recent error.
fn status_card(
    context: &PageContext<'_>,
    tokens: &Tokens,
    cx: &mut gpui_kit::Context<JanusApp>,
) -> AnyElement {
    let locale = context.locale();
    let params = context.serial_params;
    let _ = cx;
    let mut body = div()
        .flex()
        .flex_col()
        .gap(crate::ui::design::text_space::SM)
        .child(section_label(
            tokens,
            t!("current_connection_title", locale = locale).to_string(),
        ));

    if context.active.connected {
        body = body
            .child(badge(
                tokens,
                BadgeTone::Ok,
                t!("port_status_connected", locale = locale).to_string(),
            ))
            .child(kv_row(
                tokens,
                t!("current_port", locale = locale).to_string(),
                context.active.port_name.clone(),
            ))
            .child(kv_row(
                tokens,
                t!("current_device_id", locale = locale).to_string(),
                context.active.device_id.to_string(),
            ))
            .child(kv_row(
                tokens,
                t!("current_frame", locale = locale).to_string(),
                format!(
                    "{} · {}",
                    frame_summary(params, locale),
                    frame_shorthand(params)
                ),
            ));
    } else {
        body = body
            .child(badge(
                tokens,
                BadgeTone::Neutral,
                t!("current_connection_none", locale = locale).to_string(),
            ))
            .child(kv_row(
                tokens,
                t!("current_port", locale = locale).to_string(),
                context.active.port_name.clone(),
            ));
    }

    if context.mock() {
        body = body.child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(
                    t!("mock_port_hint", locale = locale).to_string(),
                )),
        );
    }

    if let Some(error) = context.last_error {
        body = body
            .child(divider(tokens))
            .child(section_label(
                tokens,
                t!("recent_error_title", locale = locale).to_string(),
            ))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(tokens.danger))
                    .child(Label::new(error.to_owned())),
            );
    }

    card(tokens, None, body.into_any_element()).into_any_element()
}
pub(crate) use models::frame_summary as live_frame;
