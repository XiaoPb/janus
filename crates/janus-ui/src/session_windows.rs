use super::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{AnyWindowHandle, Point, WeakEntity, WindowBounds, WindowId, WindowOptions};
use state::navigation::{FRAME_INSET, FRAME_RADIUS, FRAME_STROKE};
use ui::design::{shell, space};
type Cx<'a> = Context<'a, JanusApp>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Tab(Route, u64);

pub(super) struct Dock {
    primary: AnyWindowHandle,
    windows: HashMap<Tab, Option<AnyWindowHandle>>,
    drag: Option<(Tab, Point<Pixels>)>,
    scope: Option<Tab>,
}

impl Dock {
    pub(super) fn new(window: &Window) -> Self {
        Self {
            primary: window.window_handle(),
            windows: HashMap::new(),
            drag: None,
            scope: None,
        }
    }

    pub(super) fn away(&self, route: Route, id: u64) -> bool {
        self.windows
            .get(&Tab(route, id))
            .is_some_and(Option::is_some)
    }

    fn tab(&self, window: WindowId) -> Option<Tab> {
        self.windows.iter().find_map(|(tab, child)| {
            child
                .filter(|handle| handle.window_id() == window)
                .map(|_| *tab)
        })
    }
}

pub(super) fn outside_tab_strip(
    start: Point<Pixels>,
    finish: Point<Pixels>,
    viewport: gpui_kit::Size<Pixels>,
) -> bool {
    let dx = f32::from(finish.x - start.x).abs();
    let dy = f32::from(finish.y - start.y).abs();
    (dx >= space::SM || dy >= space::SM)
        && (dy >= shell::TAB_HEIGHT + space::XS
            || finish.x < px(0.)
            || finish.x >= viewport.width
            || finish.y < px(0.)
            || finish.y >= viewport.height)
}

