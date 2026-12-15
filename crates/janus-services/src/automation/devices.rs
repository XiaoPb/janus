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

fn route_id(route: &Route) -> BindingRoute {
    match route {
        Route::Default => BindingRoute::Default,
        Route::Topic(name) => BindingRoute::Topic { name: name.clone() },
        Route::Gatt {
            service,
            characteristic,
        } => BindingRoute::Gatt {
            service: format!("{service:032x}"),
            characteristic: format!("{characteristic:032x}"),
        },
    }
}

impl AppService {
    /// Identity captured from the actual connection, never the current configuration form.
    pub fn live_device_identity(&self, key: SessionKey) -> Option<&DeviceIdentity> {
        self.live_session(key)
            .filter(|s| s.state == TransportState::Open)?;
        self.automation_devices.get(&key.session_id)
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
                [tx, rx].iter().all(|t| {
                    !t.is_empty() && t.len() <= u16::MAX as usize && !t.contains(['#', '+', '\0'])
                })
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
            tx: route_id(tx),
            rx: route_id(rx),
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
