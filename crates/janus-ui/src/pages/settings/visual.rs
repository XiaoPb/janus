//! Section navigation and visual settings use the shared Tabler adapter.
use super::*;
use crate::components::{
    app_icon::{Icon, IconId},
    brand_mark::BrandMark,
};
use crate::privacy::show_policy;
use crate::ui::grid::{Columns, Grid};
use crate::{theme::glass, ui::design::glass as optics};
mod rail_metrics {
    pub const MIN_WIDTH: f32 = 184.;
    pub const BODY_MIN_WIDTH: f32 = 520.;
    pub const ROW: f32 = super::control::FORM;
    pub const MARKER_INSET: f32 = 3.;
    pub const MARKER_HEIGHT: f32 = 17.;
    pub const DIRTY_DOT: f32 = 5.;
}
mod preview_metrics {
    pub const TILE: f32 = 108.;
    pub const WINDOW_HEIGHT: f32 = 58.;
    pub const LABEL_HEIGHT: f32 = 23.;
    pub const CHECK_ICON: f32 = 14.;
    pub const MINI_GAP: f32 = 3.;
    pub const MINI_PAD: f32 = 5.;
    pub const MINI_LINE: f32 = 3.;
    pub const MINI_SWITCH_WIDTH: f32 = 13.;
    pub const MINI_SWITCH_HEIGHT: f32 = 6.;
    pub const HUE_MIN: f32 = 144.;
    pub const HUE_MAX: f32 = 288.;
    pub const HUE_HEIGHT: f32 = 22.;
    pub const SWATCH: f32 = 28.;
    pub const SWATCH_TARGET: f32 = SWATCH + 2. * super::space::XS;
    pub const SWATCH_GAP: f32 = super::space::XS;
}
const DIVIDER_ALPHA: u32 = 0x50;
type Cx<'a> = Context<'a, JanusApp>;
pub(super) const COLORS: [u32; 10] = [
    0x1265d7, 0x00765f, 0x7248c7, 0xb34d06, 0x5354ae, 0xad3977, 0xaf3436, 0x995800, 0x007f8b,
    0x526d80,
];
pub(super) fn word(en: bool, zh: &'static str, eng: &'static str) -> &'static str {
    if en { eng } else { zh }
}
fn glyph(id: IconId, col: u32) -> Icon {
    Icon::new(id)
        .size(px(control::INLINE_ICON))
        .text_color(rgb(col))
}
fn active_key(e: &KeyDownEvent) -> bool {
    !e.is_held
        && e.keystroke.modifiers == Modifiers::default()
        && matches!(e.keystroke.key.as_str(), "enter" | "space")
}
fn section_icon(section: Section) -> IconId {
    match section {
        Appearance => IconId::Theme,
        Language => IconId::Language,
        Terminal => IconId::Terminal,
        Connection => IconId::Connection,
        Plot => IconId::Plot,
        Storage => IconId::OpenFolder,
        Mcp => IconId::Robot,
        Shortcuts => IconId::Keyboard,
        About => IconId::Info,
    }
}
// GPUI already reports logical pixels. Resizing the outer rail must not
// change the Settings navigation or mutate the current category or draft.
fn rail_span(width: Pixels) -> Option<f32> {
    let grid = Grid::new(f32::from(width), Columns::Twelve);
    [(2, 10), (3, 9)].into_iter().find_map(|(rail, body)| {
        grid.fits(&[
            (rail, rail_metrics::MIN_WIDTH),
            (body, rail_metrics::BODY_MIN_WIDTH),
        ])
        .then(|| grid.span(rail))
    })
}
fn compact_rail(width: Pixels) -> bool {
    rail_span(width).is_none()
}
pub(super) fn rail_width(width: Pixels) -> Pixels {
    px(rail_span(width).unwrap_or(crate::ui::design::shell::RAIL_COMPACT_WIDTH))
}
fn category_target(index: usize, key: &str) -> Option<usize> {
    let last = SECTIONS.len() - 1;
    match key {
        "up" => Some(index.saturating_sub(1)),
        "down" => Some((index + 1).min(last)),
        "home" => Some(0),
        "end" => Some(last),
        _ => None,
    }
}
#[inline(never)]
pub(super) fn rail(
    locale: &'static str,
    t: Tokens,
    prefs: &Preferences,
    viewport_width: Pixels,
    cx: &mut Cx<'_>,
) -> Div {
    use gpui_kit::component::tooltip::Tooltip;
    let compact = compact_rail(viewport_width);
    let state = &prefs.state;
    // Keep the same handles after reflow. The whole list is one Tab stop;
    // navigation keys are local to these items, never the settings editors.
    let handles = prefs
        .category_focus
        .get_or_init(|| std::array::from_fn(|_| cx.focus_handle()));
    let hover = glass::hover_fill(t);
    let radius = glass::radius(crate::ui::design::corner::MD, optics::NAV_RADIUS);
    let selection = glass::motion::settings_layer(t);
    let liquid = selection.is_some();
    let mut nav = div()
        .relative()
        .children(selection)
        .flex()
        .flex_col()
        .gap(px(space::XXS))
        .p(px(space::SM))
        .w_full()
        .flex_shrink_0()
        .bg(crate::theme::glass::fill(
            t,
            t.background,
            crate::theme::glass::Layer::Preview,
        ))
        .rounded(glass::radius(
            crate::ui::design::corner::MD,
            optics::GROUP_RADIUS,
        ));
    for (i, section) in SECTIONS.into_iter().enumerate() {
        let selected = section == state.section;
        let title = if section == About {
            about_title(locale)
        } else {
            labels(locale, section.label_key())
        };
        let mut item = div()
            .id(("preference", i))
            .relative()
            .flex()
            .flex_shrink_0()
            .gap(px(space::SM))
            .items_center()
            .h(px(rail_metrics::ROW))
            .when(compact, |s| s.justify_center())
            .when(!compact, |s| s.px(px(space::MD)))
            .border_1()
            .border_color(rgba(0))
            .rounded(radius)
            .when(selected, |item| {
                item.children(glass::motion::settings_target(i))
            })
            .children(glass::control_light(t, radius))
            .text_size(gpui_kit::rems(13. / 14.))
            .role(Role::Tab)
            .aria_selected(selected)
            .aria_label(title)
            .track_focus(&handles[i])
            .tab_index(0)
            .tab_stop(selected)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.border_color(rgb(t.focus_ring())))
            .on_click(cx.listener(move |app, _, _, cx| select(app, section, cx)))
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                if app.searching || event.keystroke.modifiers != Modifiers::default() {
                    return;
                }
                if let Some(to) = category_target(i, &event.keystroke.key) {
                    if to != i {
                        select(app, SECTIONS[to], cx);
                        if let Some(handles) = app.preferences.category_focus.get() {
                            handles[to].focus(window, cx);
                        }
                    }
                    cx.stop_propagation();
                } else if active_key(event) {
                    select(app, section, cx);
                    cx.stop_propagation()
                }
            }))
            .child(
                glyph(
                    section_icon(section),
                    if selected { t.accent } else { t.ink_muted },
                )
                .flex_shrink_0(),
            )
            .when(!compact, |s| {
                s.child(div().min_w_0().truncate().child(title))
            })
            .tooltip(move |w, cx| Tooltip::new(title).build(w, cx));
        if selected && liquid {
            item = item.font_weight(FontWeight::SEMIBOLD);
        } else if selected {
            item = item
                .bg(rgb(t.surface_hover))
                .font_weight(FontWeight::SEMIBOLD)
                .child(
                    div()
                        .absolute()
                        .left(px(rail_metrics::MARKER_INSET))
                        .top(px(space::SM))
                        .w(px(space::XXS))
                        .h(px(rail_metrics::MARKER_HEIGHT))
                        .rounded(crate::ui::design::corner::FULL)
                        .bg(rgb(t.accent)),
                );
        }
        if state.dirty(section) {
            item = item.child(
                div()
                    .absolute()
                    .right(px(rail_metrics::MARKER_INSET))
                    .top(px(space::XS))
                    .size(px(rail_metrics::DIRTY_DOT))
                    .rounded(crate::ui::design::corner::FULL)
                    .bg(rgb(t.accent)),
            )
        }
        nav = nav.child(item);
    }
    nav
}
fn group_inner_radius() -> Pixels {
    glass::radius(crate::ui::design::corner::LG, optics::GROUP_RADIUS) - px(space::HAIRLINE)
}

