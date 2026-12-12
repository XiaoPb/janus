//! 终端页：实时收发文本行、发送命令与清空。
//!
//! 当前为骨架版本：展示设备最近一行 RX/TX 并提供发送入口；多行滚动日志与
//! HEX 视图在 Task 6.3 完善。

use gpui_kit::{
    IntoElement, ParentElement, Styled, component::button::Button, component::label::Label, div,
};
use rust_i18n::t;

use super::PageContext;

/// 渲染终端页。
pub fn render(
    context: &PageContext<'_>,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> gpui_kit::AnyElement {
    let locale = context.locale();
    let device_id = context.active.device_id;
    let connected = context.active.connected;
    let rx = context
        .view
        .map(|view| view.latest_rx.clone())
        .filter(|line| !line.is_empty())
        .unwrap_or_else(|| t!("waiting_stub", locale = locale).to_string());
    let tx = context
        .view
        .map(|view| view.latest_tx.clone())
        .filter(|line| !line.is_empty());

    let mut page = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(Label::new(t!("live_textline", locale = locale).to_string()))
        .child(Label::new(rx))
        .child(Label::new(tx.map_or_else(
            || t!("waiting_tx", locale = locale).to_string(),
            |line| t!("last_sent", locale = locale, line = line).to_string(),
        )));

    if connected {
        page = page.child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("send-stub-command")
                        .label(t!("send_stub", locale = locale).to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(error) = this.send_line(device_id, "Janus ping") {
                                this.set_last_error(error.to_string());
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("clear-terminal")
                        .label(t!("clear_terminal", locale = locale).to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.clear_terminal(device_id);
                            cx.notify();
                        })),
                ),
        );
    } else {
        page = page.child(
            Button::new("goto-connect")
                .label(t!("connect_device", locale = locale).to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.goto(super::Route::Connect);
                    cx.notify();
                })),
        );
    }

    if let Some(error) = context.last_error {
        page = page.child(Label::new(error.to_owned()));
    }
    page.into_any_element()
}