fn owns_tab_window<T: Eq>(
    detached: Option<Option<T>>,
    primary: T,
    origin: T,
    active_primary: bool,
) -> bool {
    match detached {
        Some(Some(child)) => child == origin,
        Some(None) => false,
        None => primary == origin && active_primary,
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn inline_tcp_owner_never_falls_back_to_active_primary() {
    assert!(owns_tab_window(None, 1, 1, true));
    assert!(!owns_tab_window(None, 1, 1, false));
    assert!(!owns_tab_window(Some(None), 1, 1, true));
    assert!(!owns_tab_window(Some(Some(2)), 1, 1, true));
    assert!(owns_tab_window(Some(Some(2)), 1, 2, false));
    assert!(!owns_tab_window(None, 1, 2, true));
    assert!(!owns_tab_window(Some(Some(3)), 1, 2, false));
}

#[cfg(all(test, feature = "fixture-driver"))]
mod rtt_owner_fixture {
    // GPUI's attribute emits an unqualified #[test]. Do not import the
    // parent gpui_kit glob's test macro into this fixture's lexical scope.
    use super::{JanusApp, Route, Tab};
    use gpui_kit::{AppContext as _, Context, Entity, IntoElement, Render, Window, div};

    #[gpui_kit::test]
    fn rtt_owner_moves_cancel_exact_wait_before_any_reopen(cx: &mut gpui_kit::TestAppContext) {
        use janus_services::{AppService, RttResetStatus, ServiceMode};
        struct Probe(Entity<JanusApp>);
        impl Render for Probe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        cx.update(|cx| gpui_kit::init(cx));
        let (probe, visual) = cx.add_window_view(|w, cx| {
            Probe(cx.new(|cx| {
                JanusApp::new(
                    w,
                    cx,
                    AppService::with_mode(ServiceMode::Mock),
                    crate::pages::settings::Preferences::fixture(),
                )
            }))
        });
        let app = visual.update(|_, cx| probe.read(cx).0.clone());
        visual.update(|_, cx| {
            app.update(cx, |app, _| {
                let (a, guard_a) = app.fixture_bind_rtt_wait(4101);
                let (b, guard_b) = app.fixture_bind_rtt_wait(4102);
                let (c, guard_c) = app.fixture_bind_rtt_wait(4103);
                for guard in [&guard_a, &guard_b, &guard_c] {
                    assert!(
                        AppService::fixture_rtt_reconnect_would_open(guard),
                        "uncancelled fake wait reaches its 60-second deadline"
                    );
                }
                // Non-RTT ownership changes are not a reset cancellation authority.
                app.cancel_session_reset_for_owner_move(Tab(Route::Tcp, 4101));
                assert_eq!(
                    app.service.rtt_reset_status(a),
                    Some(RttResetStatus::Reconnecting)
                );
                // Same pre-map-update hook used by production validated detach and
                // child-window close/redock. Assert each exact ticket is cancelled
                // before any owner mapping is moved, not 50ms later in UI polling.
                app.cancel_session_reset_for_owner_move(Tab(Route::Rtt, 4101));
                assert_eq!(
                    app.service.rtt_reset_status(a),
                    Some(RttResetStatus::Cancelled)
                );
                assert!(!AppService::fixture_rtt_reconnect_would_open(&guard_a));
                assert_eq!(
                    app.service.rtt_reset_status(b),
                    Some(RttResetStatus::Reconnecting)
                );
                assert!(AppService::fixture_rtt_reconnect_would_open(&guard_b));
                app.session_windows
                    .windows
                    .insert(Tab(Route::Rtt, 4102), None);
                app.cancel_session_reset_for_owner_move(Tab(Route::Rtt, 4102));
                assert_eq!(
                    app.service.rtt_reset_status(b),
                    Some(RttResetStatus::Cancelled)
                );
                assert!(!AppService::fixture_rtt_reconnect_would_open(&guard_b));
                app.session_windows.windows.remove(&Tab(Route::Rtt, 4102));
                assert_eq!(
                    app.service.rtt_reset_status(c),
                    Some(RttResetStatus::Reconnecting)
                );
                // Primary close also covers a still-primary RTT ticket (not only
                // children in the map) and clears pending child owner entries.
                app.session_windows
                    .windows
                    .insert(Tab(Route::Tcp, 88), None);
                assert!(app.close_primary_session_windows().is_empty());
                assert!(app.session_windows.windows.is_empty());
                assert_eq!(
                    app.service.rtt_reset_status(c),
                    Some(RttResetStatus::Cancelled)
                );
                assert!(!AppService::fixture_rtt_reconnect_would_open(&guard_c));
            })
        });
    }
}

impl JanusApp {
    pub(crate) fn window_listener<E: ?Sized>(
        cx: &Cx<'_>,
        handler: impl Fn(&mut Self, &E, &mut Window, &mut Cx<'_>) + 'static,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        cx.listener(move |app, event, window, cx| {
            app.with_session_window(window, cx, |app, window, cx| {
                handler(app, event, window, cx)
            });
        })
    }

    pub(crate) fn primary_notice_window(&self) -> AnyWindowHandle {
        self.session_windows.primary
    }

    pub(crate) fn session_action_window(&self, route: Route, id: u64) -> AnyWindowHandle {
        self.session_windows
            .windows
            .get(&Tab(route, id))
            .copied()
            .flatten()
            .unwrap_or(self.session_windows.primary)
    }

    pub(crate) fn owns_rtt_reset_origin(
        &self,
        id: u64,
        origin: AnyWindowHandle,
        require_active: bool,
    ) -> bool {
        owns_tab_window(
            self.session_windows
                .windows
                .get(&Tab(Route::Rtt, id))
                .copied(),
            self.session_windows.primary,
            origin,
            !require_active
                || (self.session_windows.scope.is_none()
                    && self.route == Route::Rtt
                    && self.devices_ui.active_tab("rtt") == Some(id)),
        )
    }

    pub(crate) fn owns_active_tcp_listener_window(&self, id: u64, handle: AnyWindowHandle) -> bool {
        let tab = Tab(Route::Tcp, id);
        let owned = owns_tab_window(
            self.session_windows.windows.get(&tab).copied(),
            self.session_windows.primary,
            handle,
            self.session_windows.scope.is_none()
                && self.route == Route::Tcp
                && self.devices_ui.active_tab("tcp") == Some(id),
        );
        owned && self.has_tcp_listener_tab(id)
    }

    pub(crate) fn inline_tcp_terminal_origin_current(
        &self,
        id: u64,
        stamp: (u64, u64),
        handle: AnyWindowHandle,
    ) -> bool {
        self.owns_active_tcp_listener_window(stamp.0, handle)
            && self.devices_ui.tcp_peer_window_owner(id) == Some(stamp)
    }

    pub(crate) fn terminal_input_window(
        &self,
        route: Route,
        id: u64,
    ) -> Option<(AnyWindowHandle, Option<(u64, u64)>)> {
        if route == Route::Tcp && self.devices_ui.accepted_tcp_peer(id) {
            let (tab, revision) = self.devices_ui.tcp_peer_window_owner(id)?;
            return Some((
                self.session_action_window(route, tab),
                Some((tab, revision)),
            ));
        }
        Some((self.session_action_window(route, id), None))
    }

    pub(super) fn focus_search_tab(
        &mut self,
        route: Route,
        id: u64,
        stamp: Option<(u64, u64, u64, u64, String)>,
        cx: &mut Cx<'_>,
    ) {
        let exists = move |app: &Self| {
            app.tabs_for_route(route, app.language)
                .items
                .iter()
                .any(|(tab, _)| *tab == id)
                && (route != Route::Plot || app.plot_workspace.search_live_stamp(id) == stamp)
        };
        if !exists(self) {
            return;
        }
        self.dismiss_search_for_navigation();
        let target_window = move |app: &Self| {
            if route == Route::Plot {
                app.plot_search_window(id)
                    .unwrap_or(app.session_windows.primary)
            } else {
                app.session_action_window(route, id)
            }
        };
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let Some(target) = weak
                .update(cx, |app, _| {
                    (!app.shell_locked() && exists(app)).then(|| target_window(app))
                })
                .ok()
                .flatten()
            else {
                return;
            };
            let _ = target.update(cx, |_, window, cx| {
                let _ = weak.update(cx, |app, cx| {
                    if app.shell_locked() || !exists(app) || target_window(app) != target {
                        return;
                    }
                    if target == app.session_windows.primary {
                        app.goto(route);
                        // A normal Plot navigation can replace the implicit live slot.
                        // Never select that replacement on behalf of the old hit.
                        app.focus_tab(exists(app).then_some(id), window, cx);
                    }
                    if app.layout_probe.is_none() {
                        window.activate_window();
                    }
                    cx.notify();
                });
            });
        });
    }

    pub(crate) fn focus_existing_tcp_client(
        &mut self,
        key: janus_services::SessionKey,
        cx: &mut Cx<'_>,
    ) {
        self.focus_existing_tcp_tab(key.session_id, move |app| app.is_open_tcp_client(key), cx);
    }

    pub(crate) fn focus_existing_tcp_listener(&mut self, id: u64, cx: &mut Cx<'_>) {
        self.focus_existing_tcp_tab(id, move |app| app.has_tcp_listener_tab(id), cx);
    }

    fn focus_existing_tcp_tab(
        &mut self,
        id: u64,
        valid: impl Fn(&Self) -> bool + 'static,
        cx: &mut Cx<'_>,
    ) {
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let route = Route::Tcp;
            let Some((target, in_primary)) = weak
                .update(cx, |app, _| {
                    if !valid(app) || app.shell_locked() {
                        return None;
                    }
                    let target = app.session_action_window(route, id);
                    Some((target, target == app.session_windows.primary))
                })
                .ok()
                .flatten()
            else {
                return;
            };
            let _ = target.update(cx, |_, window, cx| {
                let _ = weak.update(cx, |app, cx| {
                    if !valid(app)
                        || app.shell_locked()
                        || app.session_action_window(route, id) != target
                    {
                        return;
                    }
                    if in_primary {
                        app.goto(route);
                        app.focus_tab(Some(id), window, cx);
                    }
                    if app.layout_probe.is_none() {
                        window.activate_window();
                    }
                    cx.notify();
                });
            });
        });
    }

    pub(super) fn focus_primary_entry(&mut self, cx: &mut Cx<'_>) -> bool {
        let Some(Tab(route, _)) = self.session_windows.scope else {
            return false;
        };
        let main = self.session_windows.primary;
        let weak = cx.weak_entity();
        let visible = self.layout_probe.is_none();
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, cx| {
                let _ = weak.update(cx, |app, cx| {
                    if !app.shell_locked() {
                        app.goto(route);
                        app.focus_tab(None, window, cx);
                        if visible {
                            window.activate_window();
                        }
                        cx.notify();
                    }
                });
            });
        });
        true
    }

    pub(crate) fn in_session_window(&self) -> bool {
        self.session_windows.scope.is_some()
    }

    pub(crate) fn with_session_window<R>(
        &mut self,
        window: &mut Window,
        cx: &mut Cx<'_>,
        action: impl FnOnce(&mut Self, &mut Window, &mut Cx<'_>) -> R,
    ) -> R {
        let Some(tab) = self.session_windows.tab(window.window_handle().window_id()) else {
            return action(self, window, cx);
        };
        self.with_tab_scope(tab, window, cx, action)
    }

    fn with_tab_scope<R>(
        &mut self,
        tab: Tab,
        window: &mut Window,
        cx: &mut Cx<'_>,
        action: impl FnOnce(&mut Self, &mut Window, &mut Cx<'_>) -> R,
    ) -> R {
        if self.session_windows.scope == Some(tab) {
            return action(self, window, cx);
        }
        // Selection and route are a view cursor; do not call navigation here.
        // That would clear command tickets and drafts on each repaint.
        let Tab(route, id) = tab;
        let parent = std::mem::replace(&mut self.route, route);
        let scope = self.session_windows.scope.replace(tab);
        let searching = std::mem::replace(&mut self.searching, false);
        let width = self.devices_ui.workspace_width;
        self.devices_ui.workspace_width = pages::workspace_width(self, window);
        let live_uart = route == Route::Uart && !self.is_mock();
        let tool_cursor = (route == Route::Tools).then(|| self.toolbox.scope_tab(id));
        if route == Route::Tools && self.toolbox.automation_open() {
            self.ensure_automation_storage(window, cx);
        }
        let selection = if route.is_device() {
            let kind = route.key();
            let previous = self.devices_ui.active_tab(kind);
            self.devices_ui.select_tab(kind, Some(id));
            previous
        } else if route == Route::Protocols {
            self.protocol_panel.scoped_protocol(Some(id))
        } else {
            None
        };
        let uart = live_uart.then(|| {
            let stats = self.service.devices_stats(id).unwrap_or_default();
            let port = self
                .live_configs
                .get(&id)
                .map(|c| c.port_name.clone())
                .unwrap_or_default();
            (
                self.live_tab.replace(id),
                std::mem::replace(&mut self.live_wire, stats),
                std::mem::replace(&mut self.active_port, port),
            )
        });
        let result = action(self, window, cx);
        if let Some((selected, stats, port)) = uart {
            self.live_tab = selected.filter(|id| self.live_configs.contains_key(id));
            self.live_wire = stats;
            self.active_port = port;
        }
        if route.is_device() {
            self.devices_ui.select_tab(route.key(), None);
            self.devices_ui.select_tab(route.key(), selection);
        } else if route == Route::Protocols {
            let available = self.unfiltered_protocol_tab(selection);
            self.protocol_panel.scoped_protocol(available);
        }
        if let Some(cursor) = tool_cursor {
            self.toolbox.restore_tab(cursor);
        }
        let destination = self.route;
        self.route = parent;
        self.searching = searching;
        self.devices_ui.workspace_width = width;
        self.session_windows.scope = scope;
        if destination != route {
            self.goto(destination);
            let main = self.session_windows.primary;
            if self.layout_probe.is_none() {
                cx.defer(move |cx| {
                    let _ = main.update(cx, |_, window, _| window.activate_window());
                });
            }
        }
        result
    }

    fn unfiltered_protocol_tab(&self, tab: Option<u64>) -> Option<u64> {
        tab.filter(|id| {
            self.protocol_panel
                .protocol_tabs(self.language)
                .items
                .iter()
                .any(|(candidate, _)| candidate == id)
        })
    }

    fn cancel_session_reset_for_owner_move(&mut self, Tab(route, id): Tab) {
        if route == Route::Rtt {
            self.cancel_rtt_tab_reset(id);
        }
    }

    fn close_primary_session_windows(&mut self) -> Vec<AnyWindowHandle> {
        // Cancel both primary and detached RTT tickets before changing window
        // ownership. A 60-second reconnect wait must not survive this event.
        self.cancel_all_rtt_tab_resets();
        std::mem::take(&mut self.session_windows.windows)
            .into_values()
            .flatten()
            .collect()
    }

    pub(super) fn register_session_windows(window: &Window, cx: &mut Cx<'_>) {
        let primary = window.window_handle();
        let owner = cx.weak_entity();
        cx.on_window_closed(move |cx, id| {
            if id == primary.window_id() {
                let children = owner
                    .update(cx, |app, _| app.close_primary_session_windows())
                    .unwrap_or_default();
                for child in children {
                    let _ = child.update(cx, |_, window, _| window.remove_window());
                }
                return;
            }
            let activate = owner
                .update(cx, |app, cx| {
                    let Some(Tab(route, id)) = app.session_windows.tab(id) else {
                        return false;
                    };
                    app.cancel_session_reset_for_owner_move(Tab(route, id));
                    app.session_windows.windows.remove(&Tab(route, id));
                    if route == Route::Tcp {
                        app.invalidate_tcp_listener_window(id);
                    }
                    if app.session_tab_exists(Tab(route, id)) {
                        app.goto(route);
                        app.select_tab(Some(id));
                        cx.notify();
                        return app.layout_probe.is_none();
                    }
                    cx.notify();
                    false
                })
                .unwrap_or(false);
            if activate {
                let _ = primary.update(cx, |_, window, _| window.activate_window());
            }
        })
        .detach();
    }

    pub(super) fn keep_detached_out_of_primary(&mut self, cx: &mut Cx<'_>) {
        let route = self.route;
        if let Some(id) = self.unfiltered_tabs().selected
            && let Some(child) = self
                .session_windows
                .windows
                .get(&Tab(route, id))
                .copied()
                .flatten()
        {
            if self.layout_probe.is_none() {
                cx.defer(move |cx| {
                    let _ = child.update(cx, |_, window, _| window.activate_window());
                });
            }
            if route == Route::Protocols {
                self.protocol_panel.scoped_protocol(None);
            } else {
                self.select_tab(None);
            }
        }
    }

    fn session_tab_exists(&mut self, Tab(route, id): Tab) -> bool {
        let saved = std::mem::replace(&mut self.route, route);
        let exists = self
            .unfiltered_tabs()
            .items
            .iter()
            .any(|(candidate, _)| *candidate == id);
        self.route = saved;
        exists
    }

    pub(crate) fn cancel_session_tab_drag(&mut self) {
        self.session_windows.drag = None;
    }

    pub(crate) fn begin_session_tab_drag(&mut self, route: Route, id: u64, p: Point<Pixels>) {
        let tab = Tab(route, id);
        if route == self.route
            && !self.shell_locked()
            && !self.session_windows.windows.contains_key(&tab)
        {
            self.session_windows.drag = Some((tab, p));
        }
    }

    pub(crate) fn drop_session_tab(
        &mut self,
        route: Route,
        id: u64,
        p: Point<Pixels>,
        outside: bool,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let tab = Tab(route, id);
        let Some((from, start)) = self.session_windows.drag else {
            return;
        };
        if from != tab {
            return;
        }
        self.cancel_session_tab_drag();
        if !outside
            || !outside_tab_strip(start, p, window.viewport_size())
            || self.route != route
            || self.shell_locked()
            || self.session_windows.windows.contains_key(&tab)
        {
            return;
        }
        let tabs = self.tabs();
        let Some((_, title)) = tabs.items.iter().find(|(candidate, _)| *candidate == id) else {
            return;
        };
        self.cancel_session_reset_for_owner_move(tab);
        self.session_windows.windows.insert(tab, None);
        if route == Route::Tcp {
            self.invalidate_tcp_listener_window(id);
        }
        let owner = cx.weak_entity();
        let visible = self.layout_probe.is_none();
        let drop = point(
            window.bounds().origin.x + p.x,
            window.bounds().origin.y + p.y,
        );
        let requested = size(px(900.), px(600.));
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
        let native_title = gpui_kit::SharedString::from(tabs.label(id, title));
        let options = WindowOptions {
            show: visible,
            focus: visible,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(480.), px(320.))),
            ..crate::components::title_bar::child_window_options(native_title.clone())
        };
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            crate::components::title_bar::configure_child_window(window);
            cx.new(|cx| SessionView::new(owner.clone(), tab, native_title, window, cx))
        });
        cx.spawn(async move |owner, cx| {
            let opened = opening.await.ok().map(|(handle, _)| handle);
            let available =
                opened.filter(|handle| cx.update(|cx| handle.update(cx, |_, _, _| ()).is_ok()));
            let keep = owner
                .update(cx, |app, cx| {
                    if !app.session_windows.windows.contains_key(&tab)
                        || !app.session_tab_exists(tab)
                    {
                        app.session_windows.windows.remove(&tab);
                        return false;
                    }
                    if let Some(child) = available {
                        app.session_windows.windows.insert(tab, Some(child));
                        if app.route == route && app.unfiltered_tabs().selected == Some(id) {
                            let next = app.tabs().items.first().map(|(id, _)| *id);
                            if route == Route::Protocols {
                                app.protocol_panel.scoped_protocol(next);
                            } else {
                                app.select_tab(next);
                            }
                        }
                        cx.notify();
                        return true;
                    }
                    app.session_windows.windows.remove(&tab);
                    cx.notify();
                    false
                })
                .unwrap_or(false);
            if !keep && let Some(child) = opened {
                cx.update(|cx| {
                    let _ = child.update(cx, |_, window, _| window.remove_window());
                });
            }
        })
        .detach();
    }
}