pub(super) fn group(t: &Tokens) -> Div {
    div()
        .flex()
        .flex_col()
        .bg(rgb(t.surface))
        .border_1()
        .border_color(rgb(t.line))
        .rounded(crate::ui::design::corner::LG)
        .when(true, |el| {
            crate::theme::glass::surface(el, *t, crate::theme::glass::Layer::Panel)
        })
        .px(px(space::MD))
}
/// Use the same paper, inset and divider as Appearance, without a second
/// stroke against the card's bottom edge.
pub(super) fn rows(t: &Tokens, mut fields: Vec<Div>) -> Div {
    let last = fields.pop();
    group(t)
        .flex_none()
        .children(fields)
        .children(last.map(|row| row.border_b(px(0.))))
}
pub(super) fn defaults_heading(t: &Tokens, icon: IconId, text: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(space::SM))
        .pt(px(space::XS))
        .child(glyph(icon, t.ink_muted))
        .child(caption(text))
}
pub(super) fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(gpui_kit::rems(13. / 14.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}
pub(super) fn help(t: &Tokens, text: &'static str) -> Div {
    div()
        .text_size(gpui_kit::rems(12. / 14.))
        .text_color(rgb(t.ink_muted))
        .child(text)
}
fn copy(t: &Tokens, id: IconId, title: impl Into<SharedString>, _desc: &'static str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .gap(px(space::SM))
        .items_center()
        .child(glyph(id, t.ink_muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(space::XS))
                .child(caption(title)),
        )
}
#[inline(never)]
pub(super) fn field(
    t: &Tokens,
    id: IconId,
    title: &'static str,
    desc: &'static str,
    control: impl IntoElement,
) -> Div {
    field_frame(t)
        .child(copy(t, id, title, desc))
        .child(control)
}

fn field_frame(t: &Tokens) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(space::SM))
        .justify_between()
        .flex_shrink_0()
        .min_h(px(
            metrics::FIELD_CONTENT + 2. * t.density.padding(metrics::FIELD_PAD)
        ))
        .py(px(t.density.padding(metrics::FIELD_PAD)))
        .border_b_1()
        .border_color(rgba((t.ink_muted << 8) | DIVIDER_ALPHA))
}
// Draw one miniature Janus window. The System tile clips two equal-size
// windows instead of shrinking two illustrations into half the available width.
fn mode_thumbnail(i: usize, v: &Values) -> Div {
    let window = |base: Tokens| {
        let t = v.appearance_tokens(base);
        let shell = v.tinted_shell(t);
        let line = |fraction: f32, color: u32| {
            div()
                .h(px(preview_metrics::MINI_LINE))
                .w(relative(fraction))
                .rounded(crate::ui::design::corner::FULL)
                .bg(rgb(color))
        };
        let rail = div()
            .w(relative(0.20))
            .flex()
            .flex_col()
            .pt(px(space::XS))
            .gap(px(preview_metrics::MINI_PAD))
            .child(line(0.92, t.ink_muted))
            .child(line(0.64, t.ink_muted))
            .child(line(0.8, t.ink_muted));
        let paper = div()
            .flex_1()
            .min_w_0()
            .rounded(crate::ui::design::corner::SM)
            .p(px(space::XS))
            .flex()
            .flex_col()
            .gap(px(preview_metrics::MINI_GAP))
            .bg(rgb(t.surface))
            .child(
                div()
                    .bg(rgb(t.accent_soft))
                    .rounded(crate::ui::design::corner::SM)
                    .p(px(space::XXS))
                    .child(line(0.59, t.accent)),
            )
            .child(line(0.79, t.line))
            .child(line(0.46, t.line))
            .child(
                div().flex().justify_end().child(
                    div()
                        .w(px(preview_metrics::MINI_SWITCH_WIDTH))
                        .h(px(preview_metrics::MINI_SWITCH_HEIGHT))
                        .rounded(crate::ui::design::corner::FULL)
                        .bg(rgb(t.accent))
                        .flex()
                        .justify_end()
                        .p(px(space::HAIRLINE))
                        .child(
                            div()
                                .size(px(space::XS))
                                .rounded(crate::ui::design::corner::FULL)
                                .bg(rgb(t.accent_ink)),
                        ),
                ),
            );
        div()
            .size_full()
            .flex()
            .p(px(preview_metrics::MINI_PAD))
            .gap(px(preview_metrics::MINI_PAD))
            .bg(rgb(shell.background))
            .child(rail)
            .child(paper)
    };
    let frame = div()
        .relative()
        .w_full()
        .h(px(preview_metrics::WINDOW_HEIGHT))
        .flex_none()
        .rounded(crate::ui::design::corner::SM)
        .overflow_hidden();
    match i {
        1 => frame.child(window(Tokens::LIGHT)),
        2 => frame.child(window(Tokens::DARK)),
        _ => frame.child(window(Tokens::LIGHT)).child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(relative(0.5))
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .w(relative(2.))
                        .child(window(Tokens::DARK)),
                ),
        ),
    }
}
// The mode cards are consecutive tab stops. A wrap moves back across
// the group rather than forwarding focus into the following accent row.
const MODES: [usize; 3] = [1, 2, 0];
fn mode_step(i: usize, key: &str) -> Option<(usize, isize)> {
    let pos = MODES.iter().position(|&mode| mode == i)?;
    let next = match key {
        "left" | "up" => (pos + MODES.len() - 1) % MODES.len(),
        "right" | "down" => (pos + 1) % MODES.len(),
        _ => return None,
    };
    Some((MODES[next], next as isize - pos as isize))
}
#[inline(never)]
fn preview(i: usize, title: &'static str, v: &Values, t: Tokens, cx: &mut Cx<'_>) -> AnyElement {
    let selected = v.theme == i;
    let hover = glass::hover_fill(t);
    let radius = glass::radius(crate::ui::design::corner::MD, optics::TILE_RADIUS);
    let choose = move |app: &mut JanusApp, cx: &mut Cx<'_>| {
        app.preferences.state.draft.theme = i;
        app.preferences.state.note = None;
        cx.notify()
    };
    div()
        .id(("scheme", i))
        .flex_none()
        .size(px(preview_metrics::TILE))
        .justify_center()
        .rounded(radius)
        .children(glass::control::lens(t, radius))
        .p(px(space::XS))
        .gap(px(space::XS))
        .flex()
        .flex_col()
        .border_2()
        .border_color(rgb(if selected { t.accent } else { t.line }))
        .role(Role::RadioButton)
        .aria_selected(selected)
        .aria_label(title)
        .cursor_pointer()
        .tab_index(0)
        .focus(move |s| s.border_color(rgb(t.ink)))
        .hover(move |s| s.bg(hover))
        .on_click(cx.listener(move |app, _, _, cx| choose(app, cx)))
        .on_key_down(cx.listener(move |app, e: &KeyDownEvent, window, cx| {
            if active_key(e) {
                choose(app, cx);
                cx.stop_propagation()
            } else if !e.is_held
                && e.keystroke.modifiers == Modifiers::default()
                && let Some((next, distance)) = mode_step(i, &e.keystroke.key)
            {
                for _ in 0..distance.unsigned_abs() {
                    if distance < 0 {
                        window.focus_prev(cx)
                    } else {
                        window.focus_next(cx)
                    }
                }
                app.preferences.state.draft.theme = next;
                app.preferences.state.note = None;
                cx.notify();
                cx.stop_propagation();
            }
        }))
        .child(mode_thumbnail(i, v))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(space::XS))
                .when(selected, |s| {
                    s.child(
                        Icon::new(IconId::Success)
                            .size(px(preview_metrics::CHECK_ICON))
                            .text_color(rgb(t.accent)),
                    )
                })
                // Allow four CJK glyphs plus the selection icon at the largest UI scale.
                .text_size(px((v.size as f32 * 12. / 14.).clamp(11., 18.)))
                .line_height(px(preview_metrics::LABEL_HEIGHT))
                .font_weight(if selected {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(title),
        )
        .into_any_element()
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AccentChoice {
    Swatch(usize),
    Windows,
    Custom,
}

impl AccentChoice {
    fn current(v: &Values) -> Self {
        if v.follow_windows_accent {
            Self::Windows
        } else if v.custom_accent.is_some() {
            Self::Custom
        } else {
            Self::Swatch(v.accent)
        }
    }
    fn stage(self, v: &mut Values) {
        v.follow_windows_accent = self == Self::Windows;
        match self {
            Self::Windows => {} // Keep the last manual color for fallback.
            Self::Custom => v.custom_accent = Some(v.manual_accent_rgb()),
            Self::Swatch(i) => {
                v.custom_accent = None;
                v.accent = i;
            }
        }
    }
    fn label(self, en: bool) -> &'static str {
        match self {
            Self::Windows => word(en, "跟随 Windows", "Follow Windows"),
            Self::Custom => word(en, "自定义", "Custom"),
            Self::Swatch(i) => {
                if en {
                    [
                        "Blue (default)",
                        "Green",
                        "Violet",
                        "Rust",
                        "Indigo",
                        "Rose",
                        "Red",
                        "Amber",
                        "Teal",
                        "Slate",
                    ][i]
                } else {
                    [
                        "蓝色（默认）",
                        "绿色",
                        "紫色",
                        "锈橙",
                        "靛蓝",
                        "玫红",
                        "红色",
                        "琥珀",
                        "青色",
                        "蓝灰",
                    ][i]
                }
            }
        }
    }
}
// A complete hue turn in ten-degree steps. Keep a little headroom on
// both ends; the semantic token mapper still enforces text contrast.
const HUES: usize = 36;
fn hue_rgb(step: usize) -> u32 {
    let n = step % HUES;
    let ramp = 26 * (n % 6) as u32;
    let (low, high) = (48, 204);
    let (up, down) = (low + ramp, high - ramp);
    let [r, g, b] = match n / 6 {
        0 => [high, up, low],
        1 => [down, high, low],
        2 => [low, high, up],
        3 => [low, down, high],
        4 => [up, low, high],
        _ => [high, low, down],
    };
    r << 16 | g << 8 | b
}
fn nearest_hue(color: u32) -> usize {
    (0..HUES)
        .min_by_key(|&i| {
            let c = hue_rgb(i);
            [0, 8, 16]
                .into_iter()
                .map(|s: u32| ((color >> s) & 255).abs_diff((c >> s) & 255).pow(2))
                .sum::<u32>()
        })
        .unwrap_or(0)
}
fn pick_hue(app: &mut JanusApp, i: usize, cx: &mut Cx<'_>) {
    let p = &mut app.preferences;
    let rgb = hue_rgb(i);
    if p.state.draft.custom_accent == Some(rgb) && !p.edits.invalid() {
        return;
    }
    p.edits.clear(1);
    p.state.draft.follow_windows_accent = false;
    p.state.draft.custom_accent = Some(rgb);
    p.state.note = None;
    cx.notify();
}
#[inline(never)]
fn hue_strip(v: &Values, t: Tokens, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    let active = nearest_hue(v.manual_accent_rgb());
    let release = |app: &mut JanusApp, _: &MouseUpEvent, _: &mut Window, _: &mut Cx<'_>| {
        app.preferences.edits.hue_drag = false
    };
    let mut strip = div()
        .id("custom-accent-hue")
        .flex_1()
        .min_w(px(preview_metrics::HUE_MIN))
        .max_w(px(preview_metrics::HUE_MAX))
        .flex()
        .h(px(preview_metrics::HUE_HEIGHT))
        .overflow_hidden()
        .rounded(crate::ui::design::corner::FULL)
        .cursor_pointer()
        .tab_index(0)
        .role(Role::Slider)
        .aria_label(format!("{}: {}°", word(en, "色相", "Hue"), active * 10))
        .border_1()
        .border_color(rgb(t.line))
        .focus(move |s| s.border_color(rgb(t.ink)))
        .on_mouse_up(MouseButton::Left, cx.listener(release))
        .on_mouse_up_out(MouseButton::Left, cx.listener(release))
        .on_key_down(cx.listener(|app, e: &KeyDownEvent, _, cx| {
            if e.keystroke.modifiers != Modifiers::default() {
                return;
            }
            let old = nearest_hue(app.preferences.state.draft.manual_accent_rgb());
            let next = match e.keystroke.key.as_str() {
                "left" | "down" => (old + HUES - 1) % HUES,
                "right" | "up" => (old + 1) % HUES,
                "home" => 0,
                "end" => HUES - 1,
                _ => return,
            };
            pick_hue(app, next, cx);
            cx.stop_propagation();
        }));
    for i in 0..HUES {
        strip = strip.child(
            div()
                .flex_1()
                .h_full()
                .bg(rgb(hue_rgb(i)))
                .when(i == active, |d| {
                    d.border_1()
                        .border_color(rgb(t.ink))
                        .child(div().size_full().border_1().border_color(rgb(t.surface)))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, _, _, cx| {
                        app.preferences.edits.hue_drag = true;
                        pick_hue(app, i, cx);
                    }),
                )
                .on_mouse_move(cx.listener(move |app, e: &MouseMoveEvent, _, cx| {
                    if app.preferences.edits.hue_drag && e.pressed_button == Some(MouseButton::Left)
                    {
                        pick_hue(app, i, cx);
                    }
                })),
        );
    }
    strip.into_any_element()
}
#[inline(never)]
fn palette(p: &Preferences, en: bool, t: Tokens, cx: &mut Cx<'_>) -> Div {
    use AccentChoice::*;
    use gpui_kit::component::tooltip::Tooltip;
    let v = &p.state.draft;
    let current = AccentChoice::current(v);
    let mut strip = div()
        .pl(px(metrics::FIELD_INDENT))
        .flex()
        .flex_wrap()
        .gap(px(preview_metrics::SWATCH_GAP));
    let choices = [3, 0, 4, 2, 5, 6, 7, 1, 8, 9]
        .map(Swatch)
        .into_iter()
        .chain([Windows, Custom]);
    for (index, choice) in choices.enumerate() {
        let label = choice.label(en);
        let selected = choice == current;
        let choose = move |app: &mut JanusApp, cx: &mut Cx<'_>| {
            choice.stage(&mut app.preferences.state.draft);
            app.preferences.edits.clear(1);
            app.preferences.state.note = None;
            cx.notify()
        };
        let dot = div()
            .size(px(preview_metrics::SWATCH))
            .flex_none()
            .rounded(crate::ui::design::corner::FULL);
        let content = match choice {
            Swatch(i) => dot.bg(rgb(COLORS[i])),
            Windows => {
                let color = v
                    .windows_accent_rgb()
                    .unwrap_or_else(|| v.manual_accent_rgb());
                dot.bg(linear_gradient(
                    135.,
                    linear_color_stop(rgb(color), 0.49),
                    linear_color_stop(rgb(crate::ui::mix_rgb(color, t.surface, 55)), 0.51),
                ))
            }
            Custom => dot
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(rgb(t.line))
                .bg(rgb(t.surface))
                .child(glyph(IconId::Palette, t.ink)),
        };
        let id = if let Swatch(i) = choice { i } else { index };
        strip = strip.child(
            div()
                .id(("swatch", id))
                .size(px(preview_metrics::SWATCH_TARGET))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .rounded(crate::ui::design::corner::FULL)
                .border_2()
                .border_color(rgb(if selected { t.ink } else { t.surface }))
                .focus(move |s| s.border_color(rgb(t.accent)))
                .hover(move |s| s.border_color(rgb(t.ink_muted)))
                .role(Role::RadioButton)
                .aria_label(label)
                .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
                .aria_selected(selected)
                .tab_index(0)
                .on_click(cx.listener(move |app, _, _, cx| choose(app, cx)))
                .on_key_down(cx.listener(move |app, e: &KeyDownEvent, _, cx| {
                    if active_key(e) {
                        choose(app, cx);
                        cx.stop_propagation()
                    }
                }))
                .child(content),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(space::XS))
        .py(px(space::SM))
        .border_b_1()
        .border_color(rgb(t.line))
        .child(
            div()
                .flex()
                .items_center()
                .child(copy(
                    &t,
                    IconId::Palette,
                    word(en, "强调色", "Accent color"),
                    "",
                ))
                .child(help(&t, current.label(en)))
                .when(current != Swatch(0), |row| {
                    row.child(
                        regular_button(Button::new("reset-accent"))
                            .w(px(control::FORM))
                            .ghost()
                            .child(glyph(IconId::Retry, t.ink_muted))
                            .accessibility_label(word(en, "重置强调色", "Reset accent"))
                            .tooltip(word(en, "重置强调色", "Reset accent"))
                            .on_click(cx.listener(|app, _, _, cx| {
                                let p = &mut app.preferences;
                                Swatch(0).stage(&mut p.state.draft);
                                p.edits.clear(1);
                                p.state.note = None;
                                cx.notify();
                            })),
                    )
                }),
        )
        .child(strip)
        .when(current == Custom, |s| {
            s.child(
                div()
                    .flex()
                    .pl(px(metrics::FIELD_INDENT))
                    .items_center()
                    .flex_wrap()
                    .gap(px(space::SM))
                    .child(hue_strip(v, t, en, cx))
                    .child(
                        div()
                            .size(px(control::INLINE_ICON))
                            .rounded(crate::ui::design::corner::FULL)
                            .bg(rgb(v.manual_accent_rgb()))
                            .border_1()
                            .border_color(rgb(t.line)),
                    )
                    .child(appearance::entry(
                        1,
                        word(en, "强调色 #RRGGBB", "Accent #RRGGBB"),
                        p,
                        t,
                        cx,
                    )),
            )
        })
}

