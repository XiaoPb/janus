//! OTA discovery and worker dispatch over existing connected BLE sessions.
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

const FAST_COMMAND: Path = Path {
    service: 0xa6ed_0701_d344_460a_8075_b9e8_ec90_d71b,
    characteristic: 0xa6ed_0702_d344_460a_8075_b9e8_ec90_d71b,
};
const FAST_DATA: Path = Path {
    service: FAST_COMMAND.service,
    characteristic: 0xa6ed_0703_d344_460a_8075_b9e8_ec90_d71b,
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
            // V1 has no control characteristic. The engine selects V2 by indication support.
            (channel(DFU_NOTIFY).is_some_and(|entry| entry.notify) && writable(DFU_WRITE))
                || (channel(FAST_COMMAND).is_some_and(|c| c.notify)
                    && writable(FAST_COMMAND)
                    && writable(FAST_DATA))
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
                matches_protocol(protocol, &session.ble_channels()).then(|| {
                    (
                        key,
                        session
                            .ble_address()
                            .unwrap_or_else(|| format!("BLE #{id}")),
                    )
                })
            })
            .collect()
    }
}

use crate::ota::{self, OtaChannel, OtaLink};
use std::sync::atomic::AtomicBool;

#[derive(Debug)]
pub enum OtaEvent {
    Progress(String, Option<(u64, u64)>),
    Finished(Result<String, String>),
}
#[derive(Debug)]
pub struct OtaJob {
    pub events: mpsc::Receiver<OtaEvent>,
    cancel: Arc<AtomicBool>,
}
impl OtaJob {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}
struct Link(crate::ble::GattLease, Protocol);
fn path(channel: OtaChannel) -> Path {
    match channel {
        OtaChannel::Smp => SMP,
        OtaChannel::DfuNotify => DFU_NOTIFY,
        OtaChannel::DfuWrite => DFU_WRITE,
        OtaChannel::DfuControl => DFU_CONTROL,
        OtaChannel::FastCommand => FAST_COMMAND,
        OtaChannel::FastData => FAST_DATA,
    }
}
impl OtaLink for Link {
    fn write(
        &self,
        channel: OtaChannel,
        bytes: &[u8],
        response: Option<bool>,
    ) -> Result<(), String> {
        let target = path(channel);
        let response = if channel != OtaChannel::Smp
            && response == Some(false)
            && self
                .0
                .channel(target)
                .is_some_and(|c| c.write && !c.write_without_response)
        {
            Some(true)
        } else {
            response
        };
        self.0
            .write(target, bytes, response)
            .map_err(|e| format!("{channel:?}: {e}"))
    }
    fn subscribe(
        &self,
        channel: OtaChannel,
    ) -> Result<tokio::sync::mpsc::Receiver<Vec<u8>>, String> {
        self.0
            .subscribe(path(channel))
            .map_err(|e| format!("{channel:?}: {e}"))
    }
    fn reconnect(&self, address: Option<String>) -> Result<(), String> {
        self.0.reconnect(address).map_err(|e| e.to_string())
    }
    fn mtu(&self) -> u16 {
        let routes: &[Path] = match self.1 {
            Protocol::Smp => &[SMP],
            Protocol::GoodixNormal => &[DFU_WRITE, DFU_CONTROL, FAST_COMMAND, FAST_DATA],
        };
        let length = routes
            .iter()
            .filter_map(|p| self.0.max_write_len(*p))
            .min()
            .unwrap_or(20);
        length.clamp(20, 512) as u16 + 3
    }
    fn mark_expected_disconnect(&self) {
        self.0.expect_disconnect();
    }
    fn address(&self) -> String {
        self.0.address()
    }
    fn supports(&self, channel: OtaChannel) -> bool {
        self.0
            .channel(path(channel))
            .is_some_and(|c| match channel {
                OtaChannel::DfuNotify => c.notify,
                OtaChannel::Smp => c.notify && c.write_without_response,
                OtaChannel::FastCommand => c.notify && (c.write || c.write_without_response),
                _ => c.write || c.write_without_response,
            })
    }
    fn indicates(&self, channel: OtaChannel) -> bool {
        self.0.indicates(path(channel))
    }
}

