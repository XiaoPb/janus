//! Shared visual language for every Janus page.
//!
//! Pages compose [`Tokens`] plus the small component helpers below instead of
//! hand-picking colors and paddings, so light/dark stay consistent and a page
//! never drifts from the rest of the app.

use gpui_kit::{IntoElement, ParentElement, Styled, div, px, rgb};
use janus_services::ThemeMode;

pub(crate) mod cascade_menu;
pub(crate) mod design;
pub(crate) mod grid;
pub(crate) mod list_style;
pub mod imp;

pub use imp::*;

/// Logical height for regular form fields and dialog actions (not dense toolbars).
pub(crate) fn regular_button(
    button: gpui_kit::component::button::Button,
) -> gpui_kit::component::button::Button {
    use gpui_kit::component::{Sizable as _, Size};
    let button = button.with_size(Size::Medium).h(px(design::control::FORM));
    crate::theme::glass::control::button(button)
}

/// The default Kit outline reads the opaque input background in light mode.
/// Only neutral actions opt into this substitution. Semantic outlines keep
/// their own variant, focus, disabled and hover behavior.
pub(crate) trait NeutralOutline {
    fn neutral_outline(self) -> Self;
}

impl NeutralOutline for gpui_kit::component::button::Button {
    fn neutral_outline(self) -> Self {
        if crate::theme::glass::active() {
            self
        } else {
            self.outline()
        }
    }
}

pub(crate) fn neutral_button(
    button: gpui_kit::component::button::Button,
) -> gpui_kit::component::button::Button {
    regular_button(button).neutral_outline()
}

/// Extend the existing full-row background to the inner border of its padded
/// card without changing vertical size. The caller restores the same positive
/// inset on the content (not independent controls). Never apply to individual
/// action buttons, navigation tiles, or cards themselves.
pub(crate) fn full_bleed_row<E: Styled>(row: E, card_inset: f32) -> E {
    row.w_auto()
        .self_stretch()
        .mx(px(-card_inset))
        .rounded_none()
}

