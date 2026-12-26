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
fn glyph(tool: Tool) -> Icon {
    Icon::new(glyph_id(tool))
}

pub(super) fn glyph_id(tool: Tool) -> IconId {
    match tool {
        Hex => IconId::Code,
        Crc => IconId::Hash,
        Rate => IconId::Pulse,
        Timer => IconId::Time,
        Codec => IconId::Barcode,
        Record => IconId::History,
        Queue => IconId::Queue,
        Ota | Goodix => IconId::Ota,
        Factory => IconId::Factory,
        Loopback => IconId::Loopback,
        Batch => IconId::Terminal,
        Automation => IconId::Queue,
        Catalog => IconId::Tools,
        DeviceCatalog => IconId::Connection,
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
fn title_line(
    tool: Tool,
    label: &'static str,
    color: u32,
    t: Tokens,
    glass: &crate::theme::glass::Glass,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(space::MD))
        .child(
            div()
                .size(px(control::FORM))
                .rounded(crate::ui::design::corner::LG)
                .bg(rgb(t.background))
                .when(glass.translucent(), |el| {
                    glass.style(el, t, crate::theme::glass::Layer::Preview)
                })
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub(super) enum CatalogLevel {
    Hardware,
    DemoTools,
    DemoJobs,
}
impl CatalogLevel {
    pub(super) fn of(device: bool, hardware: bool) -> Self {
        if hardware {
            Self::Hardware
        } else if device {
            Self::DemoJobs
        } else {
            Self::DemoTools
        }
    }
    pub(super) fn available(self) -> &'static [usize] {
        directory_order(self == Self::DemoJobs, self == Self::Hardware)
    }
}

pub(super) fn stable_id(tool: Tool) -> &'static str {
    match tool {
        Hex => "hex",
        Crc => "crc",
        Rate => "rate",
        Timer => "timer",
        Codec => "codec",
        Record => "record",
        Queue => "queue",
        Ota => "smp-ota",
        Factory => "factory",
        Loopback => "loopback",
        Goodix => "goodix-ota",
        Batch => "batch",
        Automation => "automation",
        Catalog => "catalog",
        DeviceCatalog => "device-jobs",
    }
}

fn ordered_indices(level: CatalogLevel, saved: &[String]) -> Vec<usize> {
    let defaults = level.available();
    let mut indices = Vec::with_capacity(defaults.len());
    for id in saved {
        if let Some(index) = defaults.iter().copied().find(|&i| {
            CATALOG
                .get(i)
                .is_some_and(|(tool, _, _)| stable_id(*tool) == id)
        }) && !indices.contains(&index)
        {
            indices.push(index);
        }
    }
    for &index in defaults {
        if !indices.contains(&index) {
            indices.push(index);
        }
    }
    indices
}

fn reordered_ids(
    level: CatalogLevel,
    saved: &[String],
    from: usize,
    to: usize,
) -> Option<Vec<String>> {
    if from == to || from == DEVICE_GATEWAY || to == DEVICE_GATEWAY {
        return None;
    }
    let mut order = ordered_indices(level, saved);
    let from = order.iter().position(|&i| i == from)?;
    let to = order.iter().position(|&i| i == to)?;
    let tool = order.remove(from);
    order.insert(to, tool);
    Some(
        order
            .into_iter()
            .filter_map(|i| CATALOG.get(i))
            .map(|(tool, _, _)| stable_id(*tool).to_owned())
            .collect(),
    )
}

#[derive(Clone, Copy)]
struct ToolDrag {
    level: CatalogLevel,
    index: usize,
}
struct ToolDragPreview {
    label: SharedString,
    tokens: Tokens,
}
impl Render for ToolDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded(crate::ui::design::corner::LG)
            .border_1()
            .border_color(rgb(self.tokens.accent))
            .bg(rgb(self.tokens.surface))
            .text_color(rgb(self.tokens.ink))
            .p(px(space::SM))
            .child(self.label.clone())
    }
}

