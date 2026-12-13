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
    Status,
    Shell,
}

#[derive(Clone)]
pub(crate) struct LayoutProbe(Rc<RefCell<[Option<Bounds<Pixels>>; 5]>>, pub (f32, f32));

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
    pub fn report(&self, window: &Window, route: Route, compact: bool) {
        let [slot, pin, rail, status, shell] = self
            .0
            .take()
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
        let status_h = px(status.size.height);
        let status_x = px(status.origin.x);
        eprintln!(
            "JANUS_LAYOUT route={route:?} compact={compact} width={width} height={height} rail={rail_w} pin_y={pin_y} pin_h={pin_h} slot_y={slot_y} slot_h={slot_h} status_h={status_h} status_x={status_x} dpi_scale={scale} split_y={split} viewport_w={viewport_w} viewport_h={viewport_h}"
        );
        for (actual, expected) in [
            (width, self.1.0),
            (height, self.1.1),
            (split, 96.),
            (pin_h, 34.),
            (slot_h, 34.),
            (slot_y, 55.),
            (pin_y, 55.),
            (status_h, 32.),
            (rail_w, if compact { 56. } else { 220. }),
            (status_x, rail_w),
            (px(status.size.width) + status_x, width),
            (px(status.origin.y) + status_h, height),
        ] {
            assert!(
                (actual - expected).abs() * scale <= 1.01,
                "{route:?}: actual {actual}, expected {expected}, scale {scale}"
            );
        }
    }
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
        _ => (1024., 720.),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smoke_sizes_do_not_change_normal_startup() {
        for value in ["880x560", "1024x720", "1280x800", "0x0"] {
            assert_eq!(initial_size(false, Some(value)), (1024., 720.));
        }
        assert_eq!(initial_size(true, Some("880x560")), (880., 560.));
        assert_eq!(initial_size(true, Some("1280x800")), (1280., 800.));
    }
}
