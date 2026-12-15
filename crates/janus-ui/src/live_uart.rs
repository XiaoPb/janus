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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let terminal_input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(
            &terminal_input,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if this.terminal_input == *input
                    && this.terminal_format.is_hex()
                    && matches!(event, InputEvent::Change)
                {
                    crate::pages::terminal::clean_hex_input(input, window, cx);
                }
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
                input: Self::new_terminal_input(window, cx),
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
        if self.route == Route::Protocols {
            return self.protocol_panel.protocol_tabs();
        }
        if self.route == Route::Plot {
            return self.uart_plot_tabs();
        }
        if self.route == Route::Uart {
            session_tabs(&self.devices, self.live_tab)
        } else {
            Tabs::default()
        }
    }
    pub(super) fn select_live(&mut self, id: Option<DeviceId>) {
        if self.route == Route::Protocols {
            self.protocol_panel.select_protocol(id);
            return;
        }
        if self.route == Route::Plot {
            self.plot_workspace
                .select_tab(id.unwrap_or_default() as usize);
            return;
        }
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
        if self.route == Route::Protocols {
            self.protocol_panel.close_protocol(id);
            return;
        }
        if self.route == Route::Plot {
            self.plot_workspace.close_tab(id as usize);
            return;
        }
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
        if matches!(self.route, Route::Ble | Route::Tcp | Route::Mqtt) {
            return self.network_status();
        }
        if self.route == Route::Uart
            && let Some(id) = self.live_tab
            && let Some(params) = self.live_configs.get(&id)
        {
            let frame = pages::connect::live_frame(params, locale_id(self.language));
            let (rx, tx) = self.live_wire;
            let received = self.devices_ui.terminal_rx_status(
                "uart",
                id,
                rx,
                self.language == Language::English,
            );
            return format!("{} · {frame}    {received}    TX {tx} B", params.port_name);
        }
        if self.route == Route::Uart {
            let ports = self.available_ports.len();
            let active = self.live_configs.len();
            if self.language == Language::English {
                format!("UART · {ports} ports · {active} connected")
            } else {
                format!("串口 · {ports} 个端口 · 已连接 {active}")
            }
        } else {
            self.route.title(self.language)
        }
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
