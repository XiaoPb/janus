//! Shared row feedback. Kit still owns selection, focus, scrolling and activation.
use super::{
    Tokens,
    design::{corner, glass as optics, list, space},
    mix_rgb,
};
use crate::theme::{
    glass,
    material::{Material, PICKER},
};
use gpui_kit::{
    base::{Selectable, TestSupportExt as _},
    *,
};
use std::{cell::Cell, time::Instant};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) struct Profile {
    material: Material,
    contrast: bool,
}

impl Profile {
    pub(crate) fn new(index: usize, contrast: bool, glass_enabled: bool) -> Self {
        let mut material = PICKER.get(index).copied().unwrap_or_default();
        if contrast || (material == Material::Glass && !glass_enabled) {
            material = Material::Solid;
        }
        Self { material, contrast }
    }

    fn radius(self) -> Pixels {
        match self.material {
            Material::Glass => optics::CONTROL_RADIUS,
            _ => corner::LG,
        }
    }

    // Leading and trailing opacity. A selected row must stay distinguishable
    // even at maximum artwork exposure, independently of its edge marker.
    fn stops(self, selected: bool) -> (u8, u8) {
        let (hover, active) = match self.material {
            Material::Solid => ((16, 16), (34, 34)),
            Material::Mica => ((20, 14), (43, 31)),
            Material::Acrylic => ((23, 15), (48, 32)),
            Material::MicaAlt => ((24, 18), (50, 38)),
            Material::Glass => ((25, 11), (51, 28)),
            Material::Transparent => ((16, 10), (38, 25)),
        };
        if selected { active } else { hover }
    }
    pub(crate) fn kit_hover(self, t: Tokens) -> SharedString {
        let (a, b) = self.stops(false);
        let accent = t.accent;
        format!("linear-gradient(160deg, #{accent:06x}{a:02x}, #{accent:06x}{b:02x})").into()
    }
    pub(crate) fn kit_active(self, t: Tokens) -> SharedString {
        let (a, _) = self.stops(true);
        format!("#{:06x}{a:02x}", t.accent).into()
    }
}

#[derive(Clone, Copy)]
struct Style {
    tokens: Tokens,
    profile: Profile,
}
impl Global for Style {}
pub(crate) fn install(cx: &mut App, tokens: Tokens, profile: Profile) {
    cx.set_global(Style { tokens, profile });
}
fn style(cx: &App) -> Style {
    cx.try_global::<Style>().copied().unwrap_or(Style {
        tokens: Tokens::LIGHT,
        profile: Profile::default(),
    })
}

#[derive(Clone, Copy)]
struct Fade {
    start: Instant,
    from: [f32; 2],
    target: [f32; 2],
}
impl Fade {
    fn new(now: Instant, target: [f32; 2]) -> Self {
        Self {
            start: now,
            from: target,
            target,
        }
    }
    fn sample(&mut self, now: Instant, target: [f32; 2], reduce: bool) -> [f32; 2] {
        if reduce {
            *self = Self::new(now, target);
            return target;
        }
        let f = (now.saturating_duration_since(self.start).as_secs_f32()
            / list::FADE.as_secs_f32())
        .min(1.);
        let amount = f * f * (3. - 2. * f);
        let value = if f >= 1. {
            self.target
        } else {
            std::array::from_fn(|i| self.from[i] + (self.target[i] - self.from[i]) * amount)
        };
        if self.target != target {
            *self = Self {
                start: now,
                from: value,
                target,
            };
        }
        value
    }
}

#[derive(IntoElement)]
pub(crate) struct Highlight {
    selected: bool,
    secondary: bool,
    native: bool,
    hoverable: bool,
}
pub(crate) fn highlight(selected: bool) -> Highlight {
    Highlight {
        selected,
        secondary: false,
        native: false,
        hoverable: true,
    }
}

