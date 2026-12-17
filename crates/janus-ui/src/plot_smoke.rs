use gpui_kit::{
    App, Bounds, Div, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, Window, point,
};
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Control {
    Link,
    Add,
    Pause,
}

thread_local! {
    static TARGET: Cell<Option<Control>> = const { Cell::new(None) };
    static HIT: Cell<Option<Point<Pixels>>> = const { Cell::new(None) };
}

// Observe existing children only during a synchronous hidden smoke draw.
pub(crate) fn probe(row: Div, control: Control, from_end: usize) -> Div {
    if TARGET.get() != Some(control) {
        return row;
    }
    row.on_children_prepainted(move |children, _, _| {
        let index = if from_end == 0 {
            0
        } else {
            children.len() - from_end
        };
        let bounds = children[index];
        let pos = bounds.center();
        HIT.set(Some(pos));
    })
}

pub(crate) fn click(window: &mut Window, cx: &mut App, control: Control) {
    TARGET.set(Some(control));
    HIT.set(None);
    window.refresh();
    window.draw(cx).clear(cx);
    TARGET.set(None);
    let position = HIT
        .take()
        .unwrap_or_else(|| panic!("missing detached control {control:?}"));
    eprintln!(
        "JANUS_PLOT_SMOKE_CONTROL {control:?} at {position:?} in {:?}",
        window.viewport_size()
    );
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: Default::default(),
        }),
        cx,
    );
    window.refresh();
    window.draw(cx).clear(cx);
    for event in [
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        }),
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Default::default(),
            click_count: 1,
        }),
    ] {
        window.dispatch_event(event, cx);
    }
}

thread_local! {
    static ZOOM_TARGET: Cell<Option<bool>> = const { Cell::new(None) };
    static ZOOM_HIT: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

pub(crate) fn zoom_probe(index: usize, overview: bool, bounds: Bounds<Pixels>) {
    if index == 0 && ZOOM_TARGET.get() == Some(overview) {
        ZOOM_HIT.set(Some(bounds));
    }
}

fn zoom_bounds(window: &mut Window, cx: &mut App, overview: bool) -> Bounds<Pixels> {
    ZOOM_TARGET.set(Some(overview));
    ZOOM_HIT.set(None);
    window.refresh();
    window.draw(cx).clear(cx);
    ZOOM_TARGET.set(None);
    ZOOM_HIT.take().expect("native plot smoke canvas")
}

pub(crate) fn zoom_wheel(window: &mut Window, cx: &mut App, control: bool) {
    let position = zoom_bounds(window, cx, false).center();
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
        cx,
    );
    window.refresh();
    window.draw(cx).clear(cx);
    window.dispatch_event(
        PlatformInput::Scroll(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., 1.)),
            modifiers: Modifiers {
                control,
                ..Modifiers::default()
            },
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        }),
        cx,
    );
}

pub(crate) fn zoom_drag_edge(window: &mut Window, cx: &mut App, fraction: f32) -> Point<Pixels> {
    let bounds = zoom_bounds(window, cx, true);
    let position = point(
        bounds.origin.x + bounds.size.width * fraction,
        bounds.center().y,
    );
    let target = point(
        bounds.origin.x + bounds.size.width * (fraction - 0.10),
        bounds.center().y,
    );
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
        cx,
    );
    window.refresh();
    window.draw(cx).clear(cx);
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: target,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        }),
        cx,
    );
    window.refresh();
    window.draw(cx).clear(cx);
    target
}

pub(crate) fn zoom_release(window: &mut Window, cx: &mut App, position: Point<Pixels>) {
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
        }),
        cx,
    );
}

thread_local! {
    static OFFSET_TARGET: Cell<bool> = const { Cell::new(false) };
    static OFFSET_HIT: Cell<Option<Point<Pixels>>> = const { Cell::new(None) };
}

pub(crate) fn offset_probe(field: Div, chart: usize, series: usize) -> Div {
    if !OFFSET_TARGET.get() || chart != 0 || series != 0 {
        return field;
    }
    field.on_children_prepainted(|children, _, _| {
        if let Some(bounds) = children.first() {
            OFFSET_HIT.set(Some(bounds.center()));
        }
    })
}

fn offset_center(window: &mut Window, cx: &mut App) -> Point<Pixels> {
    OFFSET_HIT.set(None);
    OFFSET_TARGET.set(true);
    window.refresh();
    window.draw(cx).clear(cx);
    OFFSET_TARGET.set(false);
    OFFSET_HIT
        .take()
        .expect("native offset field did not paint")
}

pub(crate) fn offset_scroll(window: &mut Window, cx: &mut App, lines: f32) {
    let position = offset_center(window, cx);
    // Existing window focus stays on the chart; the hit field alone owns wheel.
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
        cx,
    );
    window.refresh();
    window.draw(cx).clear(cx);
    window.dispatch_event(
        PlatformInput::Scroll(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., lines)),
            modifiers: Modifiers {
                control: true,
                ..Modifiers::default()
            },
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        }),
        cx,
    );
    assert_eq!(
        offset_center(window, cx),
        position,
        "offset wheel must not scroll its workspace"
    );
}
