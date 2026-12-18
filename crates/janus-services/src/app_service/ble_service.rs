use super::*;
use crate::{
    PreparedBle,
    ble::{BleBackend, BleConfig},
};

impl AppService {
    pub(super) fn lua_notification_permit(
        &self,
        key: crate::SessionKey,
        path: crate::ble::Path,
    ) -> Result<crate::ble::GattNotifyPermit, &'static str> {
        if !matches!(self.connections.get(&key.session_id), Some(Connection::Hardware { stream,.. })
            if stream.history.transactions.check_external().is_ok())
        {
            return Err("permission_denied");
        }
        let s = self.devices.ble_session(key).ok_or("permission_denied")?;
        s.authorize_gatt_notifications(path)
            .map_err(|_| "unsupported")
    }

    #[cfg(windows)]
    pub(crate) fn lua_ble_read_ready(
        &self,
        key: crate::SessionKey,
        path: crate::ble::Path,
    ) -> bool {
        self.lua_owns_ble_rx(key, path)
            && self
                .devices
                .ble_session(key)
                .is_some_and(|s| s.ble_readable_paths().contains(&path))
            && matches!(self.connections.get(&key.session_id), Some(Connection::Hardware{stream,..})
                if stream.history.transactions.check_external().is_ok())
    }

    #[cfg(windows)]
    pub(crate) fn lua_begin_ble_read(
        &self,
        key: crate::SessionKey,
        path: crate::ble::Path,
        deadline: Instant,
    ) -> Result<crate::ble::PendingGattRead, &'static str> {
        if Instant::now() >= deadline {
            return Err("timeout");
        }
        let s = self
            .devices
            .ble_session(key)
            .filter(|_| self.lua_ble_read_ready(key, path))
            .ok_or("permission_denied")?;
        if s.gatt_busy() {
            return Err("busy");
        }
        s.begin_gatt_read(path, deadline)
            .map_err(|_| "read_unavailable")
    }

    pub fn ble_channels(&self, key: crate::SessionKey) -> Vec<crate::ble::Channel> {
        self.devices
            .ble_session(key)
            .map(|s| s.ble_channels())
            .unwrap_or_default()
    }
    pub fn ble_unavailable_notifications(&self, key: crate::SessionKey) -> Vec<crate::ble::Path> {
        self.devices
            .ble_session(key)
            .map(|s| s.ble_unavailable_notifications())
            .unwrap_or_default()
    }
    /// Start an explicit GATT connection without scanning or waiting on the caller.
    /// Poll with try_recv, then call attach_ble. Drop the receiver to abandon opening.
    pub fn begin_ble<B: BleBackend>(
        &self,
        backend: B,
        cfg: BleConfig<B::Id>,
    ) -> Result<mpsc::Receiver<Result<PreparedBle, Error>>, Error> {
        if self.mode != ServiceMode::Hardware {
            return Err(Error::InvalidConfiguration(
                "BLE requires hardware mode".into(),
            ));
        }
        // Rendezvous: an abandoned connection is released on the opener thread.
        let (tx, rx) = mpsc::sync_channel(0);
        thread::Builder::new()
            .name("janus-ble-open".into())
            .spawn(move || {
                let _ = tx.send(PreparedBle::open(backend, cfg));
            })
            .map_err(|e| Error::Operation(e.to_string()))?;
        Ok(rx)
    }
    /// Register an open connection. Cleanup completes asynchronously with Disconnected.
    pub fn attach_ble(&mut self, ready: PreparedBle) -> Result<DeviceId, Error> {
        if self.mode != ServiceMode::Hardware {
            return Err(Error::InvalidConfiguration(
                "BLE requires hardware mode".into(),
            ));
        }
        let id = self.next_device_id;
        let mut stream = PlainStream::new("ble", ready.started);
        stream.paths = Some(ready.paths);
        stream.protocol = &binding::RAW;
        let peer = ready.peer.clone();
        self.devices.attach_ble(id, ready)?;
        if !peer.is_empty() {
            self.automation_devices
                .insert(id, crate::automation_plans::DeviceIdentity::Ble { peer });
        }
        self.next_device_id += 1;
        self.connections.insert(
            id,
            Connection::Hardware {
                generation: Arc::new(AtomicU64::new(0)),
                stream,
            },
        );
        self.publish_connected(id, TransportType::BleNative);
        Ok(id)
    }
}
