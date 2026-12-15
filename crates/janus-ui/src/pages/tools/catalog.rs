//! Two catalog levels within the pinned Tools tab.
use super::*;
use crate::components::app_icon::{Icon, IconId};
use crate::ui::grid::{Columns, Grid};
const CRC_VIOLET: usize = 3;
const CODEC_TEAL: usize = 5;
pub(super) const JOB_MIN_WIDTH: f32 = 280.;
pub(super) const JOB_FONT_GROWTH: f32 = 8.;
const TILE_MIN_EN: f32 = 348.;
const TILE_MIN_ZH: f32 = 304.;
const TILE_FONT_GROWTH: f32 = 6.;
const TILE_GLYPH: f32 = 19.;
const TILE_TITLE: f32 = 16.;
const EXAMPLE_HEIGHT: f32 = 46.;
const EXAMPLE_TEXT: f32 = 17.;
const DIRECTORY_TITLE: f32 = 22.;
pub(super) const LOCAL_RAIL_MIN: f32 = 144.;
const LOCAL_RAIL_TEXT: f32 = 13.;
fn glyph(tool: Tool) -> Icon {
    match tool {
        Hex => Icon::new(IconId::Code),
        Crc => Icon::new(IconId::Hash),
        Rate => Icon::new(IconId::Pulse),
        Timer => Icon::new(IconId::Time),
        Codec => Icon::new(IconId::Barcode),
        Record => Icon::new(IconId::History),
        Queue => Icon::new(IconId::Queue),
        Ota | Goodix => Icon::new(IconId::Ota),
        Factory => Icon::new(IconId::Factory),
        Loopback => Icon::new(IconId::Loopback),
        Batch => Icon::new(IconId::Terminal),
        Catalog => Icon::new(IconId::Tools),
        DeviceCatalog => Icon::new(IconId::Connection),
    }
}
// Example text sits on the recessed tile. Preserve the palette only if readable.
fn example_ink(t: Tokens, preferred: u32) -> u32 {
    let threshold = if t.ink == t.ink_muted { 7.0 } else { 4.5 };
    if crate::ui::contrast(preferred, t.background) >= threshold {
        preferred
    } else {
        t.ink
    }
}
fn example(tool: Tool, en: bool, t: Tokens) -> (&'static str, &'static str, u32) {
    match tool {
        Hex => ("48 69", "Hi", t.accent),
        Crc => ("123456789", "0x4B37", t.chart_colors()[CRC_VIOLET]),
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
        Codec => ("Hi  /  UTF-8", "SGk=", t.chart_colors()[CODEC_TEAL]),
        _ => ("", "", t.accent),
    }
}
#[inline(never)]
fn title_line(tool: Tool, label: &'static str, color: u32, t: Tokens) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(space::MD))
        .child(
            div()
                .size(px(control::FORM))
                .rounded(crate::ui::design::corner::LG)
                .bg(rgb(t.background))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(tool).size(px(TILE_GLYPH)).text_color(rgb(color))),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(TILE_TITLE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(
            Icon::new(IconId::Right)
                .size(px(control::INLINE_ICON))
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
    let (tool, title, _) = CATALOG[index];
    let label = labels::label(en, title);
    let (left, right, color) = example(tool, en, t);
    let color = example_ink(t, color);
    let mut el = div()
        .id(("tool-tile", index))
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(space::MD))
        .justify_between()
        .p(px(space::LG))
        .rounded(crate::ui::design::corner::LG)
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
        .child(title_line(tool, label, color, t));
    if hardware {
        return el.into_any_element();
    }
    if index < 5 {
        el = el.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .rounded(crate::ui::design::corner::MD)
                .bg(rgb(t.background))
                .h(px(EXAMPLE_HEIGHT))
                .px(px(space::MD))
                .child(div().text_sm().child(left))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(EXAMPLE_TEXT))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color))
                        .child(right),
                ),
        );
    } else {
        // Job cards already describe the operation. Leave the safety boundary
        // in the shared heading rather than repeat a third line per card.
        el = el.p(px(space::SM)).gap(px(space::XS));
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
        .gap(px(space::MD))
        .justify_between()
        .p(px(space::LG))
        .rounded(crate::ui::design::corner::LG)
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
                .gap(px(space::SM))
                .min_h(px(EXAMPLE_HEIGHT))
                .child(
                    div()
                        .id("device-tools")
                        .flex()
                        .items_center()
                        .gap(px(space::SM))
                        .px(px(space::MD))
                        .h(px(control::FORM))
                        .rounded(crate::ui::design::corner::MD)
                        .bg(rgb(t.accent))
                        .text_color(rgb(t.accent_ink))
                        .role(Role::Button)
                        .tab_index(0)
                        .cursor_pointer()
                        .border_2()
                        .border_color(rgb(t.accent))
                        .hover(move |s| s.border_color(rgb(t.accent_ink)))
                        .focus(move |s| s.border_color(rgb(t.ink)))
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
                                .size(px(control::INLINE_ICON))
                                .text_color(rgb(t.accent_ink)),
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
const DIRECTORY_INSET: f32 = space::MD;
fn directory_grid(area: f32) -> Grid {
    Grid::new(area - 2. * DIRECTORY_INSET, Columns::Twelve)
}
fn job_columns(area: f32, font: u8) -> usize {
    let min = JOB_MIN_WIDTH + f32::from(font.saturating_sub(14)) * JOB_FONT_GROWTH;
    if directory_grid(area).span(6) >= min {
        2
    } else {
        1
    }
}
fn catalog_columns(area: f32, en: bool, font: u8) -> usize {
    let min = (if en { TILE_MIN_EN } else { TILE_MIN_ZH })
        + f32::from(font.saturating_sub(14)) * TILE_FONT_GROWTH;
    if directory_grid(area).span(6) >= min {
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
        .gap(px(space::SM))
        .items_center()
        .border_b_1()
        .border_color(rgb(t.line))
        .pb(px(space::SM))
        .child(
            Icon::new(IconId::Tools)
                .size(px(control::INLINE_ICON))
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
    let grid = directory_grid(area);
    let columns = if device {
        job_columns(area, font)
    } else {
        catalog_columns(area, en, font)
    };
    let gap = grid.gutter();
    let mut page = div().flex().flex_col().gap(px(gap)).px(px(DIRECTORY_INSET));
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
        page = page.child(top);
    }
    page = page.child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .py(px(space::XS))
            .child(
                div()
                    .text_size(px(DIRECTORY_TITLE))
                    .font_weight(FontWeight::BOLD)
                    .child(if device {
                        if en { "Device jobs" } else { "设备任务" }
                    } else {
                        title
                    }),
            ),
    );
    for line in directory_order(device, hardware).chunks(columns) {
        let mut row = div().flex().flex_shrink_0().gap(px(gap));
        for &index in line {
            let item = if index == CATALOG.len() {
                gateway(en, t, cx).into_any_element()
            } else {
                tile(index, en, t, hardware, cx)
            };
            row = row.child(
                div()
                    .flex()
                    .min_w_0()
                    .flex_shrink_0()
                    .w(px(grid.span(12 / columns)))
                    .child(item),
            );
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
    width: f32,
    split: bool,
    show_device_jobs: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let mut rail = div()
        .flex()
        .when(split, |rail| rail.flex_col())
        .when(!split, |rail| rail.flex_wrap().items_center())
        .gap(px(space::SM))
        .p(px(space::SM))
        .bg(rgb(t.background))
        .rounded(crate::ui::design::corner::MD)
        .w(px(width))
        .flex_shrink_0()
        .child(note(&t, if en { "Local tools" } else { "本地计算" }));
    for (index, &(tool, label, _)) in CATALOG[..5].iter().enumerate() {
        let title = labels::label(en, label);
        let mut item = div()
            .id(("local-tool", index))
            .flex()
            .items_center()
            .gap(px(space::SM))
            .rounded(crate::ui::design::corner::MD)
            .px(px(space::SM))
            .h(px(control::FORM))
            .text_size(px(LOCAL_RAIL_TEXT))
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
            .child(glyph(tool).size(px(control::INLINE_ICON)))
            .child(title);
        if active == tool {
            item = item
                .bg(rgb(t.accent_soft))
                .text_color(rgb(t.accent))
                .font_weight(FontWeight::SEMIBOLD)
        }
        rail = rail.child(item);
    }
    rail.when(show_device_jobs, |rail| {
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
    })
}

const DEVICE_GATEWAY: usize = CATALOG.len();
fn directory_order(device: bool, hardware: bool) -> &'static [usize] {
    if hardware {
        &[0, 1, 2, 3, 4, 7, 10]
    } else if device {
        &[7, 10, 8, 9, 5, 11, 6]
    } else {
        &[0, 1, 2, 3, 4, DEVICE_GATEWAY]
    }
}
#[cfg(test)]
mod layout_tests {
    use super::{catalog_columns, directory_order, job_columns};
    #[test]
    fn examples_stay_legible_on_the_tile_in_both_contrast_modes() {
        use super::{Codec, Crc, Hex, Rate, Timer, Tokens, example, example_ink};
        for base in [Tokens::LIGHT, Tokens::DARK] {
            for high in [false, true] {
                let t = base.with_appearance(base.accent, high);
                for tool in [Hex, Crc, Rate, Timer, Codec] {
                    let color = example_ink(t, example(tool, true, t).2);
                    assert!(
                        crate::ui::contrast(color, t.background) >= if high { 7. } else { 4.5 }
                    );
                }
            }
        }
    }
    #[test]
    fn device_demos_are_only_available_in_mock_mode() {
        assert_eq!(directory_order(false, true), &[0, 1, 2, 3, 4, 7, 10]);
        assert_eq!(directory_order(true, true), directory_order(false, true));
        assert!(directory_order(false, false).contains(&super::CATALOG.len()));
        assert!(directory_order(true, false).contains(&7));
    }
    #[test]
    fn jobs_fit_in_pairs_at_compact_width_but_allow_larger_type() {
        assert_eq!(job_columns(618., 14), 2);
        assert_eq!(job_columns(593., 14), 1);
        assert_eq!(job_columns(618., 20), 1);
    }
    #[test]
    fn catalog_reserves_both_insets_and_card_gap() {
        assert_eq!(catalog_columns(618., false, 14), 1);
        assert_eq!(catalog_columns(650., false, 14), 2);
        assert_eq!(catalog_columns(716., true, 14), 1);
        assert_eq!(catalog_columns(762., true, 14), 2);
        assert_eq!(catalog_columns(762., true, 20), 1);
        assert_eq!(catalog_columns(1018., true, 20), 2);
    }
}