/// Hidden native verification: title-strip mouse dispatch, multiple independent
/// windows, action routing, main navigation stability, and redock.
pub(super) async fn smoke(
    app: &Entity<JanusApp>,
    primary: AnyWindowHandle,
    cx: &mut gpui_kit::AsyncApp,
) {
    let mut tabs = Vec::new();
    for route in [Route::Uart, Route::Ble, Route::Tcp, Route::Mqtt] {
        cx.update(|cx| {
            primary
                .update(cx, |_, window, cx| {
                    app.update(cx, |app, cx| {
                        app.goto(route);
                        assert!(app.devices_ui.smoke_open_session(route.key(), window, cx));
                        if route == Route::Uart {
                            app.devices_ui.smoke_second_uart(window, cx);
                        }
                        cx.notify();
                    });
                })
                .expect("stage terminal tab")
        });
        tabs.push(smoke_drag(app, primary, cx, route).await);
    }
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.goto(Route::Home);
            cx.notify();
        })
    });
    for &(Tab(route, id), child) in &tabs {
        cx.update(|cx| {
            primary
                .update(cx, |_, window, cx| {
                    app.update(cx, |model, cx| {
                        model.smoke_search_for_tab(route, id, window, cx)
                    });
                })
                .expect("search for detached tab from the primary workspace");
        });
        cx.update(|cx| {
            let model = app.read(cx);
            assert_eq!(
                model.route,
                Route::Home,
                "detached search must not navigate the main window"
            );
            assert_eq!(
                model.session_windows.windows.get(&Tab(route, id)),
                Some(&Some(child))
            );
        });
        cx.update(|cx| {
            child
                .update(cx, |_, window, cx| {
                    crate::components::title_bar::smoke_child_caption(window, cx);
                    pages::connect::DeviceWorkspace::smoke_detached_terminal(
                        app, window, cx, route, id, false,
                    );
                })
                .expect("detached content")
        });
        cx.update(|cx| {
            child
                .update(cx, |_, window, cx| {
                    pages::connect::DeviceWorkspace::smoke_detached_terminal(
                        app, window, cx, route, id, true,
                    );
                    assert_eq!(app.read(cx).route, Route::Home);
                })
                .expect("detached action")
        });
    }
    for (tab, child) in tabs {
        smoke_redock(app, cx, tab, child).await;
        cx.update(|cx| {
            primary
                .update(cx, |_, window, cx| {
                    app.update(cx, |model, cx| {
                        model.goto(Route::Home);
                        model.smoke_search_for_tab(tab.0, tab.1, window, cx);
                    });
                })
                .expect("search for redocked tab from another route");
        });
        cx.update(|cx| {
            let model = app.read(cx);
            assert_eq!(model.route, tab.0);
            assert_eq!(model.tabs().selected, Some(tab.1));
        });
    }
    cx.update(|cx| {
        primary
            .update(cx, |_, window, cx| {
                app.update(cx, |model, cx| model.smoke_search_tool(window, cx));
            })
            .expect("global search opens an unopened toolbox tab");
    });
    eprintln!("JANUS_SEARCH_TABS_AND_TOOLS_OK");
    eprintln!("JANUS_SESSION_TEAR_OFF_OK UART BLE TCP MQTT");
}