// The current appearance draft is previewed, without applying or saving it.
fn material_status(applied: &Values, draft: &Values, en: bool) -> (&'static str, &'static str) {
    use crate::theme::material::resolve;
    let current = resolve(applied.material, applied.contrast);
    let requested = resolve(draft.material, draft.contrast);
    let label = if requested != current {
        word(en, "背景质感 · 预览中", "Material · Preview")
    } else {
        word(en, "背景质感 · 当前", "Material · Current")
    };
    (label, requested.description(en))
}

fn material_field(p: &Preferences, t: Tokens, en: bool, cx: &mut Cx<'_>) -> Div {
    let (label, mut description) = material_status(p.applied(), &p.state.draft, en);
    if crate::theme::material::native_enabled() {
        let visual = p.appearance_for(Route::Settings);
        description = p
            .backdrop
            .current(visual.material, visual.contrast)
            .description(en);
    }
    let w = |zh, english| word(en, zh, english);
    let v = &p.state.draft;
    let open = p.edits.frame_options_open();
    let focus = p
        .frame_options_focus
        .get_or_init(|| cx.focus_handle())
        .clone();
    // Align all subordinate rows to the material label, not its glyph.
    let row = |name: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(space::SM))
            .child(div().w(px(control::INLINE_ICON)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(rgb(t.ink_muted))
                    .child(name),
            )
    };
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(space::SM))
        .py(px(space::SM))
        .border_b_1()
        .border_color(rgba((t.ink_muted << 8) | DIVIDER_ALPHA))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space::SM))
                .justify_between()
                .child(copy(&t, IconId::WindowMaximize, label, description))
                .child(appearance::picker(true, p, en, cx)),
        )
        .child(row(w("外框色调", "Frame tint")).child(appearance::tint_picker(p, en, cx)))
        .when(v.tint_choice() == preferences::Tint::Custom, |el| {
            el.child(
                row(w("自定义色调", "Custom tint"))
                    .child(
                        div()
                            .size(px(control::INLINE_ICON))
                            .rounded(crate::ui::design::corner::FULL)
                            .bg(rgb(v
                                .custom_background
                                .unwrap_or(appearance::CUSTOM_BACKGROUND_DEFAULT)))
                            .border_1()
                            .border_color(rgb(t.line)),
                    )
                    .child(appearance::entry(
                        2,
                        w("自定义色调 #RRGGBB", "Background #RRGGBB"),
                        p,
                        t,
                        cx,
                    )),
            )
        })
        .child(
            div().flex().items_center().child(
                regular_button(Button::new("frame-options"))
                    .track_focus(&focus)
                    .aria_expanded(open)
                    .ghost()
                    .child(glyph(
                        if open { IconId::Expand } else { IconId::Right },
                        t.ink_muted,
                    ))
                    .label(w("高级选项", "Advanced options"))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if let Some(input) = app.preferences.edits.toggle_frame_options() {
                            let editor = input.read(cx).focus_handle(cx);
                            window.focus(&editor, cx);
                        } else {
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                    })),
            ),
        )
        .when(open, |el| {
            el.child(
                row(w("外框覆盖强度", "Frame overlay strength")).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(space::XS))
                        .child(appearance::entry(
                            3,
                            w("外框覆盖强度 %", "Frame overlay strength %"),
                            p,
                            t,
                            cx,
                        ))
                        .child("%"),
                ),
            )
        })
}

