//! Shared, application-local glass material layers. Paint surfaces, never text.
use crate::ui::{Tokens, luminance, mix_rgb};
use gpui_kit::{
    Bounds, BoxShadow, Div, ObjectFit, ParentElement, Pixels, RenderImage, Rgba, Styled,
    StyledImage, canvas, div, img, px, rgb, rgba,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};
pub(crate) mod control;
mod curved;
pub(crate) mod fusion;
mod lighting;
pub(crate) mod motion;
pub(crate) use curved::Recipe;

/// Source is the existing decoded application-local image, never a screen capture.
#[derive(Clone)]
pub(crate) struct Refraction {
    pub(crate) texture: Arc<RenderImage>,
    pub(crate) recipe: curved::Recipe,
    pub(crate) bounds: [u32; 2],
    pub(crate) requested_opacity: f32,
    pub(crate) cover_viewport: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(crate) session_projection: bool,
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
/// Pure, comparable input to the global component theme cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ControlSurfaces {
    pub(crate) list: crate::ui::list_style::Profile,
    pub(crate) artwork: bool,
    pub(crate) glass: bool,
    pub(crate) percent: u8,
}

impl ControlSurfaces {
    pub(crate) fn new(artwork: bool, glass: bool, percent: u8) -> Self {
        if !artwork || (!glass && percent == 0) {
            return Self::default();
        }
        Self {
            list: Default::default(),
            artwork,
            glass,
            percent: percent.min(100),
        }
    }

    /// Keep menu contents legible even above unrelated foreground controls.
    /// Only the fill is translucent: selected rows, glyphs, focus and outlines are not.
    pub(crate) fn popup_alpha(self) -> u8 {
        // Reserve contrast for secondary labels even above opposite-tone text.
        self.alpha((238, 226), 224)
    }
    pub(crate) fn button_alpha(self) -> u8 {
        self.alpha((56, 32), 138)
    }
    pub(crate) fn button_hover_alpha(self) -> u8 {
        self.alpha((85, 54), 172)
    }
    fn alpha(self, glass: (u32, u32), ordinary_floor: u32) -> u8 {
        if !self.artwork {
            return 255;
        }
        let (start, floor) = if self.glass {
            glass
        } else {
            (255, ordinary_floor)
        };
        (start - ((start - floor) * u32::from(self.percent.min(100)) + 50) / 100) as u8
    }
}

struct Scope {
    glass: Glass,
    tokens: Tokens,
    namespace: usize,
    next: usize,
}
thread_local! {
    // Kit constructs notifications and dialogs after the route scope exits.
    // Keep only scalar settings, never a second reference to the artwork.
    static OVERLAYS: RefCell<std::collections::HashMap<gpui_kit::WindowId, Glass>> = RefCell::default();
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}
struct RestoreScope(Option<Scope>);
impl Drop for RestoreScope {
    fn drop(&mut self) {
        SCOPE.with_borrow_mut(|slot| *slot = self.0.take());
    }
}
pub(crate) const INPUT_ORDINARY_FLOOR: u8 = 138;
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
/// Secondary blocks need enough separation for captions without covering the
/// entire parent panel. Retain the original fill on opaque surfaces.
pub(crate) fn secondary_fill(t: Tokens) -> Rgba {
    fill(t, t.surface_hover, Layer::Input)
}

pub(crate) fn reduced_motion(window: &gpui_kit::Window) -> bool {
    motion::reduced(window.window_handle().window_id())
}

pub(crate) fn active() -> bool {
    SCOPE.with_borrow(|scope| scope.as_ref().is_some_and(|s| s.glass.enabled))
}

pub(crate) fn radius(ordinary: Pixels, glass: Pixels) -> Pixels {
    if active() { glass } else { ordinary }
}

/// Capture at construction: hover styles run after the material scope exits.
pub(crate) fn hover_fill(t: Tokens) -> Rgba {
    if active() {
        rgba((t.surface_hover << 8) | 72)
    } else {
        rgb(t.surface_hover)
    }
}
pub(crate) fn strength() -> f32 {
    SCOPE.with_borrow(|scope| {
        scope
            .as_ref()
            .filter(|s| s.glass.enabled)
            .map_or(0., |s| f32::from(s.glass.rim.min(100)) / 100.)
    })
}