async fn smoke_drag(
    app: &Entity<JanusApp>,
    primary: AnyWindowHandle,
    cx: &mut gpui_kit::AsyncApp,
    route: Route,
) -> (Tab, AnyWindowHandle) {
    use gpui_kit::{MouseMoveEvent, PlatformInput};
    let tab = cx.update(|cx| {
        primary
            .update(cx, |_, window, cx| {
                let (tab, start) = app.update(cx, |app, cx| {
                    assert_eq!(app.route, route);
                    let tabs = app.tabs();
                    let id = tabs.selected.unwrap();
                    let slot = tabs
                        .items
                        .iter()
                        .position(|(candidate, _)| *candidate == id)
                        .unwrap();
                    let width = if app.language == Language::English {
                        shell::TAB_WIDTH_EN
                    } else {
                        shell::TAB_WIDTH_ZH
                    };
                    let start = point(
                        px(app.rail.width()
                            + width
                            + space::PAGE
                            + slot as f32 * (width + space::XS)),
                        px(shell::TITLE_ROW + 20.),
                    );
                    cx.notify();
                    (Tab(route, id), start)
                });
                window.refresh();
                window.draw(cx).clear(cx);
                let finish = point(start.x, start.y + px(64.));
                for input in [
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
                    window.dispatch_event(input, cx);
                }
                assert!(app.read(cx).session_windows.windows.contains_key(&tab));
                tab
            })
            .expect("main tab drag")
    });
    let until = Instant::now() + Duration::from_secs(4);
    let child = loop {
        if let Some(child) = cx.update(|cx| app.read(cx).session_windows.windows[&tab]) {
            break child;
        }
        assert!(Instant::now() < until, "could not open detached {route:?}");
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
    };
    (tab, child)
}