#[cfg(all(test, feature = "fixture-driver"))]
#[gpui_kit::test]
fn full_bleed_geometry_keeps_child_locations_and_scroll_viewport_height(
    cx: &mut gpui_kit::TestAppContext,
) {
    use gpui_kit::{
        Bounds, Context, InteractiveElement, Pixels, Render, StatefulInteractiveElement, Window,
    };
    use std::{cell::RefCell, rc::Rc};
    const MARKER: u32 = 0x157ec3;
    #[derive(Default)]
    struct Observation {
        rows: Vec<Bounds<Pixels>>,
        reference: Vec<Bounds<Pixels>>,
        bleed: Vec<Bounds<Pixels>>,
        card: Vec<Bounds<Pixels>>,
    }
    struct Probe {
        inset: f32,
        width: f32,
        scroll: bool,
        facts: Rc<RefCell<Observation>>,
    }
    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let facts = self.facts.clone();
            let children = |row: gpui_kit::Div| {
                row.flex()
                    .items_center()
                    .gap(px(design::space::SM))
                    .h(px(32.))
                    .child(div().w(px(18.)).h(px(18.)))
                    .child(div().flex_1().min_w_0().h(px(14.)))
                    .child(div().w(px(12.)).h(px(12.)))
            };
            let reference = children(div().w_full().px(px(design::space::XS)))
                .on_children_prepainted({
                    let facts = facts.clone();
                    move |boxes, _, _| facts.borrow_mut().reference = boxes.to_vec()
                });
            let bleed =
                children(full_bleed_row(div(), self.inset).px(px(self.inset + design::space::XS)))
                    .on_children_prepainted({
                        let facts = facts.clone();
                        move |boxes, _, _| facts.borrow_mut().bleed = boxes.to_vec()
                    })
                    .id("full-bleed-geometry-row")
                    .hover(|s| s.bg(rgb(MARKER)));
            let list = div()
                .flex()
                .flex_col()
                .min_w_0()
                .min_h_0()
                .flex_1()
                .gap(px(design::space::XS))
                .child(reference)
                .child(bleed)
                .on_children_prepainted({
                    let facts = facts.clone();
                    move |boxes, _, _| facts.borrow_mut().rows = boxes.to_vec()
                });
            let outer = if self.scroll {
                full_bleed_row(list, self.inset)
                    .px(px(self.inset))
                    .id("geometry-scroll")
                    .overflow_y_scroll()
                    .into_any_element()
            } else {
                list.into_any_element()
            };
            div()
                .w(px(self.width))
                .h(px(160.))
                .border_1()
                .border_color(rgb(0xbababa))
                .p(px(self.inset))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(div().h(px(20.)).w_full())
                .child(outer)
                .on_children_prepainted(move |boxes, _, _| facts.borrow_mut().card = boxes.to_vec())
        }
    }
    let facts = Rc::new(RefCell::new(Observation::default()));
    cx.update(|cx| gpui_kit::init(cx));
    let (view, cx) = cx.add_window_view(|_, _| Probe {
        inset: design::space::MD,
        width: 420.,
        scroll: false,
        facts: facts.clone(),
    });
    for inset in [design::space::MD, design::space::LG] {
        for width in [420., 680.] {
            let mut reference_viewport = None;
            for scroll in [false, true] {
                view.update(cx, |p, cx| {
                    p.inset = inset;
                    p.width = width;
                    p.scroll = scroll;
                    cx.notify();
                });
                cx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    let marker: gpui_kit::Background = rgb(MARKER).into();
                    assert!(
                        !window
                            .painted_quads()
                            .iter()
                            .any(|q| q.background == marker),
                        "an unselected row must not gain background paint"
                    );
                });
                let target;
                {
                    let facts = facts.borrow();
                    let reference = facts.rows[0];
                    let bleed = facts.rows[1];
                    let heading = facts.card[0];
                    let viewport = facts.card[1];
                    if let Some((top, height)) = reference_viewport {
                        assert_eq!(
                            (viewport.top(), viewport.size.height),
                            (top, height),
                            "scroll viewport vertical geometry changed"
                        );
                    } else {
                        reference_viewport = Some((viewport.top(), viewport.size.height));
                    }
                    assert_eq!(reference.left(), heading.left(), "group heading alignment");
                    assert_eq!(reference.size.width, heading.size.width);
                    assert_eq!(bleed.left(), reference.left() - px(inset));
                    assert_eq!(bleed.right(), reference.right() + px(inset));
                    assert_eq!(bleed.size.height, reference.size.height);
                    assert_eq!(facts.reference.len(), facts.bleed.len());
                    for (before, after) in facts.reference.iter().zip(&facts.bleed) {
                        assert_eq!(before.left(), after.left(), "content x changed");
                        assert_eq!(before.size, after.size, "content sizes changed");
                        assert_eq!(
                            before.top() - reference.top(),
                            after.top() - bleed.top(),
                            "content vertical offset changed"
                        );
                    }
                    target = bleed.center();
                }
                cx.simulate_mouse_move(target, None, Default::default());
                cx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    let marker: gpui_kit::Background = rgb(MARKER).into();
                    let quad = window
                        .painted_quads()
                        .into_iter()
                        .find(|q| q.background == marker)
                        .expect("hover background is painted");
                    let row = facts.borrow().rows[1];
                    let scale = window.scale_factor();
                    assert!(
                        (quad.bounds.size.width.0 / scale - f32::from(row.size.width)).abs() <= 1.,
                        "highlight width"
                    );
                });
                cx.simulate_mouse_move(gpui_kit::point(px(0.), px(0.)), None, Default::default());
            }
        }
    }
}

/// GPUI Select retains its delegate, keyboard navigation and native popup.
pub(crate) fn select_surface<E: Styled>(select: E, fill: Option<gpui_kit::Rgba>) -> E {
    crate::theme::glass::control::select(select, fill)
}

