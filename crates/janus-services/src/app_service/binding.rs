use super::*;
use janus_protocols::{
    ProtocolDescriptor,
    rpc::{FrameError, RpcFrame},
    session::{NumericMapping, SessionRegistry},
};

/// Compare-and-swap token. Device IDs are unique for the lifetime of an AppService;
/// callers must reacquire this token after clearing a plot or changing its field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamBinding {
    pub device_id: DeviceId,
    pub transport: TransportType,
    pub generation: u64,
    pub protocol: ProtocolDescriptor,
}

/// Decoded receive frames, never interpreted as samples or dispatched as commands.
#[derive(Default)]
pub struct RpcBatch {
    pub frames: Vec<Result<RpcFrame, FrameError>>,
    pub dropped: u64,
}

impl RpcBatch {
    pub(super) fn append(&mut self, frames: Vec<Result<RpcFrame, FrameError>>) {
        const MAX: usize = 256;
        let keep = frames.len().min(MAX - self.frames.len());
        self.dropped = self.dropped.saturating_add((frames.len() - keep) as u64);
        self.frames.extend(frames.into_iter().take(keep));
    }
}

pub(super) const RAW: ProtocolDescriptor = ProtocolDescriptor {
    id: "raw",
    version: 1,
    name: "Raw",
    max_frame_bytes: 0,
};
/// A complete, route-aware Bluetooth SIG GATT value; not a byte-stream codec.
pub(super) const BLE_GATT: ProtocolDescriptor = ProtocolDescriptor {
    id: "ble-gatt",
    version: 1,
    name: "BLE Standard GATT",
    max_frame_bytes: 512,
};
pub(super) const MODBUS_READ: ProtocolDescriptor = ProtocolDescriptor {
    id: "modbus-read",
    version: 1,
    name: "Modbus Read",
    max_frame_bytes: 260,
};

impl AppService {
    /// Receive bytes only. No attempt is made to decode or replay earlier data.
    pub fn unbind_protocol(&mut self, expected: StreamBinding) -> Result<StreamBinding, Error> {
        self.replace_binding(expected, Session::Lines(Box::<TextCodec>::default()), &RAW)
    }

    pub fn stream_binding(&self, device_id: DeviceId) -> Result<StreamBinding, Error> {
        let Some(Connection::Hardware { stream, generation }) = self.connections.get(&device_id)
        else {
            return Err(Error::DeviceNotFound(device_id));
        };
        let transport = match stream.source {
            "serial" => TransportType::Serial,
            "tcp" => TransportType::Tcp,
            "udp" => TransportType::Udp,
            "rtt" => TransportType::Rtt,
            "ble" => TransportType::BleNative,
            "mqtt" => {
                return self
                    .mqtt_dashboard_binding(device_id)
                    .ok_or(Error::InvalidConfiguration(
                        "select an exact MQTT topic and protocol".into(),
                    ));
            }
            _ => return Err(Error::InvalidConfiguration("unsupported stream".into())),
        };
        Ok(StreamBinding {
            device_id,
            transport,
            protocol: *stream.protocol,
            generation: generation.load(Ordering::Acquire),
        })
    }

    /// Standard GATT is a parallel read-only binding on a GUI BLE connection.
    /// The same DeviceId identifies the physical session. Its generation is
    /// independent of a custom decoder's rebind; no additional link is opened.
    pub fn standard_gatt_binding(&self, device_id: DeviceId) -> Option<StreamBinding> {
        #[cfg(feature = "ble-native")]
        {
            let primary = self.stream_binding(device_id).ok()?;
            if primary.protocol == BLE_GATT {
                return Some(primary);
            }
            let Connection::Hardware { stream, .. } = self.connections.get(&device_id)? else {
                return None;
            };
            stream.standard_gatt.as_ref()?;
            Some(StreamBinding {
                protocol: BLE_GATT,
                generation: 0,
                ..primary
            })
        }
        #[cfg(not(feature = "ble-native"))]
        {
            let _ = device_id;
            None
        }
    }

    /// Typed read projections use the physical Raw generation, never a
    /// fabricated second session or an inferred transport.
    pub fn modbus_read_binding(&self, device_id: DeviceId) -> Option<StreamBinding> {
        let primary = self.stream_binding(device_id).ok()?;
        let key = self.session_key(device_id)?;
        if primary.protocol != RAW
            || !self
                .modbus_target(key, false)
                .is_some_and(|target| target.raw)
        {
            return None;
        }
        let Connection::Hardware { stream, .. } = self.connections.get(&device_id)? else {
            return None;
        };
        stream.modbus_read.as_ref()?;
        Some(StreamBinding {
            protocol: MODBUS_READ,
            ..primary
        })
    }

    pub fn binding_is_current(&self, binding: StreamBinding) -> bool {
        self.stream_binding(binding.device_id).ok() == Some(binding)
            || (binding.protocol == BLE_GATT
                && self.standard_gatt_binding(binding.device_id) == Some(binding))
            || (binding.protocol == MODBUS_READ
                && self.modbus_read_binding(binding.device_id) == Some(binding))
    }

