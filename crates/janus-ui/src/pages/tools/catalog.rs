//! Two catalog levels within the pinned Tools tab.
use super::*;
use crate::components::app_icon::{Icon, IconId};
fn glyph(tool: Tool) -> Icon {
    match tool {
        Hex => Icon::new(IconId::Code),
        Crc => Icon::new(IconId::Hash),
        Rate => Icon::new(IconId::Pulse),
        Timer => Icon::new(IconId::Time),
        Codec => Icon::new(IconId::Barcode),
        Record => Icon::new(IconId::History),
        Queue => Icon::new(IconId::Queue),
        Ota => Icon::new(IconId::Ota),
        Factory => Icon::new(IconId::Factory),
        Loopback => Icon::new(IconId::Loopback),
        Batch => Icon::new(IconId::Terminal),
        Catalog => Icon::new(IconId::Tools),
        DeviceCatalog => Icon::new(IconId::Connection),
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
            Icon::new(IconId::Right)
                .size(px(16.))
                .text_color(rgb(t.ink_muted)),
        )
}
#[inline(never)]
fn tile(
    index: usize,
    en: bool,
    t: Tokens,
    hardware: bool,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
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
    if hardware {
        return el.into_any_element();
    }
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
        // Job cards already describe the operation. Leave the safety boundary
        // in the shared heading rather than repeat a third line per card.
        el = el.p_2().gap_1();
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
                            Icon::new(IconId::Right)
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
const JOB_GAP: f32 = 10.;
fn job_columns(area: f32, font: u8) -> usize {
    let min = 280. + f32::from(font.saturating_sub(14)) * 8.;
    if area >= 2. * (DIRECTORY_INSET + min) + JOB_GAP {
        2
    } else {
        1
    }
}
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
    hardware: bool,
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
    let (columns, gap) = if device {
        (job_columns(area, font), JOB_GAP)
    } else {
        (catalog_columns(area, en, font), TILE_GAP)
    };
    let mut page = div()
        .flex()
        .flex_col()
        .gap(px(gap))
        .px(px(DIRECTORY_INSET - 12.)); // shell supplies p_3
    if device {
        page = page.child(
            top.child(div().flex_1()).child(
                go(
                    "device-queue",
                    0,
                    Queue,
                    labels::label(en, CATALOG[6].1),
                    cx,
                )
                .outline(),
            ),
        );
    } else {
        page = page.child(top.child(div().flex_1()).child(note(
            &t,
            if hardware {
                if en { "Local tools" } else { "本地计算" }
            } else if en {
                "Local tools and simulated jobs"
            } else {
                "离线计算与设备任务 / 模拟数据"
            },
        )));
    }
    page = page.child(
        div()
            .flex()
            .flex_wrap()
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
                if hardware {
                    if en {
                        "5 local tools"
                    } else {
                        "5 个本地工具"
                    }
                } else {
                    match (device, en) {
                        (false, false) => "5 个本地工具 · 5 个设备任务",
                        (false, true) => "5 local tools · 5 device jobs",
                        (true, true) => "Simulated · No hardware access",
                        _ => "仅模拟 · 不访问硬件",
                    }
                },
            )),
    );
    let order = if device {
        [7, 8, 9, 5, 10, 6]
    } else {
        [0, 1, 2, 3, 4, 11]
    };
    for line in order.chunks(columns) {
        let mut row = div().flex().flex_shrink_0().gap(px(gap));
        for &index in line {
            row = if index == 11 && hardware {
                row.child(div().flex_1().min_w_0().flex().flex_col().gap_3().p_4().rounded_lg().border_1().border_color(rgb(t.line)).bg(rgb(t.surface))
                    .child(title_line(DeviceCatalog,if en{"Device jobs"}else{"设备任务"},t.ink_muted,t))
                    .child(note(&t,if en{"Device jobs are not connected. Use the UART terminal for recording or the TCP page for local echo."}else{"设备任务尚未接入。串口录制请使用终端，本机回显请使用 TCP 连接页。"}))
                    .child(Button::new("device-tools").label(if en{"View jobs"}else{"查看设备任务"}).disabled(true)))
            } else if index == 11 {
                row.child(gateway(en, t, cx))
            } else {
                row.child(tile(index, en, t, hardware, cx))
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
    use super::{catalog_columns, job_columns};
    #[test]
    fn jobs_fit_in_pairs_at_compact_width_but_allow_larger_type() {
        assert_eq!(job_columns(642., 14), 2);
        assert_eq!(job_columns(617., 14), 1);
        assert_eq!(job_columns(642., 20), 1);
    }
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