#[inline(never)]
pub(super) fn appearance(p: &Preferences, t: Tokens, locale: &'static str, cx: &mut Cx<'_>) -> Div {
    let v = &p.state.draft;
    let en = locale == "en";
    let w = |z, e| word(en, z, e);
    let l = |k| labels(locale, k);
    let mut strip = div()
        .flex()
        .flex_wrap()
        .gap(px(space::SM))
        .py(px(space::SM));
    for i in MODES {
        let name = match i {
            1 => l("prefs_light"),
            2 => l("prefs_dark"),
            _ => w("跟随系统", "System"),
        };
        strip = strip.child(preview(i, name, v, t, cx));
    }
    let dark_label = w("深色样式", "Dark style");
    let shade = div().flex_1().min_w_0().child(dark_label);
    let theme = group(&t).child(strip).child(
        div()
            .flex()
            .items_center()
            .gap(px(space::SM))
            .py(px(space::SM))
            .pl(px(space::LG))
            .child(shade)
            .child(choice(
                "dark-style",
                dark_label,
                &[l("prefs_dark"), w("深灰", "Dark gray")],
                usize::from(v.dark_gray),
                cx,
                |p, i| p.state.draft.dark_gray = i == 1,
            )),
    );
    let size = div()
        .flex()
        .items_center()
        .gap(px(space::XS))
        .child(step_size(false, cx).disabled(v.size <= 10))
        .child(appearance::entry(
            0,
            l("prefs_interface_font_size_px"),
            p,
            t,
            cx,
        ))
        .child(step_size(true, cx).disabled(v.size >= 24));
    let mut families = vec![w("系统默认", "System default").to_owned()];
    families.extend(p.interface_fonts.iter().cloned());
    let selected = v
        .interface_font
        .as_ref()
        .and_then(|name| families.iter().skip(1).position(|s| s == name))
        .map_or(0, |i| i + 1);
    let label = w("界面字体", "Interface font");
    let picker = choice("interface-font", label, &families, selected, cx, |p, i| {
        p.state.draft.interface_font = i
            .checked_sub(1)
            .and_then(|index| p.interface_fonts.get(index))
            .cloned();
    });
    let font = group(&t)
        .child(field(&t, IconId::Terminal, label, "", picker))
        .child(field(
            &t,
            IconId::Terminal,
            l("prefs_interface_font_size_px"),
            "",
            size,
        ));
    let sidebar_modes = [l("prefs_sidebar_collapsed"), l("prefs_sidebar_expanded")];
    let main_sidebar = l("prefs_main_sidebar_startup");
    let device_sidebar = l("prefs_device_sidebar_startup");
    let sidebars = group(&t)
        .child(field(
            &t,
            IconId::ToggleSidebar,
            main_sidebar,
            "",
            choice(
                "main-sidebar-startup",
                main_sidebar,
                &sidebar_modes,
                usize::from(v.main_sidebar_expanded),
                cx,
                |p, i| p.state.draft.main_sidebar_expanded = i == 1,
            ),
        ))
        .child(field(
            &t,
            IconId::ExpandSidebar,
            device_sidebar,
            "",
            choice(
                "device-sidebar-startup",
                device_sidebar,
                &sidebar_modes,
                usize::from(v.device_sidebar_expanded),
                cx,
                |p, i| p.state.draft.device_sidebar_expanded = i == 1,
            ),
        ));
    let readability = group(&t)
        .child(toggle_field!(
            Switch,
            contrast,
            Contrast,
            w("高对比度", "High contrast"),
            "",
            &t,
            v,
            cx
        ))
        .child(field(
            &t,
            IconId::Density,
            w("列表密度", "List density"),
            "",
            appearance::picker(false, p, en, cx),
        ))
        .child(toggle_field!(
            Switch,
            reduce,
            Time,
            l("prefs_reduce_motion"),
            "",
            &t,
            v,
            cx
        ));
    div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(caption(w("主题模式", "Theme mode")))
        .child(theme)
        .child(caption(w("颜色与背景", "Colors and background")))
        .child(custom_colors(p, en, t, cx))
        .child(caption(w("字体与大小", "Font and size")))
        .child(font)
        .child(caption(l("prefs_sidebar_defaults")))
        .child(sidebars)
        .child(caption(w("可读性与动效", "Readability and motion")))
        .child(readability)
}
#[inline(never)]
pub(super) fn language(v: &Values, t: Tokens, locale: &'static str, cx: &mut Cx<'_>) -> Div {
    let en = locale == "en";
    let w = |z, e| word(en, z, e);
    let l = |k| labels(locale, k);
    macro_rules! picker {
        ($id:ident,$title:expr,$on:expr,$off:expr) => {
            choice(
                stringify!($id),
                $title,
                &[$off, $on],
                usize::from(v.$id),
                cx,
                |p, i| p.state.draft.$id = i == 1,
            )
        };
    }
    let lang = rows(
        &t,
        vec![field(
            &t,
            IconId::Language,
            l("prefs_display_language"),
            w("应用后更新界面。", "Changes after you apply."),
            picker!(
                english,
                l("prefs_display_language"),
                "English",
                l("prefs_simplified_chinese")
            ),
        )],
    );
    let date = rows(
        &t,
        vec![
            field(
                &t,
                IconId::History,
                w("日期格式", "Date format"),
                w(
                    "不改 CSV 的源列或原始索引。",
                    "CSV columns and indices stay unchanged.",
                ),
                picker!(
                    slash,
                    w("日期格式", "Date format"),
                    "YYYY/MM/DD",
                    "YYYY-MM-DD"
                ),
            ),
            field(
                &t,
                IconId::Time,
                w("时间制", "Clock"),
                w("只改变显示格式。", "Affects display only."),
                picker!(
                    twelve,
                    w("时间制", "Clock"),
                    l("prefs_12_hour"),
                    l("prefs_24_hour")
                ),
            ),
            field(
                &t,
                IconId::World,
                w("日志显示时区", "Log time zone"),
                "",
                picker!(
                    utc,
                    w("日志显示时区", "Log time zone"),
                    "UTC",
                    l("prefs_local")
                ),
            ),
            field(
                &t,
                IconId::Time,
                w("显示精度", "Precision"),
                w(
                    "原始时间精度不会被截断。",
                    "Original precision is preserved.",
                ),
                picker!(
                    millis,
                    w("显示精度", "Precision"),
                    l("prefs_milliseconds"),
                    l("prefs_seconds")
                ),
            ),
        ],
    );
    div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .pb(px(space::LG))
        .child(caption(w("界面语言", "Language")))
        .child(lang)
        .child(caption(w("日期与时间", "Date and time")))
        .child(date)
}
// Like Arke's expander, the entire header is a single focusable button.
fn about_expander(
    t: Tokens,
    id: &'static str,
    icon: IconId,
    title: impl Into<SharedString>,
    expanded: bool,
) -> Button {
    let title = title.into();
    crate::ui::full_bleed_row(regular_button(Button::new(id)).ghost(), space::MD)
        // Match field() rows instead of inheriting the button content inset.
        .px_0()
        .min_h(px(
            metrics::FIELD_CONTENT + 2. * t.density.padding(metrics::FIELD_PAD)
        ))
        .cursor_pointer()
        .accessibility_label(title.clone())
        .aria_expanded(expanded)
        .child(
            div()
                .w_full()
                .px(px(space::MD))
                .flex()
                .items_center()
                .gap(px(space::SM))
                .child(copy(&t, icon, title, ""))
                .child(div().flex_none().child(glyph(
                    if expanded {
                        IconId::Expand
                    } else {
                        IconId::Right
                    },
                    t.ink_muted,
                ))),
        )
}