pub(crate) fn regular_input(
    state: &gpui_kit::Entity<gpui_kit::base::input::InputState>,
) -> gpui_kit::component::input::Input {
    // Input::h configures its multiline editor, not the single-line frame.
    let input = Styled::h(
        gpui_kit::component::input::Input::new(state),
        px(design::control::FORM),
    );
    input_surface(input)
}

/// Preserve each editor's sizing, semantics and native focus handling.
pub(crate) fn input_surface<E: Styled>(input: E) -> E {
    crate::theme::glass::control::field(input, crate::theme::glass::input_fill())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListDensity {
    Compact,
    #[default]
    Standard,
    Comfortable,
}

impl ListDensity {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::Comfortable];

    // Adjust whitespace, never text metrics or a control's hit area.
    pub fn padding(self, standard: f32) -> f32 {
        match self {
            Self::Compact => standard * 0.5,
            Self::Standard => standard,
            Self::Comfortable => standard + 2.,
        }
    }
}

/// Neutral ground, paper and overlay follow Arke's three palettes. Resolve
/// interactive accents against them, never the other way around.
///
/// Values mirror `assets/themes/janus-light.json` and `janus-dark.json`; the unit
/// tests below keep them in sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub density: ListDensity,
    pub background: u32,
    pub surface: u32,
    pub surface_hover: u32,
    pub ink: u32,
    pub ink_muted: u32,
    pub line: u32,
    pub accent: u32,
    pub accent_ink: u32,
    pub accent_soft: u32,
    pub(crate) brand_wordmark: u32,
    pub danger: u32,
    pub warn: u32,
    pub ok: u32,
    pub(crate) rail_violet: u32,
    shell_stops: [u32; 2],
    chrome: u32,
    control: u32,
    overlay: u32,
    channels: [u32; 8],
}

