//! Native module shell: one title strip, one pinned entry per module.
use super::*;
use gpui_kit::component::input::Input;
use state::navigation::{STATUS_HEIGHT, Tabs};

impl JanusApp {
    pub(crate) fn open_record_panel(&mut self, cx: &mut Context<Self>) {
        self.goto(Route::Home);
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
        self.searching = !self.searching;
        if self.searching {
            self.search.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
        }
        cx.notify();
    }
    pub(crate) fn tabs(&self) -> Tabs {
        let kind = self.route.key();
        if self.route.is_device() {
            return Tabs::from_items(self.devices_ui.tabs(kind), self.devices_ui.active_tab(kind));
        }
        if self.route == Route::Plot {
            let w = &self.plot_workspace;
            let mut items = vec![];
            if w.has_csv() {
                items.push((1, "CSV".to_string()));
            }
            if w.has_live() {
                items.push((2, "Live".to_string()));
            }
            return Tabs::from_items(items, Some(w.active_tab() as u64));
        }
        Tabs::default()
    }
    pub(crate) fn select_tab(&mut self, id: Option<u64>) {
        self.searching = false;
        if self.route == Route::Plot {
            self.plot_workspace
                .select_tab(id.unwrap_or_default() as usize);
        }
        if self.route.is_device() {
            self.devices_ui.select_tab(self.route.key(), id);
        }
    }
    pub(crate) fn close_tab(&mut self, id: u64) {
        if self.route == Route::Plot {
            self.plot_workspace.close_tab(id as usize);
        }
        if self.route.is_device() {
            self.devices_ui.close_tab(self.route.key(), id);
        }
    }
    fn workspace(&self, t: ui::Tokens, cx: &mut Context<Self>) -> AnyElement {
        if self.searching {
            let routes = self.matches(self.search.read(cx).value().as_ref());
            return div()
                .id("search-results")
                .size_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .child(Input::new(&self.search))
                .children(routes.into_iter().map(|r| {
                    components::title_bar::action(
                        format!("find-{}", r.key()),
                        r.title(self.language),
                        r.icon(),
                        true,
                        false,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.goto(r);
                            cx.notify()
                        }),
                    )
                }))
                .into_any_element();
        }
        let content = match self.route {
            Route::Home => return pages::home::render(self, cx),
            Route::Uart | Route::Ble | Route::Tcp | Route::Mqtt => {
                return pages::connect::render_workspace(
                    &self.devices_ui,
                    self.route.key(),
                    self.theme,
                    self.language,
                    cx,
                );
            }
            Route::Protocols => {
                pages::protocols::render(&self.protocol_panel, self.theme, self.language, cx)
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
            Route::Tools => self.with_page_context(|context| pages::tools::render(context, cx)),
            Route::Settings => {
                self.with_page_context(|context| pages::settings::render(context, cx))
            }
        };
        div()
            .id(("workspace", self.route as usize))
            .size_full()
            .overflow_y_scroll()
            .p_3()
            .child(content)
            .into_any_element()
    }
    pub(super) fn render_shell(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = ui::Tokens::for_theme(self.theme);
        let status = if self.route.is_device() {
            self.devices_ui.status(self.route.key())
        } else {
            self.route.title(self.language)
        };
        let mode = if self.is_mock() {
            "Mock"
        } else {
            "Hardware / UI preview"
        };
        div()
            .id("janus-shell")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(t.background))
            .text_color(rgb(t.ink))
            .text_size(px(self.service.settings().font_size() as f32))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.rail.resizing {
                    if e.pressed_button == Some(MouseButton::Left) {
                        this.rail.resize(e.position.x.into());
                    } else {
                        this.rail.resizing = false;
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.rail.resizing = false),
            )
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let k = &e.keystroke;
                if k.modifiers.control {
                    match k.key.as_str() {
                        "tab" => this.select_tab(this.tabs().step(k.modifiers.shift)),
                        "f4" => {
                            if let Some(id) = this.tabs().selected {
                                this.close_tab(id)
                            }
                        }
                        "k" => this.toggle_search(window, cx),
                        _ => return,
                    }
                } else if this.searching && k.key == "escape" {
                    this.searching = false;
                } else {
                    return;
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(components::title_bar::render(self, t, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(components::sidebar::render(self, t, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(self.workspace(t, cx)),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(STATUS_HEIGHT))
                                    .flex_shrink_0()
                                    .px_3()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .text_xs()
                                    .border_t_1()
                                    .border_color(rgb(t.line))
                                    .bg(rgb(t.surface))
                                    .text_color(rgb(t.ink_muted))
                                    .child(div().text_color(rgb(t.accent)).child(mode))
                                    .child(div().flex_1().truncate().child(status)),
                            ),
                    ),
            )
    }
}