impl Highlight {
    pub(crate) fn hoverable(mut self, value: bool) -> Self {
        self.hoverable = value;
        self
    }
}

impl RenderOnce for Highlight {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = style(cx);
        let fade = window.use_keyed_state("list-feedback", cx, |_, _| Cell::new(None::<Fade>));
        // A normal hitbox respects scroll masks and popovers. It never captures
        // pointer events from the row or its nested action buttons.
        div().absolute().inset_0().size_full().hover(|s| s).child(
            canvas(
                |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, hit, w, cx| {
                    let now = cx.background_executor().now();
                    let target = if self.selected {
                        [0., 1.]
                    } else if self.hoverable && hit.is_hovered(w) {
                        [1., 0.]
                    } else {
                        [0., 0.]
                    };
                    let cell = fade.read(cx);
                    let mut tween = cell.get().unwrap_or_else(|| Fade::new(now, target));
                    let value = tween.sample(
                        now,
                        target,
                        style.profile.contrast || cx.reduce_motion() || glass::reduced_motion(w),
                    );
                    cell.set(Some(tween));
                    if value != target {
                        w.request_animation_frame();
                    }
                    style.paint(bounds, value, self.secondary, self.native, w);
                },
            )
            .size_full(),
        )
    }
}

impl Style {
    fn paint(
        self,
        b: Bounds<Pixels>,
        [hover, selected]: [f32; 2],
        secondary: bool,
        native: bool,
        w: &mut Window,
    ) {
        if b.size.width <= px(0.) || b.size.height <= px(0.) {
            return;
        }
        let t = self.tokens;
        let radius = self.profile.radius();
        if !native && hover + selected > 0. {
            let (h1, h2) = self.profile.stops(false);
            let (a1, a2) = self.profile.stops(true);
            let color = |h: u8, a: u8| {
                let alpha = hover * f32::from(h) + selected * f32::from(a);
                if self.profile.material == Material::Solid {
                    rgb(mix_rgb(
                        t.surface,
                        t.accent,
                        (alpha * 100. / 255.).round() as u32,
                    ))
                } else {
                    rgba((t.accent << 8) | alpha.round() as u32)
                }
            };
            let wash = linear_gradient(
                155.,
                linear_color_stop(color(h1, a1), 0.),
                linear_color_stop(color(h2, a2), 1.),
            );
            w.paint_quad(fill(b, wash).corner_radii(radius));
            if self.profile.material == Material::Glass {
                let rim = f32::from(glass::Glass::overlay(w).rim.min(100)) / 100.;
                if rim > 0. {
                    let gleam =
                        glass::fusion::reflection(t).opacity(rim * (hover * 0.45 + selected));
                    w.paint_quad(fill(b, gleam).corner_radii(radius));
                }
            }
        }
        if selected > 0. || secondary {
            let inset = px(space::SM).min(b.size.height / 4.);
            let mark = Bounds::new(
                point(b.left() + px(space::XXS), b.top() + inset),
                size(px(list::MARK_WIDTH), b.size.height - inset * 2.),
            );
            let alpha = if secondary { 1. } else { selected };
            w.paint_quad(
                fill(mark, rgba((t.accent << 8) | (255. * alpha).round() as u32))
                    .corner_radii(px(space::XXS)),
            );
        }
    }
}

pub(crate) fn native_mark(selected: bool) -> Highlight {
    Highlight {
        native: true,
        ..highlight(selected)
    }
}

/// Kit Tree requires a concrete ListItem and applies its own selected background.
pub(crate) fn native_item(
    id: impl Into<ElementId>,
    selected: bool,
    cx: &App,
) -> gpui_kit::component::list::ListItem {
    gpui_kit::component::list::ListItem::new(id)
        .rounded(style(cx).profile.radius())
        .child(native_mark(selected))
}