pub(super) async fn smoke_tools(
    app: &Entity<JanusApp>,
    primary: AnyWindowHandle,
    cx: &mut gpui_kit::AsyncApp,
) {
    // The normal tab gesture, not a direct call to window creation.
    let (tab, child) = smoke_drag(app, primary, cx, Route::Tools).await;
    cx.update(|cx| {
        child
            .update(cx, |_, window, cx| {
                crate::components::title_bar::smoke_child_caption(window, cx);
            })
            .expect("draw the detached OTA tool");
        let main = app.read(cx);
        assert_eq!(main.tabs().items.len(), 1);
        assert!(main.session_windows.away(Route::Tools, tab.1));
    });
    smoke_redock(app, cx, tab, child).await;
    cx.update(|cx| {
        app.update(cx, |model, _| {
            assert_eq!(model.tabs().items.len(), 2);
            model.close_tab(tab.1);
            assert_eq!(model.tabs().items.len(), 1);
            model.select_tab(None);
            assert!(model.tabs().selected.is_none());
        });
    });
    eprintln!("JANUS_TOOL_TABS_OK separate reuse close redock");
}

pub(super) async fn smoke_automation_tab(
    app: &Entity<JanusApp>,
    primary: AnyWindowHandle,
    cx: &mut gpui_kit::AsyncApp,
) {
    let (tab, child) = smoke_drag(app, primary, cx, Route::Tools).await;
    cx.update(|cx| {
        child
            .update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .expect("draw the detached automation tool");
        let main = app.read(cx);
        assert!(main.tabs().items.is_empty());
        assert!(main.session_windows.away(Route::Tools, tab.1));
    });
    smoke_redock(app, cx, tab, child).await;
    cx.update(|cx| {
        let main = app.read(cx);
        assert_eq!(main.tabs().items.len(), 1);
        assert!(main.tabs().items.iter().any(|(id, _)| *id == tab.1));
    });
}