pub(super) fn about_title(locale: &str) -> &'static str {
    if crate::windows_delivery::current().github_checks() {
        word(locale == "en", "关于与更新", "About & updates")
    } else {
        word(locale == "en", "关于", "About")
    }
}

#[inline(never)]
pub(super) fn about(
    p: &Preferences,
    t: Tokens,
    locale: &'static str,
    summary: String,
    cx: &mut Cx<'_>,
) -> (Div, Div) {
    let w = |z, e| word(locale == "en", z, e);
    let l = |k| labels(locale, k);
    let focus = p.diagnostic_focus.get_or_init(|| cx.focus_handle()).clone();
    let license = crate::ui::neutral_button(Button::new("license"))
        .label(l("prefs_apache_2_0_view_license"))
        .on_click(cx.listener(|app, _, _, cx| {
            app.preferences.license = !app.preferences.license;
            cx.notify()
        }));
    let header = div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(space::LG))
        .p(px(space::SM))
        .child(BrandMark::About.render(px(metrics::APP_MARK), t))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(space::XS))
                .child(
                    div()
                        .text_size(gpui_kit::rems(22. / 14.))
                        .font_weight(FontWeight::BOLD)
                        .child("Janus"),
                )
                .child(div().w_full().whitespace_normal().text_sm().child(w(
                    "设备调试、协议解析与波形分析",
                    "Device debugging, protocol decoding, and waveform analysis.",
                )))
                .child(note(&t, summary.clone()))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .gap(px(space::SM))
                        .child(license)
                        .child(
                            crate::ui::neutral_button(Button::new("open-privacy-policy"))
                                .label(w("隐私说明", "Privacy policy"))
                                .on_click(move |_, window, cx| {
                                    show_policy(locale == "en", window, cx)
                                }),
                        )
                        .child(
                            crate::ui::neutral_button(Button::new("copy-version"))
                                .label(if p.version_copied {
                                    w("已请求复制版本", "Copy requested")
                                } else {
                                    w("复制版本", "Copy version")
                                })
                                .on_click(cx.listener(|app, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(format!(
                                        "Janus {}",
                                        about_version()
                                    )));
                                    app.preferences.version_copied = true;
                                    cx.notify();
                                })),
                        ),
                ),
        );
    let mut result = div().flex().flex_col().gap(px(space::SM)).child(header);
    if p.license {
        result = result.child(group(&t).child(note(&t, include_str!("../../../../../LICENSE"))));
    }
    let github_updates = crate::windows_delivery::current().github_checks();
    let info = group(&t).overflow_hidden().when(github_updates, |card| {
        card.child(
            about_expander(
                t,
                "update-details",
                IconId::Export,
                w("更新", "Updates"),
                p.update_info,
            )
            .rounded_tl(group_inner_radius())
            .rounded_tr(group_inner_radius())
            .on_click(cx.listener(|app, _, _, cx| {
                app.preferences.update_info = !app.preferences.update_info;
                cx.notify()
            })),
        )
        .when(p.update_info, |card| {
            card.child(disclosure_body(&t).child(updates::panel(p, &t, locale, cx)))
        })
    });

    let info = info
        .child(field(
            &t,
            IconId::Info,
            w("帮助", "Help"),
            "",
            crate::ui::neutral_button(Button::new("open-janus-help"))
                .label(w("打开帮助", "Open help"))
                .on_click(cx.listener(|app, _, window, cx| app.open_help("home", window, cx))),
        ))
        .child(field(
            &t,
            IconId::Home,
            w("欢迎页", "Welcome"),
            w(
                "重新打开主页，保留当前会话和配置。",
                "Open Home without closing sessions.",
            ),
            crate::ui::neutral_button(Button::new("home"))
                .label(w("重新打开", "Reopen"))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.goto(Route::Home);
                    cx.notify()
                })),
        ))
        .child(
            about_expander(
                t,
                "diagnostics",
                IconId::Info,
                w("反馈问题", "Feedback"),
                p.summary,
            )
            .when(!p.summary, |row| {
                row.rounded_bl(group_inner_radius())
                    .rounded_br(group_inner_radius())
            })
            .track_focus(&focus)
            .on_click(cx.listener(move |app, _, window, cx| {
                app.preferences.toggle_diagnostics();
                // The header stays focused; copying is a separate action.
                window.focus(&focus, cx);
                cx.notify()
            })),
        );
    let info = info.when(p.summary, |card| {
        card.child(disclosure_body(&t).child(feedback::panel(&t, locale, summary, p, cx)))
    });
    (
        result.child(caption(if github_updates {
            w("更新与帮助", "Updates and help")
        } else {
            w("帮助", "Help")
        })),
        info,
    )
}
fn path_line(t: &Tokens, path: String) -> Div {
    note(t, path).min_w_0().flex_1().truncate()
}