    pub(super) fn protocol_stream(&self, expected: StreamBinding) -> Result<&PlainStream, Error> {
        if !self.binding_is_current(expected) {
            return Err(Error::InvalidConfiguration("stale binding".into()));
        }
        let Some(Connection::Hardware { stream, .. }) = self.connections.get(&expected.device_id)
        else {
            return Err(Error::DeviceNotFound(expected.device_id));
        };
        #[cfg(feature = "ble-native")]
        if expected.protocol == BLE_GATT && *stream.protocol != BLE_GATT {
            return stream
                .standard_gatt
                .as_deref()
                .ok_or(Error::DeviceNotFound(expected.device_id));
        }
        if expected.protocol == MODBUS_READ {
            return stream
                .modbus_read
                .as_deref()
                .ok_or(Error::DeviceNotFound(expected.device_id));
        }
        if expected.transport == TransportType::Mqtt {
            return stream
                .mqtt_feed
                .as_ref()
                .map(|feed| &feed.stream)
                .ok_or(Error::DeviceNotFound(expected.device_id));
        }
        Ok(stream)
    }

    // This mutable variant is reserved for passive history/CSV only. Existing
    // checked_stream remains primary-only for command and rebind operations.
    pub(super) fn passive_protocol_stream_mut(
        &mut self,
        expected: StreamBinding,
    ) -> Result<&mut PlainStream, Error> {
        if !self.binding_is_current(expected) {
            return Err(Error::InvalidConfiguration("stale binding".into()));
        }
        let Some(Connection::Hardware { stream, .. }) =
            self.connections.get_mut(&expected.device_id)
        else {
            return Err(Error::DeviceNotFound(expected.device_id));
        };
        #[cfg(feature = "ble-native")]
        if expected.protocol == BLE_GATT && *stream.protocol != BLE_GATT {
            return stream
                .standard_gatt
                .as_deref_mut()
                .ok_or(Error::DeviceNotFound(expected.device_id));
        }
        if expected.protocol == MODBUS_READ {
            return stream
                .modbus_read
                .as_deref_mut()
                .ok_or(Error::DeviceNotFound(expected.device_id));
        }
        if expected.transport == TransportType::Mqtt {
            return stream
                .mqtt_feed
                .as_mut()
                .map(|feed| &mut feed.stream)
                .ok_or(Error::DeviceNotFound(expected.device_id));
        }
        Ok(stream)
    }

    pub(super) fn checked_stream(
        &mut self,
        expected: StreamBinding,
    ) -> Result<&mut PlainStream, Error> {
        if expected.transport == TransportType::Mqtt
            || self.stream_binding(expected.device_id)? != expected
        {
            return Err(Error::InvalidConfiguration(
                "stale, mismatched, or non-stream binding".into(),
            ));
        }
        match self.connections.get_mut(&expected.device_id) {
            Some(Connection::Hardware { stream, .. }) => Ok(stream),
            _ => Err(Error::DeviceNotFound(expected.device_id)),
        }
    }

    /// Only JSON Lines takes a mapping. Invalid requests leave history, partial
    /// bytes and subscriptions untouched. A successful replacement clears all three
    /// decoder-side buffers; event subscribers must discard older generations.
    pub fn bind_protocol(
        &mut self,
        expected: StreamBinding,
        id: &str,
        version: u16,
        mapping: Option<NumericMapping<'_>>,
    ) -> Result<StreamBinding, Error> {
        self.checked_stream(expected)?;
        let codec = SessionRegistry::open(id, version, mapping)
            .map_err(|e| Error::InvalidConfiguration(e.to_string()))?;
        let protocol = SessionRegistry::DESCRIPTORS
            .iter()
            .find(|p| p.id == id && p.version == version)
            .ok_or_else(|| Error::InvalidConfiguration("unknown protocol".into()))?;
        self.replace_binding(expected, codec, protocol)
    }

