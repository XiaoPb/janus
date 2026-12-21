//! Shared, application-local glass material layers. Paint surfaces, never text.
use crate::ui::{Tokens, luminance, mix_rgb};
use gpui_kit::{
    BoxShadow, Div, ObjectFit, ParentElement, Pixels, RenderImage, Rgba, Styled, StyledImage, div,
    img, px, rgba,
};
use std::{cell::RefCell, sync::Arc};
mod curved;
pub(crate) use curved::Recipe;

/// Source is the existing decoded application-local image, never a screen capture.
#[derive(Clone)]
pub(crate) struct Refraction {
    pub(crate) texture: Arc<RenderImage>,
    pub(crate) recipe: curved::Recipe,
}

#[derive(Clone, Default)]
pub(crate) struct Glass {
    /// Glass optics, not ordinary translucent fill.
    pub(crate) enabled: bool,
    pub(crate) component_transparency: u8,
    pub(crate) rim: u8,
    pub(crate) refraction: Option<Refraction>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layer {
    Workspace,
    Panel,
    Log,
    Input,
    Preview,
    Dialog,
    Chart,
    Terminal,
}
struct Scope {
    glass: Glass,
    tokens: Tokens,
    namespace: usize,
    next: usize,
}
thread_local! {
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}
struct RestoreScope(Option<Scope>);
impl Drop for RestoreScope {
    fn drop(&mut self) {
        SCOPE.with_borrow_mut(|slot| *slot = self.0.take());
    }
}
const MAX_SCOPE_CURVES: usize = 32;
fn next_scoped_slot() -> Option<usize> {
    SCOPE.with_borrow_mut(|scope| {
        let scope = scope.as_mut()?;
        if !scope.glass.enabled || scope.next >= MAX_SCOPE_CURVES {
            return None;
        }
        let slot = 100_000 + scope.namespace * 4096 + scope.next;
        scope.next += 1;
        Some(slot)
    })
}
pub(crate) fn current() -> Option<Glass> {
    SCOPE.with_borrow(|scope| scope.as_ref().map(|s| s.glass.clone()))
}
fn scoped_glass() -> Glass {
    SCOPE.with_borrow(|scope| scope.as_ref().map(|s| s.glass.clone()).unwrap_or_default())
}
/// Structural card/panel: grouped surfaces only. Dense rows are fill-only.
pub(crate) fn surface<E: Styled + ParentElement>(el: E, t: Tokens, layer: Layer) -> E {
    let glass = scoped_glass();
    let radius = match layer {
        Layer::Panel => px(16.),
        Layer::Dialog => px(12.),
        Layer::Workspace => px(12.),
        _ => px(8.),
    };
    glass.decorate(el, t, layer, radius)
}
/// Small/scrolling surfaces retain their foreground and have no texture tasks.
pub(crate) fn fill(t: Tokens, base: u32, layer: Layer) -> Rgba {
    let glass = scoped_glass();
    let alpha = (glass.fill(t, layer).a * 255.).round() as u32;
    rgba((base << 8) | alpha)
}
pub(crate) fn active() -> bool {
    scoped_glass().enabled
}
pub(crate) fn input_fill() -> Option<Rgba> {
    SCOPE.with_borrow(|s| {
        let s = s.as_ref()?;
        s.glass
            .translucent()
            .then(|| s.glass.fill(s.tokens, Layer::Input))
    })
}
pub(crate) fn close_window(id: gpui_kit::WindowId) {
    curved::close_window(id);
}
impl Glass {
    pub(crate) fn translucent(&self) -> bool {
        self.enabled || self.component_transparency > 0
    }
    fn adjusted_alpha(&self, legacy: u32, glass_floor: u32, ordinary_floor: u32) -> u32 {
        let (start, end) = if self.enabled {
            (legacy, glass_floor)
        } else {
            (255, ordinary_floor)
        };
        let extra = u32::from(self.component_transparency.min(100));
        start - ((start - end) * extra + 50) / 100
    }
    pub(crate) fn bubble_alpha(&self) -> u32 {
        self.adjusted_alpha(180, 140, 150)
    }
    /// Add an explicitly painted ancestor surface. The recipe is a bounded
    /// colour stack, not a capture of arbitrary siblings or their text.
    pub(crate) fn with_parent(&self, t: Tokens, layer: Layer) -> Self {
        let mut next = self.clone();
        if let Some(source) = &mut next.refraction {
            let fill = self.fill(t, layer);
            source.recipe.push(fill);
        }
        next
    }
    fn rim_source(&self, t: Tokens, layer: Layer) -> Option<Refraction> {
        let source = self.refraction.as_ref()?;
        if layer == Layer::Terminal {
            let mut src = self.with_parent(t, Layer::Panel).refraction?;
            src.recipe.push(self.fill(t, Layer::Terminal));
            return Some(src);
        }
        // Content controls over a grouped workspace panel. Title/search chrome
        // has no workspace parent and must sample the root directly.
        if source.recipe.has_parent()
            && matches!(
                layer,
                Layer::Log | Layer::Input | Layer::Preview | Layer::Chart
            )
        {
            self.with_parent(t, Layer::Panel).refraction
        } else {
            Some(source.clone())
        }
    }
    /// Paint the exact same cached texture and effective opacity sampled by the rim.
    pub(crate) fn wallpaper(&self) -> Option<Div> {
        let source = self.refraction.as_ref()?;
        Some(
            div()
                .absolute()
                .inset_0()
                .size_full()
                .overflow_hidden()
                .child(
                    img(source.texture.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .opacity(source.recipe.opacity()),
                ),
        )
    }
    pub(crate) fn retire_disabled(&self, window: &mut gpui_kit::Window) {
        if !self.enabled || self.rim == 0 {
            curved::clear_disabled(window);
        }
    }
    /// Scope exists only while constructing this window's page tree. Nested
    /// scopes restore the previous value even if construction unwinds.
    pub(crate) fn scope<R>(
        &self,
        tokens: Tokens,
        namespace: usize,
        render: impl FnOnce() -> R,
    ) -> R {
        let previous = SCOPE.with_borrow_mut(|s| {
            s.replace(Scope {
                glass: self.clone(),
                tokens,
                namespace,
                next: 0,
            })
        });
        let _restore = RestoreScope(previous);
        render()
    }

    pub(crate) fn terminal_alpha(max_parent: f32) -> u32 {
        // Target maximum neutral background around #262626: the existing
        // terminal edge still exceeds 3:1 and regular ANSI inks exceed 4.5:1.
        let base = (crate::ui::design::terminal_surface::BACKGROUND & 255) as f32;
        let needed = if max_parent > 38. {
            ((max_parent - 38.) / (max_parent - base) * 255.).ceil()
        } else {
            0.
        };
        (needed as u32).clamp(140, 228)
    }
    pub(crate) fn fill(&self, t: Tokens, layer: Layer) -> Rgba {
        let (base, alpha) = match layer {
            Layer::Workspace => (t.status_surface(), 32),
            Layer::Panel => (t.surface, 82),
            Layer::Log => (t.background, 108),
            Layer::Input => (t.surface, 138),
            Layer::Preview => (t.background, 116),
            Layer::Dialog => (t.surface, 220),
            Layer::Chart => (t.surface, 210),
            Layer::Terminal => {
                let max = self
                    .with_parent(t, Layer::Panel)
                    .refraction
                    .as_ref()
                    .map_or(255., |s| s.recipe.max_channel());
                (
                    crate::ui::design::terminal_surface::BACKGROUND,
                    Self::terminal_alpha(max),
                )
            }
        };
        let (glass_floor, ordinary_floor) = match layer {
            Layer::Workspace => (0, 32),
            Layer::Panel => (44, 82),
            Layer::Log => (65, 108),
            Layer::Input => (96, 138),
            Layer::Preview => (75, 116),
            Layer::Dialog => (190, 220),
            Layer::Chart => (175, 210),
            // Never reduce the existing contrast-protected terminal alpha.
            Layer::Terminal => (alpha, alpha),
        };
        rgba((base << 8) | self.adjusted_alpha(alpha, glass_floor, ordinary_floor))
    }
    fn highlight(t: Tokens) -> u32 {
        if luminance(t.ink) > 0.5 {
            mix_rgb(t.ink, t.accent_soft, 8)
        } else {
            mix_rgb(t.surface, t.accent_soft, 8)
        }
    }
    fn edge(&self, t: Tokens) -> Rgba {
        rgba((t.line << 8) | (if self.rim == 0 { 78 } else { 100 }))
    }
    fn shadows(&self, t: Tokens, layer: Layer) -> Vec<BoxShadow> {
        if !self.enabled || self.rim == 0 {
            return Vec::new();
        }
        let strength = u32::from(self.rim.min(100));
        let shade = if luminance(t.ink) > 0.5 {
            t.background
        } else {
            t.ink
        };
        let color = |rgb: u32, alpha: u32| rgba((rgb << 8) | (alpha * strength / 100)).into();
        let input = matches!(
            layer,
            Layer::Log | Layer::Input | Layer::Preview | Layer::Terminal
        );
        // A barely visible cast shadow provides depth; the actual rim below is
        // separately sampled from the background, not fabricated with glow.
        vec![
            BoxShadow::new(px(0.), px(2.), color(shade, if input { 12 } else { 28 }))
                .blur_radius(px(5.)),
        ]
    }
    pub(crate) fn decorate<E: Styled + ParentElement>(
        &self,
        el: E,
        t: Tokens,
        layer: Layer,
        radius: Pixels,
    ) -> E {
        if !self.enabled {
            return self.style(el, t, layer);
        }
        let radius = if layer == Layer::Panel {
            radius.max(px(16.))
        } else {
            radius
        };
        if let Some(slot) = next_scoped_slot() {
            return self.decorate_curved(el, t, layer, radius, slot);
        }
        // Deterministic budget fallback: still a translucent surface, no task.
        self.style(el, t, layer).rounded(radius)
    }
    /// Stable explicit slots are used by the toolbox and independent window chrome.
    pub(crate) fn decorate_curved<E: Styled + ParentElement>(
        &self,
        el: E,
        t: Tokens,
        layer: Layer,
        radius: Pixels,
        slot: usize,
    ) -> E {
        if !self.enabled {
            return self.style(el, t, layer);
        }
        let mut element = self.style(el, t, layer).relative().rounded(radius);
        if self.rim > 0
            && let Some(source) = self.rim_source(t, layer)
        {
            let strength = f32::from(self.rim.min(100)) / 100.;
            element = element.child(curved::overlay(
                slot,
                source,
                radius,
                Self::highlight(t),
                strength,
            ));
        }
        element
    }
    /// Overlay is absolute and drawn only on narrow edges. The parent owns its
    /// normal hitbox and layout; only cache misses allocate perimeter buffers.
    pub(crate) fn edge_layer(
        &self,
        t: Tokens,
        layer: Layer,
        radius: Pixels,
        scale: f32,
    ) -> Option<Div> {
        let source = self.rim_source(t, layer)?;
        if !self.enabled || self.rim == 0 {
            return None;
        }
        let strength = f32::from(self.rim.min(100)) / 100. * scale;
        if let Some(slot) = next_scoped_slot() {
            return Some(curved::overlay(
                slot,
                source,
                radius,
                Self::highlight(if layer == Layer::Terminal {
                    Tokens::DARK
                } else {
                    t
                }),
                strength,
            ));
        }
        None
    }
    /// Call only on surface elements, never on a text subtree opacity.
    /// Ordinary materials only paint the shared fill, with no optical styling.
    pub(crate) fn style<E: Styled>(&self, element: E, t: Tokens, layer: Layer) -> E {
        if !self.enabled {
            return if self.translucent() {
                element.bg(self.fill(t, layer))
            } else {
                element
            };
        }
        element
            .bg(self.fill(t, layer))
            .border_color(self.edge(t))
            .shadow(self.shadows(t, layer))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scopes_restore_and_cap_curves() {
        let glass = Glass {
            enabled: true,
            ..Default::default()
        };
        assert!(!active());
        glass.scope(Tokens::LIGHT, 1, || {
            assert!(active());
            assert!(input_fill().unwrap().a < 1.);
            let a = next_scoped_slot().unwrap();
            Glass::default().scope(Tokens::DARK, 2, || {
                assert!(!active());
                assert!(next_scoped_slot().is_none());
            });
            assert_eq!(next_scoped_slot(), Some(a + 1));
            for _ in 2..MAX_SCOPE_CURVES {
                assert!(next_scoped_slot().is_some());
            }
            assert!(next_scoped_slot().is_none());
        });
        assert!(!active());
    }
    #[test]
    fn component_transparency_preserves_legacy_and_layer_order_without_optics() {
        let layers = [
            Layer::Workspace,
            Layer::Panel,
            Layer::Log,
            Layer::Input,
            Layer::Preview,
            Layer::Dialog,
            Layer::Chart,
            Layer::Terminal,
        ];
        for t in [Tokens::LIGHT, Tokens::DARK, Tokens::DARK_GRAY] {
            for enabled in [false, true] {
                let baseline = Glass {
                    enabled,
                    ..Default::default()
                };
                let mut previous = layers.map(|l| baseline.fill(t, l).a);
                for component_transparency in (5..=100).step_by(5) {
                    let glass = Glass {
                        enabled,
                        component_transparency,
                        rim: 100,
                        ..Default::default()
                    };
                    let current = layers.map(|l| glass.fill(t, l).a);
                    for (old, new) in previous.iter().zip(current) {
                        assert!(new <= *old);
                    }
                    assert!(current[..4].windows(2).all(|p| p[0] < p[1]));
                    assert!(current[5] > current[4] && current[6] > current[4]);
                    assert!(
                        current[7] >= 228. / 255. - 0.001,
                        "brightest possible parent"
                    );
                    if !enabled {
                        assert!(glass.shadows(t, Layer::Panel).is_empty());
                        glass.scope(t, 0, || {
                            assert!(!active(), "ordinary material must not get glass optics");
                            assert!(input_fill().unwrap().a < 1.);
                            assert!(next_scoped_slot().is_none());
                            for semantic in [t.accent_soft, t.surface_hover, t.background] {
                                let actual = fill(t, semantic, Layer::Input);
                                let expected = rgba((semantic << 8) | 255);
                                assert_eq!(
                                    (actual.r, actual.g, actual.b),
                                    (expected.r, expected.g, expected.b)
                                );
                            }
                        });
                    }
                    previous = current;
                }
                assert!(previous[1] < baseline.fill(t, Layer::Panel).a);
            }
        }
    }

    #[test]
    fn distinct_layers_and_highlight_are_bounded() {
        for t in [Tokens::LIGHT, Tokens::DARK] {
            let glass = Glass {
                enabled: true,
                component_transparency: 0,
                rim: 100,
                refraction: None,
            };
            let alphas = [Layer::Workspace, Layer::Panel, Layer::Log, Layer::Input]
                .map(|l| glass.fill(t, l).a);
            assert!(alphas.windows(2).all(|p| p[0] < p[1]));
            assert!(alphas[3] < 1.);
            let shadows = glass.shadows(t, Layer::Panel);
            assert_eq!(shadows.len(), 1);
            assert!(!shadows[0].inset);
            assert!(
                Glass {
                    enabled: true,
                    component_transparency: 0,
                    rim: 0,
                    refraction: None,
                }
                .shadows(t, Layer::Panel)
                .is_empty()
            );
            assert!(Glass::default().shadows(t, Layer::Panel).is_empty());
            assert_eq!(Glass::default().fill(t, Layer::Log).a, 1.);
        }
    }
}