// A long path may have no breakable spaces. Add visual line breaks only to
// the tooltip; the original string is always used for display and copying.
fn path_tooltip_text(path: &str) -> String {
    const MAX_CHARS: usize = 48;
    let mut text = String::with_capacity(path.len());
    let mut columns = 0;
    for ch in path.chars() {
        if columns >= MAX_CHARS {
            text.push('\n');
            columns = 0;
        }
        text.push(ch);
        columns += 1;
    }
    text
}

pub(crate) fn path_readout(
    t: &Tokens,
    id: &str,
    path: Option<String>,
    en: bool,
    right: bool,
) -> Div {
    use gpui_kit::component::tooltip::Tooltip;
    let mut row = div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(space::XS));
    if let Some(path) = path {
        let copy_label = word(en, "复制路径", "Copy path");
        let full = path.clone();
        row = row
            .child(
                path_line(t, path.clone())
                    .when(right, |value| value.text_right())
                    .id(format!("{id}-value"))
                    .tooltip(move |window, cx| {
                        let max = (window.viewport_size().width - px(2. * space::LG))
                            .max(px(control::FORM * 3.));
                        Tooltip::new(path_tooltip_text(&full))
                            .max_w(max.min(px(metrics::SELECT_WIDTH * 2.)))
                            .build(window, cx)
                    }),
            )
            .child(
                regular_button(Button::new(format!("{id}-copy")))
                    .ghost()
                    .w(px(control::FORM))
                    .min_w(px(control::FORM))
                    .flex_shrink_0()
                    .px_0()
                    .accessibility_label(copy_label)
                    .tooltip(copy_label)
                    .child(glyph(IconId::Copy, t.ink_muted))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                    }),
            );
    } else {
        row = row.child(path_line(t, "—".into()).when(right, |value| value.text_right()));
    }
    row
}

fn path_title(t: &Tokens, id: IconId, title: &'static str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(space::SM))
        .child(glyph(id, t.ink_muted))
        .child(caption(title).whitespace_nowrap())
}

// Like field(), but the label is protected from intrinsic path text width.
pub(super) fn path_field(
    t: &Tokens,
    icon: IconId,
    title: &'static str,
    _desc: &'static str,
    value: impl IntoElement,
) -> Div {
    field_frame(t)
        .child(path_title(t, icon, title))
        .child(value)
}

