//! Passive OTA discovery over existing connected BLE sessions.
//! A catalog match is a prerequisite, not proof of a compatible or writable target.
use super::*;
use crate::{
    SessionKey,
    ble::{Channel, Path},
    ota::Protocol,
};

const SMP: Path = Path {
    service: 0x8d53_dc1d_1db7_4cd3_868b_8a52_7460_aa84,
    characteristic: 0xda2e_7828_fbce_4e01_ae9e_2611_7499_7c48,
};
const DFU_SERVICE: u128 = 0xa6ed_0401_d344_460a_8075_b9e8_ec90_d71b;
const DFU_NOTIFY: Path = Path {
    service: DFU_SERVICE,
    characteristic: 0xa6ed_0402_d344_460a_8075_b9e8_ec90_d71b,
};
const DFU_WRITE: Path = Path {
    service: DFU_SERVICE,
    characteristic: 0xa6ed_0403_d344_460a_8075_b9e8_ec90_d71b,
};

const DFU_CONTROL: Path = Path {
    service: DFU_SERVICE,
    characteristic: 0xa6ed_0404_d344_460a_8075_b9e8_ec90_d71b,
};

fn matches_protocol(protocol: Protocol, channels: &[Channel]) -> bool {
    let channel = |path| {
        let mut matches = channels.iter().filter(|entry| entry.path == path);
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    };
    match protocol {
        Protocol::Smp => {
            channel(SMP).is_some_and(|entry| entry.notify && entry.write_without_response)
        }
        Protocol::GoodixNormal => {
            let writable = |path| {
                channel(path).is_some_and(|entry| entry.write || entry.write_without_response)
            };
            channel(DFU_NOTIFY).is_some_and(|entry| entry.notify)
                && writable(DFU_WRITE)
                && writable(DFU_CONTROL)
        }
    }
}

