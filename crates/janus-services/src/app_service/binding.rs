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
            "ble" => TransportType::BleNative,
            _ => return Err(Error::InvalidConfiguration("unsupported stream".into())),
        };
        Ok(StreamBinding {
            device_id,
            transport,
            protocol: *stream.protocol,
            generation: generation.load(Ordering::Acquire),
        })
    }

    pub(super) fn checked_stream(
        &mut self,
        expected: StreamBinding,
    ) -> Result<&mut PlainStream, Error> {
        if self.stream_binding(expected.device_id)? != expected {
            return Err(Error::InvalidConfiguration(
                "stale or mismatched binding".into(),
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
        self.require_idle_csv(expected.device_id)?;
        self.checked_stream(expected)?;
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