impl Tokens {
    pub fn for_theme(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::DARK,
            ThemeMode::System | ThemeMode::Light => Self::LIGHT,
        }
    }

    pub const LIGHT: Self = Self {
        density: ListDensity::Standard,
        background: 0xf3f3f3,
        surface: 0xfbfbfb,
        surface_hover: 0xe9e9e9,
        ink: 0x16273c,
        ink_muted: 0x4c6077,
        line: 0xdedede,
        accent: 0x1356b0,
        accent_ink: 0xffffff,
        accent_soft: 0xe0ecff,
        brand_wordmark: 0x1265d7,
        danger: 0xb32643,
        warn: 0x8b4a05,
        ok: 0x006946,
        rail_violet: 0x7852ab,
        // R5.4 full-window rail gradient, now continued behind both title rows.
        shell_stops: [0xececec, 0xf3f3f3],
        chrome: 0xf3f3f3,
        control: 0x738298,
        overlay: 0xffffff,
        channels: [
            0x1356b0, 0x006946, 0x9c4503, 0x7541aa, 0xb32655, 0x006876, 0x815b06, 0x4d4caf,
        ],
    };

    pub const DARK: Self = Self {
        density: ListDensity::Standard,
        background: 0x101012,
        surface: 0x18191b,
        surface_hover: 0x252628,
        ink: 0xe6edf7,
        ink_muted: 0xadbed3,
        line: 0x343537,
        accent: 0x8abfff,
        accent_ink: 0x0b1a2c,
        accent_soft: 0x223e5e,
        brand_wordmark: 0xe6edf7,
        danger: 0xff99ac,
        warn: 0xf6c36b,
        ok: 0x72d7ad,
        rail_violet: 0xc7afff,
        shell_stops: [0x19191b, 0x101012],
        chrome: 0x101012,
        control: 0x8398b2,
        overlay: 0x222326,
        channels: [
            0x8abfff, 0x72d7ad, 0xffb37c, 0xd0a6ff, 0xff93b4, 0x59d8e3, 0xf8d470, 0xb2b0ff,
        ],
    };

    /// Neutral raised surfaces, keeping the semantic dark ink and chart palette.
    pub(crate) const DARK_GRAY: Self = Self {
        background: 0x1c1c1c,
        surface: 0x272727,
        surface_hover: 0x3b3b3b,
        line: 0x505050,
        shell_stops: [0x222222, 0x1c1c1c],
        chrome: 0x1c1c1c,
        overlay: 0x353535,
        control: 0xa0a0a0,
        ..Self::DARK
    };

    /// A validated custom color replaces both ends of the shell gradient.
    pub(crate) fn set_window_background(&mut self, bg: u32) {
        self.background = bg;
        self.shell_stops = [bg; 2];
    }

    /// Existing in-app opacity: blend each endpoint against the same opaque
    /// surface without changing the alpha of controls or the OS window.
    pub(crate) fn blend_window_background(&mut self, opacity: u8) {
        let weight = 100 - u32::from(opacity.min(100));
        self.background = mix_rgb(self.background, self.surface, weight);
        self.shell_stops = self.shell_stops.map(|bg| mix_rgb(bg, self.surface, weight));
    }

    pub(crate) fn shell_stops(&self) -> [u32; 2] {
        self.shell_stops
    }

    /// The only exterior paint layer. Do not restart the gradient on either
    /// title row, the navigation rail, or the gutters around the workspace.
    pub(crate) fn shell_backdrop(&self) -> gpui_kit::Background {
        let [from, to] = self.shell_stops;
        if from == to {
            return gpui_kit::solid_background(rgb(from));
        }
        gpui_kit::linear_gradient(
            135.,
            gpui_kit::linear_color_stop(rgb(from), 0.),
            gpui_kit::linear_color_stop(rgb(to), 1.),
        )
    }

    /// Chrome controls are transparent at rest: the root owns their background.
    pub(crate) fn shell_item_fill(&self, selected: bool) -> gpui_kit::Rgba {
        if selected {
            // Arke's neutral ink wash: keep the material and its tint visible.
            let alpha = match self.surface {
                v if v == Self::DARK.surface => 28,
                v if v == Self::DARK_GRAY.surface => 33,
                _ => 26,
            };
            gpui_kit::rgba((self.ink << 8) | alpha)
        } else {
            gpui_kit::rgba(0)
        }
    }

    pub(crate) fn shell_item_hover(&self) -> gpui_kit::Rgba {
        gpui_kit::rgba((self.ink << 8) | 13)
    }

    /// Fallback for GPUI component slots, not a separate shell paint layer.
    pub fn chrome(&self) -> u32 {
        self.chrome
    }
    pub fn status_surface(&self) -> u32 {
        self.chrome
    }
    pub fn control_border(&self) -> u32 {
        self.control
    }
    pub fn overlay(&self) -> u32 {
        self.overlay
    }
    pub(crate) fn modal_scrim(&self) -> gpui_kit::Rgba {
        // Use the same overlay strength for every modal, without tinting it by accent.
        let ink = if self.surface == Self::LIGHT.surface {
            0x13243b
        } else {
            0x080a0d
        };
        gpui_kit::rgba((ink << 8) | 0x66)
    }
    pub fn focus_ring(&self) -> u32 {
        self.accent
    }
    /// The wordmark is neither a control accent nor a selection fill. Resolve
    /// it once against the actual title-bar backdrop, not the workspace.
    pub(crate) fn with_brand_wordmark(
        mut self,
        effective: ThemeMode,
        selected_accent: u32,
        backdrop: [u32; 2],
        high_contrast: bool,
    ) -> Self {
        self.brand_wordmark = if effective == ThemeMode::Dark {
            self.ink
        } else {
            brand_wordmark_light(selected_accent, backdrop, high_contrast)
        };
        self
    }
    pub fn on_danger(&self) -> u32 {
        contrasting_ink(self.danger)
    }

    /// Preferences use the same swatch identifier in light and dark mode.
    /// Resolve it against every surface where selected-navigation text appears.
    pub fn with_appearance(mut self, accent: u32, high_contrast: bool) -> Self {
        const DEFAULT_BLUE: u32 = 0x1265d7;
        let default = accent == DEFAULT_BLUE || accent == self.accent;
        if high_contrast {
            self.shell_stops = [self.background; 2];
            self.ink_muted = self.ink;
            self.line = self.ink;
            self.control = self.ink;
        }
        if default && !high_contrast {
            return self;
        }
        let input = if default { self.accent } else { accent };
        let [shell_start, shell_end] = self.shell_stops;
        let threshold = if high_contrast { 7.0 } else { 4.5 };
        let anchor = contrasting_ink(self.surface);
        for step in 0..=20 {
            let candidate = mix_rgb(input, anchor, step * 5);
            let selected = mix_rgb(self.surface, candidate, if high_contrast { 6 } else { 10 });
            let surfaces = [
                self.surface,
                self.background,
                self.chrome,
                self.surface_hover,
                self.overlay,
                shell_start,
                shell_end,
                selected,
            ];
            if surfaces
                .iter()
                .all(|&bg| contrast(candidate, bg) >= threshold)
            {
                self.accent = candidate;
                self.accent_ink = contrasting_ink(candidate);
                self.accent_soft = selected;
                break;
            }
        }
        self
    }

    /// Plot colors remain stable when the user picks a different button accent.
    pub fn channel_palette(&self) -> [(u32, &'static str); 6] {
        let names = ["blue", "green", "amber", "violet", "rose", "teal"];
        std::array::from_fn(|i| (self.channels[i], names[i]))
    }
    pub(crate) fn chart_colors(&self) -> [u32; 8] {
        self.channels
    }
}
// A small wordmark uses the same contrast goal as small labels where possible.
// Prefer a gentle tint of the chosen swatch, then the nearest darkening that
// meets the goal. A native backdrop may span both sides of any hue; when even
// black misses the goal, pick the endpoint with the best worst-case contrast.
fn brand_wordmark_light(selected: u32, backdrop: [u32; 2], high_contrast: bool) -> u32 {
    const MAX_WHITE_TINT: u32 = 6;
    // Bound channels separately so a tinted gradient with crossing channels
    // cannot have an interior luminance outside the range we test.
    let [a, b] = backdrop.map(u32::to_be_bytes);
    let low = luminance(u32::from_be_bytes(std::array::from_fn(|i| a[i].min(b[i]))));
    let high = luminance(u32::from_be_bytes(std::array::from_fn(|i| a[i].max(b[i]))));
    let minimum = if high_contrast { 7. } else { 4.5 };
    let worst_contrast = |color| {
        let value = luminance(color);
        if value < low {
            (low + 0.05) / (value + 0.05)
        } else if value > high {
            (value + 0.05) / (high + 0.05)
        } else {
            1.
        }
    };
    (0..=MAX_WHITE_TINT)
        .rev()
        .map(|weight| mix_rgb(selected, 0xffffff, weight))
        .chain((1..=100).map(|weight| mix_rgb(selected, 0, weight)))
        .find(|&color| worst_contrast(color) >= minimum)
        .unwrap_or_else(|| {
            if worst_contrast(0) >= worst_contrast(0xffffff) {
                0
            } else {
                0xffffff
            }
        })
}

