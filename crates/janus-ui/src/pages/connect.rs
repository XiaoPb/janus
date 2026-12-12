//! 连接页：端口列表、连接参数、最近连接与状态提示。
//!
//! 这一版仍是「骨架接线版」：结构、文案与交互入口都到位，视觉细节随
//! Task 6.1 的组件基座一起升级。

use gpui_kit::{
    IntoElement, ParentElement, Styled, component::button::Button, component::label::Label, div,
    rgb,
};
use rust_i18n::t;

use super::PageContext;

/// 渲染连接页。
pub fn render(
    context: &PageContext<'_>,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> gpui_kit::AnyElement {
    let locale = context.locale();
    let active = context.active;
    let service = context.service;
    let mock = context.mock();
    let ports = context.available_ports;
    let connected = active.connected;

    let list_title = if mock {
        t!("mock_serial_devices", locale = locale).to_string()
    } else {
        t!("serial_devices", locale = locale).to_string()
    };
    let backend = if mock {
        t!("backend_mock", locale = locale).to_string()
    } else {
        t!("backend_hardware", locale = locale).to_string()
    };

    let mut port_rows = div().flex().flex_col().gap_2();
    if ports.is_empty() {
        port_rows = port_rows.child(Label::new(
            t!("no_serial_port", locale = locale).to_string(),
        ));
    }
    for port in ports {
        let taken_by_other = service
            .settings()
            .recent_connections()
            .iter()
            .any(|recent| recent.port_name == port.port_name && port.port_name != active.port_name);
        let mut row = div()
            .flex()
            .justify_between()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(if port.port_name == active.port_name {
                if context.theme == janus_services::ThemeMode::Dark {
                    0x262626
                } else {
                    0xe5f1fb
                }
            } else {
                if context.theme == janus_services::ThemeMode::Dark {
                    0x1a1a1a
                } else {
                    0xfbfbfb
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(Label::new(port.port_name.clone()))
                    .child(
                        div().text_xs().child(Label::new(
                            port.product
                                .clone()
                                .or_else(|| port.manufacturer.clone())
                                .unwrap_or_else(|| t!("bits_setting", locale = locale).to_string()),
                        )),
                    ),
            );
        if port.port_name == active.port_name {
            row = row.child(
                Button::new(format!("toggle-connection-{}", port.port_name)).label(if connected {
                    t!("disconnect_device", locale = locale).to_string()
                } else {
                    t!("connect_device", locale = locale).to_string()
                }),
            );
        } else if taken_by_other {
            row = row.child(Label::new(
                t!("device_connected", locale = locale).to_string(),
            ));
        } else {
            let port_name = port.port_name.clone();
            row = row.child(
                Button::new(format!("select-port-{}", port.port_name))
                    .label(t!("connect_device", locale = locale).to_string())
                    .compact()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_port(port_name.clone());
                        cx.notify();
                    })),
            );
        }
        port_rows = port_rows.child(row);
    }

    let details = if connected {
        t!(
            "connected_device",
            locale = locale,
            port = active.port_name.clone(),
            device_id = active.device_id,
            bits = t!("bits_setting", locale = locale)
        )
        .to_string()
    } else {
        t!(
            "disconnected_device",
            locale = locale,
            port = active.port_name.clone()
        )
        .to_string()
    };

    let connect_button = Button::new("toggle-device-connection")
        .label(if connected {
            t!("disconnect_device", locale = locale).to_string()
        } else {
            t!("connect_device", locale = locale).to_string()
        })
        .on_click(cx.listener(|this, _, _, cx| {
            if let Err(error) = this.toggle_active_connection() {
                this.set_last_error(error.to_string());
            }
            cx.notify();
        }));

    let rescan_button = Button::new("rescan-ports")
        .label(t!("rescan_ports", locale = locale).to_string())
        .on_click(cx.listener(|this, _, _, cx| {
            this.rescan_ports();
            cx.notify();
        }));

    let mut page = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(Label::new(list_title))
        .child(port_rows)
        .child(
            div()
                .flex()
                .gap_2()
                .child(connect_button)
                .child(rescan_button),
        )
        .child(Label::new(details))
        .child(Label::new(
            t!("backend_name", locale = locale, mode = backend).to_string(),
        ))
        .child(Label::new(
            t!("serial_mode_hint", locale = locale).to_string(),
        ));

    if let Some(error) = context.scan_error {
        page = page.child(Label::new(
            t!("serial_scan_failed", locale = locale, message = error).to_string(),
        ));
    }
    if let Some(error) = context.last_error {
        page = page.child(Label::new(error.to_owned()));
    }
    page.into_any_element()
}
