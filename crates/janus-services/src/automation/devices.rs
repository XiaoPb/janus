use crate::automation_plans::{BindingRoute, DeviceBinding, DeviceIdentity};
use crate::{AppService, Route, SessionKey, TransportState};

pub(crate) fn serial_identity(port: &str) -> DeviceIdentity {
    let port = if cfg!(windows) {
        port.strip_prefix(r"\\.\")
            .unwrap_or(port)
            .to_ascii_uppercase()
    } else {
        port.to_owned()
    };
    DeviceIdentity::Uart { port }
}

fn route_id(route: &Route) -> Result<BindingRoute, String> {
    Ok(match route {
        Route::RttUp(_) => {
            return Err("RTT monitor routes cannot be stored as automation bindings".into());
        }
        Route::UdpPeer(_) => {
            return Err("UDP datagram routes are not supported by automation".into());
        }
        Route::Default => BindingRoute::Default,
        Route::Topic(name) => BindingRoute::Topic { name: name.clone() },
        Route::Gatt {
            service,
            characteristic,
        } => BindingRoute::Gatt {
            service: format!("{service:032x}"),
            characteristic: format!("{characteristic:032x}"),
        },
    })
}

fn valid_topic(t: &str) -> bool {
    !t.is_empty() && t.len() <= u16::MAX as usize && !t.contains(['#', '+', '\0'])
}

impl AppService {
    /// Identity captured from the actual connection, never the current configuration form.
    pub fn live_device_identity(&self, key: SessionKey) -> Option<&DeviceIdentity> {
        self.live_session(key)
            .filter(|s| s.state == TransportState::Open)?;
        self.automation_devices.get(&key.session_id)
    }

    pub(super) fn automation_check_routes(
        &self,
        key: SessionKey,
        tx: &Route,
        rx: Option<&Route>,
    ) -> Result<(), String> {
        let live = self
            .live_session(key)
            .filter(|s| s.state == TransportState::Open)
            .ok_or("session closed")?;
        let valid = match (&live.capabilities.boundary, tx, rx) {
            (crate::Boundary::Stream, Route::Default, None | Some(Route::Default)) => true,
            (crate::Boundary::Message, Route::Topic(tx), rx) if valid_topic(tx) => match rx {
                None => true,
                Some(Route::Topic(src)) if valid_topic(src) => self
                    .mqtt_snapshot_since(key, u64::MAX)
                    .is_some_and(|s| s.subscriptions.contains(src)),
                _ => false,
            },
            #[cfg(feature = "ble-native")]
            (crate::Boundary::Notification, Route::Gatt { .. }, rx) => {
                let channels = self.ble_channels(key);
                channels
                    .iter()
                    .any(|c| (c.write || c.write_without_response) && Route::from(c.path) == *tx)
                    && rx.is_none_or(|rx| {
                        let unavailable = self.ble_unavailable_notifications(key);
                        channels.iter().any(|c| {
                            c.notify && !unavailable.contains(&c.path) && Route::from(c.path) == *rx
                        })
                    })
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err("route unavailable".into())
        }
    }

    pub fn automation_device_binding(
        &self,
        key: SessionKey,
        tx: &Route,
        rx: &Route,
    ) -> Result<DeviceBinding, String> {
        let live = self
            .live_session(key)
            .filter(|s| s.state == TransportState::Open)
            .ok_or("session closed")?;
        let device = self
            .automation_devices
            .get(&key.session_id)
            .cloned()
            .ok_or("device has no persistent identity")?;
        let route_ok = match (&device, tx, rx) {
            (
                DeviceIdentity::Uart { .. } | DeviceIdentity::Tcp { .. },
                Route::Default,
                Route::Default,
            ) => live.capabilities.boundary == crate::Boundary::Stream,
            (DeviceIdentity::Mqtt { .. }, Route::Topic(tx), Route::Topic(rx)) => {
                valid_topic(tx) && valid_topic(rx)
            }
            #[cfg(feature = "ble-native")]
            (DeviceIdentity::Ble { .. }, Route::Gatt { .. }, Route::Gatt { .. }) => {
                let channels = self.ble_channels(key);
                channels
                    .iter()
                    .any(|c| (c.write || c.write_without_response) && Route::from(c.path) == *tx)
                    && channels
                        .iter()
                        .any(|c| c.notify && Route::from(c.path) == *rx)
            }
            _ => false,
        };
        if !route_ok {
            return Err("device route mismatch".into());
        }
        Ok(DeviceBinding {
            device,
            tx: route_id(tx)?,
            rx: route_id(rx)?,
        })
    }

    pub fn automation_validate_device_binding(
        &self,
        key: SessionKey,
        tx: &Route,
        rx: &Route,
        binding: Option<&DeviceBinding>,
    ) -> Result<(), String> {
        let binding = binding.ok_or("device binding required")?;
        if self.automation_device_binding(key, tx, rx)? != *binding {
            return Err("automation belongs to another device or route".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn datagram_peer_cannot_be_persisted_as_legacy_automation_route() {
        let peer = Route::UdpPeer("127.0.0.1:12345".parse().unwrap());
        assert!(route_id(&peer).is_err());
    }

    #[test]
    fn route_or_binding_failure_keeps_inflight_ownership_until_write_settles() {
        for binding_changed in [false, true] {
            verify_inflight_ownership(binding_changed);
        }
    }

    fn verify_inflight_ownership(binding_changed: bool) {
        use crate::SendRequest;
        use crate::automation::{AutomationState, Step};
        use std::{
            io::Read,
            time::{Duration, Instant},
        };

        let mut app = AppService::new();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let key = app.session_key(id).unwrap();
        let now = Instant::now();
        app.automation_sequence(
            key,
            SendRequest::bytes(vec![]),
            Route::Default,
            &[
                Step::Send(b"A".to_vec()),
                Step::Expect {
                    mode: "text".into(),
                    pattern: "OK".into(),
                    timeout_ms: 500,
                },
            ],
            now,
        )
        .unwrap();
        app.automation_tick(now);
        // Emulate an invalidation while the driver owns the submitted write.
        let run = app.automation.runs.get_mut(&key).unwrap();
        if binding_changed {
            assert!(run.binding.is_some());
            run.binding = None;
        } else {
            run.rx = Some(Route::Topic("missing".into()));
        }
        // The matching TX event also crosses a simulated sequence gap. It must
        // still be accepted as a definitive settlement, not wait for timeout.
        run.sequence = Some(u64::MAX - 1);
        app.automation_tick(now);
        let snap = app.automation_snapshot(key).unwrap();
        assert_eq!(snap.state, AutomationState::Stopping);
        assert!(snap.pending.is_some());
        assert!(
            app.send_request(key, SendRequest::bytes(b"B".to_vec()))
                .is_err()
        );
        let mut wire = [0];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(wire, *b"A");
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            app.pump();
            let snap = app.automation_snapshot(key).unwrap();
            if snap.state == AutomationState::Failed {
                assert!(snap.pending.is_none());
                assert_eq!(snap.written, 1);
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn exact_device_and_generation_are_required() {
        let mut app = AppService::new();
        let make = |app: &mut AppService| {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
            (app.session_key(id).unwrap(), listener.accept().unwrap().0)
        };
        let (a, _a) = make(&mut app);
        let (b, _b) = make(&mut app);
        let route = &Route::Default;
        // Simulate two discovered UART identities, using open local handles only.
        app.automation_devices
            .insert(a.session_id, serial_identity("COM9"));
        app.automation_devices
            .insert(b.session_id, serial_identity("COM10"));
        assert_eq!(app.live_device_identity(a), Some(&serial_identity("COM9")));
        assert_eq!(app.live_device_identity(b), Some(&serial_identity("COM10")));
        assert_eq!(
            app.live_device_identity(SessionKey {
                epoch: a.epoch + 1,
                ..a
            }),
            None
        );
        let binding = app.automation_device_binding(a, route, route).unwrap();
        assert!(
            app.automation_validate_device_binding(a, route, route, Some(&binding))
                .is_ok()
        );
        assert!(
            app.automation_validate_device_binding(b, route, route, Some(&binding))
                .is_err()
        );
        assert!(
            app.automation_validate_device_binding(
                SessionKey {
                    epoch: a.epoch + 1,
                    ..a
                },
                route,
                route,
                Some(&binding)
            )
            .is_err()
        );
        assert!(
            app.automation_validate_device_binding(a, route, route, None)
                .is_err()
        );
        if cfg!(windows) {
            assert_eq!(serial_identity("com9"), serial_identity(r"\\.\COM9"));
        }
    }
}