#[inline(never)]
pub(super) fn third_party_card(
    p: &Preferences,
    t: Tokens,
    locale: &'static str,
    cx: &mut Cx<'_>,
) -> Div {
    let w = |z, e| word(locale == "en", z, e);
    let libraries = third_party::libraries();
    let title = format!(
        "{} ({})",
        w("开源库", "Open-source libraries"),
        libraries.len()
    );
    let card = group(&t).overflow_hidden().child(
        about_expander(
            t,
            "component-details",
            IconId::Code,
            title,
            p.component_info,
        )
        .rounded_tl(group_inner_radius())
        .rounded_tr(group_inner_radius())
        .when(!p.component_info, |row| {
            row.rounded_bl(group_inner_radius())
                .rounded_br(group_inner_radius())
        })
        .on_click(cx.listener(|app, _, _, cx| {
            let prefs = &mut app.preferences;
            prefs.component_info = !prefs.component_info;
            prefs.expanded_library = None;
            cx.notify();
        })),
    );
    card.when(p.component_info, |card| {
        card.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .children(libraries.iter().enumerate().map(|(index, library)| {
                    let expanded = p.expanded_library == Some(index);
                    let version = library
                        .version
                        .as_deref()
                        .unwrap_or(w("内嵌资源", "Bundled asset"));
                    div()
                        .w_full()
                        .min_w_0()
                        .border_t_1()
                        .border_color(rgb(t.line))
                        .child(
                            crate::ui::full_bleed_row(
                                regular_button(Button::new(("third-party-library", index))).ghost(),
                                space::MD,
                            )
                            .min_h(px(control::FORM + space::SM))
                            .px(px(space::MD + space::SM))
                            .when(index + 1 == libraries.len() && !expanded, |row| {
                                row.rounded_bl(group_inner_radius())
                                    .rounded_br(group_inner_radius())
                            })
                            .accessibility_label(format!(
                                "{} · {} · {}",
                                library.name, version, library.license
                            ))
                            .aria_expanded(expanded)
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(space::SM))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .whitespace_normal()
                                                    .child(library.name.clone()),
                                            )
                                            .child(note(&t, version.to_owned())),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink(1.)
                                            .min_w_0()
                                            .max_w(px(metrics::LICENSE_BADGE_MAX))
                                            .rounded(px(space::XS))
                                            .px(px(space::SM))
                                            .py(px(space::XXS))
                                            .bg(rgb(t.accent_soft))
                                            .text_color(rgb(t.ink))
                                            .text_sm()
                                            .whitespace_normal()
                                            .child(library.license.clone()),
                                    )
                                    .child(div().flex_none().child(glyph(
                                        if expanded {
                                            IconId::Expand
                                        } else {
                                            IconId::Right
                                        },
                                        t.ink_muted,
                                    ))),
                            )
                            .on_click(cx.listener(
                                move |app, _, _, cx| {
                                    let selected = &mut app.preferences.expanded_library;
                                    *selected = if *selected == Some(index) {
                                        None
                                    } else {
                                        Some(index)
                                    };
                                    cx.notify();
                                },
                            )),
                        )
                        .when(expanded, |row| {
                            row.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .px(px(space::MD))
                                    .py(px(space::SM))
                                    .gap(px(space::MD))
                                    .when(library.declared != library.license, |body| {
                                        body.child(
                                            note(
                                                &t,
                                                format!(
                                                    "{}: {}",
                                                    w(
                                                        "上游许可声明",
                                                        "Upstream license declaration"
                                                    ),
                                                    library.declared
                                                ),
                                            )
                                            .whitespace_normal(),
                                        )
                                    })
                                    .children(library.documents().map(|(name, text)| {
                                        let heading = if let Some(id) = name.strip_prefix("SPDX: ")
                                        {
                                            format!(
                                                "{} · {id}",
                                                w("SPDX 参考正文", "SPDX reference text")
                                            )
                                        } else {
                                            name.to_owned()
                                        };
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(space::XS))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(heading),
                                            )
                                            .child(note(&t, text).w_full().whitespace_normal())
                                    })),
                            )
                        })
                })),
        )
    })
}
#[inline(never)]
pub(super) fn locations(p: &Preferences, t: Tokens, locale: &'static str, cx: &mut Cx<'_>) -> Div {
    let w = |z, e| word(locale == "en", z, e);
    let l = |k| labels(locale, k);

    let mut fields = group(&t)
        .child(path_field(
            &t,
            IconId::Save,
            l("prefs_settings_file"),
            "",
            path_readout(
                &t,
                "about-settings-path",
                storage::location()
                    .ok()
                    .map(|path| path.display().to_string()),
                locale == "en",
                true,
            ),
        ))
        .child(field(
            &t,
            IconId::OpenFolder,
            w("记录目录", "Recording folder"),
            w(
                "在数据与存储中查看或更改默认目录。",
                "View or change defaults in Data and storage.",
            ),
            crate::ui::neutral_button(Button::new("about-data"))
                .label(l("prefs_view_recording_folder"))
                .on_click(cx.listener(|app, _, _, cx| select(app, Storage, cx))),
        ))
        .child(field(
            &t,
            IconId::Info,
            w("卸载说明", "Uninstall"),
            w("仅提供操作说明。", "Instructions only."),
            regular_button(Button::new("uninstall-help"))
                .label(if p.uninstall {
                    w("收起", "Hide")
                } else {
                    w("查看", "Show")
                })
                .ghost()
                .on_click(cx.listener(|app, _, _, cx| {
                    app.preferences.uninstall = !app.preferences.uninstall;
                    cx.notify()
                })),
        ));
    if p.uninstall {
        fields=fields.child(note(&t,w("安装版请在 Windows 设置 → 应用 → 已安装的应用中管理。此处不会卸载应用或删除记录。","For installed builds, use Windows Settings → Apps → Installed apps. No data is removed here.")).py(px(space::SM)));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(caption(w("文件位置", "File locations")))
        .child(fields)
}

fn step_size(inc: bool, cx: &mut Cx<'_>) -> Button {
    crate::ui::neutral_button(Button::new(("size-step", inc as usize)))
        .min_w(px(control::FORM))
        .label(if inc { "+" } else { "−" })
        .on_click(cx.listener(move |app, _, _, cx| {
            let p = &mut app.preferences;
            p.edits.clear(0);
            let d = &mut p.state.draft;
            d.size = if inc {
                (d.size + 1).min(24)
            } else {
                d.size.saturating_sub(1).max(10)
            };
            p.state.note = None;
            cx.notify()
        }))
}
#[inline(never)]
fn custom_colors(p: &Preferences, en: bool, t: Tokens, cx: &mut Cx<'_>) -> Div {
    group(&t)
        .child(palette(p, en, t, cx))
        .child(material_field(p, t, en, cx))
        .child(artwork::panel(p, en, t, cx))
}

#[cfg(test)]
mod about_row_tests {
    use super::{IconId, Tokens, about_expander, field};
    use gpui_kit::{Styled, div};

    #[test]
    fn long_path_value_is_a_shrinkable_single_line_not_intrinsic_width() {
        let path = format!("C:/{}preferences-v1.json", "long folder/".repeat(30));
        let mut value = super::path_line(&Tokens::LIGHT, path);
        let mut expected = div().min_w_0().flex_1().truncate();
        assert_eq!(
            value.text_style().white_space,
            expected.text_style().white_space
        );
        assert_eq!(
            value.text_style().text_overflow,
            expected.text_style().text_overflow
        );
        assert_eq!(value.style().flex_grow, expected.style().flex_grow);
        assert_eq!(value.style().flex_shrink, expected.style().flex_shrink);
    }

    #[test]
    fn path_titles_and_tooltip_keep_original_content() {
        let mut label = super::path_title(&Tokens::LIGHT, IconId::Save, "Settings file");
        assert_eq!(label.style().flex_shrink, Some(0.));
        let original = format!("C:/测试/{}/preferences-v1.json", "条件folder".repeat(40));
        let tooltip = super::path_tooltip_text(&original);
        assert_eq!(tooltip.replace('\n', ""), original);
        assert!(tooltip.lines().all(|line| line.chars().count() <= 48));
        assert_eq!(super::path_tooltip_text("C:/short.json"), "C:/short.json");
    }

    #[cfg(feature = "fixture-driver")]
    #[gpui_kit::test]
    fn path_row_actual_geometry_and_clipboard(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        use gpui_kit::{Bounds, Context, ParentElement, Pixels, Render, Window, div, px};
        use std::{cell::RefCell, rc::Rc};
        struct Probe {
            width: f32,
            title: &'static str,
            path: String,
            bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
        }
        impl Render for Probe {
            fn render(
                &mut self,
                _: &mut Window,
                _: &mut Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                let bounds = self.bounds.clone();
                let t = Tokens::LIGHT;
                div().w(px(self.width)).child(
                    super::path_field(
                        &t,
                        IconId::Save,
                        self.title,
                        "",
                        super::path_readout(&t, "probe-path", Some(self.path.clone()), true, true),
                    )
                    .on_children_prepainted(move |children, _, _| {
                        *bounds.borrow_mut() = children.to_vec()
                    }),
                )
            }
        }
        cx.update(|cx| gpui_kit::init(cx));
        let bounds = Rc::new(RefCell::new(Vec::new()));
        let (view, cx) = cx.add_window_view(|_, _| Probe {
            width: 420.,
            title: "Settings file",
            path: "C:/short.json".into(),
            bounds: bounds.clone(),
        });
        let long = format!("C:/测试/{}/preferences-v1.json", "long folder/".repeat(30));
        for width in [420., 680.] {
            for title in ["Settings file", "设置文件"] {
                view.update(cx, |p, cx| {
                    p.width = width;
                    p.title = title;
                    p.path = "C:/short.json".into();
                    cx.notify();
                });
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let short = bounds.borrow().clone();
                view.update(cx, |p, cx| {
                    p.path = long.clone();
                    cx.notify();
                });
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let large = bounds.borrow().clone();
                assert_eq!(short.len(), 2);
                assert_eq!(large.len(), 2);
                assert_eq!(short[0], large[0], "path length changed title bounds");
                assert_eq!(short[1], large[1], "path length changed value bounds");
                assert!(large[0].right() <= large[1].left());
                assert!(large[1].right() - large[0].left() <= px(width));
            }
        }
        cx.update(|window, cx| {
            window.click("probe-path-copy", cx);
        });
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(long.as_str())
        );
    }

    #[test]
    fn about_expander_highlight_reaches_card_edges_without_moving_content() {
        use super::{px, space};
        for expanded in [false, true] {
            let mut row = about_expander(
                Tokens::LIGHT,
                "highlight-test",
                IconId::Info,
                "Updates",
                expanded,
            );
            let mut expected = div().w_auto().mx(px(-space::MD)).px_0();
            assert_eq!(row.style().margin.left, expected.style().margin.left);
            assert_eq!(row.style().margin.right, expected.style().margin.right);
            assert_eq!(row.style().size.width, expected.style().size.width);
        }
    }

    #[cfg(feature = "fixture-driver")]
    #[gpui_kit::test]
    fn about_expanders_fill_real_card_width_and_keep_row_height(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Bounds, Context, ParentElement, Pixels, Render, Window, px};
        use std::{cell::RefCell, rc::Rc};
        struct Probe(Rc<RefCell<Vec<Bounds<Pixels>>>>);
        impl Render for Probe {
            fn render(
                &mut self,
                _: &mut Window,
                _: &mut Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                let t = Tokens::LIGHT;
                let bounds = self.0.clone();
                super::group(&t)
                    .w(px(420.))
                    .overflow_hidden()
                    .child(super::about_expander(
                        t,
                        "actual-expander-update",
                        IconId::Export,
                        "Updates",
                        false,
                    ))
                    .child(super::about_expander(
                        t,
                        "actual-expander-components",
                        IconId::Code,
                        "Core components",
                        true,
                    ))
                    .child(super::field(&t, IconId::Info, "Help", "", div().w(px(24.))))
                    .child(super::about_expander(
                        t,
                        "actual-expander-feedback",
                        IconId::Info,
                        "Feedback",
                        false,
                    ))
                    .on_children_prepainted(move |children, _, _| {
                        *bounds.borrow_mut() = children.to_vec()
                    })
            }
        }
        cx.update(|cx| gpui_kit::init(cx));
        let bounds = Rc::new(RefCell::new(Vec::new()));
        let (_view, cx) = cx.add_window_view(|_, _| Probe(bounds.clone()));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let measured = bounds.borrow().clone();
        assert_eq!(measured.len(), 4);
        let standard = measured[2];
        for row in [measured[0], measured[1], measured[3]] {
            assert_eq!(row.left(), standard.left() - px(super::space::MD));
            assert_eq!(row.right(), standard.right() + px(super::space::MD));
            assert_eq!(row.size.height, standard.size.height);
        }
    }

    #[test]
    fn expander_uses_the_same_content_inset_as_a_field() {
        let mut zero_inset = div().px_0();
        let expected = zero_inset.style();
        for t in [Tokens::LIGHT, Tokens::DARK] {
            let mut action = field(&t, IconId::Info, "Help", "", div());
            for expanded in [false, true] {
                let mut expander = about_expander(t, "test", IconId::Info, "Help", expanded);
                let expander_style = expander.style();
                let action_style = action.style();
                // Field has no component default padding; a Button requires an override.
                assert_eq!(
                    expander_style.padding.left,
                    action_style.padding.left.or(expected.padding.left)
                );
                assert_eq!(
                    expander_style.padding.right,
                    action_style.padding.right.or(expected.padding.right)
                );
                assert_eq!(expander_style.min_size.height, action_style.min_size.height);
            }
        }
    }
}

