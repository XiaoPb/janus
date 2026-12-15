use super::*;
use janus_protocols::{
    rpc::RpcFrame,
    session::{Command, preview_command},
};

#[derive(Clone, Debug)]
pub enum ProtocolCommand {
    Line(String),
    Version,
    Rpc { key: String, params: Vec<u8> },
}

/// Immutable wire bytes. Copies share a single-use ticket tied to one stream.
#[derive(Clone, Debug)]
pub struct CommandPreview {
    binding: StreamBinding,
    session: crate::SessionKey,
    bytes: Vec<u8>,
    issued: Instant,
    consumed: Arc<AtomicBool>,
    owner: Arc<AtomicU64>,
}
impl CommandPreview {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn binding(&self) -> StreamBinding {
        self.binding
    }
}

impl AppService {
    pub fn preview_command(
        &self,
        expected: StreamBinding,
        command: ProtocolCommand,
    ) -> Result<CommandPreview, Error> {
        let id = expected.device_id;
        if self.stream_binding(id)? != expected {
            return Err(Error::InvalidConfiguration("stale binding".into()));
        }
        let session = self.session_key(id).ok_or(Error::Disconnected(id))?;
        let frame;
        let input = match &command {
            ProtocolCommand::Version => Command::VersionQuery,
            ProtocolCommand::Line(s) => Command::Line(s),
            ProtocolCommand::Rpc { key, params } => {
                if key.trim().is_empty() || key.chars().any(char::is_control) {
                    return Err(Error::InvalidConfiguration("invalid RPC key".into()));
                }
                frame = RpcFrame::command(key.as_bytes(), None, None, params)
                    .map_err(|_| Error::InvalidConfiguration("invalid RPC command".into()))?;
                Command::Rpc(&frame)
            }
        };
        let bytes = preview_command(expected.protocol.id, expected.protocol.version, input)
            .map_err(|e| Error::InvalidConfiguration(e.to_string()))?;
        Ok(CommandPreview {
            binding: expected,
            session,
            bytes,
            issued: Instant::now(),
            consumed: Arc::default(),
            owner: self.connections[&id].generation(),
        })
    }

    /// Explicit submit only. Success means enqueued, never an acknowledgement.
    /// Observe the transport event using send_command_request for its request ID.
    pub fn send_command(&mut self, preview: CommandPreview) -> Result<(), Error> {
        self.send_command_request(preview).map(drop)
    }
    pub fn send_command_request(
        &mut self,
        preview: CommandPreview,
    ) -> Result<crate::RequestId, Error> {
        let id = preview.binding.device_id;
        if self.session_key(id) != Some(preview.session)
            || !self
                .connections
                .get(&id)
                .is_some_and(|c| Arc::ptr_eq(&c.generation(), &preview.owner))
        {
            return Err(Error::Disconnected(id));
        }
        #[cfg(feature = "ble-native")]
        self.require_live_routes(preview.binding, preview.session)?;
        let stream = self.checked_stream(preview.binding)?;
        if stream.history.profile.is_some() || stream.history.transactions.busy() {
            return Err(Error::InvalidConfiguration(
                "use typed commands for the applied declaration".into(),
            ));
        }
        if preview.issued.elapsed() > Duration::from_secs(30)
            || preview.issued < stream.boundary
            || preview.consumed.swap(true, Ordering::AcqRel)
        {
            return Err(Error::InvalidConfiguration(
                "expired command preview".into(),
            ));
        }
        if stream
            .history
            .last_command
            .is_some_and(|t| t.elapsed() < Duration::from_millis(100))
        {
            return Err(Error::Operation("protocol command rate limit".into()));
        }
        stream.history.last_command = Some(Instant::now());
        let request = stream.protocol_request(preview.bytes);
        self.send_request(preview.session, request)
    }
}