    pub(super) fn replace_binding(
        &mut self,
        expected: StreamBinding,
        codec: Session,
        protocol: &'static ProtocolDescriptor,
    ) -> Result<StreamBinding, Error> {
        if self
            .session_key(expected.device_id)
            .is_some_and(|key| self.rtt_reset_admitted_for(key))
        {
            return Err(Error::Operation("RTT reset is closing this session".into()));
        }
        self.require_idle_csv_binding(expected)?;
        if expected.protocol == RAW
            && let Some(modbus) = self.modbus_read_binding(expected.device_id)
        {
            self.require_idle_csv_binding(modbus)?;
        }
        self.checked_stream(expected)?;
        // A monitor has no TX and must never be rebound to a command/stream codec.
        // GATT decoding requires the full characteristic identity.
        if expected.protocol == BLE_GATT || *protocol == BLE_GATT {
            return Err(Error::InvalidConfiguration(
                "Standard GATT is selected when opening a read-only BLE connection".into(),
            ));
        }
        if expected.transport == TransportType::Udp
            && *protocol != RAW
            && !MessageProtocol::supports(protocol.id)
        {
            return Err(Error::InvalidConfiguration(
                "UDP requires a passive datagram protocol".into(),
            ));
        }
        self.require_idle_protocol_operation(expected.device_id)?;
        self.retire_query(expected.device_id);
        let stream = self.checked_stream(expected)?;
        if !is_line(stream.protocol.id) || !is_line(protocol.id) {
            stream.partial = false;
        }
        stream.history.profile = None;
        stream.codec = codec;
        stream.protocol = protocol;
        stream.key = None;
        self.reset_plot(expected.device_id)?;
        if let Some(key) = self.session_key(expected.device_id) {
            self.cancel_modbus_write_for(key);
        }
        self.stream_binding(expected.device_id)
    }

    /// Drain up to 256 FIFO results and the overflow count for this generation.
    pub fn drain_rpc(&mut self, expected: StreamBinding) -> Result<RpcBatch, Error> {
        let stream = self.checked_stream(expected)?;
        if !matches!(stream.codec, Session::Rpc(_)) {
            return Err(Error::InvalidConfiguration("requires RPC binding".into()));
        }
        Ok(stream
            .rpc
            .as_deref_mut()
            .map(std::mem::take)
            .unwrap_or_default())
    }
}

impl PlainStream {
    pub(super) fn protocol_request(&self, payload: Vec<u8>) -> crate::SendRequest {
        #[cfg(feature = "ble-native")]
        if let Some([_, tx]) = self.paths {
            return crate::SendRequest {
                route: tx.into(),
                ..crate::SendRequest::bytes(payload)
            };
        }
        crate::SendRequest::bytes(payload)
    }
}

#[cfg(feature = "ble-native")]
impl AppService {
    pub(super) fn require_live_routes(
        &self,
        binding: StreamBinding,
        key: crate::SessionKey,
    ) -> Result<(), Error> {
        if let Some(paths) = self.protocol_ble_paths(binding) {
            self.validate_ble_routes(key, paths)?;
        }
        Ok(())
    }
    fn validate_ble_routes(
        &self,
        key: crate::SessionKey,
        paths: [crate::ble::Path; 2],
    ) -> Result<(), Error> {
        let channels = self.ble_channels(key);
        if channels
            .iter()
            .filter(|c| c.path == paths[0] && c.notify)
            .count()
            != 1
            || channels
                .iter()
                .filter(|c| c.path == paths[1] && (c.write || c.write_without_response))
                .count()
                != 1
        {
            return Err(Error::InvalidConfiguration(
                "BLE RX/TX unavailable; rebind protocol".into(),
            ));
        }
        Ok(())
    }
    pub fn protocol_ble_paths(&self, expected: StreamBinding) -> Option<[crate::ble::Path; 2]> {
        if self.stream_binding(expected.device_id).ok()? != expected {
            return None;
        }
        match self.connections.get(&expected.device_id)? {
            Connection::Hardware { stream, .. } => stream.paths,
            _ => None,
        }
    }
    /// Validate both routes before replacing any state. The decoder and paths
    /// become visible together in a fresh binding generation.
    pub fn bind_ble_protocol(
        &mut self,
        expected: StreamBinding,
        paths: [crate::ble::Path; 2],
        config: ProtocolConfig,
        mapping: Option<NumericMapping<'_>>,
        yaml: Option<&str>,
    ) -> Result<StreamBinding, Error> {
        let prior = self
            .protocol_ble_paths(expected)
            .ok_or(Error::Disconnected(expected.device_id))?;
        let key = self
            .session_key(expected.device_id)
            .ok_or(Error::Disconnected(expected.device_id))?;
        self.validate_ble_routes(key, paths)?;
        let next = if let Some(yaml) = yaml {
            let profile =
                janus_protocols::profile::parse(yaml).map_err(Error::InvalidConfiguration)?;
            if config.id != profile.protocol
                || config.version != 1
                || mapping.is_some()
                || config.line.is_some()
            {
                return Err(Error::InvalidConfiguration("Profile mismatch".into()));
            }
            self.bind_profile(expected, yaml)?
        } else if mapping.is_some() {
            if config.id != "json-lines" || config.line.is_some() {
                return Err(Error::InvalidConfiguration("Unexpected mapping".into()));
            }
            self.bind_protocol(expected, &config.id, config.version, mapping)?
        } else {
            self.bind_protocol_config(expected, config)?
        };
        let stream = self.checked_stream(next)?;
        if prior[0] != paths[0] {
            stream.partial =
                is_line(stream.protocol.id) && stream.ble_lines.partial.contains(&paths[0]);
            stream.skip_tail = stream.partial;
        }
        stream.paths = Some(paths);
        Ok(next)
    }
}
