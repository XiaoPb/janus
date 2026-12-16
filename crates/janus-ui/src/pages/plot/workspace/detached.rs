//! Tear-off lifecycle. The primary model retains the documents and all L2 subscriptions.
use super::*;
use gpui_kit::{
    AnyWindowHandle, TitlebarOptions, WeakEntity, WindowBounds, WindowId, WindowOptions, size,
};

#[derive(Default)]
pub(super) struct Dock {
    // Pending native window opens are reserved too, preventing duplicate opens.
    windows: BTreeMap<usize, Option<AnyWindowHandle>>,
    pub(super) primary: Option<AnyWindowHandle>,
    pub(super) panes: BTreeMap<WindowId, pane::Slot>,
    drag: Option<(usize, gpui_kit::Point<Pixels>)>,
    pub(super) pin_live_source: bool,
}

impl Dock {
    pub(super) fn new(window: &Window) -> Self {
        Self {
            primary: Some(window.window_handle()),
            ..Self::default()
        }
    }

    pub(super) fn handle(&self, tab: usize) -> Option<AnyWindowHandle> {
        self.windows.get(&tab).copied().flatten()
    }

    pub(super) fn cancel_pending(&mut self, tab: usize) {
        if self.windows.get(&tab).is_some_and(Option::is_none) {
            self.windows.remove(&tab);
        }
    }

    pub(super) fn reserved(&self, tab: usize) -> bool {
        self.windows.contains_key(&tab)
    }
    pub(super) fn away(&self, tab: usize) -> bool {
        self.windows.get(&tab).is_some_and(Option::is_some)
    }

    fn closed(&mut self, closed: WindowId) -> Option<usize> {
        self.panes.remove(&closed);
        let tab = self
            .windows
            .iter()
            .find(|(_, handle)| handle.is_some_and(|h| h.window_id() == closed))
            .map(|(&tab, _)| tab)?;
        self.windows.remove(&tab);
        Some(tab)
    }
}

use crate::session_windows::outside_tab_strip;

