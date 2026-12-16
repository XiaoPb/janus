//! Probes are installed only in --smoke-mock. These are actual GPUI layout
//! boxes, not estimates from the design tokens or synthetic DPI overrides.
use crate::Route;
use gpui_kit::{Bounds, Div, Pixels, Window};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy)]
pub(crate) enum Part {
    Slot,
    Pinned,
    Rail,
    Frame,
    Body,
    Status,
    Shell,
    Toggle,
    Search,
    SearchDialog,
    CaptionActions,
    Brand,
    BrandLogo,
    RailGlyph,
}

#[derive(Clone)]
pub(crate) struct LayoutProbe(Rc<RefCell<[Option<Bounds<Pixels>>; 14]>>, pub (f32, f32));

impl LayoutProbe {
    pub fn new(width: f32, height: f32) -> Self {
        Self(Default::default(), (width, height))
    }
    pub fn observe(&self, parent: Div, item: usize, part: Part) -> Div {
        let probe = self.clone();
        parent.on_children_prepainted(move |children, _, _| {
            probe.0.borrow_mut()[part as usize] = children.get(item).copied()
        })
    }
    pub fn check_toggle(&self, window: &Window, expected: f32, compact: bool) {
        let boxes = self.0.borrow();
        let get = |part: Part| boxes[part as usize].expect("missing header bounds");
        let rail = get(Part::Rail);
        let toggle = get(if compact { Part::Slot } else { Part::Toggle });
        let search = get(Part::Search);
        let brand = get(Part::Brand);
        assert!(
            brand.right() <= search.left(),
            "search overlaps the wordmark"
        );
        if !compact {
            assert!(
                brand.right() <= toggle.left(),
                "toggle overlaps the wordmark"
            );
        }
        let right = f32::from(toggle.right());
        let gutter = f32::from(rail.right() - toggle.center().x);
        let close = |a: f32, b: f32| (a - b).abs() * window.scale_factor() <= 1.01;
        assert!(close(f32::from(rail.size.width), expected));
        assert!(
            close(
                f32::from(get(Part::BrandLogo).center().x),
                f32::from(get(Part::RailGlyph).center().x)
            ),
            "caption logo and sidebar glyph must share a horizontal center"
        );
        assert!(close(
            f32::from(brand.size.width),
            crate::ui::design::shell::BRAND_WORDMARK_WIDTH
        ));
        assert!(close(
            f32::from(brand.size.height),
            crate::ui::design::shell::BRAND_WORDMARK_HEIGHT
        ));
        assert!(close(f32::from(toggle.size.width), 32.));
        assert!(close(f32::from(toggle.size.height), 32.));
        assert!(close(
            f32::from(toggle.top()),
            if compact { 56. } else { 8. }
        ));
        assert!(close(
            f32::from(get(Part::Pinned).left() - rail.right()),
            12.
        ));
        assert!(search.left() >= rail.right(), "search intrudes on rail");
        eprintln!(
            "JANUS_RAIL width={expected} toggle_right={right} center_inset={gutter} search_x={}",
            f32::from(search.left())
        );
        if compact {
            assert!(close(
                f32::from(toggle.center().x),
                f32::from(rail.center().x)
            ));
        } else {
            let center = toggle.center().x;
            assert!(close(f32::from(rail.right() - center), 2.));
            assert!(close(f32::from(get(Part::Frame).left() - center), 10.));
            assert!(toggle.right() <= search.left());
            assert!(
                close(gutter, super::navigation::RAIL_TOGGLE_GUTTER),
                "width {expected}, toggle right {right}, gutter {gutter}"
            );
        }
    }
    pub(crate) fn search_input_center(&self) -> gpui_kit::Point<Pixels> {
        self.0.borrow()[Part::Search as usize]
            .expect("missing search field")
            .center()
    }

