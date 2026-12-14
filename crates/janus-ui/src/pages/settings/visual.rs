//! Section navigation and visual settings use the shared Tabler adapter.
use super::*;
use crate::components::app_icon::{Icon, IconId};
type Cx<'a> = Context<'a, JanusApp>;
pub(super) const COLORS: [u32; 10] = [
    0x1265d7, 0x00765f, 0x7248c7, 0xb34d06, 0x5354ae, 0xad3977, 0xaf3436, 0x995800, 0x007f8b,
    0x526d80,
];
pub(super) fn word(en: bool, zh: &'static str, eng: &'static str) -> &'static str {
    if en { eng } else { zh }
}
fn glyph(id: IconId, col: u32) -> Icon {
    Icon::new(id).size(px(16.)).text_color(rgb(col))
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
        Shortcuts => IconId::Keyboard,
        About => IconId::Info,
    }
}
// GPUI already reports logical pixels. Resizing the outer rail must not
// change the Settings navigation or mutate the current category or draft.
fn compact_rail(viewport: Pixels) -> bool {
    viewport < px(1040.)
}
pub(super) fn rail_width(viewport: Pixels) -> Pixels {
    if compact_rail(viewport) {
        px(56.)
    } else {
        px(208.)
    }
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
    let mut nav = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .p(px(8.))
        .w_full()
        .flex_shrink_0()
        .bg(rgb(t.background))
        .rounded_md();
    for (i, section) in SECTIONS.into_iter().enumerate() {
        let selected = section == state.section;
        let title = if section == About {
            word(locale == "en", "关于与更新", "About & updates")
        } else {
            labels(locale, section.label_key())
        };
        let mut item = div()
            .id(("preference", i))
            .relative()
            .flex()
            .flex_shrink_0()
            .gap(px(10.))
            .items_center()
            .h(px(35.))
            .when(compact, |s| s.justify_center())
            .when(!compact, |s| s.px(px(12.)))
            .border_1()
            .border_color(rgba(0))
            .rounded_md()
            .text_size(gpui_kit::rems(13. / 14.))
            .role(Role::Tab)
            .aria_selected(selected)
            .aria_label(title)
            .track_focus(&handles[i])
            .tab_index(0)
            .tab_stop(selected)
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(t.surface_hover)))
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
        if selected {
            item = item
                .bg(rgb(t.surface_hover))
                .font_weight(FontWeight::SEMIBOLD)
                .child(
                    div()
                        .absolute()
                        .left(px(3.))
                        .top(px(8.))
                        .w(px(2.))
                        .h(px(17.))
                        .rounded_full()
                        .bg(rgb(t.accent)),
                );
        }
        if state.dirty(section) {
            item = item.child(
                div()
                    .absolute()
                    .right(px(3.))
                    .top(px(4.))
                    .size(px(5.))
                    .rounded_full()
                    .bg(rgb(t.accent)),
            )
        }
        nav = nav.child(item);
    }
    nav
}
pub(super) fn group(t: &Tokens) -> Div {
    div()
        .flex()
        .flex_col()
        .bg(rgb(t.surface))
        .border_1()
        .border_color(rgb(t.line))
        .rounded_lg()
        .px_3()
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
        .gap_2()
        .pt_1()
        .child(glyph(icon, t.ink_muted))
        .child(caption(text))
}
pub(super) fn caption(text: &'static str) -> Div {
    div()
        .text_size(gpui_kit::rems(13. / 14.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}
pub(super) fn help(t: &Tokens, text: &'static str) -> Div {
    div()
        .text_size(gpui_kit::rems(12. / 14.))
        .text_color(rgb(t.ink_muted))
        .child(text)
}
fn copy(t: &Tokens, id: IconId, title: &'static str, desc: &'static str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .gap_2()
        .items_center()
        .child(glyph(id, t.ink_muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(caption(title))
                .child(help(t, desc)),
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
    div()
        .flex()
        .items_center()
        .gap_2()
        .justify_between()
        .flex_shrink_0()
        .min_h(px(37. + 2. * t.density.padding(8.)))
        .py(px(t.density.padding(8.)))
        .border_b_1()
        .border_color(rgba((t.ink_muted << 8) | 0x50))
        .child(copy(t, id, title, desc))
        .child(control)
}
// Draw one miniature Janus window. The System tile clips two equal-size
// windows instead of shrinking two illustrations into half the available width.
fn mode_thumbnail(i: usize, v: &Values) -> Div {
    let window = |base: Tokens| {
        let t = v.appearance_tokens(base);
        let shell = v.tinted_shell(t);
        let line = |fraction: f32, color: u32| {
            div()
                .h(px(3.))
                .w(relative(fraction))
                .rounded_full()
                .bg(rgb(color))
        };
        let rail = div()
            .w(relative(0.20))
            .flex()
            .flex_col()
            .pt(px(4.))
            .gap(px(5.))
            .child(line(0.92, t.ink_muted))
            .child(line(0.64, t.ink_muted))
            .child(line(0.8, t.ink_muted));
        let paper = div()
            .flex_1()
            .min_w_0()
            .rounded_sm()
            .p(px(4.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .bg(rgb(t.surface))
            .child(
                div()
                    .bg(rgb(t.accent_soft))
                    .rounded_sm()
                    .p(px(2.))
                    .child(line(0.59, t.accent)),
            )
            .child(line(0.79, t.line))
            .child(line(0.46, t.line))
            .child(
                div().flex().justify_end().child(
                    div()
                        .w(px(13.))
                        .h(px(6.))
                        .rounded_full()
                        .bg(rgb(t.accent))
                        .flex()
                        .justify_end()
                        .p(px(1.))
                        .child(div().size(px(4.)).rounded_full().bg(rgb(t.accent_ink))),
                ),
            );
        div()
            .size_full()
            .flex()
            .p(px(5.))
            .gap(px(5.))
            .bg(rgb(shell.background))
            .child(rail)
            .child(paper)
    };
    let frame = div()
        .relative()
        .w_full()
        .h(px(58.))
        .flex_none()
        .rounded_sm()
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
    let choose = move |app: &mut JanusApp, cx: &mut Cx<'_>| {
        app.preferences.state.draft.theme = i;
        app.preferences.state.note = None;
        cx.notify()
    };
    div()
        .id(("scheme", i))
        .flex_none()
        .size(px(108.))
        .justify_center()
        .rounded_md()
        .p_1()
        .gap_1()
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
        .hover(move |s| s.bg(rgb(t.surface_hover)))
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
                .gap(px(4.))
                .when(selected, |s| {
                    s.child(
                        Icon::new(IconId::Success)
                            .size(px(14.))
                            .text_color(rgb(t.accent)),
                    )
                })
                // Allow four CJK glyphs plus the selection icon at the largest UI scale.
                .text_size(px((v.size as f32 * 12. / 14.).clamp(11., 18.)))
                .line_height(px(23.))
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
        .min_w(px(144.))
        .max_w(px(288.))
        .flex()
        .h(px(22.))
        .overflow_hidden()
        .rounded_full()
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
    let mut strip = div().pl(px(24.)).flex().flex_wrap().gap(px(5.));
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
        let dot = div().size(px(28.)).flex_none().rounded_full();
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
                .size(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .rounded_full()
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
        .gap_1()
        .py_2()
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
                    word(
                        en,
                        "用于选中项、主按钮与焦点边框。",
                        "For selection, primary actions and focus.",
                    ),
                ))
                .child(help(&t, current.label(en)))
                .when(current != Swatch(0), |row| {
                    row.child(
                        Button::new("reset-accent")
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
                    .pl(px(24.))
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(hue_strip(v, t, en, cx))
                    .child(
                        div()
                            .size(px(16.))
                            .rounded_full()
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

#[inline(never)]
fn switch(
    id: &'static str,
    value: bool,
    t: Tokens,
    f: fn(&mut Values),
    cx: &mut Cx<'_>,
) -> AnyElement {
    let run = move |app: &mut JanusApp, cx: &mut Cx<'_>| {
        f(&mut app.preferences.state.draft);
        app.preferences.state.note = None;
        cx.notify()
    };
    let mut knob = div()
        .id(id)
        .w(px(36.))
        .h(px(20.))
        .p(px(3.))
        .rounded_full()
        .bg(rgb(if value { t.accent } else { t.ink_muted }))
        .role(Role::Switch)
        .aria_label(id)
        .aria_selected(value)
        .cursor_pointer()
        .tab_index(0)
        .flex()
        .items_center()
        .focus(move |s| s.border_1().border_color(rgb(t.ink)))
        .on_click(cx.listener(move |app, _, _, cx| run(app, cx)))
        .on_key_down(cx.listener(move |app, e: &KeyDownEvent, _, cx| {
            if active_key(e) {
                run(app, cx);
                cx.stop_propagation()
            }
        }));
    if value {
        knob = knob.justify_end()
    }
    knob.child(div().size(px(14.)).rounded_full().bg(rgb(0xffffff)))
        .into_any_element()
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
    // One material setting, with a subordinate tint row. Match copy()'s
    // 16 px glyph and scalable gap so both labels align at any font size.
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap_2()
        .py_2()
        .border_b_1()
        .border_color(rgba((t.ink_muted << 8) | 0x50))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .justify_between()
                .child(copy(&t, IconId::WindowMaximize, label, description))
                .child(appearance::picker(true, p, en, cx)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(16.)).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(rgb(t.ink_muted))
                        .child(word(en, "外框色调", "Frame tint")),
                )
                .child(appearance::tint_picker(p, en, cx)),
        )
}

#[inline(never)]
pub(super) fn appearance(p: &Preferences, t: Tokens, locale: &'static str, cx: &mut Cx<'_>) -> Div {
    let v = &p.state.draft;
    let en = locale == "en";
    let w = |z, e| word(en, z, e);
    let l = |k| labels(locale, k);
    let mut strip = div().flex().flex_wrap().gap_2().py_2();
    for i in MODES {
        let name = match i {
            1 => l("prefs_light"),
            2 => l("prefs_dark"),
            _ => w("跟随系统", "System"),
        };
        strip = strip.child(preview(i, name, v, t, cx));
    }
    let dark_label = w("深色样式", "Dark style");
    let mut shade = div().flex().flex_col().flex_1().min_w_0().child(dark_label);
    if v.theme == 1 {
        shade = shade.child(
            div()
                .text_sm()
                .text_color(rgb(t.ink_muted))
                .child(w("选择深色或跟随系统时应用", "Used with Dark and System")),
        );
    }
    let theme = group(&t).child(strip).child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .py_2()
            .pl(px(16.))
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
        .gap_1()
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
        .child(field(
            &t,
            IconId::Terminal,
            label,
            w(
                "仅用于界面，不改变终端字体。",
                "Leaves the terminal font unchanged.",
            ),
            picker,
        ))
        .child(field(
            &t,
            IconId::Terminal,
            l("prefs_interface_font_size_px"),
            w(
                "独立于终端字号，范围 10–24。",
                "Separate from the terminal font, 10–24 px.",
            ),
            size,
        ))
        .child(field(
            &t,
            IconId::Density,
            w("列表密度", "List density"),
            w(
                "紧凑布局可同时查看更多内容。",
                "Compact spacing fits more content.",
            ),
            appearance::picker(false, p, en, cx),
        ))
        .child(field(
            &t,
            IconId::Time,
            l("prefs_reduce_motion"),
            w("减少界面动画的偏好。", "Prefer fewer animations."),
            switch(
                l("prefs_reduce_motion"),
                v.reduce,
                t,
                |d| d.reduce = !d.reduce,
                cx,
            ),
        ));
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(caption(w("主题模式", "Theme mode")))
        .child(theme)
        .child(caption(w("颜色与背景", "Colors and background")))
        .child(custom_colors(p, en, t, cx))
        .child(artwork::panel(p, en, t, cx))
        .child(caption(w("字体与大小", "Font and size")))
        .child(font)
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
                w(
                    "模拟日志的本地时间固定为 UTC+8。",
                    "Mock logs use UTC+8 for local time.",
                ),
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
    let sample = v.example();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .pb_4()
        .child(help(
            &t,
            w(
                "仅调整显示格式，不改采集时间。",
                "Display formatting never changes the capture time.",
            ),
        ))
        .child(caption(w("界面语言", "Language")))
        .child(lang)
        .child(caption(w("日期与时间", "Date and time")))
        .child(date)
        .child(caption(l("prefs_format_preview")))
        .child(rows(
            &t,
            vec![field(
                &t,
                IconId::Time,
                w("采集时间样例", "Sample timestamp"),
                w("按当前选择预览。", "Preview the selected format."),
                div().text_sm().child(sample),
            )],
        ))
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
    static LOGO: std::sync::OnceLock<std::sync::Arc<Image>> = std::sync::OnceLock::new();
    let image = LOGO.get_or_init(|| {
        std::sync::Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../../../../../assets/icons/app_icon_128.png").to_vec(),
        ))
    });
    let focus = p.diagnostic_focus.get_or_init(|| cx.focus_handle()).clone();
    let license = Button::new("license")
        .label(l("prefs_apache_2_0_view_license"))
        .outline()
        .on_click(cx.listener(|app, _, _, cx| {
            app.preferences.license = !app.preferences.license;
            cx.notify()
        }));
    let header = div()
        .w_full()
        .flex()
        .items_center()
        .gap_4()
        .p_2()
        .child(img(image.clone()).size(px(64.)).flex_shrink_0())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(gpui_kit::rems(22. / 14.))
                        .font_weight(FontWeight::BOLD)
                        .child("Janus"),
                )
                .child(div().w_full().whitespace_normal().text_sm().child(w(
                    "用于设备调试、协议解析与波形分析的 Windows 工作台",
                    "A Windows workspace for device debugging, protocols and waveform analysis.",
                )))
                .child(note(&t, summary))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(license)
                        .child(
                            Button::new("copy-version")
                                .outline()
                                .label(if p.version_copied {
                                    w("已请求复制版本", "Copy requested")
                                } else {
                                    w("复制版本", "Copy version")
                                })
                                .on_click(cx.listener(|app, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        concat!("Janus ", env!("CARGO_PKG_VERSION")).to_owned(),
                                    ));
                                    app.preferences.version_copied = true;
                                    cx.notify();
                                })),
                        ),
                ),
        );
    let mut result = div().flex().flex_col().gap_2().child(header);
    if p.license {
        result = result.child(
            group(&t)
                .child(note(&t, include_str!("../../../../../LICENSE")))
                .child(note(&t, crate::components::app_icon::TABLER_NOTICE))
                .child(note(&t, crate::components::app_icon::TABLER_LICENSE)),
        );
    }
    let info = group(&t).child(field(
        &t,
        IconId::Export,
        w("更新", "Updates"),
        w(
            "版本检查与更新说明",
            "Version checks and release information",
        ),
        div()
            .flex()
            .items_center()
            .children((!p.update_info).then(|| glyph(IconId::Expand, t.ink)))
            .child(
                Button::new("update-details")
                    .ghost()
                    .label(if p.update_info {
                        w("收起", "Hide")
                    } else {
                        w("未接入", "Unavailable")
                    })
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.preferences.update_info = !app.preferences.update_info;
                        cx.notify()
                    })),
            ),
    ));
    let info = if p.update_info {
        info.child(note(&t, l("prefs_unavailable_latest_version_not_checked")).py_2())
    } else {
        info
    };
    let info = info
        .child(field(
            &t,
            IconId::Home,
            w("欢迎页", "Welcome"),
            w(
                "重新打开主页，保留当前会话和配置。",
                "Open Home without closing sessions.",
            ),
            Button::new("home")
                .label(w("重新打开", "Reopen"))
                .outline()
                .on_click(cx.listener(|app, _, _, cx| {
                    app.goto(Route::Home);
                    cx.notify()
                })),
        ))
        .child(field(
            &t,
            IconId::Info,
            w("反馈问题", "Feedback"),
            w(
                "先查看摘要，再手动复制。",
                "Preview diagnostics before copying.",
            ),
            div()
                .flex()
                .items_center()
                .children((!p.summary).then(|| glyph(IconId::Expand, t.ink)))
                .child(
                    Button::new("diagnostics")
                        .track_focus(&focus)
                        .aria_expanded(p.summary)
                        .label(if p.summary {
                            w("收起", "Hide")
                        } else {
                            w("诊断摘要", "Diagnostics")
                        })
                        .ghost()
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.preferences.toggle_diagnostics();
                            // Preserve the same disclosure target across Hide/Show;
                            // Tab reaches Copy next, without activating it.
                            window.focus(&focus, cx);
                            cx.notify()
                        })),
                ),
        ));
    (
        result.child(caption(w("更新与帮助", "Updates and help"))),
        info,
    )
}
#[inline(never)]
pub(super) fn locations(p: &Preferences, t: Tokens, locale: &'static str, cx: &mut Cx<'_>) -> Div {
    let w = |z, e| word(locale == "en", z, e);
    let l = |k| labels(locale, k);
    let saved = if p.revision == 0 {
        l("prefs_not_yet_loaded_or_saved").to_owned()
    } else {
        format!("{} {}", l("prefs_local_preferences_revision"), p.revision)
    };
    let mut fields = group(&t)
        .child(field(
            &t,
            IconId::World,
            w("更新网络", "Update network"),
            w(
                "未接入更新服务，不提供镜像或代理。",
                "No update server, mirror or proxy is configured.",
            ),
            note(&t, w("未启用", "Disabled")),
        ))
        .child(field(
            &t,
            IconId::Save,
            l("prefs_settings_file"),
            "%LOCALAPPDATA% / Janus / preferences-v1.json",
            note(&t, saved),
        ))
        .child(field(
            &t,
            IconId::OpenFolder,
            w("记录目录", "Recording folder"),
            w(
                "在数据与存储中查看或更改默认目录。",
                "View or change defaults in Data and storage.",
            ),
            Button::new("about-data")
                .label(l("prefs_view_recording_folder"))
                .outline()
                .on_click(cx.listener(|app, _, _, cx| select(app, Storage, cx))),
        ))
        .child(field(
            &t,
            IconId::Info,
            w("卸载说明", "Uninstall"),
            w("仅提供操作说明。", "Instructions only."),
            Button::new("uninstall-help")
                .label(if p.uninstall {
                    w("收起  ∧", "Hide  ∧")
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
        fields=fields.child(note(&t,w("安装版请在 Windows 设置 → 应用 → 已安装的应用中管理。此处不会卸载应用或删除记录。","For installed builds, use Windows Settings → Apps → Installed apps. No data is removed here.")).py_2());
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(caption(w("网络与文件位置", "Network and files")))
        .child(fields)
}

fn step_size(inc: bool, cx: &mut Cx<'_>) -> Button {
    Button::new(("size-step", inc as usize))
        .label(if inc { "+" } else { "−" })
        .outline()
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
    let w = |a, b| word(en, a, b);
    let v = &p.state.draft;
    let mut colors = div().flex().flex_wrap().gap_3().py_2();
    if v.tint_choice() == preferences::Tint::Custom {
        let label = w("自定义色调", "Custom tint");
        let c = v.custom_background.unwrap_or(0x808080);
        colors = colors.child(
            div().flex().flex_col().gap_1().child(label).child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(16.))
                            .rounded_full()
                            .bg(rgb(c))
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
            ),
        );
    }
    colors = colors.child(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(w("不透明度", "Opacity"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(appearance::entry(
                        3,
                        w("不透明度 %", "Background opacity %"),
                        p,
                        t,
                        cx,
                    ))
                    .child("%"),
            ),
    );
    let contrast_label = w("高对比度", "High contrast");
    let opacity_help = w(
        "色调仅影响外框，不改变工作区。高对比模式停用色调。",
        "Tint affects only the frame, not the workspace. High contrast disables tint.",
    );
    group(&t)
        .child(palette(p, en, t, cx))
        .child(material_field(p, t, en, cx))
        .child(colors)
        .child(help(&t, opacity_help))
        .child(field(
            &t,
            IconId::Contrast,
            contrast_label,
            w(
                "增强文字与边框对比度。",
                "Increase text and border contrast.",
            ),
            switch(
                contrast_label,
                v.contrast,
                t,
                |d| d.contrast = !d.contrast,
                cx,
            ),
        ))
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
    fn settings_rail_uses_logical_window_breakpoint_in_both_directions() {
        for (logical, expected) in [
            (1041., 208.),
            (1040., 208.),
            (1039., 56.),
            (880., 56.),
            (1040., 208.),
        ] {
            assert_eq!(rail_width(px(logical)), px(expected));
        }
        for (physical, expected) in [(1299., 56.), (1300., 208.)] {
            assert_eq!(rail_width(px(physical / 1.25)), px(expected));
        }
    }
}
