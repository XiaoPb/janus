//! Two catalog levels within the pinned Tools tab.
use super::*;
use crate::components::app_icon::{Icon, IconId};
fn icon(key: &str, fallback: IconId) -> Icon {
    Icon::new(key.parse().unwrap_or(fallback))
}
fn glyph(tool: Tool) -> Icon {
    match tool {
        Hex => icon("Code", IconId::Protocols),
        Crc => icon("Hash", IconId::Terminal),
        Rate => icon("Pulse", IconId::Plot),
        Timer => Icon::new(IconId::Time),
        Codec => icon("Barcode", IconId::Protocols),
        Record => Icon::new(IconId::History),
        Queue => Icon::new(IconId::Tools),
        Ota => Icon::new(IconId::Export),
        Factory => Icon::new(IconId::Success),
        Loopback => Icon::new(IconId::Retry),
        Batch => Icon::new(IconId::Terminal),
        _ => Icon::new(IconId::Uart),
    }
}
fn example(tool: Tool, en: bool, t: Tokens) -> (&'static str, &'static str, u32) {
    match tool {
        Hex => ("48 69", "Hi", t.accent),
        Crc => (
            "123456789",
            "0x4B37",
            if t.ink == Tokens::DARK.ink {
                0xb699ff
            } else {
                0x7450ce
            },
        ),
        Rate => (
            if en {
                "8 MHz / 69 · 115,200 baud"
            } else {
                "8 MHz / 总分频 69 · 115,200 baud"
            },
            "+0.64%",
            t.ok,
        ),
        Timer => (if en { "Paused" } else { "已暂停" }, "00:12:34.560", t.warn),
        Codec => (
            "Hi  /  UTF-8",
            "SGk=",
            if t.ink == Tokens::DARK.ink {
                0x54d3df
            } else {
                0x007f92
            },
        ),
        _ => ("", "", t.accent),
    }
}
#[inline(never)]
fn title_line(tool: Tool, label: &'static str, color: u32, t: Tokens) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .size(px(34.))
                .rounded_lg()
                .bg(rgb(t.background))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(tool).size(px(19.)).text_color(rgb(color))),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(
            icon("Right", IconId::Expand)
                .size(px(16.))
                .text_color(rgb(t.ink_muted)),
        )
}
#[inline(never)]
fn tile(index: usize, en: bool, t: Tokens, cx: &mut Context<JanusApp>) -> AnyElement {
    let (tool, title, desc) = CATALOG[index];
    let label = labels::label(en, title);
    let (left, right, color) = example(tool, en, t);
    let mut el = div()
        .id(("tool-tile", index))
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_3()
        .justify_between()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.surface))
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .cursor_pointer()
        .hover(move |s| s.border_color(rgb(t.accent)))
        .focus(move |s| s.border_color(rgb(t.accent)).border_2())
        .on_click(cx.listener(move |app, _, w, cx| app.toolbox.open(tool, 0, w, cx)))
        .on_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space")
                && !e.is_held
                && e.keystroke.modifiers == Modifiers::default()
            {
                app.toolbox.open(tool, 0, w, cx);
                cx.stop_propagation();
            }
        }))
        .child(title_line(tool, label, color, t))
        .child(note(&t, labels::label(en, desc)));
    if index < 5 {
        el = el.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .rounded_md()
                .bg(rgb(t.background))
                .h(px(46.))
                .px_3()
                .child(div().text_sm().child(left))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color))
                        .child(right),
                ),
        );
    } else {
        let text = match tool {
            Record => {
                if en {
                    "Raw segments / Index / Replay"
                } else {
                    "原始段 / 索引 / 只读回放"
                }
            }
            Queue => {
                if en {
                    "Progress / Logs / Cancel"
                } else {
                    "任务状态 / 日志 / 取消"
                }
            }
            Ota => {
                if en {
                    "Firmware / Target / Recovery"
                } else {
                    "固件 / 目标 / 恢复"
                }
            }
            Factory => {
                if en {
                    "Plan / Limits / Results"
                } else {
                    "测试计划 / 阈值 / 判定"
                }
            }
            Loopback => "RTT / 100 × 64 B",
            _ => "YAML / 1–3",
        };
        el = el.child(
            div()
                .border_t_1()
                .border_color(rgb(t.line))
                .pt_2()
                .text_sm()
                .text_color(rgb(t.ink_muted))
                .child(text),
        );
    }
    el.into_any_element()
}
#[inline(never)]
fn gateway(en: bool, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let name = if en { "Device jobs" } else { "设备任务" };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_3()
        .justify_between()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.surface))
        .child(
            div()
                .id("device-jobs-tile")
                .cursor_pointer()
                .on_click(cx.listener(|app, _, w, cx| app.toolbox.open(DeviceCatalog, 0, w, cx)))
                .child(title_line(DeviceCatalog, name, t.accent, t)),
        )
        .child(note(
            &t,
            if en {
                "Update, test, loopback, replay and batch commands"
            } else {
                "固件升级、产测、回环、记录与回放、批量命令"
            },
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .min_h(px(46.))
                .child(
                    div()
                        .id("device-tools")
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .h(px(32.))
                        .rounded_md()
                        .bg(rgb(Tokens::LIGHT.accent))
                        .text_color(rgb(0xffffff))
                        .role(Role::Button)
                        .tab_index(0)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0x005da6)))
                        .focus(move |s| s.border_2().border_color(rgb(t.ink)))
                        .on_click(
                            cx.listener(|app, _, w, cx| app.toolbox.open(DeviceCatalog, 0, w, cx)),
                        )
                        .on_key_down(cx.listener(|app, e: &KeyDownEvent, w, cx| {
                            if matches!(e.keystroke.key.as_str(), "enter" | "space")
                                && !e.is_held
                                && e.keystroke.modifiers == Modifiers::default()
                            {
                                app.toolbox.open(DeviceCatalog, 0, w, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(if en {
                            "View jobs"
                        } else {
                            "查看设备任务"
                        })
                        .child(
                            icon("Right", IconId::Expand)
                                .size(px(16.))
                                .text_color(rgb(0xffffff)),
                        ),
                )
                .child(go(
                    "tool-logs",
                    0,
                    Queue,
                    if en {
                        "Queue & logs"
                    } else {
                        "任务队列与日志"
                    },
                    cx,
                )),
        )
}
const DIRECTORY_INSET: f32 = 24.;
const TILE_GAP: f32 = 18.;
fn catalog_columns(area: f32, en: bool, font: u8) -> usize {
    let min_tile = (if en { 348. } else { 304. }) + f32::from(font.saturating_sub(14)) * 6.;
    let inner = area - 2. * DIRECTORY_INSET;
    if inner >= 2. * min_tile + TILE_GAP {
        2
    } else {
        1
    }
}

#[inline(never)]
pub(super) fn directory(
    device: bool,
    en: bool,
    t: Tokens,
    area: f32,
    font: u8,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let title = if en { "Toolbox" } else { "工具箱" };
    let mut top = div()
        .flex()
        .flex_wrap()
        .gap_2()
        .items_center()
        .border_b_1()
        .border_color(rgb(t.line))
        .pb_2()
        .child(
            Icon::new(IconId::Tools)
                .size(px(16.))
                .text_color(rgb(t.ink_muted)),
        );
    if device {
        top = top.child(
            go(
                "catalog-back",
                0,
                Catalog,
                if en {
                    "‹ All tools"
                } else {
                    "‹ 工具目录"
                },
                cx,
            )
            .ghost(),
        );
    } else {
        top = top.child(if en { "All tools" } else { "工具目录" });
    }
    let mut page = div()
        .flex()
        .flex_col()
        .gap(px(TILE_GAP))
        .px(px(DIRECTORY_INSET - 12.)) // shell supplies p_3
        .child(top.child(div().flex_1()).child(note(
            &t,
            if en {
                "Local tools and simulated jobs"
            } else {
                "离线计算与设备任务 / 模拟数据"
            },
        )))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .py_1()
                .child(
                    div()
                        .text_size(px(22.))
                        .font_weight(FontWeight::BOLD)
                        .child(if device {
                            if en { "Device jobs" } else { "设备任务" }
                        } else {
                            title
                        }),
                )
                .child(note(
                    &t,
                    match (device, en) {
                        (false, false) => "5 个本地工具 · 5 个设备任务",
                        (false, true) => "5 local tools · 5 device jobs",
                        (true, true) => "Simulated · No hardware access",
                        _ => "仅模拟 · 不访问硬件",
                    },
                )),
        );
    let order = if device {
        [7, 8, 9, 5, 10, 6]
    } else {
        [0, 1, 2, 3, 4, 11]
    };
    for line in order.chunks(catalog_columns(area, en, font)) {
        let mut row = div().flex().flex_shrink_0().gap(px(TILE_GAP));
        for &index in line {
            row = if index == 11 {
                row.child(gateway(en, t, cx))
            } else {
                row.child(tile(index, en, t, cx))
            };
        }
        page = page.child(row);
    }
    page.into_any_element()
}

#[inline(never)]
pub(super) fn local_navigation(
    active: Tool,
    en: bool,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    let mut rail = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .bg(rgb(t.background))
        .rounded_md()
        .w(px(158.))
        .flex_shrink_0()
        .child(note(&t, if en { "Local tools" } else { "本地计算" }));
    for (index, &(tool, label, _)) in CATALOG[..5].iter().enumerate() {
        let title = labels::label(en, label);
        let mut item = div()
            .id(("local-tool", index))
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .px_2()
            .h(px(34.))
            .text_size(px(13.))
            .cursor_pointer()
            .tab_index(0)
            .role(Role::Button)
            .aria_label(title)
            .hover(move |s| s.bg(rgb(t.surface_hover)))
            .focus(move |s| s.border_1().border_color(rgb(t.accent)))
            .on_click(cx.listener(move |app, _, window, cx| app.toolbox.open(tool, 0, window, cx)))
            .on_key_down(cx.listener(move |app, e: &KeyDownEvent, window, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space")
                    && !e.is_held
                    && e.keystroke.modifiers == Modifiers::default()
                {
                    app.toolbox.open(tool, 0, window, cx);
                    cx.stop_propagation()
                }
            }))
            .child(glyph(tool).size(px(16.)))
            .child(title);
        if active == tool {
            item = item
                .bg(rgb(t.accent_soft))
                .text_color(rgb(t.accent))
                .font_weight(FontWeight::SEMIBOLD)
        }
        rail = rail.child(item);
    }
    rail.child(
        go(
            "switch-device",
            0,
            DeviceCatalog,
            if en {
                "Device jobs ›"
            } else {
                "浏览设备任务 ›"
            },
            cx,
        )
        .ghost(),
    )
}

#[cfg(test)]
mod layout_tests {
    use super::catalog_columns;
    #[test]
    fn catalog_reserves_both_insets_and_card_gap() {
        assert_eq!(catalog_columns(642., false, 14), 1);
        assert_eq!(catalog_columns(674., false, 14), 2);
        assert_eq!(catalog_columns(740., true, 14), 1);
        assert_eq!(catalog_columns(786., true, 14), 2);
        assert_eq!(catalog_columns(786., true, 20), 1);
        assert_eq!(catalog_columns(1042., true, 20), 2);
    }
}