impl JanusApp {
    pub(crate) fn smoke_begin_plot_drag(
        app: &Entity<Self>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
        index: usize,
    ) -> usize {
        use gpui_kit::{MouseMoveEvent, PlatformInput};
        let (tab, start) = app.update(cx, |app, cx| {
            app.goto(crate::Route::Plot);
            let ids = app.plot_workspace.smoke_documents();
            let tab = ids[index];
            let tabs = app.tabs();
            let slot = tabs
                .items
                .iter()
                .position(|(item, _)| *item == tab as u64)
                .unwrap();
            let tile = if app.language == janus_services::Language::English {
                crate::ui::design::shell::TAB_WIDTH_EN
            } else {
                crate::ui::design::shell::TAB_WIDTH_ZH
            };
            let x = app.rail.width() + tile + space::PAGE + (tile + space::XS) * slot as f32;
            let start = point(px(x), px(crate::ui::design::shell::TITLE_ROW + 20.));
            cx.notify();
            (tab, start)
        });
        window.refresh();
        window.draw(cx).clear(cx);
        let finish = point(start.x, start.y + px(64.));
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            PlatformInput::MouseMove(MouseMoveEvent {
                position: finish,
                pressed_button: Some(MouseButton::Left),
                modifiers: Default::default(),
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: finish,
                modifiers: Default::default(),
                click_count: 1,
            }),
        ] {
            window.dispatch_event(event, cx);
        }
        assert!(
            app.read(cx).plot_workspace.dock.windows.contains_key(&tab),
            "plot drag must schedule a native window"
        );
        tab
    }

    pub(crate) fn smoke_plot_child(&self, tab: usize) -> Option<AnyWindowHandle> {
        let target = self
            .plot_workspace
            .dock
            .windows
            .get(&tab)
            .copied()
            .flatten()?;
        assert!(self.plot_workspace.document(tab).is_some());
        assert!(self.smoke_plot_search_hit(tab as u64));
        assert_eq!(self.plot_search_window(tab as u64), Some(target));
        eprintln!("JANUS_SEARCH_DETACHED_PLOT_OK tab={tab}");
        assert!(!self.tabs().items.iter().any(|(id, _)| *id == tab as u64));
        Some(target)
    }

    pub(crate) fn smoke_plot_docked(&self, tab: usize) -> bool {
        self.route == crate::Route::Plot
            && self.tabs().selected == Some(tab as u64)
            && !self.is_plot_tab_detached(tab)
            && self.plot_workspace.document(tab).is_some()
    }

    pub(crate) fn register_plot_windows(window: &Window, cx: &mut Cx<'_>) {
        let primary = window.window_handle();
        let weak = cx.weak_entity();
        cx.on_window_closed(move |cx, id| {
            if id == primary.window_id() {
                let handles = weak
                    .update(cx, |app, _| {
                        app.plot_workspace.dock.panes.clear();
                        std::mem::take(&mut app.plot_workspace.dock.windows)
                            .into_values()
                            .flatten()
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                for handle in handles {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
                return;
            }
            let select = weak
                .update(cx, |app, cx| {
                    let Some(tab) = app.plot_workspace.dock.closed(id) else {
                        return false;
                    };
                    app.goto(crate::Route::Plot);
                    app.plot_workspace.select_tab(tab);
                    cx.notify();
                    app.layout_probe.is_none()
                })
                .unwrap_or(false);
            if select {
                let _ = primary.update(cx, |_, window, _| window.activate_window());
            }
        })
        .detach();
    }

    pub(crate) fn plot_search_window(&self, tab: u64) -> Option<AnyWindowHandle> {
        self.plot_workspace.dock.handle(tab as usize)
    }

    pub(crate) fn is_plot_tab_detached(&self, tab: usize) -> bool {
        self.plot_workspace.dock.away(tab)
    }

    pub(crate) fn cancel_plot_tab_drag(&mut self) {
        self.plot_workspace.dock.drag = None;
    }

    pub(crate) fn begin_plot_tab_drag(&mut self, tab: usize, start: gpui_kit::Point<Pixels>) {
        if self.route == crate::Route::Plot
            && !self.shell_locked()
            && !self.plot_workspace.dock.windows.contains_key(&tab)
        {
            self.plot_workspace.dock.drag = Some((tab, start));
        }
    }

    pub(crate) fn drop_plot_tab(
        &mut self,
        tab: usize,
        finish: gpui_kit::Point<Pixels>,
        outside: bool,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let w = &mut self.plot_workspace;
        if w.dock.drag.is_none_or(|(start_tab, _)| start_tab != tab) {
            return;
        }
        let (_, start) = w.dock.drag.take().expect("matching drag checked");
        if outside && outside_tab_strip(start, finish, window.viewport_size()) {
            self.detach_plot_tab(tab, finish, false, window, cx);
        }
    }

    pub(super) fn detach_plot_beside(&mut self, tab: usize, window: &mut Window, cx: &mut Cx<'_>) {
        if let Some(handle) = self.plot_workspace.dock.handle(tab) {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            return;
        }
        self.detach_plot_tab(tab, point(px(0.), px(0.)), true, window, cx);
    }

    fn detach_plot_tab(
        &mut self,
        tab: usize,
        drop: gpui_kit::Point<Pixels>,
        beside: bool,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        if (!beside && self.route != crate::Route::Plot) || self.shell_locked() {
            return;
        }
        let w = &mut self.plot_workspace;
        if w.dock.windows.contains_key(&tab) || (tab != 0 && w.document(tab).is_none()) {
            return;
        }
        let title = w.tab_title(tab, self.language == janus_services::Language::English);
        w.dock.windows.insert(tab, None);
        let weak: WeakEntity<JanusApp> = cx.weak_entity();
        let visible = self.layout_probe.is_none();
        let drop = point(
            window.bounds().origin.x + drop.x,
            window.bounds().origin.y + drop.y,
        );
        let requested = size(px(760.), px(500.));
        let bounds = cx
            .displays()
            .into_iter()
            .find(|screen| screen.bounds().contains(&drop))
            .or_else(|| window.display(cx))
            .map_or_else(
                || Bounds::centered(None, requested, cx),
                |screen| {
                    let area = screen.visible_bounds();
                    let fitted = requested.min(&area.size);
                    if beside {
                        return beside_bounds(window.bounds(), area, fitted);
                    }
                    Bounds::new(
                        point(
                            (drop.x - px(space::PAGE))
                                .clamp(area.left(), area.right() - fitted.width),
                            (drop.y - px(space::PAGE))
                                .clamp(area.top(), area.bottom() - fitted.height),
                        ),
                        fitted,
                    )
                },
            );
        let options = WindowOptions {
            show: visible,
            focus: visible,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(480.), px(320.))),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| super::detached_view::DetachedView::new(weak.clone(), tab, window, cx))
        });
        cx.spawn(async move |owner, cx| {
            let opened = opening.await.ok().map(|(handle, _)| handle);
            let available =
                opened.filter(|handle| cx.update(|cx| handle.update(cx, |_, _, _| ()).is_ok()));
            let update = owner.update(cx, |app, cx| {
                let w = &mut app.plot_workspace;
                if !w.dock.windows.contains_key(&tab) {
                    return false;
                }
                if let Some(handle) = available {
                    w.dock.windows.insert(tab, Some(handle));
                    if tab == LIVE_TAB {
                        w.dock.pin_live_source = true;
                    }
                    if w.pane.active == tab {
                        let en = app.language == janus_services::Language::English;
                        let next = w.tabs(en).first().map(|(id, _)| *id as usize).unwrap_or(0);
                        if next == 0 && w.dock.away(0) {
                            w.pane.active = 0;
                            if app.route == crate::Route::Plot {
                                app.goto(crate::Route::Home);
                            }
                        } else {
                            w.select_tab(next);
                        }
                    }
                } else {
                    w.dock.windows.remove(&tab);
                }
                cx.notify();
                true
            });
            if !update.unwrap_or(false)
                && let Some(handle) = opened
            {
                cx.update(|cx| {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                });
            }
        })
        .detach();
    }
}

