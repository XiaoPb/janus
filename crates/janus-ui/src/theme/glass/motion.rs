//! Record selected geometry during prepaint. A separate layer below the whole
//! strip paints the traveling lens, never the target's clipped child.
use super::fusion::Shape;
use crate::ui::{Tokens, design::glass::TRAVEL};
use gpui_kit::{Bounds, ContentMask, Div, ParentElement, Pixels, Styled, WindowId, canvas, div};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    time::Instant,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Strip {
    Rail,
    Tabs,
    Settings,
}

impl Strip {
    fn shell(vertical: bool) -> Self {
        if vertical { Self::Rail } else { Self::Tabs }
    }
}

struct Anchor {
    identity: String,
    bounds: Bounds<Pixels>,
    mask: Bounds<Pixels>,
}

struct Track {
    target: Anchor,
    from: Shape,
    clip: Bounds<Pixels>,
    started: Option<Instant>,
}

type Key = (WindowId, Strip);
thread_local! {
    static TRACKS: RefCell<HashMap<Key, Track>> = RefCell::default();
    static ANCHORS: RefCell<HashMap<Key, Anchor>> = RefCell::default();
    static REDUCED: RefCell<HashSet<WindowId>> = RefCell::default();
}

// Appearance previews belong only to the main window. Do not change GPUI's
// process-wide animation preferences when the draft is updated or cancelled.
pub(crate) fn set_reduced(id: WindowId, reduced: bool) {
    REDUCED.with_borrow_mut(|windows| {
        if reduced {
            windows.insert(id);
        } else {
            windows.remove(&id);
        }
    });
}

pub(super) fn reduced(id: WindowId) -> bool {
    REDUCED.with_borrow(|windows| windows.contains(&id))
}

pub(crate) fn close_window(id: WindowId) {
    set_reduced(id, false);
    TRACKS.with_borrow_mut(|tracks| tracks.retain(|(window, _), _| *window != id));
    ANCHORS.with_borrow_mut(|anchors| anchors.retain(|(window, _), _| *window != id));
}

fn smooth(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

fn interpolate(from: Shape, to: Shape, t: f32, strength: f32) -> Shape {
    if t <= 0. {
        return from;
    }
    if t >= 1. {
        return to;
    }
    // A bounded difference in cap travel prevents a distant selection from
    // becoming one long bar. Preserve the current neck when reversing.
    let p = smooth(t / 0.84);
    let length = to.end - to.start;
    let shift = (to.start + to.end - from.start - from.end) * 0.5;
    let pulse = 4. * p * (1. - p) * strength;
    let stretch = pulse * (shift.abs() * 0.32).min(length * 0.42);
    let contact = smooth((t - 0.64) / 0.17) * (1. - smooth((t - 0.81) / 0.19));
    let recoil = length * contact * 0.048 * strength;
    // Clamp only the advancing cap at the destination. The trailing cap can
    // remain extended while the lens catches up to a rapid change of direction.
    let a = from.start + (to.start - from.start) * p - stretch;
    let b = from.end + (to.end - from.end) * p + stretch;
    Shape {
        start: a.max(from.start.min(to.start)) + recoil,
        end: b.min(from.end.max(to.end)) - recoil,
        waist: (from.waist * (1. - p) + pulse * 0.16).min(0.21),
    }
}

impl Track {
    fn new(target: Anchor, vertical: bool) -> Self {
        Self {
            from: Shape::at(target.bounds, vertical),
            clip: target.mask,
            target,
            started: None,
        }
    }

    fn sample(&self, vertical: bool, now: Instant, strength: f32) -> Shape {
        let to = Shape::at(self.target.bounds, vertical);
        match self.started {
            None => to,
            Some(start) => interpolate(
                self.from,
                to,
                now.duration_since(start).as_secs_f32() / TRAVEL.as_secs_f32(),
                strength,
            ),
        }
    }

    fn update(&mut self, next: Anchor, vertical: bool, now: Instant, strength: f32) -> Shape {
        if self.target.identity != next.identity {
            let old = self.target.bounds;
            // The expanded Home slot includes the rail's resize gutter.
            // Allow that small difference but snap on a genuine reflow.
            let a = Shape::at(old, !vertical);
            let b = Shape::at(next.bounds, !vertical);
            let aligned = (a.start - b.start).abs().max((a.end - b.end).abs())
                <= crate::ui::design::space::SM;
            // The pin and scroll list have different masks. Only join masks
            // when the originating item is really visible in its own viewport.
            let visible = self.target.mask.contains(&old.center())
                && next.mask.contains(&next.bounds.center());
            if aligned && visible {
                self.from = self.sample(vertical, now, strength);
                self.clip = self.clip.union(&next.mask);
                self.started = Some(now);
            } else {
                self.started = None;
            }
        } else if self.target.bounds != next.bounds || self.target.mask != next.mask {
            // Scrolling the same item, a DPI change or a resized window never
            // leaves the indicator animating from stale screen coordinates.
            self.started = None;
        }
        self.target = next;
        if strength == 0.
            || self
                .started
                .is_some_and(|start| now.duration_since(start) >= TRAVEL)
        {
            self.started = None;
        }
        if self.started.is_none() {
            self.clip = self.target.mask;
        }
        self.sample(vertical, now, strength)
    }
}

fn anchor(strip: Strip, identity: String) -> Div {
    div().absolute().inset_0().size_full().child(
        canvas(
            move |bounds, window, _| {
                let key = (window.window_handle().window_id(), strip);
                let mask = window.content_mask().bounds;
                ANCHORS.with_borrow_mut(|anchors| {
                    anchors.insert(
                        key,
                        Anchor {
                            identity,
                            bounds,
                            mask,
                        },
                    );
                });
            },
            |_, (), _, _| {},
        )
        .size_full(),
    )
}

fn layer(t: Tokens, strip: Strip) -> Option<Div> {
    let strength = super::strength();
    if strength <= 0. {
        return None;
    }
    let vertical = strip != Strip::Tabs;
    Some(
        div().absolute().inset_0().size_full().child(
            canvas(
                |_, _, _| (),
                move |_, (), window, cx| {
                    let key = (window.window_handle().window_id(), strip);
                    let Some(next) = ANCHORS.with_borrow_mut(|a| a.remove(&key)) else {
                        TRACKS.with_borrow_mut(|tracks| tracks.remove(&key));
                        return;
                    };
                    // Selection movement communicates the destination of a route change.
                    // Janus can disable it per window. System reduction softens only the
                    // decorative deformation, without changing GPUI's global preference.
                    let strength = if reduced(key.0) {
                        0.
                    } else if cx.reduce_motion() {
                        strength * 0.35
                    } else {
                        strength
                    };
                    let now = cx.background_executor().now();
                    let bounds = next.bounds;
                    let (shape, clip, moving) = TRACKS.with_borrow_mut(|tracks| {
                        use std::collections::hash_map::Entry;
                        match tracks.entry(key) {
                            Entry::Vacant(slot) => {
                                let state = slot.insert(Track::new(next, vertical));
                                (state.from, state.clip, false)
                            }
                            Entry::Occupied(mut slot) => {
                                let state = slot.get_mut();
                                let shape = state.update(next, vertical, now, strength);
                                (shape, state.clip, state.started.is_some())
                            }
                        }
                    });
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                        shape.paint(window, t, bounds, vertical);
                    });
                    if moving {
                        window.request_animation_frame();
                    }
                },
            )
            .size_full(),
        ),
    )
}

