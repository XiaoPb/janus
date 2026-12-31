//! Native module shell: one title strip, one pinned entry per module.
use super::*;
use components::app_icon::{Icon, IconId};
use gpui_kit::prelude::FluentBuilder;
mod search;
use state::layout::{Part, observe_pair};
use state::navigation::{FRAME_INSET, FRAME_RADIUS, FRAME_STROKE, STATUS_HEIGHT, Tabs};
use ui::design::shell as metrics;

// Follows both the real viewport and the native layout probe. Shell padding
// is already applied around Tools/Settings, so subtract it exactly once here.
fn workspace_content_width(app: &JanusApp, window: &Window) -> f32 {
    (pages::workspace_width(app, window) - 2. * ui::design::space::MD).max(0.)
}

impl JanusApp {
    pub(super) fn tab_status(&self) -> String {
        let en = self.language == Language::English;
        let mock = self.is_mock();
        let route = self.route;
        let title = route.title(self.language);
        let status = match route {
            Route::Home => {
                let count = ["uart", "ble", "tcp", "rtt", "mqtt"]
                    .into_iter()
                    .map(|kind| self.devices_ui.online_count(kind))
                    .sum::<usize>();
                if en {
                    format!("Janus · {count} connected")
                } else {
                    format!("Janus · 已连接 {count}")
                }
            }
            Route::Plot => self.plot_workspace.tab_status(en),
            Route::Dashboard => self.dashboard.status(en),
            Route::Settings => self.preferences.tab_status(locale_id(self.language)),
            Route::Tools => self
                .toolbox
                .automation_status(&self.service, en)
                .unwrap_or_else(|| self.toolbox.tab_status(en, mock)),
            Route::Protocols if !mock => self.protocol_panel.tab_status(self),
            Route::Protocols => title,
            _ if mock && self.devices_ui.active_tab(route.key()).is_some() => {
                return self.devices_ui.status(route.key(), self.language);
            }
            _ if mock => route.pinned(self.language),
            _ => {
                let mut status = self.live_status();
                let active = if route == Route::Uart {
                    self.live_tab
                } else {
                    self.devices_ui.active_tab(route.key())
                };
                if let Some(name) =
                    active.and_then(|id| pages::protocols::applied_protocol_name(self, id))
                {
                    let label = if en { "Protocol" } else { "协议" };
                    let protocol = format!("    {label}: {name}");
                    if let Some(metrics) = status.find("    ") {
                        status.insert_str(metrics, &protocol);
                    } else {
                        status.push_str(&protocol);
                    }
                }
                if let Some(info) = active
                    .and_then(|id| self.service.session_key(id))
                    .and_then(|k| self.toolbox.automation_run_status(&self.service, k, en))
                {
                    status.push_str("    ");
                    status.push_str(&info);
                }
                return self.devices_ui.with_export_status(route.key(), status, en);
            }
        };
        // User-provided names must not create extra status metrics.
        status.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    pub(crate) fn shell_locked(&self) -> bool {
        self.route.is_device() && self.devices_ui.is_modal(self.route.key())
    }
    pub(crate) fn focus_tab(
        &mut self,
        id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shell_locked() {
            return;
        }
        if id.is_none() && self.focus_primary_entry(cx) {
            return;
        }
        // Activating the *current* tab is also an explicit exit from search.
        self.dismiss_search_for_navigation();
        if self.route == Route::Plot && id.is_none_or(|id| id == 0) {
            self.plot_workspace.show_sources();
        } else if (self.route == Route::Tools && id.is_none()) || id != self.tabs().selected {
            self.select_tab(id);
        }
        if let Some(idx) = self
            .tabs()
            .items
            .iter()
            .position(|(candidate, _)| Some(*candidate) == id)
        {
            self.input.instance_list.scroll_to_item(idx);
        }
        self.input.tab.focus(window, cx);
    }
    fn shell_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let key = k.key.as_str();
        let plain = k.modifiers == Modifiers::default();
        let ctrl = k.modifiers.control && !k.modifiers.alt && !k.modifiers.platform;
        if self.shell_locked() {
            if plain && key == "escape" && !event.is_held {
                self.devices_ui.escape_modal(self.route.key(), window, cx);
                if !self.shell_locked() {
                    self.input.tab.focus(window, cx);
                }
            } else if !ctrl || !matches!(key, "k" | "tab" | "f4") {
                return;
            }
        } else if self.searching && plain && key == "escape" {
            if self.search.read(cx).is_composing() {
                return;
            }
            self.toggle_search(window, cx);
        } else if plain && key == "escape" && self.input.hint.is_some() {
            self.input.hint = None;
        } else if ctrl && key == "k" && !event.is_held {
            self.toggle_search(window, cx);
        } else if ctrl && key == "tab" {
            self.focus_tab(self.tabs().step(k.modifiers.shift), window, cx);
        } else if self.searching {
            if !self.search_key(k, window, cx) {
                return;
            }
        } else if ctrl && key == "f4" && !k.modifiers.shift {
            if !event.is_held
                && let Some(id) = self.tabs().selected
            {
                self.request_tab_close(id, window, cx);
                if !self.shell_locked() {
                    self.focus_tab(self.tabs().selected, window, cx);
                }
            }
        } else if plain && self.input.tab.is_focused(window) {
            let tabs = self.tabs();
            let target = match key {
                "left" => tabs.step(true),
                "right" => tabs.step(false),
                "home" => None,
                "end" => tabs.items.last().map(|(id, _)| *id),
                _ => return,
            };
            self.focus_tab(target, window, cx);
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn open_record_panel(&mut self, cx: &mut Context<Self>) {
        self.goto(Route::Tools);
        self.toolbox.open_record_picker(cx);
    }
    pub(crate) fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shell_locked() {
            return;
        }
        if !self.searching {
            self.retire_primary_stream_ime();
        }
        self.searching = !self.searching;
        if self.searching {
            let search = self.search.read(cx).focus_handle(cx);
            self.input.previous_focus = window.focused(cx).filter(|id| *id != search);
            self.reset_search_cursor();
            self.search.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
        } else {
            self.input
                .previous_focus
                .take()
                .unwrap_or_else(|| self.input.tab.clone())
                .focus(window, cx);
        }
        cx.notify();
    }
    pub(crate) fn tabs(&self) -> Tabs {
        let Tabs {
            mut items,
            selected,
        } = self.unfiltered_tabs();
        items.retain(|(id, _)| !self.session_windows.away(self.route, *id));
        Tabs::from_items(items, selected)
    }
    pub(super) fn unfiltered_tabs(&self) -> Tabs {
        if self.route == Route::Plot {
            return self.uart_plot_tabs();
        }
        self.tabs_for_route(self.route, self.language)
    }

    pub(super) fn tabs_for_route(&self, route: Route, language: Language) -> Tabs {
        let en = language == Language::English;
        match route {
            Route::Tools => self.toolbox.tabs(en),
            Route::Dashboard => self.dashboard.shell_tabs(en),
            Route::Plot => Tabs::from_items(
                self.plot_workspace.all_tabs(en),
                Some(self.plot_workspace.active_tab() as u64),
            ),
            Route::Uart | Route::Protocols if !self.is_mock() => self.live_tabs(route),
            route if route.is_device() => {
                let key = route.key();
                Tabs::from_items(
                    self.devices_ui.tabs(key, language),
                    self.devices_ui.active_tab(key),
                )
            }
            _ => Tabs::default(),
        }
    }
    pub(super) fn remember_selected_session(&mut self) {
        let route = self.route;
        if !route.is_device() {
            return;
        }
        // Do not rebuild device labels or write history on every data redraw.
        let selected = if route == Route::Uart && !self.is_mock() {
            self.live_tab
        } else {
            self.devices_ui.active_tab(route.key())
        };
        let Some(id) = selected.filter(|id| !self.input.is_latest_session(route, *id)) else {
            return;
        };
        // Use the actual tab selection, not a pinned connection entry.
        let tabs = self.tabs_for_route(route, Language::English);
        if let Some((id, label)) = tabs.items.into_iter().find(|(tab, _)| *tab == id) {
            self.input.remember_session(route, &label, id);
        }
    }

    pub(super) fn open_recent_session(
        &mut self,
        route: Route,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        let tabs = self.tabs_for_route(route, Language::English);
        if let Some(id) = self.input.recent_session(route, label)
            && tabs
                .items
                .iter()
                .any(|(tab, name)| *tab == id && name == label)
        {
            self.focus_search_tab(route, id, None, cx);
        } else {
            self.goto(route);
            if self.is_mock() {
                self.devices_ui.prefill(route.key(), label);
            } else {
                self.select_tab(None);
            }
            cx.notify();
        }
    }

    pub(crate) fn select_tab(&mut self, id: Option<u64>) {
        if self.route == Route::Uart && self.devices_ui.active_terminal_id("uart") != id {
            self.retire_primary_stream_ime();
        }
        self.dismiss_search_for_navigation();
        if self.route == Route::Dashboard {
            self.dashboard.select_shell_tab(id, &self.service);
            return;
        }
        if self.route == Route::Tools {
            self.toolbox.select_tab(id);
            return;
        }
        if !self.is_mock() && !self.network_route() {
            self.select_live(id);
            return;
        }
        if self.route == Route::Plot {
            self.plot_workspace
                .select_tab(id.unwrap_or_default() as usize);
        }
        if self.route.is_device() {
            self.devices_ui.select_tab(self.route.key(), id);
        }
    }
    pub(crate) fn request_tab_close(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.route == Route::Dashboard {
            self.request_dashboard_tab_close(id, window, cx);
        } else {
            self.close_tab(id);
        }
    }
    pub(crate) fn close_tab(&mut self, id: u64) {
        self.dismiss_search_for_navigation();
        if self.route == Route::Dashboard {
            self.dashboard.close_clean_shell_tab(id, &self.service);
            return;
        }
        if self.route == Route::Tools {
            self.toolbox.close_tab(id);
            return;
        }
        if !self.is_mock() {
            if self.network_route() {
                self.close_network(id, true);
            } else {
                self.close_live(id);
            }
            return;
        }
        if self.route == Route::Plot {
            self.plot_workspace.close_tab(id as usize);
        }
        if self.route.is_device() {
            self.devices_ui.close_tab(self.route.key(), id);
        }
    }
    pub(super) fn workspace(
        &self,
        t: ui::Tokens,
        window: &Window,
        cx: &mut Context<Self>,
        glass: crate::theme::glass::Glass,
    ) -> AnyElement {
        glass.scope(t, self.route as usize, || {
            self.workspace_content(t, window, cx)
        })
    }
    fn workspace_content(
        &self,
        t: ui::Tokens,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.is_mock() && self.route == Route::Uart {
            return self.hardware_console(t, cx);
        }

        let content = match self.route {
            Route::Home => return pages::home::render(self, window, cx),
            Route::Uart | Route::Ble | Route::Tcp | Route::Rtt | Route::Mqtt => {
                return self.render_device_workspace(t, cx);
            }
            Route::Protocols if !self.is_mock() => {
                pages::protocols::live_library(self, t, cx).into_any_element()
            }
            Route::Protocols => {
                pages::protocols::render(&self.protocol_panel, t, self.language, cx)
                    .into_any_element()
            }
            Route::Dashboard => return pages::dashboard::render(self, window, t, cx),
            Route::Plot => return self.render_plot_page(t, cx),
            Route::Tools if self.toolbox.record_picker_open() => {
                pages::tools::render_record_picker(self, t, cx)
            }
            Route::Tools => self.with_page_context(|context| {
                pages::tools::render(context, workspace_content_width(self, window), cx)
            }),
            Route::Settings => self.with_page_context(|context| {
                pages::settings::render(
                    context,
                    px(workspace_content_width(self, window)),
                    self.layout_probe.is_some(),
                    cx,
                )
            }),
        };
        div()
            .id(("workspace", self.route as usize))
            .size_full()
            .when(
                self.route != Route::Tools || !self.toolbox.automation_open(),
                |node| node.overflow_y_scroll(),
            )
            .p(crate::ui::design::text_space::MD)
            .child(content)
            .into_any_element()
    }
    pub(super) fn workspace_status(
        &self,
        t: ui::Tokens,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let status = self.tab_status();
        let modem_id = match self.route {
            Route::Uart => self.live_tab,
            Route::Tcp => self.devices_ui.active_tab("tcp"),
            _ => None,
        };
        let uart_modem = if !self.is_mock() {
            modem_id
                .and_then(|id| self.service.session_key(id))
                .and_then(|key| {
                    self.devices_ui.collapsed_uart_modem_indicators(
                        key,
                        pages::workspace_width(self, window),
                        t,
                        self.language == Language::English,
                    )
                })
        } else {
            None
        };
        let recording = (!self.is_mock() && self.route.is_device())
            .then(|| self.capture_footer(self.route.key(), self.language == Language::English))
            .flatten();
        let device_clock = (self.route.is_device() && pages::workspace_width(self, window) >= 650.)
            .then(|| {
                let p = self.preferences.applied();
                let clock = pages::connect::hardware_clock(
                    janus_core::time::unix_now_ms(),
                    p.utc,
                    p.twelve,
                    false,
                );
                let zone = if p.utc {
                    "UTC"
                } else if self.language == Language::English {
                    "Local"
                } else {
                    "本地"
                };
                format!("{clock} {zone}")
            });
        let mut parts = status.split("    ");
        let mut message = parts.next().unwrap_or_default().to_owned();
        let rtt = self
            .rtt_setup_status(cx)
            .or_else(|| self.rtt_connected_status());
        if let Some(detail) = rtt.as_ref().and_then(|rtt| rtt.detail.as_ref()) {
            if !message.is_empty() {
                message.push_str(" · ");
            }
            message.push_str(detail);
        }
        let full_message = rtt.as_ref().map_or_else(
            || message.clone(),
            |rtt| {
                format!(
                    "{message} · {}",
                    rtt.summary(self.language == Language::English)
                )
            },
        );
        let channel_indicators = rtt.map(|rtt| rtt.render(t, self.language == Language::English));
        let metrics: Vec<_> = parts.map(str::to_owned).collect();
        let show_detail = !message.is_empty();
        let mode = if crate::synthetic_gh_plot() {
            Some("Synthetic")
        } else if self.is_mock() {
            Some("Mock")
        } else {
            None
        };
        div()
            .id("session-status")
            .role(Role::Status)
            .w_full()
            .h(px(STATUS_HEIGHT - FRAME_STROKE))
            .flex_shrink_0()
            .px(crate::ui::design::text_space::MD)
            .flex()
            .items_center()
            .gap(crate::ui::design::text_space::MD)
            .text_xs()
            .border_t_1()
            .border_color(rgb(t.line))
            .text_color(rgb(t.ink_muted))
            .children(mode.map(|mode| {
                div()
                    .flex()
                    .items_center()
                    .gap(crate::ui::design::text_space::XS)
                    .flex_shrink_0()
                    .text_color(rgb(t.accent))
                    .child(Icon::new(IconId::Info).size(px(metrics::STATUS_ICON)))
                    .child(mode)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(crate::ui::design::text_space::SM)
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("active-device-summary")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .aria_label(full_message.clone())
                            .child(message.clone())
                            .when(show_detail, |el| {
                                el.tooltip(move |w, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(full_message.clone())
                                        .build(w, cx)
                                })
                            }),
                    )
                    .children(channel_indicators)
                    .children(metrics.into_iter().map(|value| {
                        let glyph = if value.starts_with("RX ") {
                            IconId::Export
                        } else if value.starts_with("TX ") {
                            IconId::Send
                        } else {
                            IconId::Record
                        };
                        div()
                            .border_l_1()
                            .border_color(rgb(t.line))
                            .pl(crate::ui::design::text_space::SM)
                            .flex()
                            .items_center()
                            .gap(crate::ui::design::text_space::XS)
                            .flex_shrink_0()
                            .child(Icon::new(glyph).size(px(metrics::STATUS_ICON)))
                            .child(value)
                    })),
            )
            .children(uart_modem.map(|row| {
                row.border_l_1()
                    .border_color(rgb(t.line))
                    .pl(crate::ui::design::text_space::SM)
            }))
            .children(recording.map(|(label, detail)| {
                div()
                    .id("capture-status")
                    .min_w_0()
                    .max_w(px(metrics::STATUS_CAPTURE_WIDTH))
                    .truncate()
                    .aria_label(detail.clone())
                    .child(label)
                    .tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(w, cx)
                    })
            }))
            .children(device_clock.map(|clock| {
                div()
                    .flex()
                    .items_center()
                    .gap(crate::ui::design::text_space::XS)
                    .flex_shrink_0()
                    .border_l_1()
                    .border_color(rgb(t.line))
                    .pl(crate::ui::design::text_space::SM)
                    .child(Icon::new(IconId::Time).size(px(metrics::STATUS_ICON)))
                    .child(clock)
            }))
            .children(
                self.input
                    .hint
                    .filter(|_| self.rail.compact && !self.shell_locked())
                    .map(|r| {
                        div()
                            .rounded(crate::ui::design::corner::MD)
                            .px(crate::ui::design::text_space::SM)
                            .bg(rgb(t.accent_soft))
                            .text_color(rgb(t.accent))
                            .child(r.title(self.language))
                    }),
            )
    }
    pub(super) fn render_shell(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // Without a focused child GPUI dispatches only to the kit window root,
        // outside our capture path. Keep the fallback out of the tab order.
        if window.focused(cx).is_none() && !self.searching && !self.shell_locked() {
            self.input.shell.focus(window, cx);
        }
        let label = self.search_label();
        if self.search.read(cx).presentation().placeholder().as_ref() != label {
            self.search
                .update(cx, |state, cx| state.set_placeholder(label, window, cx));
        }
        let t = self.ui_tokens();
        let prefs = self.preferences.appearance_for(self.route);
        let material = self
            .preferences
            .backdrop
            .current(prefs.material, prefs.contrast);
        let material = material.with_tint(prefs.tinted_material(), prefs.opacity);
        let coat = prefs.tinted_shell(t);
        let shell = material.shell_tokens(coat).with_brand_wordmark(
            self.theme,
            prefs.accent_rgb(),
            material.wordmark_backgrounds(&coat, prefs.opacity),
            prefs.contrast,
        );
        let glass = self.preferences.glass_style_at(
            self.route,
            shell,
            material.wordmark_backgrounds(&coat, prefs.opacity),
        );
        glass.retire_disabled(window);
        div()
            .relative()
            .id("janus-shell")
            .track_focus(&self.input.shell)
            .size_full()
            .flex()
            .flex_col()
            .bg(material.backdrop(&coat, prefs.opacity))
            .text_color(rgb(t.ink))
            .font_family(self.preferences.interface_family(self.route).to_owned())
            .text_size(px(self.visual_font_size() as f32))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                this.dashboard
                    .trajectory_pointer(e.position, e.pressed_button == Some(MouseButton::Left));
                if this.rail.resizing() {
                    if e.pressed_button == Some(MouseButton::Left)
                        && !this.shell_locked()
                        && !this.searching
                    {
                        let old_width = this.rail.width();
                        this.rail.drag_to(e.position.x.into());
                        if this.rail.width() != old_width {
                            cx.notify();
                        }
                    } else {
                        this.rail.end_resize();
                    }
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, e: &gpui_kit::MouseUpEvent, _, _| {
                if e.button == MouseButton::Left {
                    this.dashboard.cancel_trajectory_drag();
                    this.rail.end_resize();
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.dashboard.cancel_trajectory_drag();
                    this.rail.end_resize();
                }),
            )
            .capture_any_mouse_down(cx.listener(|this, e: &gpui_kit::MouseDownEvent, _, _| {
                if e.button == MouseButton::Left {
                    // Capture runs before the graph's bubble-phase press. A
                    // fresh click always retires any preceding orbit gesture.
                    this.dashboard.cancel_trajectory_drag();
                    this.rail.end_resize();
                    this.cancel_plot_tab_drag();
                    this.cancel_session_tab_drag();
                }
            }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    this.rail.end_resize();
                    // One Escape cancels the orbit. Only the next Escape
                    // should reach the dashboard's expanded-card handler.
                    if this.dashboard.cancel_trajectory_drag()
                        && this.route == Route::Dashboard
                        && !this.searching
                        && !this.shell_locked()
                    {
                        cx.stop_propagation();
                        return;
                    }
                }
                if this.device_log_filter_key(e, window, cx) {
                    return;
                }
                if e.keystroke.key == "escape" {
                    this.cancel_session_tab_drag();
                    this.cancel_plot_tab_drag();
                }
                if this.searching
                    || (e.keystroke.modifiers.control
                        && matches!(e.keystroke.key.as_str(), "k" | "tab" | "f4"))
                {
                    this.shell_key(e, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if !e.keystroke.modifiers.control {
                    this.shell_key(e, window, cx)
                }
            }))
            .children(glass.wallpaper())
            .child(glass.scope(shell, 91, || {
                components::title_bar::render(self, shell, window, cx)
            }))
            .children(crate::remote_modbus_write::banner(self, t, window, cx))
            .child(
                observe_pair(self.layout_probe.as_ref(), Part::Rail, Part::Frame)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(glass.scope(shell, 92, || components::sidebar::render(self, shell, cx)))
                    .child(
                        // The frame owns all four corners and the bottom stroke.
                        // Only its body scrolls; the status is a non-scrolling sibling.
                        observe_pair(self.layout_probe.as_ref(), Part::Body, Part::Status)
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .mx(px(FRAME_INSET))
                            .mb(px(FRAME_INSET))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .rounded(px(FRAME_RADIUS))
                            .border(px(FRAME_STROKE))
                            .border_color(rgb(material.frame(&t)))
                            .bg(glass.workspace_fill(t, t.status_surface()))
                            .child(self.preferences.workspace_body(self.workspace(
                                t,
                                window,
                                cx,
                                glass.with_parent(t, crate::theme::glass::Layer::Workspace),
                            )))
                            .child(self.workspace_status(t, window, cx))
                            .children(self.searching.then(|| self.search_backdrop(t, cx))),
                    ),
            )
            .children(
                self.searching
                    .then(|| glass.scope(t, 90, || self.search_overlay(t, window, cx))),
            )
    }
}