impl AppService {
    /// List exact OTA GATT candidates from Janus's active subscription catalog.
    ///
    /// No scan, device command, firmware access, subscription or session mutation.
    /// No activation, version/board compatibility or negotiated write size is
    /// inferred. This does not issue a preflight ticket.
    pub fn ota_devices(&self, protocol: Protocol) -> Vec<(SessionKey, String)> {
        if self.mode != ServiceMode::Hardware {
            return Vec::new();
        }
        self.devices
            .connected_ids()
            .into_iter()
            .filter_map(|id| {
                let key = self.devices.key(id)?;
                let session = self.devices.ble_session(key)?;
                matches_protocol(protocol, &session.ble_channels())
                    .then(|| (key, format!("BLE #{id}")))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ble::{BleBackend, BleConfig};
    fn caps(path: Path, notify: bool, write: bool, write_without_response: bool) -> Channel {
        Channel {
            path,
            notify,
            write,
            write_without_response,
        }
    }

    #[test]
    fn smp_uses_unique_full_gatt_path_with_subscription_and_write_command() {
        let valid = caps(SMP, true, true, true);
        assert!(matches_protocol(Protocol::Smp, &[valid]));
        let wrong_service = Path {
            service: DFU_SERVICE,
            ..SMP
        };
        assert!(!matches_protocol(
            Protocol::Smp,
            &[caps(wrong_service, true, false, true)]
        ));
        assert!(!matches_protocol(
            Protocol::Smp,
            &[caps(SMP, false, false, true)]
        ));
        assert!(!matches_protocol(
            Protocol::Smp,
            &[caps(SMP, true, true, false)]
        ));
        assert!(!matches_protocol(Protocol::Smp, &[valid, valid]));
    }

    #[test]
    fn goodix_normal_requires_three_unique_normal_routes() {
        let rx = caps(DFU_NOTIFY, true, false, false);
        let tx = caps(DFU_WRITE, false, true, false);
        let control = caps(DFU_CONTROL, false, true, false);
        assert!(matches_protocol(Protocol::GoodixNormal, &[rx, tx, control]));
        assert!(!matches_protocol(Protocol::GoodixNormal, &[rx, tx]));
        assert!(matches_protocol(
            Protocol::GoodixNormal,
            &[rx, caps(DFU_WRITE, false, false, true), control]
        ));
        assert!(!matches_protocol(Protocol::GoodixNormal, &[tx]));
        assert!(!matches_protocol(
            Protocol::GoodixNormal,
            &[rx, rx, tx, control]
        ));
        assert!(!matches_protocol(
            Protocol::GoodixNormal,
            &[
                caps(
                    Path {
                        service: SMP.service,
                        ..DFU_NOTIFY
                    },
                    true,
                    false,
                    false
                ),
                tx,
                control,
            ]
        ));
        assert!(!matches_protocol(Protocol::Smp, &[rx, tx]));
    }
    #[derive(Clone)]
    struct Fixture {
        channels: Vec<Channel>,
        refuse_notify: Option<Path>,
        writes: Arc<AtomicU64>,
    }

    impl BleBackend for Fixture {
        type Id = u8;
        type Connection = Self;
        async fn advertisements(
            &self,
        ) -> Result<
            impl futures_util::Stream<Item = crate::ble::Advertisement<u8>> + '_,
            janus_transports::TransportError,
        > {
            Err::<futures_util::stream::Empty<_>, _>(janus_transports::TransportError::Unsupported)
        }
        async fn connect(&self, _: &Self::Id) -> Result<Self, janus_transports::TransportError> {
            Ok(self.clone())
        }
    }

    impl crate::ble::Gatt for Fixture {
        async fn discover(&mut self) -> Result<Vec<Channel>, janus_transports::TransportError> {
            Ok(self.channels.clone())
        }
        async fn subscribe(
            &self,
            path: Path,
        ) -> Result<
            impl futures_util::Stream<Item = Result<Vec<u8>, janus_transports::TransportError>> + '_,
            janus_transports::TransportError,
        > {
            if self.refuse_notify == Some(path) {
                return Err(janus_transports::TransportError::Unsupported);
            }
            Ok(futures_util::stream::pending())
        }
        async fn write(
            &self,
            _: Path,
            _: &[u8],
            _: bool,
        ) -> Result<(), janus_transports::TransportError> {
            self.writes.fetch_add(1, Ordering::Relaxed);
            Err(janus_transports::TransportError::Unsupported)
        }
        async fn disconnect(self) -> Result<(), janus_transports::TransportError> {
            Ok(())
        }
    }

    #[test]
    fn session_catalog_detects_both_protocols_passively_and_excludes_closed_or_failed_notify() {
        let mut app = AppService::new();
        let traffic = caps(
            Path {
                service: 1,
                characteristic: 1,
            },
            true,
            true,
            false,
        );
        let writes = Arc::new(AtomicU64::new(0));
        let mut attach = |refuse_notify| {
            let fixture = Fixture {
                channels: vec![
                    traffic,
                    caps(SMP, true, false, true),
                    caps(DFU_NOTIFY, true, false, false),
                    caps(DFU_WRITE, false, true, false),
                    caps(DFU_CONTROL, false, true, false),
                ],
                refuse_notify,
                writes: writes.clone(),
            };
            let ready = app
                .begin_ble(
                    fixture,
                    BleConfig {
                        id: 1,
                        rx: traffic.path,
                        tx: traffic.path,
                        without_response: false,
                    },
                )
                .unwrap()
                .recv_timeout(Duration::from_secs(4))
                .unwrap()
                .unwrap();
            app.attach_ble(ready).unwrap()
        };
        let complete = attach(None);
        let partial = attach(Some(SMP));
        let first = app.session_key(complete).unwrap();
        let second = app.session_key(partial).unwrap();
        let keys = |app: &AppService, protocol| {
            app.ota_devices(protocol)
                .into_iter()
                .map(|(key, _)| key)
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&app, Protocol::Smp), vec![first]);
        assert_eq!(keys(&app, Protocol::GoodixNormal), vec![first, second]);
        app.disconnect(complete).unwrap();
        assert!(keys(&app, Protocol::Smp).is_empty());
        assert_eq!(keys(&app, Protocol::GoodixNormal), vec![second]);
        assert_eq!(writes.load(Ordering::Relaxed), 0);
    }
}
