//! Explicit hardware mode. No preview document, session or simulated log is a live source.
use super::*;
use state::navigation::Tabs;

fn session_tabs(devices: &[DeviceTab], selected: Option<DeviceId>) -> Tabs {
    Tabs::from_items(
        devices
            .iter()
            .filter(|d| d.connected)
            .map(|d| (d.device_id, d.port_name.clone()))
            .collect(),
        selected,
    )
}

pub(super) struct Draft {
    input: Entity<InputState>,
    history: TerminalHistory,
    format: TerminalSendFormat,
}
impl JanusApp {
    pub(super) fn new_terminal_input(
        language: Language,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let placeholder =
            t!("terminal_input_placeholder", locale = locale_id(language)).to_string();
        let terminal_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        cx.subscribe_in(
            &terminal_input,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if this.terminal_input == *input
                    && is_submit_enter(event)
                    && !input.read(cx).is_composing()
                {
                    let device_id = this.active_device().device_id;
                    this.submit_terminal_input(device_id, window, cx);
                    cx.notify();
                }
            },
        )
        .detach();

        terminal_input
    }

    // A delayed Enter event from an inactive editor must never reach a different device.
    pub(super) fn sync_live_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.live_drafts
            .retain(|id, _| self.live_configs.contains_key(id));
        if self.live_tab == self.live_editor {
            return;
        }
        let next = self
            .live_tab
            .and_then(|id| self.live_drafts.remove(&id))
            .unwrap_or_else(|| Draft {
                input: Self::new_terminal_input(self.language, window, cx),
                history: TerminalHistory::new(),
                format: TerminalSendFormat::Text,
            });
        let previous = Draft {
            input: std::mem::replace(&mut self.terminal_input, next.input),
            history: std::mem::replace(&mut self.terminal_history, next.history),
            format: std::mem::replace(&mut self.terminal_format, next.format),
        };
        if let Some(old) = self.live_editor
            && self.live_configs.contains_key(&old)
        {
            self.live_drafts.insert(old, previous);
        }
        self.live_editor = self.live_tab;
        self.terminal_history_cursor = None;
        self.terminal_input_error = None;
    }

    pub(super) fn live_tabs(&self) -> Tabs {
        if self.route == Route::Uart {
            session_tabs(&self.devices, self.live_tab)
        } else {
            Tabs::default()
        }
    }
    pub(super) fn select_live(&mut self, id: Option<DeviceId>) {
        if self.route != Route::Uart {
            return;
        }
        if let Some(id) = id {
            let Some(params) = self.live_configs.get(&id) else {
                return;
            };
            self.active_port = params.port_name.clone();
        }
        self.live_tab = id;
        self.terminal_input_error = None;
        self.terminal_scroll.scroll_to_bottom();
    }
    pub(super) fn close_live(&mut self, id: DeviceId) {
        if self.route != Route::Uart || !self.live_configs.contains_key(&id) {
            return;
        }
        let previous = self.live_tab;
        self.select_live(Some(id));
        if let Err(error) = self.toggle_active_connection() {
            self.set_last_error(error.to_string());
        } else if previous != Some(id) {
            self.select_live(previous);
        }
    }
    pub(super) fn live_status(&self) -> String {
        if matches!(self.route, Route::Uart | Route::Plot)
            && let Some(id) = self.live_tab
            && let Some(params) = self.live_configs.get(&id)
        {
            let frame = pages::connect::live_frame(params, locale_id(self.language));
            let (rx, tx) = self.live_wire;
            return format!("{} · {}    RX {rx} B    TX {tx} B", params.port_name, frame);
        }
        format!("UART · {}", self.live_configs.len())
    }
    pub(super) fn live_workspace(&self, cx: &mut Context<Self>) -> AnyElement {
        let content = match self.route {
            Route::Uart if self.live_tab.is_none() => {
                self.with_page_context(|ctx| pages::connect::render(ctx, cx))
            }
            Route::Uart => self.with_page_context(|ctx| {
                pages::terminal::render(
                    ctx,
                    &pages::terminal::TerminalPageData {
                        wire: Some(self.live_wire),
                        log: self.terminal_log.get(&ctx.active.device_id),
                        input: Some(&self.terminal_input),
                        format: self.terminal_format,
                        auto_scroll: self.terminal_auto_scroll,
                        history: Some(&self.terminal_history),
                        input_error: self.terminal_input_error.as_deref(),
                        scroll: Some(&self.terminal_scroll),
                    },
                    cx,
                )
            }),
            Route::Plot => self.live_plot(),
            _ => div()
                .child(if self.language == Language::English {
                    "Hardware mode: only UART, live plot and settings are available."
                } else {
                    "硬件模式目前仅开放串口、实时绘图和设置。"
                })
                .into_any_element(),
        };
        div()
            .id(("live-workspace", self.route as usize))
            .size_full()
            .overflow_y_scroll()
            .p_3()
            .child(content)
            .into_any_element()
    }
    fn live_plot(&self) -> AnyElement {
        let mut page = div().flex().flex_col().gap_3();
        let channels = self
            .live_tab
            .and_then(|id| self.views.get(&id))
            .map(|v| v.channels.channels())
            .unwrap_or_default();
        if channels.is_empty() {
            return page
                .child(if self.language == Language::English {
                    "Select a UART tab and receive key=value lines."
                } else {
                    "请先选择串口设备标签，并接收 key=value 格式的行。"
                })
                .into_any_element();
        }
        for (name, series) in channels {
            let Some((min, max)) = series.value_extent() else {
                continue;
            };
            let samples: Vec<_> = series.points().iter().map(|(_, v)| *v).collect();
            let color = pages::plot::channel_color(&self.ui_tokens(), series.color());
            page = page
                .child(format!(
                    "{} · {}    min {}    max {}",
                    name,
                    series.latest_value().unwrap_or_default(),
                    min,
                    max
                ))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, win, _| {
                            let mut line = PathBuilder::stroke(px(1.6));
                            for (i, value) in samples.iter().enumerate() {
                                let x = i as f32 / samples.len().saturating_sub(1).max(1) as f32;
                                let y = if max > min {
                                    ((max - value) / (max - min)) as f32
                                } else {
                                    0.5
                                };
                                let p = point(
                                    bounds.origin.x + bounds.size.width * x,
                                    bounds.origin.y + bounds.size.height * (0.05 + 0.9 * y),
                                );
                                if i == 0 {
                                    line.move_to(p);
                                } else {
                                    line.line_to(p);
                                }
                            }
                            if let Ok(path) = line.build() {
                                win.paint_path(path, rgb(color));
                            }
                        },
                    )
                    .w_full()
                    .h(px(155.)),
                );
        }
        page.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{DeviceTab, session_tabs};
    #[test]
    fn hardware_tabs_only_expose_connected_sessions_and_reject_stale_ids() {
        let d = |device_id, connected| DeviceTab {
            device_id,
            connected,
            port_name: format!("COM{device_id}"),
        };
        let devices = [d(9, true), d(10, true), d(0, false)];
        let tabs = session_tabs(&devices, Some(10));
        assert_eq!(tabs.items, vec![(9, "COM9".into()), (10, "COM10".into())]);
        assert_eq!(tabs.selected, Some(10));
        assert_eq!(session_tabs(&devices, None).selected, None);
        assert_eq!(session_tabs(&devices[..1], Some(10)).selected, None);
    }
}
