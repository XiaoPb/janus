//! A moving caustic over the cached rim. Pointer events never invalidate its texture.
use super::Glass;
use crate::ui::{
    Tokens,
    design::glass::{FADE_S, FOCUS_RADIUS, PRESS_S, RELEASE_S},
};
use gpui_kit::{
    App, Bounds, Div, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Styled, Window, WindowId, canvas, div, fill, linear_color_stop,
    linear_gradient, point, px, rgba, size,
};
use std::{cell::RefCell, collections::VecDeque, time::Instant};

// Only hovered surfaces and their short-lived release trails need state.
const MAX_TRAILS: usize = 64;
const LIGHT_STEPS: usize = 8;

#[derive(Clone, Copy, PartialEq)]
struct Target {
    window: WindowId,
    bounds: Bounds<Pixels>,
    interactive: bool,
}

struct Trail {
    target: Target,
    pointer: Point<Pixels>,
    inside: bool,
    held: bool,
    hover: f32,
    depth: f32,
    changed: Instant,
    pressure_changed: Instant,
}

thread_local! {
    static TRAILS: RefCell<VecDeque<Trail>> = const { RefCell::new(VecDeque::new()) };
}

pub(crate) fn close_window(id: WindowId) {
    TRAILS.with_borrow_mut(|trails| trails.retain(|trail| trail.target.window != id));
}

fn fade(from: f32, inside: bool, elapsed: f32) -> f32 {
    let t = (elapsed / FADE_S).clamp(0., 1.);
    from + (u8::from(inside) as f32 - from) * t * t * (3. - 2. * t)
}

fn pressure(from: f32, held: bool, elapsed: f32) -> f32 {
    if held {
        1. - (1. - from) * (1. - elapsed / PRESS_S).max(0.).powi(2)
    } else if elapsed < RELEASE_S {
        let t = elapsed / RELEASE_S;
        from * (1. - t).powi(3) * (t * std::f32::consts::TAU).cos()
    } else {
        0.
    }
}

impl Trail {
    fn set_held(&mut self, held: bool, now: Instant) {
        if self.held != held {
            let elapsed = now.duration_since(self.pressure_changed).as_secs_f32();
            self.depth = pressure(self.depth, self.held, elapsed);
            // Preserve a short click even if down and up fell in the same frame.
            if !held {
                self.depth = self.depth.max(0.45);
            }
            self.pressure_changed = now;
            self.held = held;
        }
    }
}

fn update(target: Target, position: Option<Point<Pixels>>, button: Option<bool>) -> bool {
    TRAILS.with_borrow_mut(|trails| {
        let now = Instant::now();
        let Some(trail) = trails.iter_mut().find(|entry| entry.target == target) else {
            let Some(pointer) = position else {
                return false;
            };
            if trails.len() >= MAX_TRAILS {
                trails.pop_front();
            }
            trails.push_back(Trail {
                target,
                pointer,
                inside: true,
                held: button == Some(true),
                hover: 0.,
                depth: 0.,
                changed: now,
                pressure_changed: now,
            });
            return true;
        };
        let mut changed = trail.inside != position.is_some();
        if changed {
            trail.hover = fade(
                trail.hover,
                trail.inside,
                now.duration_since(trail.changed).as_secs_f32(),
            );
            trail.changed = now;
            trail.inside = position.is_some();
        }
        if let Some(pointer) = position {
            changed |= trail.pointer != pointer;
            trail.pointer = pointer;
        }
        if !trail.inside || button.is_some() {
            let held = trail.inside && button == Some(true);
            changed |= trail.held != held;
            trail.set_held(held, now);
        }
        changed
    })
}

// Project the focus onto the rounded rectangle eroded by the disc radius.
// The remaining circular arc lets a glint move even on a fully round button.
fn focus(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    r: Pixels,
    pointer: Point<Pixels>,
) -> Point<Pixels> {
    let core = bounds.inset(radius.max(r));
    let nearest = point(
        pointer.x.max(core.left()).min(core.right()),
        pointer.y.max(core.top()).min(core.bottom()),
    );
    let delta = pointer - nearest;
    let length = f32::from(delta.x).hypot(f32::from(delta.y));
    let arc = f32::from(radius - r).max(0.);
    if length <= arc {
        pointer
    } else {
        nearest + point(delta.x * (arc / length), delta.y * (arc / length))
    }
}

