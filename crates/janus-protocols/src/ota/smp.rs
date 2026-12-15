//! SMP v1 image upload (group 1, command 1); no test/confirm/reset commands.
use super::{OtaError, Session};
use OtaError::{Integrity, InvalidImage, Protocol};
use mcumgr_toolkit::commands::image::ImageUpload;
use sha2::{Digest, Sha256};

/// For legacy structural inspection only, unsigned images may end at the
/// payload. Neither that case nor a matching TLV digest proves authenticity.
pub(super) fn parse(bytes: &[u8]) -> Result<String, OtaError> {
    if bytes.len() < 32 || !bytes.starts_with(&[0x3d, 0xb8, 0xf3, 0x96]) {
        return Err(InvalidImage);
    }
    let half = |i| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let word = |i| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let head = usize::from(half(8));
    let protected = usize::from(half(10));
    let size = word(12) as usize;
    let end = head.checked_add(size).ok_or(InvalidImage)?;
    if head < 32 || size == 0 || end > bytes.len() {
        return Err(InvalidImage);
    }
    let hash_end = end + protected;
    if hash_end > bytes.len()
        || (protected != 0
            && (protected < 4 || half(end) != 0x6908 || usize::from(half(end + 2)) != protected))
    {
        return Err(InvalidImage);
    }
    if protected > 0 {
        let mut i = end + 4;
        while i < hash_end {
            if i + 4 > hash_end {
                return Err(InvalidImage);
            }
            i += 4 + usize::from(half(i + 2));
            if i > hash_end {
                return Err(InvalidImage);
            }
        }
        if hash_end == bytes.len() {
            return Err(Integrity);
        }
    }
    if hash_end < bytes.len() {
        if hash_end + 4 > bytes.len() || half(hash_end) != 0x6907 {
            return Err(InvalidImage);
        }
        let limit = hash_end + usize::from(half(hash_end + 2));
        let mut i = hash_end + 4;
        if limit > bytes.len() || limit <= i {
            return Err(InvalidImage);
        }
        let mut seen = false;
        while i < limit {
            if i + 4 > limit {
                return Err(InvalidImage);
            }
            let tag = half(i);
            let len = usize::from(half(i + 2));
            i += 4;
            if i + len > limit {
                return Err(if tag == 0x10 { Integrity } else { InvalidImage });
            }
            if tag == 0x10 {
                if seen || len != 32 || Sha256::digest(&bytes[..hash_end])[..] != bytes[i..i + len]
                {
                    return Err(Integrity);
                }
                seen = true;
            }
            i += len;
        }
        if !seen {
            return Err(Integrity);
        }
        if bytes[limit..].iter().any(|&byte| byte != 0xff) {
            return Err(InvalidImage);
        }
    }
    let base = format!("{}.{}.{}", bytes[20], bytes[21], half(22));
    let build = word(24);
    Ok(if build == 0 {
        base
    } else {
        format!("{base}+{build}")
    })
}
pub(super) fn frame(op: u8, seq: u8, body: &impl serde::Serialize) -> Result<Vec<u8>, OtaError> {
    let mut packet = vec![op, 0, 0, 0, 0, 1, seq, 1];
    ciborium::into_writer(body, &mut packet).map_err(|_| Protocol)?;
    let len = u16::try_from(packet.len() - 8).map_err(|_| Protocol)?;
    packet[2..4].copy_from_slice(&len.to_be_bytes());
    Ok(packet)
}
pub(super) fn decode<T: serde::de::DeserializeOwned>(
    packet: &[u8],
    op: u8,
    seq: u8,
) -> Result<T, OtaError> {
    if packet.len() < 8
        || packet.len() > 512
        || packet[..2] != [op, 0]
        || packet[4..8] != [0, 1, seq, 1]
        || usize::from(u16::from_be_bytes([packet[2], packet[3]])) != packet.len() - 8
    {
        return Err(Protocol);
    }
    let mut body = &packet[8..];
    let result = ciborium::from_reader(&mut body).map_err(|_| Protocol)?;
    if !body.is_empty() {
        return Err(Protocol);
    }
    Ok(result)
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack {
    off: u64,
    r#match: Option<bool>,
    rc: Option<i32>,
}
pub(super) fn send(
    session: &mut Session<'_>,
    data: &[u8],
    digest: &[u8; 32],
) -> Result<(), OtaError> {
    let mut off = 0;
    for (n, chunk) in data.chunks(384).enumerate() {
        let seq = n as u8;
        let request = frame(
            2,
            seq,
            &ImageUpload {
                image: None,
                len: (off == 0).then_some(data.len() as u64),
                off: off as u64,
                sha: (off == 0).then_some(digest),
                data: chunk,
                upgrade: None,
            },
        )?;
        let response = session.request(&request)?;
        let ack: Ack = decode(&response, 3, seq)?;
        if ack.rc.unwrap_or(0) != 0 {
            return Err(Protocol);
        }

        off += chunk.len();
        if ack.off != off as u64 {
            return Err(Protocol);
        }
        if ack.r#match == Some(false) {
            return Err(Integrity);
        }
        session.acknowledged(off)?;
    }
    Ok(())
}
