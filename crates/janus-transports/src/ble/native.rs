use super::*;
use bluest::{Adapter, Characteristic, ConnectionEvent, Device, DeviceId};
use futures_util::stream;

fn error(e: bluest::Error) -> Error {
    use bluest::error::ErrorKind as K;
    use janus_core::diagnostic::{Domain, Incident, Operation, Reason, Severity};
    let reason = match e.kind() {
        K::AdapterUnavailable | K::NotReady => Reason::Unavailable,
        K::AlreadyScanning => Reason::Busy,
        K::ConnectionFailed => Reason::Network,
        K::NotConnected => Reason::Disconnected,
        K::NotSupported => Reason::Unsupported,
        K::NotAuthorized => Reason::PermissionDenied,
        K::NotFound => Reason::NotFound,
        K::InvalidParameter => Reason::Invalid,
        K::Timeout => Reason::Timeout,
        K::Protocol(_) => Reason::ProtocolException,
        _ => Reason::Failed,
    };
    let severity = match reason {
        Reason::Busy | Reason::Invalid | Reason::PermissionDenied | Reason::Unsupported => {
            Severity::Warn
        }
        _ => Severity::Error,
    };
    Error::Diagnosed {
        incident: Incident::new(Domain::Ble, Operation::Unknown, reason, severity),
        message: format!("operation failed: {e}"),
    }
}

#[derive(Clone)]
pub struct NativeBle(Adapter);
impl NativeBle {
    /// Windows OS connection snapshot only; never discover, subscribe, or disconnect.
    /// This is a preflight check, not an exclusive reservation.
    #[cfg(windows)]
    pub async fn has_connection(&self, target: &DeviceId) -> Result<bool> {
        let devices = bounded(async { self.0.connected_devices().await.map_err(error) }).await?;
        Ok(devices
            .iter()
            .any(|d| d.id().to_string().eq_ignore_ascii_case(&target.to_string())))
    }
    pub async fn new() -> Result<Self> {
        bounded(async { Adapter::default().await.map(Self).map_err(error) }).await
    }
}
pub struct Connection {
    adapter: Adapter,
    device: Device,
    indications: Vec<Path>,
    readable: Vec<Path>,
    chars: Vec<(Path, Characteristic)>,
}
impl Connection {
    fn get(&self, path: Path) -> Result<&Characteristic> {
        self.chars
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, c)| c)
            .ok_or_else(|| Error::InvalidConfiguration("unknown characteristic".into()))
    }
}
impl BleBackend for NativeBle {
    type Id = DeviceId;
    type Connection = Connection;
    fn address(&self, id: &DeviceId) -> String {
        let raw = id.to_string();
        raw.strip_prefix("BluetoothLE#BluetoothLE")
            .and_then(|s| s.split_once('-'))
            .map_or(raw.clone(), |(_, peer)| peer.to_owned())
    }
    async fn advertisements(&self) -> Result<impl Stream<Item = Advertisement<DeviceId>> + '_> {
        Ok(self
            .0
            .scan(&[])
            .await
            .map_err(error)?
            .map(|ad| Advertisement {
                id: ad.device.id(),
                name: ad.adv_data.local_name,
                rssi: ad.rssi,
            }))
    }
    async fn connect(&self, id: &DeviceId) -> Result<Connection> {
        let device = self.0.open_device(id).await.map_err(error)?;
        self.0.connect_device(&device).await.map_err(error)?;
        Ok(Connection {
            adapter: self.0.clone(),
            device,
            indications: Vec::new(),
            readable: Vec::new(),
            chars: Vec::new(),
        })
    }
}
impl Gatt for Connection {
    fn readable(&self, path: Path) -> bool {
        self.readable.contains(&path)
    }
    async fn read(&self, path: Path) -> Result<Vec<u8>> {
        // Bluest's Windows backend calls ReadValueWithCacheModeAsync(Uncached).
        // This is a private OS result, independent of ValueChanged callbacks.
        self.get(path)?.read().await.map_err(error)
    }
    async fn monitor_disconnected(&self) -> Result<()> {
        let events = self
            .adapter
            .device_connection_events(&self.device)
            .await
            .map_err(error)?;
        futures_util::pin_mut!(events);
        while let Some(event) = events.next().await {
            if matches!(event, ConnectionEvent::Disconnected) {
                return Err(Error::Operation("BLE disconnected".into()));
            }
        }
        Err(Error::Operation("BLE connection events ended".into()))
    }
    fn indicates(&self, path: Path) -> bool {
        self.indications.contains(&path)
    }
    async fn max_write_len(&self, path: Path) -> Result<usize> {
        self.get(path)?.max_write_len_async().await.map_err(error)
    }
    async fn discover(&mut self) -> Result<Vec<Channel>> {
        self.chars.clear();
        self.indications.clear();
        self.readable.clear();
        let mut channels = Vec::new();
        for svc in self.device.discover_services().await.map_err(error)? {
            let service = svc.uuid_async().await.map_err(error)?.as_u128();
            for c in svc.discover_characteristics().await.map_err(error)? {
                let path = Path {
                    service,
                    characteristic: c.uuid_async().await.map_err(error)?.as_u128(),
                };
                let props = c.properties().await.map_err(error)?;
                if props.read {
                    self.readable.push(path);
                }
                if props.indicate {
                    self.indications.push(path);
                }
                channels.push(Channel {
                    path,
                    notify: props.notify || props.indicate,
                    write: props.write,
                    write_without_response: props.write_without_response,
                });
                self.chars.push((path, c));
            }
        }
        Ok(channels)
    }
    async fn subscribe(&self, rx: Path) -> Result<impl Stream<Item = Result<Vec<u8>>> + '_> {
        let events = self
            .adapter
            .device_connection_events(&self.device)
            .await
            .map_err(error)?;
        let notifications = self.get(rx)?.notify().await.map_err(error)?;
        let disconnected = events.filter_map(|e| {
            std::future::ready(
                matches!(e, ConnectionEvent::Disconnected)
                    .then_some(Err(Error::Operation("BLE disconnected".into()))),
            )
        });
        let bytes = notifications
            .map(|v| v.map_err(error))
            .chain(stream::once(async {
                Err(Error::Operation("BLE notifications ended".into()))
            }));
        Ok(stream::select(bytes, disconnected))
    }
    async fn write(&self, tx: Path, data: &[u8], without_response: bool) -> Result<()> {
        let c = self.get(tx)?;
        if without_response {
            c.write_without_response(data).await
        } else {
            c.write(data).await
        }
        .map_err(error)
    }
    async fn disconnect(mut self) -> Result<()> {
        self.chars.clear();
        self.adapter
            .disconnect_device(&self.device)
            .await
            .map_err(error)
    }
}