async fn smoke_redock(
    app: &Entity<JanusApp>,
    cx: &mut gpui_kit::AsyncApp,
    Tab(route, id): Tab,
    child: AnyWindowHandle,
) {
    cx.update(|cx| child.update(cx, |_, window, _| window.remove_window()))
        .expect("redock window");
    let until = Instant::now() + Duration::from_secs(4);
    while !cx.update(|cx| {
        let app = app.read(cx);
        app.route == route
            && app.tabs().selected == Some(id)
            && !app.session_windows.away(route, id)
    }) {
        assert!(Instant::now() < until, "could not redock {route:?}");
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
    }
}

#[cfg(debug_assertions)]
pub(super) async fn smoke_protocol(
    app: &Entity<JanusApp>,
    primary: AnyWindowHandle,
    cx: &mut gpui_kit::AsyncApp,
    binding: janus_services::StreamBinding,
    width: f32,
    height: f32,
) {
    if std::env::var_os("JANUS_SMOKE_DEVICE_PROTOCOL").is_some() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        cx.update(|cx| {
            primary
                .update(cx, |_, window, cx| {
                    app.update(cx, |app, cx| {
                        app.goto(Route::Tcp);
                        cx.notify();
                    });
                    window.refresh();
                    window.draw(cx).clear(cx);
                    app.update(cx, |app, cx| {
                        app.devices_ui.stage_sidebar_test("tcp");
                        pages::connect::DeviceWorkspace::smoke_stage_next_tcp(
                            app,
                            binding.device_id,
                            address,
                            window,
                            cx,
                        );
                    });
                })
                .expect("apply inline TCP connection parameters")
        });
        let until = Instant::now() + Duration::from_secs(4);
        loop {
            let ready = cx.update(|cx| {
                let app = app.read(cx);
                assert_eq!(
                    app.service.stream_binding(binding.device_id).unwrap(),
                    binding
                );
                app.tabs()
                    .items
                    .iter()
                    .any(|(id, _)| *id != binding.device_id)
            });
            if ready {
                break;
            }
            assert!(
                Instant::now() < until,
                "TCP sidebar did not open a second session"
            );
            cx.background_executor()
                .timer(Duration::from_millis(20))
                .await;
        }
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.devices_ui.select_tab("tcp", Some(binding.device_id));
                cx.notify();
            })
        });
        eprintln!("JANUS_DEVICE_SIDEBAR_TCP_INLINE_OK existing session preserved");
        // Keep the listener alive until the second session has been published.
        drop(listener);
    }
    let binding = cx.update(|cx| {
        primary
            .update(cx, |_, window, cx| {
                let sidebar = std::env::var_os("JANUS_SMOKE_DEVICE_PROTOCOL").is_some();
                app.update(cx, |app, cx| {
                    app.layout_probe = Some(state::layout::LayoutProbe::new(width, height));
                    if sidebar {
                        app.goto(Route::Tcp);
                    }
                    cx.notify();
                });
                if sidebar {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    app.update(cx, |app, cx| {
                        app.devices_ui.stage_sidebar_test("tcp");
                        cx.notify();
                    });
                    window.refresh();
                    window.draw(cx).clear(cx);
                }
                app.update(cx, |app, cx| {
                    let binding = if sidebar {
                        let binding = app.stage_sidebar_protocol_test(binding, window, cx);
                        assert!(app.tab_status().contains("GH µProtocol"));
                        eprintln!(
                            "JANUS_DEVICE_SIDEBAR_PROTOCOL_OK TCP application, registry and footer"
                        );
                        app.goto(Route::Protocols);
                        binding
                    } else {
                        app.stage_detached_protocol_test(binding, window, cx);
                        binding
                    };
                    cx.notify();
                    binding
                })
            })
            .expect("stage a bound protocol tab")
    });
    let (tab, child) = smoke_drag(app, primary, cx, Route::Protocols).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.goto(Route::Home);
            cx.notify();
        });
        child
            .update(cx, |_, window, cx| {
                crate::components::title_bar::smoke_child_caption(window, cx);
                app.update(cx, |app, cx| {
                    app.with_session_window(window, cx, |app, _, _| {
                        assert_eq!(app.route, Route::Protocols);
                        assert_eq!(
                            app.protocol_panel.protocol_tabs(app.language).selected,
                            Some(tab.1)
                        );
                        assert!(app.binding_open(binding));
                    });
                });
                assert_eq!(app.read(cx).route, Route::Home);
            })
            .expect("render real protocol workspace");
    });
    smoke_redock(app, cx, tab, child).await;
    eprintln!("JANUS_PROTOCOL_TEAR_OFF_OK");
}

