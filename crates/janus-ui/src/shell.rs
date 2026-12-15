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
    fn tab_status(&self) -> String {
        let en = self.language == Language::English;
        let mock = self.is_mock();
        let route = self.route;
        let title = route.title(self.language);
        let status = match route {
            Route::Home => {
                let count = ["uart", "ble", "tcp", "mqtt"]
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
            Route::Settings => self.preferences.tab_status(locale_id(self.language)),
            Route::Tools => self.toolbox.tab_status(en, mock),
            Route::Protocols if !mock => self.protocol_panel.tab_status(self),
            Route::Protocols => title,
            _ if mock && self.devices_ui.active_tab(route.key()).is_some() => {
                return self.devices_ui.status(route.key(), self.language);
            }
            _ if mock => route.pinned(self.language),
            _ => {
                return self
                    .devices_ui
                    .with_export_status(route.key(), self.live_status(), en);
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
        // Activating the *current* tab is also an explicit exit from search.
        self.dismiss_search_for_navigation();
        if self.route == Route::Plot && id.is_none_or(|id| id == 0) {
            self.plot_workspace.show_sources();
        } else if id != self.tabs().selected {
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
                self.close_tab(id);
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
        self.record_picker = true;
        cx.notify();
    }
    pub(crate) fn matches(&self, q: &str) -> Vec<Route> {
        let q = q.trim().to_lowercase();
        Route::ALL
            .into_iter()
            .filter(|r| {
                r.key().contains(&q)
                    || r.title(self.language).to_lowercase().contains(&q)
                    || r.pinned(self.language).to_lowercase().contains(&q)
            })
            .collect()
    }
    pub(crate) fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shell_locked() {
            return;
        }
        self.searching = !self.searching;
        if self.searching {
            self.input.previous_focus = window.focused(cx);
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
        if !self.is_mock() && !self.network_route() {
            return self.live_tabs();
        }
        let kind = self.route.key();
        if self.route.is_device() {
            return Tabs::from_items(
                self.devices_ui.tabs(kind, self.language),
                self.devices_ui.active_tab(kind),
            );
        }
        if self.route == Route::Plot {
            let w = &self.plot_workspace;
            return Tabs::from_items(
                w.tabs(self.language == janus_services::Language::English),
                Some(w.active_tab() as u64),
            );
        }
        Tabs::default()
    }
    pub(crate) fn select_tab(&mut self, id: Option<u64>) {
        self.dismiss_search_for_navigation();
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
    pub(crate) fn close_tab(&mut self, id: u64) {
        self.dismiss_search_for_navigation();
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
    fn workspace(&self, t: ui::Tokens, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.is_mock() && self.route == Route::Uart {
            return self.hardware_console(t, cx);
        }
        if !self.is_mock() && self.route == Route::Plot {
            return self.render_uart_plot(cx);
        }
        let content = match self.route {
            Route::Home => return pages::home::render(self, window, cx),
            Route::Uart | Route::Ble | Route::Tcp | Route::Mqtt => {
                return pages::connect::render_workspace_with_tokens(
                    &self.devices_ui,
                    self.route.key(),
                    t,
                    self.language,
                    &self.preferences,
                    cx,
                );
            }
            Route::Protocols if !self.is_mock() => {
                pages::protocols::live_library(self, t, cx).into_any_element()
            }
            Route::Protocols => {
                pages::protocols::render(&self.protocol_panel, t, self.language, cx)
                    .into_any_element()
            }
            Route::Plot => {
                let fields = YRangeInputs {
                    min: Some(&self.plot_y_min_input),
                    max: Some(&self.plot_y_max_input),
                    error: self.plot_y_error.as_deref(),
                };
                return self
                    .with_page_context(|context| {
                        pages::plot::render(context, &fields, &self.plot_workspace, cx)
                    })
                    .into_any_element();
            }
            Route::Tools if self.record_picker => pages::tools::render_record_picker(self, t, cx),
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
            .overflow_y_scroll()
            .p(crate::ui::design::text_space::MD)
            .child(content)
            .into_any_element()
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
        let t = self.ui_tokens();
        let prefs = self.preferences.appearance_for(self.route);
        let material = self
            .preferences
            .backdrop
            .current(prefs.material, prefs.contrast);
        let material = material.with_tint(prefs.tinted_material(), prefs.opacity);
        let coat = prefs.tinted_shell(t);
        let shell = material.shell_tokens(coat);
        let status = self.tab_status();
        let recording = (!self.is_mock() && self.route.is_device())
            .then(|| self.capture_footer(self.route.key(), self.language == Language::English))
            .flatten();
        let device_clock = (self.route.is_device() && pages::workspace_width(self, window) >= 650.)
            .then(|| {
                if !self.is_mock() {
                    let p = self.preferences.applied();
                    let clock = pages::connect::hardware_clock(
                        pages::connect::wire_time(std::time::Instant::now()),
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
                    return format!("{clock} {zone}");
                }
                let second = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
                    % 86400;
                format!(
                    "{:02}:{:02}:{:02} UTC",
                    second / 3600,
                    second / 60 % 60,
                    second % 60
                )
            });
        let mut parts = status.split("    ");
        let message = parts.next().unwrap_or_default().to_owned();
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
                if this.rail.resizing() {
                    if e.pressed_button == Some(MouseButton::Left) {
                        this.rail.drag_to(e.position.x.into());
                    } else {
                        this.rail.end_resize();
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.rail.end_resize()),
            )
            .capture_any_mouse_down(cx.listener(|this, e: &gpui_kit::MouseDownEvent, _, _| {
                if e.button == MouseButton::Left {
                    this.cancel_plot_tab_drag();
                }
            }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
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
            .child(components::title_bar::render(self, shell, window, cx))
            .child(
                observe_pair(self.layout_probe.as_ref(), Part::Rail, Part::Frame)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(components::sidebar::render(self, shell, cx))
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
                            .bg(rgb(t.status_surface()))
                            .child(self.preferences.workspace_body(
                                self.route,
                                self.record_picker,
                                t,
                                self.workspace(t, window, cx),
                            ))
                            .child(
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
                                            .child(
                                                Icon::new(IconId::Info)
                                                    .size(px(metrics::STATUS_ICON)),
                                            )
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
                                                    .aria_label(message.clone())
                                                    .child(message.clone())
                                                    .when(show_detail, |el| {
                                                        el.tooltip(move |w, cx| {
                                                        gpui_kit::component::tooltip::Tooltip::new(
                                                            message.clone(),
                                                        )
                                                        .build(w, cx)
                                                    })
                                                    }),
                                            )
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
                                                    .child(
                                                        Icon::new(glyph)
                                                            .size(px(metrics::STATUS_ICON)),
                                                    )
                                                    .child(value)
                                            })),
                                    )
                                    .children(recording.map(|(label, detail)| {
                                        div()
                                            .id("capture-status")
                                            .min_w_0()
                                            .max_w(px(metrics::STATUS_CAPTURE_WIDTH))
                                            .truncate()
                                            .aria_label(detail.clone())
                                            .child(label)
                                            .tooltip(move |w, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(
                                                    detail.clone(),
                                                )
                                                .build(w, cx)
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
                                            .child(
                                                Icon::new(IconId::Time)
                                                    .size(px(metrics::STATUS_ICON)),
                                            )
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
                                    ),
                            )
                            .children(self.searching.then(|| self.search_backdrop(t, cx))),
                    ),
            )
            .children(self.searching.then(|| self.search_overlay(t, cx)))
    }
}
