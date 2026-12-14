//! GH RPC semantics on Janus' AA 11 framing. One instance per route/generation.
//! An invoke ID is a correlation hint, not authentication or proof of reply.
use crate::rpc::{FrameError, RpcDecoder, RpcFrame};
use std::time::{Duration, Instant};
mod samples;
pub use samples::Sample;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GhRpcError {
    Frame(FrameError),
    BadParameter,
    InvalidSample,
    FragmentOrder,
    Expired,
    Limit,
}
use GhRpcError::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Values {
    Unsigned(Vec<u64>),
    Signed(Vec<i64>),
    DoubleBits(Vec<u64>),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    pub width_bits: u8,
    pub array: bool,
    pub values: Values,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GhRpcMessage {
    /// FIN header with complete parameter bytes. Original non-final indices in order.
    pub frame: RpcFrame,
    pub indices: Vec<u8>,
    /// Unknown keys may carry arbitrary bytes. No guessed layout.
    pub parameters: Option<Vec<Parameter>>,
    pub samples: Vec<Sample>,
}
impl GhRpcMessage {
    pub fn into_records(self) -> Vec<Vec<(String, f64)>> {
        self.samples.iter().map(Sample::fields).collect()
    }
    pub fn is_unknown(&self) -> bool {
        !known(&self.frame.key)
    }
}
fn known(key: &[u8]) -> bool {
    matches!(key, b"GH3X_GetVersion" | b"Event" | b"F" | b"FW" | b"G")
}

/// ComBridge rpc/package.rs TypeHeader: kind, array, log2(bits), end, split.
pub fn unpack(mut p: &[u8]) -> Result<Vec<Parameter>, GhRpcError> {
    let mut out = Vec::new();
    while !p.is_empty() {
        if out.len() >= 10 {
            return Err(Limit);
        }
        let kind = p[0] & 63;
        let bits = 1u8 << ((kind >> 3) & 7);
        let array = kind & 4 != 0;
        if !matches!(bits, 8 | 16 | 32 | 64) || kind & 3 == 3 || (kind & 3 == 0 && bits != 64) {
            return Err(BadParameter);
        }
        let n = bits as usize / 8;
        let mut values = vec![];
        loop {
            let (&h, rest) = p.split_first().ok_or(BadParameter)?;
            p = rest;
            if h & 63 != kind || (h & 128 != 0 && (!array || h & 64 != 0)) {
                return Err(BadParameter);
            }
            let count = if array {
                let (&count, rest) = p.split_first().ok_or(BadParameter)?;
                p = rest;
                count as usize
            } else {
                1
            };
            let (data, rest) = p.split_at_checked(count * n).ok_or(BadParameter)?;
            p = rest;
            for chunk in data.chunks_exact(n) {
                let mut b = [0; 8];
                b[..n].copy_from_slice(chunk);
                values.push(u64::from_le_bytes(b));
            }
            if h & 128 == 0 {
                if (h & 64 != 0) != p.is_empty() {
                    return Err(BadParameter);
                }
                break;
            }
        }
        out.push(Parameter {
            width_bits: bits,
            array,
            values: match kind & 3 {
                0 => Values::DoubleBits(values),
                1 => Values::Unsigned(values),
                _ => Values::Signed(
                    values
                        .into_iter()
                        .map(|x| ((x << (64 - bits)) as i64) >> (64 - bits))
                        .collect(),
                ),
            },
        });
    }
    Ok(out)
}

fn decode(frame: RpcFrame, indices: Vec<u8>) -> Result<GhRpcMessage, GhRpcError> {
    let parameters = if known(&frame.key) {
        Some(unpack(&frame.params)?)
    } else {
        unpack(&frame.params).ok()
    };

    let samples = if frame.key == b"G" {
        let Some(
            [
                Parameter {
                    width_bits: 8,
                    array: true,
                    values: Values::Unsigned(bytes),
                },
            ],
        ) = parameters.as_deref()
        else {
            return Err(BadParameter);
        };
        samples::decode(&bytes.iter().map(|v| *v as u8).collect::<Vec<_>>())?
    } else {
        vec![]
    };
    Ok(GhRpcMessage {
        frame,
        indices,
        parameters,
        samples,
    })
}
struct Group {
    first: RpcFrame,
    indices: Vec<u8>,
    started: Instant,
}
#[derive(Default)]
pub struct GhRpcDecoder {
    wire: RpcDecoder,
    groups: Vec<Group>,
}
impl std::fmt::Debug for GhRpcDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GhRpcDecoder")
            .field("pending", &self.groups.len())
            .finish_non_exhaustive()
    }
}
impl GhRpcDecoder {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Result<GhRpcMessage, GhRpcError>> {
        self.feed_at(bytes, Instant::now())
    }
    fn feed_at(&mut self, bytes: &[u8], now: Instant) -> Vec<Result<GhRpcMessage, GhRpcError>> {
        let mut events = Vec::new();
        let mut expired = vec![];
        self.groups.retain(|g| {
            if now.saturating_duration_since(g.started) >= Duration::from_secs(5) {
                expired.push((g.first.key.clone(), g.first.invoke));
                events.push(Err(Expired));
                false
            } else {
                true
            }
        });
        for item in self.wire.feed(bytes) {
            let mut frame = match item {
                Ok(f) => f,
                Err(e) => {
                    self.groups.clear();
                    events.push(Err(Frame(e)));
                    continue;
                }
            };
            let route = (frame.key.clone(), frame.invoke);
            if expired.contains(&route) && frame.index.is_none() {
                expired.retain(|r| *r != route);
                continue;
            }
            expired.retain(|r| *r != route);
            let group = self
                .groups
                .iter()
                .position(|g| g.first.key == frame.key && g.first.invoke == frame.invoke)
                .map(|i| self.groups.swap_remove(i));
            let mut indices = vec![];
            if let Some(mut g) = group {
                if g.first.type_key & 127 != frame.type_key & 127 {
                    events.push(Err(FragmentOrder));
                    continue;
                }
                if g.first.params.len() + frame.params.len() > 65536 {
                    events.push(Err(Limit));
                    continue;
                }
                g.first.params.append(&mut frame.params);
                frame.params = g.first.params;
                indices = g.indices;
                if let Some(i) = frame.index {
                    if i != indices.len() as u8 {
                        events.push(Err(FragmentOrder));
                        continue;
                    }
                    indices.push(i);
                    self.groups.push(Group {
                        first: frame,
                        indices,
                        started: g.started,
                    });
                    continue;
                }
            } else if let Some(i) = frame.index {
                if i != 0 {
                    events.push(Err(FragmentOrder));
                    continue;
                }
                if self.groups.len() >= 16 {
                    events.push(Err(Limit));
                    continue;
                }
                self.groups.push(Group {
                    first: frame,
                    indices: vec![0],
                    started: now,
                });
                continue;
            }
            events.push(decode(frame, indices))
        }
        events
    }
    pub fn finish(&mut self) -> Result<(), GhRpcError> {
        let truncated = !self.groups.is_empty();
        self.groups.clear();
        self.wire.finish().map_err(Frame)?;
        if truncated {
            Err(Frame(FrameError::Truncated))
        } else {
            Ok(())
        }
    }
}