struct SessionView {
    owner: WeakEntity<JanusApp>,
    native_title: gpui_kit::SharedString,
    tab: Tab,
    fallback: gpui_kit::FocusHandle,
}

impl SessionView {
    fn new(
        owner: WeakEntity<JanusApp>,
        tab: Tab,
        native_title: gpui_kit::SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(entity) = owner.upgrade() {
            cx.observe(&entity, |_, _, cx| cx.notify()).detach();
            cx.observe_release_in(&entity, window, |_, _, window, _| window.remove_window())
                .detach();
        }
        Self {
            owner,
            native_title,
            tab,
            fallback: cx.focus_handle(),
        }
    }
}

impl Render for SessionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab;
        let native_title = &mut self.native_title;
        let fallback = self.fallback.clone();
        if window.focused(cx).is_none() {
            fallback.focus(window, cx);
        }
        self.owner
            .update(cx, |app, cx| {
                if !app.session_tab_exists(tab) {
                    window.on_next_frame(|window, _| window.remove_window());
                    return div().into_any_element();
                }
                app.with_tab_scope(tab, window, cx, |app, window, cx| {
                    if app.is_mock() && tab.0.is_device() {
                        app.devices_ui
                            .sync_log(tab.0.key(), &app.preferences, window, cx);
                    } else if tab.0 == Route::Uart {
                        app.sync_hardware_console(window, cx);
                    } else if tab.0.is_device() {
                        app.sync_network(window, cx);
                    }
                    let t = app.ui_tokens();
                    let tabs = app.unfiltered_tabs();
                    let title = tabs
                        .items
                        .iter()
                        .find(|(id, _)| *id == tab.1)
                        .map(|(id, title)| tabs.label(*id, title))
                        .unwrap_or_else(|| tab.0.title(app.language));
                    let title = gpui_kit::SharedString::from(title);
                    if *native_title != title {
                        window.set_window_title(title.as_ref());
                        *native_title = title.clone();
                    }
                    let glass = app
                        .preferences
                        .glass_style_at(tab.0, t, [t.status_surface(); 2]);
                    glass.retire_disabled(window);
                    let caption = crate::components::title_bar::render_child(
                        app,
                        title,
                        t,
                        glass.has_wallpaper(),
                        window,
                        cx,
                    );
                    div()
                        .id("detached-session")
                        .when(glass.has_wallpaper(), |el| el.relative())
                        .track_focus(&fallback)
                        .size_full()
                        .flex()
                        .flex_col()
                        .bg(rgb(t.status_surface()))
                        .text_color(rgb(t.ink))
                        .font_family(app.preferences.interface_family(tab.0).to_owned())
                        .text_size(px(app.visual_font_size() as f32))
                        .capture_key_down(JanusApp::window_listener(
                            cx,
                            |app, e: &KeyDownEvent, window, cx| {
                                app.device_log_filter_key(e, window, cx);
                            },
                        ))
                        .on_key_down(JanusApp::window_listener(
                            cx,
                            |app, e: &KeyDownEvent, window, cx| {
                                if e.keystroke.key == "escape" && app.shell_locked() {
                                    app.devices_ui.escape_modal(app.route.key(), window, cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            },
                        ))
                        .children(glass.wallpaper())
                        .child(caption)
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .m(px(FRAME_INSET))
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .rounded(px(FRAME_RADIUS))
                                .border(px(FRAME_STROKE))
                                .border_color(rgb(t.line))
                                .when(glass.has_wallpaper(), |el| {
                                    el.bg(glass.workspace_fill(t, t.status_surface()))
                                })
                                .child(app.preferences.workspace_body(app.workspace(
                                    t,
                                    window,
                                    cx,
                                    glass.with_parent(t, crate::theme::glass::Layer::Workspace),
                                )))
                                .child(app.workspace_status(t, window, cx)),
                        )
                        .into_any_element()
                })
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}
