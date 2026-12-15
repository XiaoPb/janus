//! Independent receiving state: accepts serialized requests, not source bytes.
use super::{Duration, Exchange, Image, MAX_IMAGE, OtaError, Protocol, goodix, smp};
use OtaError::{Integrity, Protocol as Invalid};
use sha2::{Digest, Sha256};
#[derive(serde::Deserialize)]
struct Upload {
    len: Option<usize>,
    off: usize,
    sha: Option<ciborium::value::Value>,
    data: ciborium::value::Value,
}
#[derive(serde::Serialize)]
struct Reply {
    off: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    r#match: Option<bool>,
}

pub(super) struct Peer {
    protocol: Protocol,
    data: Vec<u8>,
    seq: u8,
    length: usize,
    digest: [u8; 32],
    start: Option<(u32, [u8; 40], u8)>,
    done: bool,
}
impl Peer {
    pub fn new(protocol: Protocol) -> Self {
        Self {
            protocol,
            data: Vec::new(),
            seq: 0,
            length: 0,
            digest: [0; 32],
            start: None,
            done: false,
        }
    }
    pub fn verify(&self, image: &Image) -> Result<(), OtaError> {
        if !self.done || self.data != image.data {
            return Err(Integrity);
        }
        Ok(())
    }
    fn smp(&mut self, packet: &[u8]) -> Result<Vec<u8>, OtaError> {
        let req: Upload = smp::decode(packet, 2, self.seq)?;
        if req.off != self.data.len() {
            return Err(Invalid);
        }
        if req.off == 0 {
            self.length = req
                .len
                .filter(|len| (1..=MAX_IMAGE).contains(len))
                .ok_or(Invalid)?;
            self.digest = req
                .sha
                .and_then(|v| v.into_bytes().ok())
                .and_then(|v| v.try_into().ok())
                .ok_or(Invalid)?;
        } else if req.sha.is_some() || req.len.is_some() {
            return Err(Invalid);
        }
        let bytes = req.data.into_bytes().map_err(|_| Invalid)?;
        if bytes.is_empty() || req.off + bytes.len() > self.length {
            return Err(Invalid);
        }
        self.data.extend(bytes);
        self.done = self.data.len() == self.length;
        let matched = self
            .done
            .then(|| Sha256::digest(&self.data)[..] == self.digest);
        let response = smp::frame(
            3,
            self.seq,
            &Reply {
                off: self.data.len(),
                r#match: matched,
            },
        )?;
        self.seq = self.seq.wrapping_add(1);
        Ok(response)
    }
    fn goodix(&mut self, packet: &[u8]) -> Result<Vec<u8>, OtaError> {
        let (op, body) = goodix::decode(packet)?;
        let word = |i| u32::from_le_bytes([body[i], body[i + 1], body[i + 2], body[i + 3]]);
        match op {
            goodix::START
                if body.len() == 41 && self.start.is_none() && matches!(body[0], 0 | 16 | 32) =>
            {
                self.start = Some((
                    word(13),
                    body[1..].try_into().map_err(|_| Invalid)?,
                    body[0],
                ));
            }
            goodix::FLASH if (8..=1031).contains(&body.len()) && body[0] == 1 => {
                let (address, _, _) = self.start.ok_or(Invalid)?;
                if address.checked_add(self.data.len() as u32) != Some(word(1))
                    || usize::from(u16::from_le_bytes([body[5], body[6]])) != body.len() - 7
                    || self.data.len() + body.len() - 7 > MAX_IMAGE
                {
                    return Err(Invalid);
                }
                self.data.extend(&body[7..]);
            }
            goodix::END if body.len() == 5 && body[0] == 0 => {
                let (_, info, kind) = self.start.ok_or(Invalid)?;
                let header = goodix::parse(&self.data)?;
                if info != header.info || kind != header.kind || word(1) != goodix::sum(&self.data)
                {
                    return Err(Integrity);
                }
                self.done = true;
            }
            _ => return Err(Invalid),
        }
        Ok(goodix::frame(op, &[1]))
    }
}
impl Exchange for Peer {
    fn exchange(&mut self, packet: &[u8], timeout: Duration) -> Result<Vec<u8>, OtaError> {
        if self.done || timeout.is_zero() {
            return Err(Invalid);
        }
        match self.protocol {
            Protocol::Smp => self.smp(packet),
            Protocol::GoodixNormal => self.goodix(packet),
        }
    }
}