/// The list delegate receives selection from Kit after constructing the item.
#[derive(IntoElement)]
pub(crate) struct Row {
    base: Stateful<Div>,
    content: Div,
    selected: bool,
    secondary: bool,
}
impl Row {
    pub(crate) fn new(id: impl Into<ElementId>) -> Self {
        Self {
            base: div()
                .id(id)
                .relative()
                .w_full()
                .flex()
                .items_center()
                .px(list::INSET_X)
                .py(list::INSET_Y)
                .text_base(),
            content: div().w_full().min_w_0(),
            selected: false,
            secondary: false,
        }
    }
}
impl Styled for Row {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}
impl ParentElement for Row {
    fn extend(&mut self, children: impl IntoIterator<Item = AnyElement>) {
        self.content.extend(children);
    }
}
impl Selectable for Row {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
    fn is_selected(&self) -> bool {
        self.selected
    }
    fn secondary_selected(mut self, secondary: bool) -> Self {
        self.secondary = secondary;
        self
    }
}
impl RenderOnce for Row {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let s = style(cx);
        self.base
            .test_support()
            .rounded(s.profile.radius())
            .text_color(rgb(s.tokens.ink))
            .child(Highlight {
                secondary: self.secondary,
                ..highlight(self.selected)
            })
            .child(self.content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn row_feedback_is_distinct_and_respects_fallbacks() {
        for (i, material) in PICKER.iter().enumerate() {
            let p = Profile::new(i, false, true);
            assert_eq!(&p.material, material);
            let (a, b) = p.stops(true);
            assert!(a >= b && b > p.stops(false).0);
            assert_eq!(Profile::new(i, true, true).material, Material::Solid);
            for t in [Tokens::LIGHT, Tokens::DARK, Tokens::DARK_GRAY] {
                for accent in [t.accent, 0xe15443, 0x8041bb] {
                    let t = t.with_appearance(accent, false);
                    let bg = mix_rgb(t.surface, t.accent, u32::from(a) * 100 / 255);
                    assert!(super::super::contrast(t.ink, bg) >= 4.5);
                }
            }
        }
        assert_eq!(Profile::new(4, false, false).material, Material::Solid);
    }

    #[::core::prelude::v1::test]
    fn selected_text_and_marker_keep_contrast_for_all_presets() {
        use crate::ui::{composite, contrast};
        let mut prefs = crate::pages::settings::Values::default();
        for index in 0..PICKER.len() {
            for high in [false, true] {
                let profile = Profile::new(index, high, true);
                let (start, end) = profile.stops(true);
                for base in [Tokens::LIGHT, Tokens::DARK, Tokens::DARK_GRAY] {
                    for swatch in 0..10 {
                        prefs.accent = swatch;
                        let t = base.with_appearance(prefs.manual_accent_rgb(), high);
                        for alpha in [start, end] {
                            let bg = if profile.material == Material::Solid {
                                mix_rgb(t.surface, t.accent, (u32::from(alpha) * 100 + 127) / 255)
                            } else {
                                composite(t.surface, t.accent, alpha)
                            };
                            assert!(contrast(t.ink, bg) >= if high { 7. } else { 4.5 });
                            assert!(contrast(t.accent, bg) >= 3.);
                        }
                    }
                }
            }
        }
    }

    #[::core::prelude::v1::test]
    fn row_feedback_retargets_without_flashing_and_stops() {
        let now = Instant::now();
        let mut fade = Fade::new(now, [0., 0.]);
        assert_eq!(fade.sample(now, [1., 0.], false), [0., 0.]);
        let mid = now + list::FADE / 2;
        let halfway = fade.sample(mid, [0., 1.], false);
        assert_eq!(halfway, [0.5, 0.]);
        assert_eq!(fade.sample(mid, [0., 1.], false), halfway);
        assert_eq!(fade.sample(mid + list::FADE, [0., 1.], false), [0., 1.]);
        assert_eq!(fade.sample(mid + list::FADE, [0., 0.], true), [0., 0.]);
    }
}
