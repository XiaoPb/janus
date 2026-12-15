//! A window owns the transient interaction state, not the plot document.
use super::*;
use gpui_kit::{AnyWindowHandle, WindowId};

pub(super) struct Slot {
    pub(super) pane: Pane,
}

pub(super) fn listen<E: ?Sized>(
    cx: &Cx<'_>,
    handler: impl Fn(&mut JanusApp, &E, &mut Window, &mut Cx<'_>) + 'static,
) -> impl Fn(&E, &mut Window, &mut gpui_kit::App) + 'static {
    cx.listener(move |app, event, window, cx| {
        apply(app, window, cx, |app, window, cx| {
            handler(app, event, window, cx)
        });
    })
}

/// Run the same renderer or action under the pane belonging to this window.
/// No async work runs with an installed child pane; completions re-enter here
/// using the actual originating WindowId. The shared model stays on JanusApp.
pub(super) fn apply<R>(
    app: &mut JanusApp,
    window: &mut Window,
    cx: &mut Cx<'_>,
    action: impl FnOnce(&mut JanusApp, &mut Window, &mut Cx<'_>) -> R,
) -> Option<R> {
    scope(app, window.window_handle().window_id(), cx, |app, cx| {
        action(app, window, cx)
    })
}

pub(super) fn scope<R>(
    app: &mut JanusApp,
    id: WindowId,
    cx: &mut Cx<'_>,
    action: impl FnOnce(&mut JanusApp, &mut Cx<'_>) -> R,
) -> Option<R> {
    if app
        .plot_workspace
        .dock
        .primary
        .is_none_or(|handle| handle.window_id() == id)
    {
        let result = action(app, cx);
        if let Some(tab) = app.plot_workspace.pane.navigate.take() {
            app.focus_plot_tab(tab, cx);
        }
        return Some(result);
    }
    let mut slot = app.plot_workspace.dock.panes.remove(&id)?;
    std::mem::swap(&mut slot.pane, &mut app.plot_workspace.pane);
    let result = action(app, cx);
    std::mem::swap(&mut slot.pane, &mut app.plot_workspace.pane);
    let navigate = slot.pane.navigate.take();
    app.plot_workspace.dock.panes.insert(id, slot);
    if let Some(tab) = navigate {
        app.focus_plot_tab(tab, cx);
    }
    Some(result)
}

impl JanusApp {
    pub(super) fn focus_plot_tab(&mut self, tab: usize, cx: &mut Cx<'_>) {
        if self.plot_workspace.pane.detached {
            self.plot_workspace.select_tab(tab);
            return;
        }
        let w = &mut self.plot_workspace;
        if let Some(child) = w.dock.handle(tab) {
            activate(child, cx, self.layout_probe.is_none());
        } else {
            self.goto(crate::Route::Plot);
            self.plot_workspace.select_tab(tab);
            if let Some(main) = self.plot_workspace.dock.primary {
                activate(main, cx, self.layout_probe.is_none());
            }
        }
        cx.notify();
    }
}

pub(super) fn activate(window: AnyWindowHandle, cx: &mut Cx<'_>, visible: bool) {
    if visible {
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, win, _| win.activate_window());
        });
    }
}
