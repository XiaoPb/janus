use super::*;
use crate::{
    ProtocolCsvStatus,
    protocol_csv::{Monitor, Sink},
};
use janus_protocols::profile::{self, Profile};
use std::path::Path;

impl AppService {
    fn csv_source_id(&self, binding: StreamBinding) -> String {
        use crate::automation_plans::DeviceIdentity;
        use crate::protocol_csv::naming::{
            ble_recording_id, compact_recording_id, endpoint_recording_id,
        };
        let runtime = match self.connections.get(&binding.device_id) {
            Some(Connection::Hardware { stream, .. }) => stream.csv_connection_id.clone(),
            _ => None,
        };
        let identity = self
            .session_key(binding.device_id)
            .and_then(|key| self.live_device_identity(key));
        let value = runtime.or_else(|| match identity {
            Some(DeviceIdentity::Uart { port }) => compact_recording_id(port),
            Some(DeviceIdentity::Ble { peer }) => ble_recording_id(peer),
            Some(DeviceIdentity::Tcp { endpoint } | DeviceIdentity::Mqtt { endpoint, .. }) => {
                endpoint_recording_id(endpoint)
            }
            None => None,
        });
        let value = match (binding.transport, value) {
            (crate::TransportType::Tcp, Some(v)) => compact_recording_id(&format!("TCP-{v}")),
            (crate::TransportType::Udp, Some(v)) => compact_recording_id(&format!("UDP-{v}")),
            (crate::TransportType::Mqtt, Some(v)) => compact_recording_id(&format!("MQTT-{v}")),
            (_, v) => v,
        }
        .unwrap_or_else(|| format!("D{}", binding.device_id));
        if binding.transport == crate::TransportType::Mqtt {
            if let Ok(topic) = self.protocol_route(binding) {
                return compact_recording_id(&format!("{value}-topic-{topic}")).unwrap_or(value);
            }
        }
        value
    }

    pub fn bind_profile(
        &mut self,
        expected: StreamBinding,
        yaml: &str,
    ) -> Result<StreamBinding, Error> {
        self.checked_stream(expected)?;
        let profile = profile::parse(yaml).map_err(Error::InvalidConfiguration)?;
        let next = self.bind_protocol(expected, profile.protocol, 1, None)?;
        self.checked_stream(next)?.history.profile = Some(Arc::new(profile));
        Ok(next)
    }
    pub fn bound_profile(&self, binding: StreamBinding) -> Result<Arc<Profile>, Error> {
        let history = self.protocol_history(binding)?;
        if let Some(p) = &history.profile {
            return Ok(p.clone());
        }
        type Cache = std::sync::OnceLock<Result<Arc<Profile>, String>>;
        static U: Cache = Cache::new();
        static RPC: Cache = Cache::new();
        let cache = match binding.protocol.id {
            "gh-uprotocol" => &U,
            "gh-rpc" => &RPC,
            _ => return Err(Error::InvalidConfiguration("no profile for stream".into())),
        };
        cache
            .get_or_init(|| profile::builtin(binding.protocol.id).map(Arc::new))
            .clone()
            .map_err(Error::InvalidConfiguration)
    }
    /// Map semantic function IDs for this open binding. This only validates
    /// and encodes a draft; it neither builds a ticket nor sends a request.
    pub fn protocol_function_mask(&self, binding: StreamBinding, ids: &[u8]) -> Result<u32, Error> {
        if self.stream_binding(binding.device_id)? != binding
            || !self
                .session_key(binding.device_id)
                .and_then(|key| self.live_session(key))
                .is_some_and(|s| s.state == crate::TransportState::Open)
        {
            return Err(Error::Disconnected(binding.device_id));
        }
        crate::function_mask::encode(binding.protocol.id, ids).map_err(Error::InvalidConfiguration)
    }

    pub fn start_protocol_csv(
        &mut self,
        binding: StreamBinding,
        root: &Path,
        functions: &[u8],
    ) -> Result<(), Error> {
        self.start_named_protocol_csv(binding, root, functions, "")
    }