impl AppService {
    pub fn probe_ota(&self, key: SessionKey, protocol: Protocol) -> Result<OtaJob, String> {
        self.ota_worker(key, protocol, None)
    }
    pub fn start_ota(
        &self,
        key: SessionKey,
        package: ota::Package,
        options: ota::UpgradeOptions,
    ) -> Result<OtaJob, String> {
        self.ota_worker(key, package.info().protocol, Some((package, options)))
    }
    fn ota_worker(
        &self,
        key: SessionKey,
        protocol: Protocol,
        operation: Option<(ota::Package, ota::UpgradeOptions)>,
    ) -> Result<OtaJob, String> {
        if self.automation.active(key) {
            return Err("automation busy".into());
        }
        if !self.ota_devices(protocol).iter().any(|(k, _)| *k == key) {
            return Err("OTA GATT service unavailable".into());
        }
        let session = self.devices.ble_session(key).ok_or("BLE session closed")?;
        let link = Arc::new(Link(
            session.lease_gatt().map_err(|e| e.to_string())?,
            protocol,
        ));
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let (tx, events) = mpsc::channel();
        std::thread::Builder::new()
            .name("janus-ota".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let result = match operation {
                    None => ota::preflight(link.clone(), protocol, stop),
                    Some((pkg, options)) => {
                        let updates = tx.clone();
                        let progress = Arc::new(move |s, n| {
                            let _ = updates.send(OtaEvent::Progress(s, n));
                        });
                        ota::upgrade(link.clone(), &pkg, options, stop, progress)
                            .map(|()| String::new())
                    }
                };
                let result = link.0.fault().map_or(result, Err);
                drop(link);
                let _ = tx.send(OtaEvent::Finished(result));
            })
            .map_err(|e| e.to_string())?;
        Ok(OtaJob { events, cancel })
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
    fn goodix_v1_needs_only_notify_and_write_and_fast_uses_its_own_service() {
        let rx = caps(DFU_NOTIFY, true, false, false);
        let tx = caps(DFU_WRITE, false, true, false);
        let control = caps(DFU_CONTROL, false, true, false);
        assert!(matches_protocol(Protocol::GoodixNormal, &[rx, tx, control]));
        assert!(matches_protocol(Protocol::GoodixNormal, &[rx, tx]));
        let command = caps(FAST_COMMAND, true, true, false);
        let data = caps(FAST_DATA, false, false, true);
        assert!(matches_protocol(Protocol::GoodixNormal, &[command, data]));
        assert!(!matches_protocol(Protocol::GoodixNormal, &[command, tx]));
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
        echo: Option<tokio::sync::broadcast::Sender<Vec<u8>>>,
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
            let sub = self
                .echo
                .as_ref()
                .filter(|_| path == SMP)
                .map(|tx| tx.subscribe());
            Ok(futures_util::stream::unfold(sub, |mut sub| async move {
                match sub.as_mut() {
                    Some(rx) => {
                        let bytes = rx.recv().await.ok()?;
                        Some((Ok(bytes), sub))
                    }
                    None => std::future::pending().await,
                }
            }))
        }
        async fn write(
            &self,
            path: Path,
            bytes: &[u8],
            without: bool,
        ) -> Result<(), janus_transports::TransportError> {
            self.writes.fetch_add(1, Ordering::Relaxed);
            if let Some(tx) = &self.echo {
                assert_eq!(path, SMP);
                assert!(without);
                let data: &[u8] = match bytes[7] {
                    6 => b"\xa2\x68buf_size\x19\x01\x00\x69buf_count\x02",
                    0 => b"\xa1\x61r\x64ping",
                    7 => b"\xa1\x66output\x67fixture",
                    _ => panic!("unexpected command"),
                };
                let mut frame = bytes[..8].to_vec();
                frame[0] |= 1;
                frame[2..4].copy_from_slice(&(data.len() as u16).to_be_bytes());
                frame.extend_from_slice(data);
                for chunk in frame.chunks(9) {
                    tx.send(chunk.to_vec()).unwrap();
                }
                return Ok(());
            }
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
                echo: None,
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

    #[test]
    fn active_smp_probe_uses_existing_connection_and_fragmented_responses() {
        let mut app = AppService::new();
        let writes = Arc::new(AtomicU64::new(0));
        let fixture = Fixture {
            channels: vec![caps(SMP, true, false, true)],
            refuse_notify: None,
            writes: writes.clone(),
            echo: Some(tokio::sync::broadcast::channel(16).0),
        };
        let ready = app
            .begin_ble(
                fixture,
                BleConfig {
                    id: 2,
                    rx: SMP,
                    tx: SMP,
                    without_response: true,
                },
            )
            .unwrap()
            .recv_timeout(Duration::from_secs(4))
            .unwrap()
            .unwrap();
        let id = app.attach_ble(ready).unwrap();
        let key = app.session_key(id).unwrap();
        for _ in 0..2 {
            let job = app.probe_ota(key, Protocol::Smp).unwrap();
            let result = job.events.recv_timeout(Duration::from_secs(4)).unwrap();
            assert!(
                matches!(&result,OtaEvent::Finished(Ok(message)) if message.contains("fixture")),
                "{result:?}"
            );
        }
        assert_eq!(writes.load(Ordering::Relaxed), 6);
        app.disconnect(id).unwrap();
        assert!(app.probe_ota(key, Protocol::Smp).is_err());
    }
}