#[cfg(test)]
mod material_tests {
    use super::{Values, material_status};

    #[test]
    fn hue_strip_is_bounded_reversible_and_wraps() {
        for i in 0..super::HUES {
            let c = super::hue_rgb(i);
            assert_eq!(super::nearest_hue(c), i);
            assert_eq!(super::hue_rgb(i + super::HUES), c);
            assert!(c <= 0xffffff);
        }
    }
    #[test]
    fn accent_source_distinguishes_matching_rgb_and_preserves_manual_color() {
        use super::AccentChoice::*;
        let mut v = Values::default();
        for option in [Swatch(3), Custom, Windows, Custom, Swatch(0)] {
            option.stage(&mut v);
            assert_eq!(super::AccentChoice::current(&v), option);
            assert_eq!(v.manual_accent_rgb(), super::COLORS[v.accent]);
        }
        v.custom_accent = Some(0x987123);
        Windows.stage(&mut v);
        assert_eq!(super::AccentChoice::current(&v), Windows);
        Custom.stage(&mut v);
        assert_eq!(v.custom_accent, Some(0x987123));
    }
    #[test]
    fn mode_arrows_wrap_within_light_dark_system() {
        use super::mode_step;
        assert_eq!(mode_step(1, "left"), Some((0, 2)));
        assert_eq!(mode_step(0, "right"), Some((1, -2)));
        assert_eq!(mode_step(2, "up"), Some((1, -1)));
        assert_eq!(mode_step(2, "down"), Some((0, 1)));
        assert_eq!(mode_step(2, "tab"), None);
    }
    #[test]
    fn material_default_never_overrides_an_explicit_saved_choice() {
        let expected = if cfg!(all(windows, feature = "windows-mica-alt")) {
            3
        } else {
            0
        };
        assert_eq!(Values::default().material, expected);
        for material in 0..=4 {
            let saved = Values {
                material,
                ..Values::default()
            };
            let json = serde_json::to_string(&saved).unwrap();
            assert_eq!(serde_json::from_str::<Values>(&json).unwrap(), saved);
        }
    }

    #[test]
    fn material_status_tracks_apply_and_contrast_without_claiming_native_support() {
        let solid = Values {
            material: 0,
            ..Values::default()
        };
        let mut draft = solid.clone();
        draft.material = 4;
        let (title, hint) = material_status(&solid, &draft, true);
        assert!(title.contains("Preview") && hint.contains("In-app Glass"));
        let glass = draft.clone();
        let (title, hint) = material_status(&glass, &draft, false);
        assert!(title.contains("当前") && hint.contains("应用内玻璃"));
        draft.contrast = true;
        let (title, hint) = material_status(&glass, &draft, false);
        assert!(title.contains("预览中") && hint.contains("高对比度"));
        draft.contrast = false;
        for index in 1..=3 {
            draft.material = index;
            let (title, hint) = material_status(&glass, &draft, true);
            assert!(title.contains("Preview") && hint.contains("Composition unverified"));
            let (title, hint) = material_status(&draft, &draft, false);
            assert!(title.contains("当前") && hint.contains("透明合成") && hint.contains("纯色"));
        }
    }
}

#[cfg(test)]
mod rail_tests {
    use super::{SECTIONS, category_target, px, rail_width};
    #[test]
    fn categories_clamp_and_do_not_consume_editor_keys() {
        let last = SECTIONS.len() - 1;
        assert_eq!(category_target(0, "up"), Some(0));
        assert_eq!(category_target(last, "down"), Some(last));
        assert_eq!(category_target(1, "home"), Some(0));
        assert_eq!(category_target(1, "end"), Some(last));
        assert_eq!(category_target(1, "down"), Some(2));
        assert_eq!(category_target(2, "up"), Some(1));
        for key in ["tab", "left", "right", "escape", "a"] {
            assert_eq!(category_target(1, key), None);
        }
    }

    #[test]
    fn settings_rail_uses_available_logical_workspace() {
        assert_eq!(rail_width(px(700.)), px(56.));
        assert!(rail_width(px(900.)) > px(184.));
        assert!(rail_width(px(1280.)) > px(184.));
        assert_eq!(rail_width(px(1125. / 1.25)), rail_width(px(900.)));
    }
}
