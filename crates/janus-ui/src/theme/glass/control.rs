//! Small glass surfaces use Kit's existing shape and GPU primitives only.
//! No texture slots, layout children on Kit controls, or additional hit targets.
use super::{Glass, SCOPE, lighting, pressed_shadow, strength};
use crate::ui::{
    Tokens,
    design::{glass::CONTROL_RADIUS, space},
    luminance,
};
use gpui_kit::{
    BoxShadow, Div, Pixels, Rgba, Styled, component::button::Button, linear_color_stop,
    linear_gradient, px, rgba,
};

fn tint(rgb: u32, alpha: f32) -> Rgba {
    rgba((rgb << 8) | alpha.round() as u32)
}

/// The opaque end protects text over unrelated controls beneath the popup.
pub(crate) fn overlay_fill(t: Tokens, material: &Glass) -> gpui_kit::Background {
    if !material.enabled {
        return gpui_kit::rgb(t.surface).into();
    }
    let profile = super::ControlSurfaces::new(true, true, material.component_transparency);
    let tint_rgb = crate::ui::mix_rgb(
        t.surface,
        t.accent_soft,
        u32::from(material.rim.min(100)) / 5,
    );
    linear_gradient(
        155.,
        linear_color_stop(tint(t.surface, 247.), 0.),
        linear_color_stop(tint(tint_rgb, f32::from(profile.popup_alpha())), 1.),
    )
}

fn shade(t: Tokens) -> u32 {
    if luminance(t.ink) > 0.5 {
        t.background
    } else {
        t.ink
    }
}

// Opposing inset lobes model the lit lip and lower return of a convex
// surface. Nothing extends outside the existing button or its focus ring.
fn curvature(t: Tokens, amount: f32) -> Vec<BoxShadow> {
    let lobe = |offset: f32, color: u32, alpha: f32, spread: f32| {
        BoxShadow::new(px(0.), px(offset), tint(color, alpha * amount).into())
            .blur_radius(px(spread))
            .inset()
    };
    vec![
        lobe(space::HAIRLINE, Glass::highlight(t), 155., space::XXS),
        lobe(-space::XXS, shade(t), 57., space::XS),
    ]
}

/// The caller places this once, before the glyph, in its positioned container.
pub(crate) fn lens(t: Tokens, radius: Pixels) -> Option<Div> {
    let amount = strength();
    if amount <= 0. {
        return None;
    }
    let wash = linear_gradient(
        162.,
        linear_color_stop(tint(Glass::highlight(t), 67. * amount), 0.),
        linear_color_stop(tint(t.accent_soft, 8. * amount), 0.67),
    );
    Some(
        lighting::overlay(t, radius, amount, true)
            .rounded(radius)
            .bg(wash)
            .shadow(curvature(t, amount)),
    )
}

fn optics() -> Option<(Tokens, f32)> {
    let amount = strength();
    SCOPE.with_borrow(|scope| (amount > 0.).then_some((scope.as_ref()?.tokens, amount)))
}

pub(crate) fn button(button: Button) -> Button {
    if !super::active() {
        return button;
    }
    let button = button.rounded(CONTROL_RADIUS);
    let Some((t, amount)) = optics() else {
        return button;
    };
    // Kit replays the instance style over every variant, including selected
    // and disabled. Leave foreground, background and all event handling to it.
    // Its active hook is only invoked for enabled, non-loading buttons.
    let button = button.shadow(curvature(t, amount));
    match pressed_shadow() {
        Some(shadow) => button.active(|s| s.shadow(vec![shadow])),
        None => button,
    }
}

/// Select can be drawn after its window scope exits. Derive the slope from
/// the captured fill alone, keeping the mean alpha and ordinary fills intact.
pub(crate) fn select<E: Styled>(element: E, fill: Option<Rgba>) -> E {
    let element = field(element, fill);
    let Some(fill) = fill else { return element };
    let headroom = f32::from(super::INPUT_ORDINARY_FLOOR) / 255. - fill.a;
    let delta = headroom.min(fill.a * 0.45);
    if delta <= 0. {
        return element;
    }
    element.bg(linear_gradient(
        158.,
        linear_color_stop(
            Rgba {
                a: fill.a + delta,
                ..fill
            },
            0.,
        ),
        linear_color_stop(
            Rgba {
                a: fill.a - delta,
                ..fill
            },
            1.,
        ),
    ))
}

pub(crate) fn field<E: Styled>(field: E, fill: Option<Rgba>) -> E {
    let Some(fill) = fill else { return field };
    let field = field.bg(fill);
    if !super::active() {
        // Deferred Select triggers also pass here outside the window scope.
        // They retain the captured fill and get their radius from Kit.
        return field;
    }
    let field = field.rounded(CONTROL_RADIUS);
    match optics() {
        Some((t, amount)) => field.shadow(curvature(t, amount)),
        None => field,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::div;

    #[test]
    fn deferred_select_keeps_its_captured_material() {
        for t in [Tokens::LIGHT, Tokens::DARK] {
            for enabled in [false, true] {
                for percent in [0, 100] {
                    let glass = Glass {
                        enabled,
                        component_transparency: percent,
                        ..Default::default()
                    };
                    let fill = glass.scope(t, 0, super::super::input_fill);
                    let mut trigger = select(div(), fill);
                    let bg = trigger.style().background.clone();
                    if enabled {
                        assert!(bg.is_some());
                        assert_ne!(bg, fill.map(Into::into));
                    } else {
                        assert_eq!(bg, fill.map(Into::into));
                    }
                }
            }
        }
    }

    #[test]
    fn curvature_preserves_control_fill_and_restores_ordinary_style() {
        for t in [Tokens::DARK, Tokens::LIGHT] {
            for (enabled, rim) in [(false, 100), (true, 0), (true, 80)] {
                Glass {
                    enabled,
                    rim,
                    ..Default::default()
                }
                .scope(t, 1, || {
                    let optics = enabled && rim != 0;
                    let fill = rgba((t.surface << 8) | 95);
                    let mut field = field(div(), Some(fill));
                    assert_eq!(field.style().background, Some(fill.into()));
                    assert_eq!(field.style().box_shadow.is_some(), optics);
                    let mut kit = button(Button::new("lens-kit"));
                    assert!(kit.style().background.is_none());
                    assert_eq!(kit.style().box_shadow.is_some(), optics);
                    assert_eq!(lens(t, CONTROL_RADIUS).is_some(), optics);
                    if optics {
                        let lobes = kit.style().box_shadow.as_ref().unwrap();
                        assert_eq!(lobes.len(), 2);
                        assert!(lobes.iter().all(|l| l.inset));
                        assert!(lobes[0].offset.y > px(0.) && lobes[1].offset.y < px(0.));
                    }
                });
            }
        }
    }
}
