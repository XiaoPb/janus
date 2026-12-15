//! Per-session selectors. Changing the log filter never changes subscriptions;
//! changing the terminal destination never changes a protocol binding.
use super::*;
use crate::pages::choice;
use janus_services::ble::{Channel, Path};

#[derive(Debug)]
pub(super) struct GattSession {
    channels: Vec<Channel>,
    pub(super) rx: Option<Path>,
    pub(super) tx: Option<Path>,
    pub(super) filter: Option<Path>,
    pub(super) unavailable: usize,
}

impl GattSession {
    pub(super) fn new(
        channels: Vec<Channel>,
        rx: Option<Path>,
        tx: Option<Path>,
        unavailable: usize,
    ) -> Self {
        Self {
            channels,
            rx,
            tx,
            filter: None,
            unavailable,
        }
    }

    pub(super) fn label(&self, path: Path) -> String {
        let label = gatt_label(path.characteristic);
        if self
            .channels
            .iter()
            .any(|c| c.path.characteristic == path.characteristic && c.path.service != path.service)
        {
            format!("{label} · {}", gatt_label(path.service))
        } else {
            label
        }
    }

    fn writable(&self, path: Path) -> bool {
        self.channels
            .iter()
            .any(|c| c.path == path && (c.write || c.write_without_response))
    }

    pub(super) fn controls(
        &self,
        key: SessionKey,
        online: bool,
        en: bool,
        t: &Tokens,
        cx: &mut Cx<'_>,
    ) -> Div {
        let tx_label = if en { "Send to" } else { "发送到" };
        let filter_label = if en { "Log UUID" } else { "记录 UUID" };
        let all = if en { "All UUIDs" } else { "全部 UUID" };
        let tx = self
            .channels
            .iter()
            .filter(|c| c.write || c.write_without_response)
            .map(|c| (c.path, self.label(c.path)))
            .collect::<Vec<_>>();
        let mut filters = vec![(None, all.to_owned())];
        filters.extend(
            self.channels
                .iter()
                .filter(|c| c.notify || c.write || c.write_without_response)
                .map(|c| (Some(c.path), self.label(c.path))),
        );
        let mut row = terminal_row().justify_end();
        if self.unavailable > 0 {
            row = row.child(text(
                if en {
                    format!("{} notifications unavailable", self.unavailable)
                } else {
                    format!("{} 个通知未能订阅", self.unavailable)
                },
                t.ink_muted,
            ));
        }
        row = row.child(
            control_group()
                .child(text(filter_label, t.ink_muted))
                .child(
                    choice::select(
                        format!("ble-log-{}-{}", key.session_id, key.epoch),
                        filter_label,
                        all,
                        Some(self.filter),
                        filters,
                        move |app, filter, _, cx| {
                            if let Some(link) = selected(app, key)
                                && let Some(gatt) = &mut link.gatt_session
                                && filter
                                    .is_none_or(|path| gatt.channels.iter().any(|c| c.path == path))
                            {
                                gatt.filter = filter;
                                cx.notify();
                            }
                        },
                        cx,
                    )
                    .w(px(175.)),
                ),
        );
        if online && !tx.is_empty() {
            row = row.child(
                control_group().child(text(tx_label, t.ink_muted)).child(
                    choice::select(
                        format!("ble-tx-{}-{}", key.session_id, key.epoch),
                        tx_label,
                        if en { "Write UUID" } else { "发送 UUID" },
                        self.tx,
                        tx,
                        move |app, path, _, cx| {
                            if let Some(link) = selected(app, key)
                                && let Some(gatt) = &mut link.gatt_session
                                && gatt.writable(path)
                            {
                                gatt.tx = Some(path);
                                if let Some(rx) = gatt.rx {
                                    link.ble_route = Some(format!(
                                        "Notify {} · Write {}",
                                        gatt.label(rx),
                                        gatt.label(path)
                                    ));
                                }
                                cx.notify();
                            }
                        },
                        cx,
                    )
                    .w(px(175.)),
                ),
            );
        }
        row
    }
}

fn selected(app: &mut JanusApp, key: SessionKey) -> Option<&mut Link> {
    let ui = &mut app.devices_ui;
    if app.route != Route::Ble || ui.active_tab("ble") != Some(key.session_id) {
        return None;
    }
    ui.mock
        .sessions
        .get_mut(&key.session_id)?
        .network
        .as_mut()
        .filter(|link| link.key == key)
}
