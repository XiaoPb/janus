//! The stream scanner owns bounds and recovery. Only pass exact, complete
//! candidate frames here: never hand notifications to the vendor FrameDecoder.
use crate::CodecError;
#[cfg(not(feature = "gh3220-pre-vendor"))]
use gh_uprotocol::{Frame, cmd::Request};

// A vendor upgrade must not silently relax either limit, even when
// compiling the rollback path. The two wire contracts must stay comparable.
const _: () = assert!(gh_uprotocol::MAX_PAYLOAD == 233 && gh_uprotocol::frame::MAX_LEN == 238);

pub(super) fn decode_complete(bytes: &[u8]) -> Option<(u8, Vec<u8>)> {
    #[cfg(not(feature = "gh3220-pre-vendor"))]
    {
        Frame::decode(bytes)
            .ok()
            .map(|frame| (frame.cmd, frame.payload))
    }
    #[cfg(feature = "gh3220-pre-vendor")]
    {
        // The scanner already checked AA 11, length, and the exact frame boundary.
        let (check, body) = bytes.split_last()?;
        (crc(body) == *check).then(|| (body[2], body[4..].to_vec()))
    }
}

pub fn encode_command(command: u8, payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    // Vendor Frame::encode permits 238; do not widen the runtime TX limit.
    if payload.len() > 233 {
        return Err(CodecError::FrameTooLong);
    }
    #[cfg(not(feature = "gh3220-pre-vendor"))]
    {
        Frame::new(command, payload.to_vec())
            .encode()
            .map_err(|_| CodecError::InvalidFrame)
    }
    #[cfg(feature = "gh3220-pre-vendor")]
    {
        let mut bytes = vec![0xaa, 0x11, command, payload.len() as u8];
        bytes.extend_from_slice(payload);
        bytes.push(crc(&bytes));
        Ok(bytes)
    }
}

/// Only called after the capability/argument check, or for the fixed FW query.
pub(crate) fn encode_query(op: u8, kind: Option<u8>) -> Result<Vec<u8>, CodecError> {
    #[cfg(not(feature = "gh3220-pre-vendor"))]
    {
        let request = match (op, kind) {
            (0x19, Some(k)) => Request::get_version(k),
            (0xa0, None) => Request::get_max_len(),
            (0x25, None) => Request::get_opened_func(),
            (0xa2, Some(k)) => Request::debug_status(k),
            _ => return Err(CodecError::InvalidField),
        };
        if request.cmd != op || request.payload.as_slice() != [kind.unwrap_or(0)] {
            return Err(CodecError::InvalidFrame);
        }
        request
            .frame()
            .encode()
            .map_err(|_| CodecError::InvalidFrame)
    }
    #[cfg(feature = "gh3220-pre-vendor")]
    match (op, kind) {
        (0x19 | 0xa2, Some(k)) => encode_command(op, &[k]),
        (0xa0 | 0x25, None) => encode_command(op, &[0]),
        _ => Err(CodecError::InvalidField),
    }
}

#[cfg(any(test, feature = "gh3220-pre-vendor"))]
pub(super) fn crc(bytes: &[u8]) -> u8 {
    let mut c = 0xffu8;
    for byte in bytes {
        c ^= *byte;
        for _ in 0..8 {
            c = (c << 1) ^ if c & 0x80 == 0 { 0 } else { 7 };
        }
    }
    c
}
