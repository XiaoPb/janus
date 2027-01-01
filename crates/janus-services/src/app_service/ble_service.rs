use super::*;
use crate::{
    PreparedBle,
    ble::{BleBackend, BleConfig, BleMonitorConfig, Path},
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
    /// Recognized, exact SIG GATT routes from this open connection.
    pub fn standard_gatt_channels(&self, key: crate::SessionKey) -> Vec<crate::ble::Channel> {
        self.devices
            .ble_session(key)
            .filter(|s| s.standard_gatt_enabled())
            .map(|s| s.ble_channels())
            .unwrap_or_default()
            .into_iter()
            .filter(|c| {
                janus_protocols::ble_gatt::characteristic_info(
                    c.path.service,
                    c.path.characteristic,
                )
                .is_some()
            })
            .collect()
    }
    pub fn standard_gatt_readable_paths(&self, key: crate::SessionKey) -> Vec<Path> {
        self.devices
            .ble_session(key)
            .map(|s| s.standard_gatt_readable_paths())
            .unwrap_or_default()
            .into_iter()
            .filter(|p| {
                janus_protocols::ble_gatt::characteristic_info(p.service, p.characteristic)
                    .is_some()
            })
            .collect()
    }
    pub fn read_standard_gatt(
        &self,
        key: crate::SessionKey,
        path: Path,
    ) -> Result<crate::RequestId, Error> {
        if janus_protocols::ble_gatt::characteristic_info(path.service, path.characteristic)
            .is_none()
        {
            return Err(Error::InvalidConfiguration(
                "Unknown standard GATT characteristic".into(),
            ));
        }
        self.reject_lua_typed(key)?;
        if self.factory_jobs.owns(key)
            || !matches!(self.connections.get(&key.session_id), Some(Connection::Hardware { stream,.. }) if stream.history.transactions.check_external().is_ok())
        {
            return Err(Error::Operation("BLE session reserved".into()));
        }
        let session = self
            .devices
            .ble_session(key)
            .ok_or(Error::Disconnected(key.session_id))?;
        session
            .read_ble_monitor(path)
            .map_err(|e| Error::Operation(e.to_string()))
    }
    /// Monitor mode is separate from the legacy RX/TX terminal.
    pub fn is_ble_monitor(&self, key: crate::SessionKey) -> bool {
        self.devices
            .ble_session(key)
            .is_some_and(|s| s.is_ble_monitor())
    }
    pub fn ble_monitor_readable_paths(&self, key: crate::SessionKey) -> Vec<Path> {
        self.devices
            .ble_session(key)
            .map(|s| s.ble_monitor_readable_paths())
            .unwrap_or_default()
    }
    /// One explicitly selected characteristic read. Its ordinary routed RX
    /// packet is decoded exactly once by AppService's authoritative L0 path.
    pub fn read_ble_monitor(
        &self,
        key: crate::SessionKey,
        path: Path,
    ) -> Result<crate::RequestId, Error> {
        let session = self
            .devices
            .ble_session(key)
            .filter(|s| s.is_ble_monitor())
            .ok_or(Error::Disconnected(key.session_id))?;
        session
            .read_ble_monitor(path)
            .map_err(|e| Error::Operation(e.to_string()))
    }
    /// Generic opening path for deterministic mock transport tests and native UI.
    pub fn begin_ble_monitor<B: BleBackend>(
        &self,
        backend: B,
        cfg: BleMonitorConfig<B::Id>,
    ) -> Result<mpsc::Receiver<Result<PreparedBle, Error>>, Error> {
        if self.mode != ServiceMode::Hardware {
            return Err(Error::InvalidConfiguration(
                "BLE requires hardware mode".into(),
            ));
        }
        let (tx, rx) = mpsc::sync_channel(0);
        thread::Builder::new()
            .name("janus-ble-monitor-open".into())
            .spawn(move || {
                let _ = tx.send(PreparedBle::open_monitor(backend, cfg));
            })
            .map_err(|e| Error::Operation(e.to_string()))?;
        Ok(rx)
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
        stream.paths = ready.paths;
        stream.protocol = if ready.paths.is_none() {
            &binding::BLE_GATT
        } else {
            &binding::RAW
        };
        let peer = ready.peer.clone();
        let standard_enabled = ready.standard_enabled;
        self.devices.attach_ble(id, ready)?;
        if standard_enabled
            && stream.protocol != &binding::BLE_GATT
            && self
                .devices
                .key(id)
                .is_some_and(|key| !self.standard_gatt_channels(key).is_empty())
        {
            let mut gatt = PlainStream::new("ble", stream.started);
            gatt.protocol = &binding::BLE_GATT;
            stream.standard_gatt = Some(Box::new(gatt));
        }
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
