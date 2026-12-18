//! Read-only MCP grant candidates from the operator's existing BLE selection.
use super::DeviceWorkspace;
use janus_services::{
    AppService, Boundary, SessionKey, TransportState,
    ble::{Channel, Path, WriteMode},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct McpBleCandidate {
    pub key: SessionKey,
    pub label: String,
    pub rx: Path,
    pub tx: Path,
    pub mode: WriteMode,
}

fn modes(channels: &[Channel], rx: Path, tx: Path) -> impl Iterator<Item = WriteMode> {
    let exact = |path| {
        let mut matched = channels.iter().filter(|c| c.path == path);
        let channel = matched.next()?;
        matched.next().is_none().then_some(channel)
    };
    let can_read = exact(rx).is_some_and(|c| c.notify);
    let write = exact(tx);
    [
        (WriteMode::WithResponse, write.is_some_and(|c| c.write)),
        (
            WriteMode::WithoutResponse,
            write.is_some_and(|c| c.write_without_response),
        ),
    ]
    .into_iter()
    .filter_map(move |(mode, can_write)| (can_read && can_write).then_some(mode))
}

impl DeviceWorkspace {
    /// This only describes candidates, not authorization or device I/O. Store
    /// the exact key/path/mode with consent and recheck before operations.
    pub(crate) fn mcp_ble_candidates(&self, service: &AppService) -> Vec<McpBleCandidate> {
        self.mock
            .sessions
            .values()
            .filter(|session| session.kind == "ble" && session.hardware && session.online)
            .filter_map(|session| {
                let link = session.network.as_ref()?;
                let key = link.session_key();
                if key.session_id != session.id || key.epoch != session.epoch {
                    return None;
                }
                service.live_session(key).filter(|live| {
                    live.state == TransportState::Open
                        && live.capabilities.boundary == Boundary::Notification
                })?;
                let (rx, tx) = link.mcp_ble_selected_paths()?;
                if service.ble_unavailable_notifications(key).contains(&rx) {
                    return None;
                }
                let channels = service.ble_channels(key);
                Some((key, &link.label, rx, tx, channels))
            })
            .flat_map(|(key, label, rx, tx, channels)| {
                modes(&channels, rx, tx)
                    .map(|mode| McpBleCandidate {
                        key,
                        label: label.clone(),
                        rx,
                        tx,
                        mode,
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_ble_scope_rejects_non_notifying_and_ambiguous_full_paths() {
        let rx = Path {
            service: 1,
            characteristic: 2,
        };
        let tx = Path {
            service: 2,
            characteristic: 2,
        };
        let read = Channel {
            path: rx,
            notify: true,
            write: false,
            write_without_response: false,
        };
        let write = Channel {
            path: tx,
            notify: false,
            write: true,
            write_without_response: true,
        };
        assert_eq!(
            modes(&[read, write], rx, tx).collect::<Vec<_>>(),
            [WriteMode::WithResponse, WriteMode::WithoutResponse]
        );
        assert_eq!(modes(&[read, read, write], rx, tx).count(), 0);
        assert_eq!(modes(&[read, write, write], rx, tx).count(), 0);
        assert_eq!(modes(&[read, write], tx, tx).count(), 0);
        assert_eq!(modes(&[read, write], rx, rx).count(), 0);
    }
}