// WCAG relative luminance for opaque sRGB token pairs. This does not claim
// that every composited native control or antialiased glyph passes an audit.
pub(crate) fn luminance(rgb: u32) -> f64 {
    let linear = |shift| {
        let n = f64::from((rgb >> shift) & 255_u32) / 255.0;
        if n <= 0.04045 {
            n / 12.92
        } else {
            ((n + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
}

pub(crate) fn contrast(a: u32, b: u32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn contrasting_ink(background: u32) -> u32 {
    if contrast(0, background) >= contrast(0xffffff, background) {
        0
    } else {
        0xffffff
    }
}

/// Source-over for an 8-bit sRGB fill on an opaque surface.
pub(crate) fn composite(base: u32, fill: u32, alpha: u8) -> u32 {
    let a = u32::from(alpha);
    let channel = |shift: u32| {
        let bg = (base >> shift) & 255;
        let fg = (fill >> shift) & 255;
        ((bg * (255 - a) + fg * a + 127) / 255) << shift
    };
    channel(16) | channel(8) | channel(0)
}

pub(crate) fn mix_rgb(a: u32, b: u32, weight: u32) -> u32 {
    let channel = |shift: u32| -> u32 {
        let (a, b) = ((a >> shift) & 255_u32, (b >> shift) & 255_u32);
        ((a * (100 - weight) + b * weight + 50_u32) / 100_u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// Tone of a status badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeTone {
    Ok,
    Warn,
    Danger,
    Neutral,
}

impl BadgeTone {
    /// Background color of the badge for a tone.
    pub fn background(self, tokens: &Tokens) -> u32 {
        match self {
            Self::Ok => tokens.ok,
            Self::Warn => tokens.warn,
            Self::Danger => tokens.danger,
            Self::Neutral => tokens.surface_hover,
        }
    }

    /// Foreground color that stays legible on [`Self::background`].
    pub fn foreground(self, tokens: &Tokens) -> u32 {
        match self {
            Self::Ok | Self::Warn | Self::Danger => contrasting_ink(self.background(tokens)),
            Self::Neutral => tokens.ink,
        }
    }
}

/// Leading tint block used by tool cards and port rows: a rounded square with
/// the entry's initial, so a tool reads as an icon before one ships.
pub fn tint_block(letter: &str, color: u32) -> impl IntoElement {
    div()
        .size(px(design::space::XL))
        .flex()
        .items_center()
        .justify_center()
        .rounded(crate::ui::design::corner::MD)
        .bg(rgb(color))
        .child(
            gpui_kit::component::label::Label::new(letter.to_uppercase())
                .text_sm()
                .text_color(rgb(contrasting_ink(color))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_wordmark_tints_no_more_than_six_percent_and_only_for_readable_chrome() {
        let selected = 0x1265d7;
        let stops = Tokens::LIGHT.shell_stops();
        let refined = brand_wordmark_light(selected, stops, false);
        // At the darkest default chrome stop, even 1% lighter misses 4.5.
        assert_eq!(refined, selected);
        assert!(contrast(refined, stops[0]) >= 4.5);
        assert!(contrast(mix_rgb(selected, 0xffffff, 1), stops[0]) < 4.5);
        let lighter = brand_wordmark_light(selected, [0xffffff; 2], false);
        assert_eq!(lighter, mix_rgb(selected, 0xffffff, 6));
        assert_ne!(lighter, Tokens::LIGHT.accent_soft);
    }

    #[test]
    fn bright_selected_wordmark_darkens_only_as_needed_and_dark_mode_keeps_ink() {
        let selected = 0xf2a85c;
        let stops = [0xffffff, 0xf4e8d8];
        for (high_contrast, minimum) in [(false, 4.5), (true, 7.)] {
            let result = brand_wordmark_light(selected, stops, high_contrast);
            let step = (1..100)
                .find(|&weight| mix_rgb(selected, 0, weight) == result)
                .expect("a readable shade of the chosen hue");
            assert!(stops.into_iter().all(|bg| contrast(result, bg) >= minimum));
            assert!(
                stops
                    .into_iter()
                    .any(|bg| { contrast(mix_rgb(selected, 0, step - 1), bg) < minimum })
            );
        }
        let mut shell = Tokens::DARK_GRAY;
        shell.ink = 0xf7ecdb;
        let actual = shell.with_brand_wordmark(ThemeMode::Dark, selected, stops, true);
        assert_eq!(actual.brand_wordmark, shell.ink);
        assert_eq!(actual.accent, shell.accent);
        assert_eq!(actual.accent_soft, shell.accent_soft);
    }

    #[test]
    fn semantic_colors_match_the_gpui_component_schema() {
        for (t, json) in [
            (
                Tokens::LIGHT,
                include_str!("../../../../assets/themes/janus-light.json"),
            ),
            (
                Tokens::DARK,
                include_str!("../../../../assets/themes/janus-dark.json"),
            ),
        ] {
            // Deserialize through GPUI first: unknown keys such as "primary" are ignored
            // by the component library and must not pass a raw JSON comparison.
            let config: gpui_kit::component::theme::ThemeConfig =
                serde_json::from_str(json).unwrap();
            let config = serde_json::to_value(config).unwrap();
            let colors = &config["colors"];
            for (name, expected) in [
                ("background", t.background),
                ("foreground", t.ink),
                ("button.background", t.surface),
                ("muted.foreground", t.ink_muted),
                ("border", t.line),
                ("primary.background", t.accent),
                ("primary.foreground", t.accent_ink),
                ("accent.background", t.accent_soft),
                ("input.border", t.control_border()),
                ("ring", t.focus_ring()),
                ("popover.background", t.overlay()),
                ("title_bar.background", t.chrome()),
                ("status_bar.background", t.status_surface()),
                ("sidebar.background", t.chrome()),
                ("danger.background", t.danger),
                ("warning.background", t.warn),
                ("success.background", t.ok),
            ] {
                assert_eq!(
                    colors[name].as_str().unwrap_or("missing"),
                    format!("#{expected:06x}"),
                    "{name}"
                );
            }
            for (index, color) in t.channels.iter().take(5).enumerate() {
                assert_eq!(
                    colors[format!("chart.{}", index + 1)],
                    format!("#{color:06x}")
                );
            }
        }
    }

    #[test]
    fn readable_titles_navigation_status_and_plot_on_each_surface() {
        for base in [Tokens::LIGHT, Tokens::DARK] {
            assert_eq!(base.with_appearance(0x1265d7, false), base);
            for accent in [
                0x1265d7,
                0x00765f,
                0x7248c7,
                0xb34d06,
                0,
                0xffffff,
                base.surface,
            ] {
                for high in [false, true] {
                    let t = base.with_appearance(accent, high);
                    assert_eq!(t.channel_palette(), base.channel_palette());
                    for bg in [
                        t.background,
                        t.chrome(),
                        t.surface,
                        t.surface_hover,
                        t.overlay(),
                        t.accent_soft,
                    ] {
                        for fg in [t.ink, t.ink_muted, t.accent] {
                            assert!(
                                contrast(fg, bg) >= if high { 7.0 } else { 4.5 },
                                "{fg:06x} on {bg:06x}"
                            );
                        }
                    }
                    for bg in [t.background, t.surface, t.status_surface()] {
                        for fg in [t.ok, t.danger, t.warn] {
                            assert!(contrast(fg, bg) >= 4.5, "status {fg:06x}");
                        }
                        for fg in t.channels {
                            assert!(contrast(fg, bg) >= 4.5, "plot {fg:06x}");
                        }
                        assert!(contrast(t.control_border(), bg) >= 3.0);
                    }
                    assert!(contrast(t.on_danger(), t.danger) >= 4.5);
                    for tone in [
                        BadgeTone::Neutral,
                        BadgeTone::Danger,
                        BadgeTone::Warn,
                        BadgeTone::Ok,
                    ] {
                        assert!(contrast(tone.foreground(&t), tone.background(&t)) >= 4.5);
                    }
                }
            }
        }
    }

    #[test]
    fn shell_selection_transmits_material_and_outweighs_hover() {
        for base in [Tokens::LIGHT, Tokens::DARK_GRAY, Tokens::DARK] {
            let active = base.shell_item_fill(true);
            let hover = base.shell_item_hover();
            assert!(hover.a > 0. && active.a >= 2. * hover.a && active.a < 0.14);
            for paint in [hover, active] {
                assert_eq!(gpui_kit::Rgba { a: 1., ..paint }, rgb(base.ink));
                for bg in base.shell_stops {
                    let over = mix_rgb(bg, base.ink, (paint.a * 100.).round() as u32);
                    assert!(contrast(base.ink, over) >= 7.);
                    assert!(contrast(base.accent, over) >= 3.);
                }
            }
        }
    }

    #[test]
    fn continuous_shell_uses_transparent_idle_controls_and_readable_color_stops() {
        for base in [Tokens::LIGHT, Tokens::DARK] {
            assert_eq!(base.shell_item_fill(false).a, 0.);
            let [start, end] = base.shell_stops;
            assert_ne!(start, end);
            for accent in [0x1265d7, 0x059669, 0x7248c7, 0xffffff, 0] {
                let t = base.with_appearance(accent, false);
                for step in 0..=100 {
                    let bg = mix_rgb(start, end, step);
                    for fg in [t.ink, t.ink_muted, t.accent] {
                        assert!(contrast(fg, bg) >= 4.5, "{fg:06x} on {bg:06x}");
                    }
                }
            }
            assert_eq!(
                base.with_appearance(base.accent, true).shell_backdrop(),
                gpui_kit::solid_background(rgb(base.background))
            );
            let mut mixed = base;
            mixed.blend_window_background(50);
            assert_eq!(
                mixed.shell_stops,
                [start, end].map(|c| mix_rgb(c, base.surface, 50))
            );
            mixed.blend_window_background(0);
            assert_eq!(
                mixed.shell_backdrop(),
                gpui_kit::solid_background(rgb(base.surface))
            );
            // A custom solid is still a solid if its RGB equals the default token.
            mixed.set_window_background(base.background);
            assert_eq!(
                mixed.shell_backdrop(),
                gpui_kit::solid_background(rgb(base.background))
            );
        }
    }

    #[test]
    fn theme_mode_selects_the_matching_palette() {
        assert_eq!(Tokens::for_theme(ThemeMode::Light), Tokens::LIGHT);
        assert_eq!(Tokens::for_theme(ThemeMode::System), Tokens::LIGHT);
        assert_eq!(Tokens::for_theme(ThemeMode::Dark), Tokens::DARK);
    }

    #[test]
    fn badge_tones_map_to_readable_pairs() {
        let tokens = Tokens::LIGHT;

        assert_eq!(BadgeTone::Ok.background(&tokens), tokens.ok);
        assert_eq!(BadgeTone::Danger.background(&tokens), tokens.danger);
        assert_eq!(BadgeTone::Neutral.background(&tokens), tokens.surface_hover);
        assert_eq!(BadgeTone::Neutral.foreground(&tokens), tokens.ink);
        assert_ne!(
            BadgeTone::Ok.foreground(&tokens),
            BadgeTone::Ok.background(&tokens)
        );
    }

    #[test]
    fn channel_palette_has_six_distinct_colors() {
        let palette = Tokens::LIGHT.channel_palette();

        assert_eq!(palette.len(), 6);
        let mut unique: Vec<u32> = palette.iter().map(|(color, _)| *color).collect();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), palette.len());
    }

    #[test]
    fn settings_accent_and_status_labels_keep_opaque_text_readable() {
        for base in [Tokens::LIGHT, Tokens::DARK] {
            for accent in [base.accent, 0x7c3aed, 0x059669, 0xea580c, base.surface] {
                for high in [false, true] {
                    let t = base.with_appearance(accent, high);
                    let threshold = if high { 7.0 } else { 4.5 };
                    assert!(contrast(t.accent, t.surface) >= threshold);
                    assert!(contrast(t.accent, t.background) >= threshold);
                    assert!(contrast(t.accent_ink, t.accent) >= 4.5);
                    if high {
                        assert!(contrast(t.line, t.surface) >= 3.0);
                    }
                }
            }
            for tone in [
                BadgeTone::Ok,
                BadgeTone::Warn,
                BadgeTone::Danger,
                BadgeTone::Neutral,
            ] {
                assert!(contrast(tone.foreground(&base), tone.background(&base)) >= 4.5);
            }
        }
    }
}