pub(crate) fn selection_layer(t: Tokens, vertical: bool) -> Option<Div> {
    layer(t, Strip::shell(vertical))
}
pub(crate) fn selection_target(vertical: bool, identity: String) -> Div {
    anchor(Strip::shell(vertical), identity)
}
pub(crate) fn settings_layer(t: Tokens) -> Option<Div> {
    layer(t, Strip::Settings)
}
pub(crate) fn settings_target(index: usize) -> Option<Div> {
    (super::strength() > 0.).then(|| anchor(Strip::Settings, index.to_string()))
}
#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px, size};

    #[test]
    fn preview_reduction_is_window_local_and_reversible() {
        let main = WindowId::from(11_u64);
        let child = WindowId::from(12_u64);
        set_reduced(main, true);
        assert!(reduced(main) && !reduced(child));
        set_reduced(main, false);
        assert!(!reduced(main));
        set_reduced(child, true);
        close_window(child);
        assert!(!reduced(child));
    }

    #[test]
    fn neighboring_lobes_join_and_settle_in_both_directions() {
        let a = Shape {
            start: 0.,
            end: 40.,
            waist: 0.,
        };
        let b = Shape {
            start: 44.,
            end: 84.,
            waist: 0.,
        };
        for (from, to) in [(a, b), (b, a)] {
            assert_eq!(interpolate(from, to, 0., 1.), from);
            let mid = interpolate(from, to, 0.43, 1.);
            assert!(mid.start < 20. && mid.end > 64. && mid.waist > 0.1);
            for i in 0..=100 {
                let s = interpolate(from, to, i as f32 / 100., 1.);
                assert!(s.start >= 0. && s.end <= 84. && s.end > s.start && s.waist < 0.5);
            }
            assert_eq!(interpolate(from, to, 1., 1.), to);
        }
    }

    #[test]
    fn retarget_scroll_and_reduced_motion_retire_the_track() {
        let now = Instant::now();
        let tile = |x| Bounds::new(point(px(x), px(0.)), size(px(120.), px(32.)));
        let mask = Bounds::new(point(px(0.), px(0.)), size(px(600.), px(32.)));

        let anchor = |id: &str, x| Anchor {
            identity: id.into(),
            bounds: tile(x),
            mask,
        };
        let mut state = Track::new(anchor("a", 0.), false);
        state.update(anchor("b", 124.), false, now, 1.);
        let mid = now + TRAVEL / 3;
        let before = state.sample(false, mid, 1.);
        assert_eq!(state.update(anchor("a", 0.), false, mid, 1.), before);
        assert_eq!(state.update(anchor("d", 372.), false, mid, 1.), before);
        let through = state.sample(false, mid + TRAVEL / 2, 1.);
        assert!(through.start > 120. && through.end < 450. && through.end - through.start < 240.);
        state.update(anchor("d", 364.), false, mid, 1.);
        assert!(state.started.is_none());
        state.update(anchor("c", 240.), false, mid, 0.);
        assert!(state.started.is_none());
        state.update(anchor("b", 116.), false, mid, 1.);
        state.update(anchor("b", 116.), false, mid + TRAVEL, 1.);
        assert!(state.started.is_none());
    }
}