/// Decorative child only. Keep the original control's hitbox and focus ring.
pub(crate) fn control_light(t: Tokens, radius: Pixels) -> Option<Div> {
    let amount = strength();
    (amount > 0.).then(|| lighting::overlay(t, radius, amount, true))
}

pub(crate) fn pressed_shadow() -> Option<BoxShadow> {
    let amount = strength();
    if amount <= 0. {
        return None;
    }
    SCOPE.with_borrow(|scope| {
        let t = scope.as_ref()?.tokens;
        let tint = rgba((Glass::highlight(t) << 8) | (amount * 105.).round() as u32);
        Some(
            BoxShadow::new(px(0.), px(crate::ui::design::space::HAIRLINE), tint.into())
                .blur_radius(crate::ui::design::corner::MD)
                .inset(),
        )
    })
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
    OVERLAYS.with_borrow_mut(|m| m.remove(&id));
    curved::close_window(id);
    motion::close_window(id);
    lighting::close_window(id);
}
impl Glass {
    pub(crate) fn for_session(mut self) -> Self {
        if let Some(source) = &mut self.refraction {
            source.session_projection = true;
        }
        self
    }
    pub(crate) fn translucent(&self) -> bool {
        self.enabled || self.component_transparency > 0
    }
    /// Artwork and optical Glass are independent; artwork remains visible at 0%.
    pub(crate) fn has_wallpaper(&self) -> bool {
        self.refraction.is_some()
    }
    /// The root still paints its original OS/application material. A selected
    /// wallpaper only changes this structural reading-plane wash; component
    /// fills keep their independent slider and optical material semantics.
    pub(crate) fn workspace_fill(&self, t: Tokens, legacy: u32) -> Rgba {
        if !self.has_wallpaper() {
            return rgb(legacy);
        }
        if self.enabled {
            return self.fill(t, Layer::Workspace);
        }
        let alpha = 32 - (32 * u32::from(self.component_transparency.min(100)) + 50) / 100;
        rgba((legacy << 8) | alpha)
    }
    // Bound the final image contribution, not the opacity of every ancestor.
    fn session_exposure(&self, _t: Tokens, layer: Layer) -> f32 {
        let maximum = match layer {
            Layer::Workspace | Layer::Panel => 0.45,
            Layer::Log => 0.40,
            Layer::Input => 0.35,
            Layer::Terminal => 0.25,
            _ => 0.,
        };
        maximum * f32::from(self.component_transparency.min(100)) / 100.
    }
    fn session_base(t: Tokens, layer: Layer) -> u32 {
        match layer {
            Layer::Workspace => t.status_surface(),
            Layer::Log => t.background,
            Layer::Terminal => crate::ui::design::terminal_surface::BACKGROUND,
            _ => t.surface,
        }
    }
    fn terminal_projection_limit(upper: u32) -> f32 {
        let base = (crate::ui::design::terminal_surface::BACKGROUND & 255) as f32;
        let brightest = [upper & 255, (upper >> 8) & 255, (upper >> 16) & 255]
            .into_iter()
            .max()
            .unwrap_or(0) as f32;
        if brightest <= 38. {
            1.
        } else {
            (38. - base) / (brightest - base)
        }
    }
    pub(crate) fn session_projection_opacity(&self, t: Tokens, layer: Layer) -> Option<f32> {
        let source = self.refraction.as_ref()?;
        let target = self.session_exposure(t, layer) * source.requested_opacity;
        if target <= 0. {
            return None;
        }
        let cap = if layer == Layer::Terminal {
            Self::terminal_projection_limit(source.bounds[1])
        } else {
            crate::theme::backdrop::glass_opacity(
                (target * 100.).ceil() as u8,
                t,
                [Self::session_base(t, layer); 2],
                source.bounds,
            )
        };
        Some(target.min(cap))
    }
    /// Clip the same GPU image at its window-local Cover coordinates. Use an
    /// opaque tinted base so ancestor alpha never attenuates the image twice.
    /// The canvas alone receives opacity; foreground controls remain opaque.
    pub(crate) fn session_projection(
        &self,
        t: Tokens,
        layer: Layer,
        radius: Pixels,
    ) -> Option<Div> {
        let opacity = self.session_projection_opacity(t, layer)?;
        let source = self.refraction.as_ref()?;
        let viewport = source.cover_viewport.clone();
        let texture = source.texture.clone();
        Some(
            div()
                .absolute()
                .inset(px(1.))
                .rounded(radius)
                .overflow_hidden()
                .bg(rgb(Self::session_base(t, layer)))
                // Canvas::paint does not push Style.opacity onto the GPUI window
                // paint stack. A dedicated Div does; keep it around only the
                // image canvas, not the opaque base or any foreground content.
                .child(
                    div().absolute().inset_0().opacity(opacity).child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, _| {
                                let Some(root) = viewport.get() else {
                                    return;
                                };
                                let cover = ObjectFit::Cover.get_bounds(root, texture.size(0));
                                let _ = window.paint_image(
                                    bounds,
                                    cover,
                                    radius.into(),
                                    texture,
                                    0,
                                    false,
                                );
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
                ),
        )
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
            let fill = if layer == Layer::Workspace {
                self.workspace_fill(t, t.status_surface())
            } else {
                self.fill(t, layer)
            };
            source.recipe.push(fill);
        }
        next
    }
    fn rim_source(&self, t: Tokens, layer: Layer) -> Option<Refraction> {
        let source = self.refraction.as_ref()?;
        if source.session_projection
            && self.session_projection_opacity(t, layer).is_some()
            && matches!(layer, Layer::Log | Layer::Input | Layer::Terminal)
        {
            let projected_parent = if layer == Layer::Terminal {
                layer
            } else {
                Layer::Panel
            };
            let mut src = source.clone();
            src.recipe = src.recipe.projected_surface(
                Self::session_base(t, projected_parent),
                self.session_projection_opacity(t, projected_parent)?,
            );
            return Some(src);
        }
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
        let viewport = source.cover_viewport.clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .size_full()
                .overflow_hidden()
                .child(
                    canvas(
                        move |bounds, _, _| viewport.set(Some(bounds)),
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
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
    pub(crate) fn overlay(window: &gpui_kit::Window) -> Self {
        OVERLAYS.with_borrow(|m| {
            m.get(&window.window_handle().window_id())
                .cloned()
                .unwrap_or_default()
        })
    }

    pub(crate) fn retire_disabled(&self, window: &mut gpui_kit::Window) {
        let id = window.window_handle().window_id();
        OVERLAYS.with_borrow_mut(|m| {
            if self.enabled {
                m.insert(
                    id,
                    Self {
                        refraction: None,
                        enabled: true,
                        component_transparency: self.component_transparency,
                        rim: self.rim,
                    },
                );
            } else {
                m.remove(&id);
            }
        });
        if !self.enabled || self.rim == 0 {
            curved::clear_disabled(window);
            motion::close_window(id);
            lighting::close_window(id);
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
            Layer::Workspace => (t.status_surface(), 10),
            Layer::Panel => (t.surface, 38),
            Layer::Log => (t.background, 67),
            Layer::Input => (t.surface, 84),
            Layer::Preview => (t.background, 48),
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
            Layer::Panel => (16, 82),
            Layer::Log => (43, 108),
            Layer::Input => (59, u32::from(INPUT_ORDINARY_FLOOR)),
            Layer::Preview => (23, 116),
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
        rgba((t.line << 8) | (if self.rim == 0 { 78 } else { 48 }))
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
        let radius = Self::surface_radius(layer, radius);
        if let Some(slot) = next_scoped_slot() {
            return self.decorate_curved(el, t, layer, radius, slot);
        }
        // Deterministic budget fallback: still a translucent surface, no task.
        self.style(el, t, layer).rounded(radius)
    }
    fn surface_radius(layer: Layer, requested: Pixels) -> Pixels {
        use crate::ui::design::glass;
        match layer {
            Layer::Panel => requested.max(glass::GROUP_RADIUS),
            Layer::Dialog => requested.max(glass::PANEL_RADIUS),
            _ => requested,
        }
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
        let radius = Self::surface_radius(layer, radius);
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
            if matches!(layer, Layer::Panel | Layer::Dialog) {
                element = element.child(lighting::overlay(t, radius, strength, false));
            }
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
    fn interactive_optics_require_active_material_and_nonzero_rim() {
        for t in [Tokens::LIGHT, Tokens::DARK] {
            for (enabled, rim, expected) in [
                (false, 90, 0.),
                (true, 0, 0.),
                (true, 50, 0.5),
                (true, 255, 1.),
            ] {
                Glass {
                    enabled,
                    rim,
                    ..Default::default()
                }
                .scope(t, 1, || {
                    assert_eq!(strength(), expected);
                    assert_eq!(
                        control_light(t, crate::ui::design::corner::MD).is_some(),
                        expected > 0.
                    );
                    assert_eq!(pressed_shadow().is_some_and(|s| s.inset), expected > 0.);
                });
                assert_eq!(strength(), 0.);
            }
        }
    }
    #[test]
    fn control_surface_cache_key_tracks_only_effective_changes() {
        let reset = ControlSurfaces::default();
        assert_eq!(ControlSurfaces::new(false, true, 65), reset);
        assert_eq!(ControlSurfaces::new(true, false, 0), reset);
        let glass = ControlSurfaces::new(true, true, 0);
        assert_ne!(glass, reset);
        assert_eq!(glass.button_alpha(), 56);
        assert_eq!(glass.button_hover_alpha(), 85);
        assert_eq!(glass.popup_alpha(), 238);
        assert!(ControlSurfaces::new(true, true, 100).button_alpha() < glass.button_alpha());
        let a = ControlSurfaces::new(true, false, 65);
        assert_ne!(a, reset);
        assert_eq!(a, ControlSurfaces::new(true, false, 65));
        assert_ne!(a, ControlSurfaces::new(true, false, 66));
        assert_ne!(a, ControlSurfaces::new(true, true, 65));
        assert_eq!(
            ControlSurfaces::new(true, false, 100),
            ControlSurfaces::new(true, false, 255)
        );
    }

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
    fn session_exposure_is_not_repeated_surface_alpha() {
        let glass = Glass {
            component_transparency: 65,
            ..Default::default()
        };
        let log = glass.session_exposure(Tokens::LIGHT, Layer::Log);
        let input = glass.session_exposure(Tokens::LIGHT, Layer::Input);
        assert!((log - 0.26).abs() < 0.001, "record exposure {log}");
        assert!((input - 0.2275).abs() < 0.001, "composer exposure {input}");
    }
    #[test]
    fn session_projection_is_monotonic_bounded_and_contrast_safe() {
        use crate::ui::{contrast, design::terminal_surface as terminal};
        let frame = image::Frame::new(image::RgbaImage::new(1, 1));
        let source = Refraction {
            texture: Arc::new(RenderImage::new(vec![frame])),
            recipe: Recipe::new([0xffffff; 2], 0.4),
            bounds: [0, 0xffffff],
            requested_opacity: 1.,
            cover_viewport: Default::default(),
            session_projection: true,
        };
        for t in [Tokens::LIGHT, Tokens::DARK, Tokens::DARK_GRAY] {
            for enabled in [false, true] {
                let mut previous = [0.; 5];
                for percent in [0, 35, 65, 100] {
                    let glass = Glass {
                        enabled,
                        component_transparency: percent,
                        refraction: Some(source.clone()),
                        ..Default::default()
                    };
                    for (index, layer) in [
                        Layer::Workspace,
                        Layer::Panel,
                        Layer::Log,
                        Layer::Input,
                        Layer::Terminal,
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let alpha = glass.session_projection_opacity(t, layer);
                        if percent == 0 {
                            assert!(alpha.is_none());
                            continue;
                        }
                        let alpha = alpha.expect("artwork is loaded");
                        assert!(alpha >= previous[index]);
                        assert!(alpha <= glass.session_exposure(t, layer));
                        let base = Glass::session_base(t, layer);
                        if layer == Layer::Terminal {
                            let lightest = mix_rgb(base, 0xffffff, (alpha * 100.).floor() as u32);
                            assert!(contrast(0x9ca3af, lightest) >= 4.5);
                            assert!(contrast(terminal::EDGE, lightest) >= 3.);
                            assert!(contrast(terminal::INK, lightest) >= 4.5);
                            if percent == 65 {
                                assert!(alpha >= 0.1, "terminal must expose real texture");
                            }
                        }
                        previous[index] = alpha;
                    }
                }
            }
        }
        let no_art = Glass {
            component_transparency: 100,
            ..Default::default()
        };
        assert!(
            no_art
                .session_projection_opacity(Tokens::LIGHT, Layer::Log)
                .is_none()
        );
        assert_eq!(Glass::terminal_projection_limit(0x202020), 1.);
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
