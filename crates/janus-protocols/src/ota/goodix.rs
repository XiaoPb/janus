//! Adapted from combridge-rust 1e49bcb ota/protocol/goodix/{firmware/image,
//! frame/basic,driver/normal}; portions derived from gr5xxx_dfu (MIT OR Apache-2.0).
//! Normal internal-flash data path only. No Fast, erase-only command or reset.
use super::{OtaError, Session};
use OtaError::{Integrity, InvalidImage, Protocol};
pub(super) const START: u16 = 0x23;
pub(super) const FLASH: u16 = 0x24;
pub(super) const END: u16 = 0x25;
const MAGIC: [u8; 2] = [0x44, 0x47];
pub(super) struct Header {
    pub version: u16,
    address: u32,
    pub(super) kind: u8,
    pub(super) info: [u8; 40],
}

pub(super) fn parse(data: &[u8]) -> Result<Header, OtaError> {
    let trailer = |offset: usize| {
        data.len()
            .checked_sub(offset)
            .filter(|&i| data[i..].starts_with(&MAGIC))
    };
    let (index, kind) = match (trailer(48), trailer(904)) {
        (Some(_), Some(_)) => return Err(OtaError::Ambiguous),
        (Some(i), None) => (i, 0),
        (None, Some(i)) if i >= 40 => (
            i,
            if data[i + 120..].starts_with(b"SIGN") {
                0x10
            } else {
                0x20
            },
        ),
        _ => return Err(InvalidImage),
    };
    let info: [u8; 40] = data[index..index + 40]
        .try_into()
        .map_err(|_| InvalidImage)?;
    let version = u16::from_le_bytes([info[2], info[3]]);
    let word = |i| u32::from_le_bytes([info[i], info[i + 1], info[i + 2], info[i + 3]]);
    let size = word(4) as usize;
    let address = word(12);
    // The boot metadata may describe an unpadded image or the original
    // image before signature data was appended. Transfer the entire file.
    if size == 0
        || index == 0
        || size > data.len()
        || address.checked_add(data.len() as u32).is_none()
    {
        return Err(InvalidImage);
    }
    Ok(Header {
        version,
        address,
        kind,
        info,
    })
}
pub(super) fn sum(data: &[u8]) -> u32 {
    data.iter().fold(0u32, |a, &b| a.wrapping_add(u32::from(b)))
}
pub(super) fn frame(op: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend(MAGIC);
    out.extend(op.to_le_bytes());
    out.extend((body.len() as u16).to_le_bytes());
    out.extend(body);
    out.extend((sum(&out[2..]) as u16).to_le_bytes());
    out
}
pub(super) fn decode(packet: &[u8]) -> Result<(u16, &[u8]), OtaError> {
    if packet.len() < 8 || !packet.starts_with(&MAGIC) {
        return Err(Protocol);
    }
    let word = |i| u16::from_le_bytes([packet[i], packet[i + 1]]);
    let end = packet.len() - 2;
    if usize::from(word(4)) + 6 != end {
        return Err(Protocol);
    }
    if sum(&packet[2..end]) as u16 != word(end) {
        return Err(Integrity);
    }
    Ok((word(2), &packet[6..end]))
}
fn request(session: &mut Session<'_>, op: u16, body: &[u8]) -> Result<(), OtaError> {
    let ack = session.request(&frame(op, body))?;
    let (reply, status) = decode(&ack)?;
    if reply != op || status.first() != Some(&1) {
        return Err(Protocol);
    }
    Ok(())
}
/// Simulator only: uses the image address. Physical DFU requires deriving a
/// separate safe bank from device BootInfo and checking overlap first.
pub(super) fn send(session: &mut Session<'_>, h: &Header, data: &[u8]) -> Result<(), OtaError> {
    let mut body = vec![h.kind];
    body.extend(h.info);
    request(session, START, &body)?;
    let mut offset = 0;
    for chunk in data.chunks(1024) {
        body.clear();
        body.push(1);
        body.extend((h.address + offset as u32).to_le_bytes());
        body.extend((chunk.len() as u16).to_le_bytes());
        body.extend(chunk);
        request(session, FLASH, &body)?;
        offset += chunk.len();
        if offset < data.len() {
            session.acknowledged(offset)?;
        }
    }
    body.clear();
    body.push(0);
    body.extend(sum(data).to_le_bytes());
    request(session, END, &body)?;
    session.acknowledged(offset)
}
