//! Binary RPC framing adapted from ComBridge protocol_rust/rpc (frame.rs, types.rs).
//! One decoder per ordered byte stream and binding generation. Parameters are
//! opaque: this layer neither dispatches commands nor authenticates frames.
//! Do not reinterpret binary frames as text samples in the text registry.

const HEADER: [u8; 2] = [0xaa, 0x11];
const ARRAY: u8 = 4;
const INVOKE: u8 = 64;
const FIN: u8 = 128;
const MAX_KEY: usize = 31;
/// Legacy builder's transmit budget, including header, length and checksum.
/// Its receiver accepts the full u8 body length (259 bytes on the wire).
pub const MAX_TX_BYTES: usize = 240;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    BadChecksum,
    InvalidLayout,
    InvalidKey,
    TooLong,
    Truncated,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcFrame {
    /// Preserve pack type, width and array representation on decode/re-encode.
    pub type_key: u8,
    pub key: Vec<u8>,
    /// The legacy secure bit only indicates the presence of this byte.
    pub invoke: Option<u8>,
    /// Absent for a final frame.
    pub index: Option<u8>,
    pub params: Vec<u8>,
}

const _: () = assert!(legacy_rpc::GHRPC_FRAME_SIZE == MAX_TX_BYTES);
#[cfg(not(feature = "gh-rpc-pre-vendor"))]
use legacy_rpc::frame::calculate_crc as checksum;

#[cfg(feature = "gh-rpc-pre-vendor")]
fn checksum(body: &[u8]) -> u8 {
    body.iter().copied().fold(0, u8::wrapping_add)
}

impl RpcFrame {
    /// Legacy FrameBuilder defaults: Signed (2), width 3.
    pub fn command(
        key: &[u8],
        invoke: Option<u8>,
        index: Option<u8>,
        params: &[u8],
    ) -> Result<Self, FrameError> {
        if !(1..=MAX_KEY).contains(&key.len()) {
            return Err(FrameError::InvalidKey);
        }
        if params.len() > MAX_TX_BYTES {
            return Err(FrameError::TooLong);
        }
        let mut type_key = 2 | (3 << 3);
        if key.len() > 1 {
            type_key |= ARRAY;
        }
        if invoke.is_some() {
            type_key |= INVOKE;
        }
        if index.is_none() {
            type_key |= FIN;
        }
        let frame = Self {
            type_key,
            key: key.into(),
            invoke,
            index,
            params: params.into(),
        };
        frame.validate_tx()?;
        Ok(frame)
    }

    fn validate_tx(&self) -> Result<(), FrameError> {
        let array = self.type_key & ARRAY != 0;
        if !(1..=MAX_KEY).contains(&self.key.len()) || (!array && self.key.len() != 1) {
            return Err(FrameError::InvalidKey);
        }
        if (self.type_key & INVOKE != 0) != self.invoke.is_some()
            || (self.type_key & FIN == 0) != self.index.is_some()
        {
            return Err(FrameError::InvalidLayout);
        }
        let overhead = 5
            + usize::from(array)
            + self.key.len()
            + usize::from(self.invoke.is_some())
            + usize::from(self.index.is_some());
        if self.params.len() > MAX_TX_BYTES - overhead {
            return Err(FrameError::TooLong);
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, FrameError> {
        self.validate_tx()?;
        // FrameBuilder takes a string and always emits a signed, width-3
        // canonical key. Keep the lossless path for every other representation.
        #[cfg(not(feature = "gh-rpc-pre-vendor"))]
        if self.type_key & !(INVOKE | FIN | ARRAY) == 0x1a
            && (self.type_key & ARRAY != 0) == (self.key.len() > 1)
            && let Ok(key) = std::str::from_utf8(&self.key)
        {
            return Ok(legacy_rpc::frame::FrameBuilder::new().build_frame(
                key,
                &self.params,
                self.invoke.is_some(),
                self.index.is_none(),
                self.invoke.unwrap_or_default(),
                self.index.unwrap_or_default(),
            ));
        }
        let mut bytes = HEADER.to_vec();
        bytes.extend([0, self.type_key]);
        if self.type_key & ARRAY != 0 {
            bytes.push(self.key.len() as u8);
        }
        bytes.extend_from_slice(&self.key);
        bytes.extend(self.invoke);
        bytes.extend(self.index);
        bytes.extend_from_slice(&self.params);
        bytes[2] = (bytes.len() - 3) as u8;
        bytes.push(checksum(&bytes[3..]));
        Ok(bytes)
    }

    fn parse(body: &[u8]) -> Result<Self, FrameError> {
        let mut bytes = body.iter().copied();
        let type_key = bytes.next().ok_or(FrameError::InvalidLayout)?;
        let len = if type_key & ARRAY != 0 {
            usize::from(bytes.next().ok_or(FrameError::InvalidLayout)?)
        } else {
            1
        };
        if !(1..=MAX_KEY).contains(&len) {
            return Err(FrameError::InvalidKey);
        }
        if bytes.len() < len {
            return Err(FrameError::InvalidLayout);
        }
        let key = bytes.by_ref().take(len).collect();
        let mut optional = |present: bool| {
            present
                .then(|| bytes.next().ok_or(FrameError::InvalidLayout))
                .transpose()
        };
        let invoke = optional(type_key & INVOKE != 0)?;
        let index = optional(type_key & FIN == 0)?;
        Ok(Self {
            type_key,
            key,
            invoke,
            index,
            params: bytes.collect(),
        })
    }
}

#[derive(Default)]
pub struct RpcDecoder {
    pending: Vec<u8>,
}

impl RpcDecoder {
    /// Noise is skipped. A plausible incomplete frame cannot be abandoned
    /// before its checksum arrives: payload may itself contain a valid frame.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<Result<RpcFrame, FrameError>> {
        let mut events = Vec::new();
        let buf = &mut self.pending;
        for &byte in chunk {
            if buf.is_empty() && byte != HEADER[0] {
                continue;
            }
            buf.push(byte);
            while buf.len() >= 2 {
                if !buf.starts_with(&HEADER) {
                    let skip = buf
                        .iter()
                        .position(|&b| b == HEADER[0])
                        .unwrap_or(buf.len())
                        .max(1);
                    buf.drain(..skip);
                    continue;
                }
                let Some(&length) = buf.get(2) else { break };
                let end = 3 + usize::from(length);
                if buf.len() <= end {
                    break;
                }
                let body = &buf[3..end];
                let result = if checksum(body) == buf[end] {
                    RpcFrame::parse(body)
                } else {
                    Err(FrameError::BadChecksum)
                };
                let consumed = if result.is_ok() { end + 1 } else { 1 };
                events.push(result);
                buf.drain(..consumed);
            }
            if buf.len() == 1 && buf[0] != HEADER[0] {
                buf.clear();
            }
        }
        events
    }

    /// Call on disconnect, loss, rebinding or EOF. Never splice across gaps.
    pub fn finish(&mut self) -> Result<(), FrameError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.pending.clear();
        Err(FrameError::Truncated)
    }
}