fn beside_bounds(
    parent: Bounds<Pixels>,
    area: Bounds<Pixels>,
    fitted: gpui_kit::Size<Pixels>,
) -> Bounds<Pixels> {
    let gap = px(space::PAGE);
    let right = parent.right() + gap;
    let left = parent.left() - fitted.width - gap;
    let x = if right + fitted.width <= area.right() {
        right
    } else if left >= area.left() {
        left
    } else {
        right.clamp(area.left(), area.right() - fitted.width)
    };
    Bounds::new(
        point(
            x,
            parent
                .top()
                .clamp(area.top(), area.bottom() - fitted.height),
        ),
        fitted,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn app_relative_position_prefers_right_then_left_then_fits() {
        let area = Bounds::new(point(px(-500.), px(0.)), size(px(1500.), px(800.)));
        let child = size(px(400.), px(300.));
        for (x, w, expected) in [
            (-300., 400., 100. + space::PAGE),
            (350., 600., -50. - space::PAGE),
            (-450., 1400., 600.),
        ] {
            let parent = Bounds::new(point(px(x), px(620.)), size(px(w), px(180.)));
            let result = beside_bounds(parent, area, child);
            assert_eq!(result.origin, point(px(expected), px(500.)));
        }
    }
    #[test]
    fn only_vertical_exit_or_desktop_exit_detaches() {
        let viewport = size(px(1024.), px(768.));
        let start = point(px(280.), px(60.));
        assert!(!outside_tab_strip(
            start,
            point(px(450.), px(64.)),
            viewport
        ));
        assert!(!outside_tab_strip(
            start,
            point(px(282.), px(65.)),
            viewport
        ));
        assert!(outside_tab_strip(
            start,
            point(px(290.), px(110.)),
            viewport
        ));
        assert!(outside_tab_strip(start, point(px(-5.), px(65.)), viewport));
    }
}