    pub(crate) fn check_search_trigger(&self, window: &Window) {
        let b = self.0.borrow();
        let search = b[Part::Search as usize].expect("missing search field");
        let shell = b[Part::Shell as usize].expect("missing shell bounds");
        let right = b[Part::CaptionActions as usize].expect("missing caption actions");
        assert!(search.right() <= right.left());
        let delta = search.center().x - shell.center().x;
        let error = f32::from(delta.abs()) * window.scale_factor();
        assert!(error <= 1.01, "search input alignment error: {error}px");
    }
    pub(crate) fn check_search_center(&self, window: &Window) {
        self.check_search_trigger(window);
        let bounds = self.0.borrow();
        let input = bounds[Part::Search as usize].expect("missing search field");
        let panel = bounds[Part::SearchDialog as usize].expect("missing search results");
        for (name, actual, expected) in [
            ("left", panel.left(), input.left()),
            ("right", panel.right(), input.right()),
            (
                "top",
                panel.top(),
                input.bottom() + gpui_kit::px(crate::ui::design::space::XS),
            ),
        ] {
            let error = f32::from((actual - expected).abs()) * window.scale_factor();
            assert!(
                error <= 1.01,
                "search anchor {name}: {actual:?} != {expected:?} ({error}px)"
            );
        }
        eprintln!("JANUS_SEARCH centered_input_anchored_results=ok");
    }
    pub(crate) fn status_top(&self) -> f32 {
        self.0.borrow()[Part::Status as usize]
            .expect("status measured")
            .origin
            .y
            .into()
    }
    pub fn report(&self, window: &Window, route: Route, compact: bool, expected: f32) {
        self.check_toggle(window, expected, compact);
        let [slot, pin, rail, frame, body, status, shell, ..] = self.0.take();
        let [slot, pin, rail, frame, body, status, shell] =
            [slot, pin, rail, frame, body, status, shell]
                .map(|b| b.expect("missing native layout bound"));
        let size = window.viewport_size();
        let scale = window.scale_factor();
        let px = |p: Pixels| f32::from(p);
        let width = px(shell.size.width);
        let height = px(shell.size.height);
        let viewport_w = px(size.width);
        let viewport_h = px(size.height);
        let rail_w = px(rail.size.width);
        let split = px(rail.origin.y);
        let pin_y = px(pin.origin.y);
        let pin_h = px(pin.size.height);
        let slot_y = px(slot.origin.y);
        let slot_h = px(slot.size.height);
        let frame_x = px(frame.origin.x);
        let frame_y = px(frame.origin.y);
        let frame_w = px(frame.size.width);
        let frame_h = px(frame.size.height);
        let body_bottom = px(body.origin.y + body.size.height);
        let status_x = px(status.origin.x);
        let status_y = px(status.origin.y);
        let status_w = px(status.size.width);
        let status_inner_h = px(status.size.height);
        let status_h = frame_y + frame_h - status_y;
        eprintln!(
            "JANUS_LAYOUT route={route:?} compact={compact} width={width} height={height} rail={rail_w} rail_target={expected} pin_y={pin_y} pin_h={pin_h} slot_y={slot_y} slot_h={slot_h} frame_x={frame_x} frame_y={frame_y} frame_w={frame_w} frame_h={frame_h} body_bottom={body_bottom} status_h={status_h} status_x={status_x} status_y={status_y} status_w={status_w} status_inner_h={status_inner_h} dpi_scale={scale} split_y={split} viewport_w={viewport_w} viewport_h={viewport_h}"
        );
        for (actual, expected) in [
            (width, self.1.0),
            (height, self.1.1),
            (split, 96.),
            (pin_h, 32.),
            (slot_h, 32.),
            (slot_y, 56.),
            (pin_y, 56.),
            (status_h, 32.),
            (rail_w, expected),
            (frame_x, rail_w + 8.),
            (frame_y, split),
            (frame_x + frame_w, width - 8.),
            (frame_y + frame_h, height - 8.),
            (px(body.origin.x), frame_x + 1.),
            (px(body.origin.y), frame_y + 1.),
            (px(body.size.width), status_w),
            (body_bottom, status_y),
            (status_x, frame_x + 1.),
            (status_x + status_w, frame_x + frame_w - 1.),
            (status_inner_h, 31.),
            (status_y + status_inner_h, height - 9.),
        ] {
            assert!(
                (actual - expected).abs() * scale <= 1.01,
                "{route:?}: actual {actual}, expected {expected}, scale {scale}"
            );
        }
    }
}

/// Both children must be observed from one prepaint callback. Installing a
/// second callback on the same div would replace the first one.
pub(crate) fn observe_pair(probe: Option<&LayoutProbe>, first: Part, second: Part) -> Div {
    let Some(probe) = probe.cloned() else {
        return gpui_kit::div();
    };
    gpui_kit::div().on_children_prepainted(move |children, _, _| {
        let mut bounds = probe.0.borrow_mut();
        bounds[first as usize] = children.first().copied();
        bounds[second as usize] = children.get(1).copied();
    })
}

pub(crate) fn observe_header(probe: Option<&LayoutProbe>) -> Div {
    let Some(probe) = probe.cloned() else {
        return gpui_kit::div();
    };
    gpui_kit::div().on_children_prepainted(move |children, _, _| {
        let mut bounds = probe.0.borrow_mut();
        bounds[Part::Search as usize] = children.get(1).copied();
        bounds[Part::CaptionActions as usize] = children.get(2).copied();
    })
}

pub(crate) fn observed(probe: Option<&LayoutProbe>, parent: Div, item: usize, part: Part) -> Div {
    if let Some(probe) = probe {
        probe.observe(parent, item, part)
    } else {
        parent
    }
}

pub(crate) fn initial_size(smoke: bool, requested: Option<&str>) -> (f32, f32) {
    match (smoke, requested) {
        (true, Some("880x560")) => (880., 560.),
        (true, Some("1280x800")) => (1280., 800.),
        (true, Some("1440x900")) => (1440., 900.),
        _ => (
            crate::ui::design::shell::DEFAULT_WINDOW_WIDTH,
            crate::ui::design::shell::DEFAULT_WINDOW_HEIGHT,
        ),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smoke_sizes_do_not_change_normal_startup() {
        for value in ["880x560", "1024x720", "1280x800", "1440x900", "0x0"] {
            assert_eq!(initial_size(false, Some(value)), (1024., 720.));
        }
        assert_eq!(initial_size(true, Some("880x560")), (880., 560.));
        assert_eq!(initial_size(true, Some("1280x800")), (1280., 800.));
    }
}
