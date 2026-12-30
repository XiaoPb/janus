//! Tear-off lifecycle. The primary model retains the documents and all L2 subscriptions.
use super::*;
use crate::components::title_bar::{child_window_options, configure_child_window};
use gpui_kit::{AnyWindowHandle, WeakEntity, WindowBounds, WindowId, WindowOptions, size};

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
            if index == 0 && app.is_mock() {
                hardware::smoke_device_wave_locale(window, cx);
            }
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

    pub(crate) fn smoke_detach_dashboard_snapshot(
        &mut self,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) -> usize {
        let tab = self.smoke_make_dashboard_snapshot();
        self.detach_plot_beside(tab, window, cx);
        assert!(self.plot_workspace.dock.reserved(tab));
        tab
    }

    pub(crate) fn smoke_closed_snapshot_callback(&mut self, closed: WindowId, cx: &mut Cx<'_>) {
        // A delayed pointer callback carries the originating native window ID.
        // Even though the document now exists in the main pane, the old
        // window must not be permitted to access it.
        assert!(pane::scope(self, closed, cx, |_, _| ()).is_none());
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
        let title: SharedString = w
            .tab_title(tab, self.language == janus_services::Language::English)
            .into();
        w.dock.windows.insert(tab, None);
        let weak: WeakEntity<JanusApp> = cx.weak_entity();
        let visible = self.layout_probe.is_none();
        // The device callbacks pass the invoking Window, and temporarily
        // scope the route for detached device pages. Never use the main dock
        // window (or the narrower work pane) as the source of this limit.
        let source = window.bounds();
        let device_beside = beside && self.route.is_device();
        let drop = point(source.origin.x + drop.x, source.origin.y + drop.y);
        let requested = size(px(760.), px(500.));
        let at_drop = || {
            cx.displays()
                .into_iter()
                .find(|screen| screen.bounds().contains(&drop))
        };
        let screen = if device_beside {
            // Source bounds and the work area must share the display's
            // logical coordinate space. The platform also needs this ID
            // when converting child bounds on a mixed-DPI desktop.
            window
                .display(cx)
                .or_else(at_drop)
                .or_else(|| cx.primary_display())
        } else {
            at_drop().or_else(|| window.display(cx))
        };
        let display_id = if device_beside {
            screen.as_ref().map(|screen| screen.id())
        } else {
            None
        };
        let bounds = screen.map_or_else(
            || {
                let fitted = if device_beside {
                    requested.min(&source.size)
                } else {
                    requested
                };
                Bounds::centered(None, fitted, cx)
            },
            |screen| {
                let area = screen.visible_bounds();
                if device_beside {
                    return beside_bounds(source, area, requested);
                }
                let fitted = requested.min(&area.size);
                if beside {
                    return place_beside(source, area, fitted);
                }
                Bounds::new(
                    point(
                        (drop.x - px(space::PAGE)).clamp(area.left(), area.right() - fitted.width),
                        (drop.y - px(space::PAGE)).clamp(area.top(), area.bottom() - fitted.height),
                    ),
                    fitted,
                )
            },
        );
        let options = WindowOptions {
            show: visible,
            focus: visible,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(native_minimum(device_beside.then_some(bounds.size))),
            display_id,
            ..child_window_options(title.clone())
        };
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            configure_child_window(window);
            cx.new(|cx| {
                super::detached_view::DetachedView::new(
                    weak.clone(),
                    tab,
                    title.clone(),
                    window,
                    cx,
                )
            })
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
    source: Bounds<Pixels>,
    area: Bounds<Pixels>,
    requested: gpui_kit::Size<Pixels>,
) -> Bounds<Pixels> {
    let fitted = requested.min(&source.size).min(&area.size);
    place_beside(source, area, fitted)
}

fn native_minimum(cap: Option<gpui_kit::Size<Pixels>>) -> gpui_kit::Size<Pixels> {
    let minimum = size(px(480.), px(320.));
    cap.map_or(minimum, |limit| minimum.min(&limit))
}

fn place_beside(
    parent: Bounds<Pixels>,
    area: Bounds<Pixels>,
    fitted: gpui_kit::Size<Pixels>,
) -> Bounds<Pixels> {
    let gap = px(space::PAGE);
    let right = parent.right() + gap;
    let left = parent.left() - fitted.width - gap;
    // Subtract lengths before adding the origin. Fractional monitor origins
    // must not produce max < min when the waveform fits the whole work area.
    let max_x = area.left() + (area.size.width - fitted.width);
    let max_y = area.top() + (area.size.height - fitted.height);
    let fits = area.left()..=max_x;
    let x = if fits.contains(&right) {
        right
    } else if fits.contains(&left) {
        left
    } else {
        right.clamp(area.left(), max_x)
    };
    Bounds::new(point(x, parent.top().clamp(area.top(), max_y)), fitted)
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
            let result = place_beside(parent, area, child);
            assert_eq!(result.origin, point(px(expected), px(500.)));
        }
    }
    #[test]
    fn device_wave_caps_each_axis_to_the_current_source_and_work_area() {
        let area = Bounds::new(point(px(-1024.), px(32.)), size(px(1024.), px(700.)));
        let requested = size(px(760.), px(500.));
        for (width, height, expected_width, expected_height) in [
            (520., 670., 520., 500.),
            (880., 352., 760., 352.),
            (360., 260., 360., 260.),
            (1120., 820., 760., 500.),
        ] {
            let source = Bounds::new(point(px(-110.), px(680.)), size(px(width), px(height)));
            let result = beside_bounds(source, area, requested);
            assert_eq!(result.size, size(px(expected_width), px(expected_height)));
            assert!(result.left() >= area.left() && result.right() <= area.right());
            assert!(result.top() >= area.top() && result.bottom() <= area.bottom());
        }

        let area = Bounds::new(point(px(-312.), px(20.)), size(px(312.), px(260.)));
        let source = Bounds::new(point(px(-300.), px(24.)), size(px(600.), px(400.)));
        assert_eq!(beside_bounds(source, area, requested), area);

        // Work areas can have fractional logical bounds on a scaled monitor;
        // a source straddling monitors may not originate inside the work area.
        let area = Bounds::new(point(px(-1034.67), px(22.95)), size(px(565.5), px(340.66)));
        for x in [-1930., -200.] {
            let source = Bounds::new(point(px(x), px(-4.)), size(px(680.), px(420.)));
            assert_eq!(beside_bounds(source, area, requested), area);
        }
    }

    #[test]
    fn only_device_wave_may_lower_the_native_minimum() {
        assert_eq!(native_minimum(None), size(px(480.), px(320.)));
        assert_eq!(
            native_minimum(Some(size(px(360.), px(500.)))),
            size(px(360.), px(320.))
        );
        assert_eq!(
            native_minimum(Some(size(px(760.), px(260.)))),
            size(px(480.), px(260.))
        );
        assert_eq!(
            native_minimum(Some(size(px(312.), px(260.)))),
            size(px(312.), px(260.))
        );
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