#[inline(never)]
fn tile(
    index: usize,
    level: CatalogLevel,
    en: bool,
    t: Tokens,
    hardware: bool,
    glass: &crate::theme::glass::Glass,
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
        .when(glass.translucent(), |el| {
            glass.decorate_curved(
                el,
                t,
                crate::theme::glass::Layer::Panel,
                px(16.),
                level as usize * 1000 + index,
            )
        })
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .cursor_pointer()
        .hover(move |s| s.border_color(rgb(t.accent)))
        .focus(move |s| s.border_color(rgb(t.accent)).border_2())
        .on_drag(ToolDrag { level, index }, move |_: &ToolDrag, _, _, cx| {
            cx.new(|_| ToolDragPreview {
                label: label.into(),
                tokens: t,
            })
        })
        .drag_over(move |style, drag: &ToolDrag, _, _| {
            if drag.level == level && drag.index != index {
                style.border_color(rgb(t.accent))
            } else {
                style
            }
        })
        .on_drop(cx.listener(move |app, drag: &ToolDrag, _, cx| {
            let hardware = !app.is_mock();
            let active = app.toolbox.active;
            if app.route != crate::Route::Tools
                || drag.level != level
                || CatalogLevel::of(active == DeviceCatalog, hardware) != level
                || !matches!(active, Catalog | DeviceCatalog)
            {
                return;
            }
            let group = level as usize;
            if let Some(order) = reordered_ids(
                level,
                &app.preferences.applied().toolbox_order[group],
                drag.index,
                index,
            ) {
                app.preferences.remember_toolbox_order(group, order);
                cx.notify();
            }
        }))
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
        .child(title_line(tool, label, color, t, glass));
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
                .when(glass.translucent(), |el| {
                    glass.style(el, t, crate::theme::glass::Layer::Preview)
                })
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
fn gateway(
    en: bool,
    t: Tokens,
    glass: &crate::theme::glass::Glass,
    cx: &mut Context<JanusApp>,
) -> Div {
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
        .when(glass.translucent(), |el| {
            glass.decorate_curved(el, t, crate::theme::glass::Layer::Panel, px(16.), 9999)
        })
        .child(
            div()
                .id("device-jobs-tile")
                .cursor_pointer()
                .on_click(cx.listener(|app, _, w, cx| app.toolbox.open(DeviceCatalog, 0, w, cx)))
                .child(title_line(DeviceCatalog, name, t.accent, t, glass)),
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
#[allow(clippy::too_many_arguments)] // Keep the catalog layout and material inputs explicit.
pub(super) fn directory(
    level: CatalogLevel,
    en: bool,
    t: Tokens,
    area: f32,
    font: u8,
    saved: &[Vec<String>; 3],
    glass: crate::theme::glass::Glass,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let device = level == CatalogLevel::DemoJobs;
    let hardware = level == CatalogLevel::Hardware;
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
                .neutral_outline(),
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
    for line in ordered_indices(level, &saved[level as usize]).chunks(columns) {
        let mut row = div().flex().flex_shrink_0().gap(px(gap));
        for &index in line {
            let item = if index == CATALOG.len() {
                gateway(en, t, &glass, cx).into_any_element()
            } else {
                tile(index, level, en, t, hardware, &glass, cx)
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

const DEVICE_GATEWAY: usize = CATALOG.len();
fn directory_order(device: bool, hardware: bool) -> &'static [usize] {
    if hardware {
        &[7, 12, 10, 8, 0, 1, 2, 3, 4]
    } else if device {
        &[7, 10, 8, 9, 5, 11, 6]
    } else {
        &[0, 1, 2, 3, 4, 12, DEVICE_GATEWAY]
    }
}
#[cfg(test)]
mod layout_tests {
    use super::{catalog_columns, directory_order, job_columns};
    #[test]
    fn search_catalog_respects_real_toolbox_availability() {
        use super::Toolbox;
        let real: Vec<_> = Toolbox::search_catalog(true)
            .into_iter()
            .map(|e| e.alias)
            .collect();
        assert_eq!(
            real,
            [
                "smp-ota",
                "automation",
                "goodix-ota",
                "factory",
                "hex",
                "crc",
                "rate",
                "timer",
                "codec"
            ]
        );
        let demo: Vec<_> = Toolbox::search_catalog(false)
            .into_iter()
            .map(|e| e.alias)
            .collect();
        assert!(demo.contains(&"queue"));
        assert!(demo.contains(&"factory"));
    }

    #[test]
    fn hardware_toolbox_default_matches_reference_row_major() {
        use super::{CATALOG, CatalogLevel, ordered_indices, stable_id};
        let keys = |saved: &[String]| {
            ordered_indices(CatalogLevel::Hardware, saved)
                .into_iter()
                .map(|i| stable_id(CATALOG[i].0))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            keys(&[]),
            [
                "smp-ota",
                "automation",
                "goodix-ota",
                "factory",
                "hex",
                "crc",
                "rate",
                "timer",
                "codec"
            ]
        );
        assert_eq!(
            &keys(&["timer".into(), "crc".into(), "hex".into()])[..3],
            &["timer", "crc", "hex"]
        );
    }

    #[test]
    fn tool_order_uses_stable_ids_and_keeps_catalog_boundaries() {
        use super::{CatalogLevel, ordered_indices, reordered_ids};
        let original = vec![
            "timer".into(),
            "retired".into(),
            "timer".into(),
            "hex".into(),
            "crc".into(),
            "queue".into(),
        ];
        let main = CatalogLevel::Hardware;
        assert_eq!(&ordered_indices(main, &original)[..3], &[3, 0, 1]);
        assert_eq!(
            &reordered_ids(main, &original, 3, 1).unwrap()[..3],
            &["hex", "crc", "timer"]
        );
        assert_eq!(
            &reordered_ids(main, &original, 1, 3).unwrap()[..3],
            &["crc", "timer", "hex"]
        );
        assert!(reordered_ids(main, &original, 6, 3).is_none());
        assert!(reordered_ids(main, &original, 3, 3).is_none());
        let demo = CatalogLevel::DemoTools;
        assert_eq!(
            ordered_indices(demo, &original).last(),
            Some(&super::DEVICE_GATEWAY)
        );
    }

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
        assert_eq!(directory_order(false, true), &[7, 12, 10, 8, 0, 1, 2, 3, 4]);
        assert!(
            !directory_order(false, true)
                .iter()
                .any(|i| [6, 9, 11].contains(i))
        );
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