fn paint(
    target: Target,
    radius: Pixels,
    tint: u32,
    strength: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let bounds = target.bounds;
    let visible = bounds.intersect(&window.content_mask().bounds);
    if visible.is_empty() {
        return;
    }
    let view = window.current_view();
    let within = move |p| visible.contains(&p).then_some(p);
    // Capture observes the pointer even over a child button. No hitbox, focus, or
    // propagation changes: the existing controls own clicks, drags and tooltips.
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
        let released = (e.pressed_button != Some(MouseButton::Left)).then_some(false);
        if phase.capture() && update(target, within(e.position), released) {
            cx.notify(view);
        }
    });
    window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
        if phase.capture() && update(target, None, Some(false)) {
            cx.notify(view);
        }
    });
    if target.interactive {
        window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
            if phase.capture()
                && e.button == MouseButton::Left
                && update(target, within(e.position), Some(true))
            {
                cx.notify(view);
            }
        });
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase.capture()
                && e.button == MouseButton::Left
                && update(target, within(e.position), Some(false))
            {
                cx.notify(view);
            }
        });
    }
    let position = window
        .is_window_hovered()
        .then(|| window.mouse_position())
        .and_then(within);
    update(
        target,
        position,
        (!window.is_window_active()).then_some(false),
    );
    let reduced = cx.reduce_motion() || super::motion::reduced(target.window);
    let frame = TRAILS.with_borrow_mut(|trails| {
        let i = trails.iter().position(|trail| trail.target == target)?;
        let trail = &trails[i];
        let now = Instant::now();
        let age = now.duration_since(trail.changed).as_secs_f32();
        if !trail.inside && (reduced || age >= FADE_S) {
            trails.remove(i);
            return None;
        }
        let pressed_age = now.duration_since(trail.pressure_changed).as_secs_f32();
        let moving = age < FADE_S
            || if trail.held {
                pressed_age < PRESS_S
            } else {
                trail.depth != 0. && pressed_age < RELEASE_S
            };
        if !reduced && moving {
            window.request_animation_frame();
        }
        let (alpha, depth) = if reduced {
            (1., 0.)
        } else {
            (
                fade(trail.hover, trail.inside, age),
                pressure(trail.depth, trail.held, pressed_age),
            )
        };
        Some((trail.pointer, alpha * strength, depth))
    });
    let Some((pointer, alpha, depth)) = frame else {
        return;
    };
    let half = bounds.size.width.min(bounds.size.height) * 0.5;
    let radius = radius.min(half);
    let color = |a: f32| rgba((tint << 8) | (a * alpha).round() as u32);
    if target.interactive {
        // Only the optical surface compresses. Layout and text remain stationary.
        let inset = half * (0.025 + 0.115 * depth);
        // The reflective shoulder tilts toward the pointer. Normalizing by each
        // axis keeps the response visible even on very wide controls.
        let delta = pointer - bounds.center();
        let slope = delta.x / bounds.size.width;
        let lift = delta.y / bounds.size.height;
        let gleam = linear_gradient(
            180. + 76. * slope,
            linear_color_stop(color(52. + 48. * depth.abs()), 0.),
            linear_color_stop(color(0.), (0.58 + lift * 0.56).clamp(0.25, 0.95)),
        );
        window.paint_quad(
            fill(bounds.inset(inset), gleam).corner_radii((radius - inset).max(px(0.))),
        );
    }
    // Concentric translucent discs approximate a radial highlight using ordinary
    // GPUI quads. Each disc stays inside the original rounded outline.
    let outer = half.min(px(FOCUS_RADIUS)) * (1. - 0.24 * depth);
    for step in 1..=LIGHT_STEPS {
        let f = step as f32 / LIGHT_STEPS as f32;
        let r = (outer * f).min(half);
        let center = focus(bounds, radius, r, pointer);
        let disc = Bounds::centered_at(center, size(r * 2., r * 2.));
        window.paint_quad(fill(disc, color((8. - 6. * f) * (1. + depth))).corner_radii(r));
    }
}

pub(crate) fn overlay(t: Tokens, radius: Pixels, strength: f32, interactive: bool) -> Div {
    let tint = Glass::highlight(t);
    let strength = strength.clamp(0., 1.);
    div().absolute().inset_0().size_full().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                if strength > 0. {
                    let target = Target {
                        window: window.window_handle().window_id(),
                        bounds,
                        interactive,
                    };
                    paint(target, radius, tint, strength, window, cx);
                }
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_control_glint_tracks_the_pointer_without_escaping_the_arc() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(32.), px(32.)));
        let at = |x| focus(bounds, px(16.), px(4.), point(px(x), px(16.)));
        assert_eq!(at(0.).x, px(4.));
        assert_eq!(at(22.).x, px(22.));
        assert_eq!(at(32.).x, px(28.));
    }

    #[test]
    fn stationary_input_does_not_notify_and_close_retires_only_one_window() {
        let a = Target {
            window: WindowId::from(1_u64),
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(32.), px(32.))),
            interactive: true,
        };
        let b = Target {
            window: WindowId::from(2_u64),
            ..a
        };
        let p = Some(a.bounds.center());
        assert!(update(a, p, None));
        assert!(update(b, p, None));
        assert!(!update(a, p, None));
        assert!(update(a, p, Some(true)));
        assert!(!update(a, p, None));
        assert!(update(a, None, None));
        assert!(!update(a, None, None));
        close_window(a.window);
        TRAILS.with_borrow(|trails| assert!(trails.iter().all(|e| e.target != a)));
        assert!(update(a, p, None));
        assert!(!update(b, p, None));
        close_window(a.window);
        close_window(b.window);
    }

    #[test]
    fn hover_reversal_is_continuous_and_stops() {
        let halfway = fade(0., true, FADE_S * 0.5);
        assert_eq!(halfway, 0.5);
        assert_eq!(fade(halfway, false, 0.), halfway);
        assert_eq!(fade(halfway, false, FADE_S), 0.);
        assert_eq!(fade(0., true, 20.), 1.);
    }

    #[test]
    fn release_rebounds_then_stops_within_bounds() {
        assert_eq!(pressure(0., true, PRESS_S), 1.);
        assert!(pressure(1., false, RELEASE_S * 0.5) < 0.);
        assert_eq!(pressure(1., false, RELEASE_S), 0.);
        for step in 0..=100 {
            let depth = pressure(1., false, RELEASE_S * step as f32 / 100.);
            assert!((0. ..0.5).contains(&(0.025 + 0.115 * depth)));
        }
    }
}
