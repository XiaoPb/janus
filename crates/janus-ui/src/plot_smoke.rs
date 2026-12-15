use gpui_kit::{
    App, Div, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput,
    Point, Window, point, px,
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
        let pos = if control == Control::Link {
            point(bounds.left() + px(8.), bounds.center().y)
        } else {
            bounds.center()
        };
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