    /// Supply the device name, not a decorated tab title or transport address.
    pub fn start_named_protocol_csv(
        &mut self,
        binding: StreamBinding,
        root: &Path,
        functions: &[u8],
        display_name: &str,
    ) -> Result<(), Error> {
        if let Some(key) = self.session_key(binding.device_id) {
            self.reject_lua_typed(key)?;
            // The live transaction reservation outlives the bounded report history.
            // Unknown recovery must remain quarantined even after report eviction.
            if self.factory_jobs.owns(key)
                || self
                    .protocol_history(binding)?
                    .transactions
                    .factory_reserved
            {
                return Err(Error::Operation("factory session reserved".into()));
            }
            if self.rtt_reset_admitted_for(key) {
                return Err(Error::Operation("RTT reset is closing this session".into()));
            }
        }
        self.require_idle_csv_binding(binding)?;
        let profile = self.bound_profile(binding)?;
        if !self
            .session_key(binding.device_id)
            .and_then(|k| self.live_session(k))
            .is_some_and(|s| s.state == crate::TransportState::Open)
        {
            return Err(Error::Disconnected(binding.device_id));
        }
        let source_id = self.csv_source_id(binding);
        let (sink, monitor) = Sink::start_with_session(
            root,
            binding,
            self.session_key(binding.device_id),
            profile,
            functions,
            display_name,
            Some(&source_id),
        )
        .map_err(|e| Error::Operation(format!("CSV start failed: {:?}", e.kind())))?;
        self.checked_stream(binding)?.history.csv = Some(sink);
        self.csv_monitors
            .retain(|_, m| !m.finished() || self.connections.contains_key(&m.binding.device_id));
        self.csv_monitors.insert(csv_key(binding), monitor);
        Ok(())
    }
    /// The same bounded writer and publication path as device-protocol CSV.
    /// Start is explicit and never replays rows already in the stream history.
    pub fn start_simple_protocol_csv(
        &mut self,
        binding: StreamBinding,
        root: &Path,
        display_name: &str,
    ) -> Result<(), Error> {
        if let Some(key) = self.session_key(binding.device_id) {
            self.reject_lua_typed(key)?;
            if self.rtt_reset_admitted_for(key) {
                return Err(Error::Operation("RTT reset is closing this session".into()));
            }
        }
        self.require_idle_csv_binding(binding)?;
        if !self
            .session_key(binding.device_id)
            .and_then(|k| self.live_session(k))
            .is_some_and(|s| s.state == crate::TransportState::Open)
        {
            return Err(Error::Disconnected(binding.device_id));
        }
        let stream = self.passive_protocol_stream_mut(binding)?;
        // The binding already skips its previous partial line when needed.
        let partial = match &stream.codec {
            Session::Structured(codec) => match codec.as_ref() {
                janus_protocols::session::StructuredDecoder::Wave(wave) => wave.partial(),
                _ => stream.partial && !stream.skip_tail,
            },
            _ => stream.partial && !stream.skip_tail,
        };
        let source_id = self.csv_source_id(binding);
        let (sink, monitor) = Sink::start_simple(
            root,
            binding,
            self.session_key(binding.device_id),
            display_name,
            Some(&source_id),
            partial,
        )
        .map_err(|e| Error::Operation(format!("CSV start failed: {:?}", e.kind())))?;
        self.passive_protocol_stream_mut(binding)?.history.csv = Some(sink);
        self.csv_monitors
            .retain(|_, m| !m.finished() || self.connections.contains_key(&m.binding.device_id));
        self.csv_monitors.insert(csv_key(binding), monitor);
        Ok(())
    }

    pub fn stop_protocol_csv(&mut self, binding: StreamBinding) -> Result<(), Error> {
        let stream = self.passive_protocol_stream_mut(binding)?;
        if let Some(mut sink) = stream.history.csv.take() {
            sink.stop(None)
        }
        Ok(())
    }
    pub fn protocol_csv_status(&self, binding: StreamBinding) -> Option<ProtocolCsvStatus> {
        self.csv_monitors
            .get(&csv_key(binding))
            .filter(|m| m.binding == binding)
            .map(Monitor::status)
    }
    pub(in crate::app_service) fn require_idle_csv_binding(
        &self,
        binding: StreamBinding,
    ) -> Result<(), Error> {
        if self
            .csv_monitors
            .get(&csv_key(binding))
            .is_some_and(|m| !m.finished())
        {
            return Err(Error::Operation(
                "Stop CSV recording and wait for final sync".into(),
            ));
        }
        Ok(())
    }
    pub(in crate::app_service) fn require_idle_csv(&self, id: DeviceId) -> Result<(), Error> {
        if self
            .csv_monitors
            .iter()
            .any(|((device, _), m)| *device == id && !m.finished())
        {
            return Err(Error::Operation(
                "Stop CSV recording and wait for final sync".into(),
            ));
        }
        Ok(())
    }
    pub(in crate::app_service) fn drain_csv(&mut self) {
        for connection in self.connections.values_mut() {
            if let Connection::Hardware { stream, .. } = connection {
                stream.history.csv.take();
                #[cfg(feature = "ble-native")]
                if let Some(gatt) = stream.standard_gatt.as_mut() {
                    gatt.history.csv.take();
                }
                if let Some(modbus) = stream.modbus_read.as_mut() {
                    modbus.history.csv.take();
                }
                if let Some(mqtt) = stream.mqtt_feed.as_mut() {
                    mqtt.stream.history.csv.take();
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && self.csv_monitors.values().any(|m| !m.finished()) {
            thread::sleep(Duration::from_millis(5))
        }
    }
}

fn csv_key(binding: StreamBinding) -> (DeviceId, &'static str) {
    let branch = match binding.protocol.id {
        "ble-gatt" => "ble-gatt",
        "modbus-read" => "modbus-read",
        _ => "primary",
    };
    (binding.device_id, branch)
}
