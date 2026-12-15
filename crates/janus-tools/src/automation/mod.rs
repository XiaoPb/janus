//! Device-independent automation plans. No session handles or I/O on compilation.
mod library;
mod matcher;
pub use library::*;
pub use matcher::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const MAX_BYTES: usize = 65536;
fn hex(b: &str) -> Result<Vec<u8>, String> {
    let raw: Vec<_> = b.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    if !raw.len().is_multiple_of(2) || !raw.iter().all(u8::is_ascii_hexdigit) {
        return Err("invalid HEX".into());
    }
    raw.as_chunks::<2>()
        .0
        .iter()
        .map(|v| {
            u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16)
                .map_err(|_| "invalid HEX".into())
        })
        .collect()
}
pub fn compile_bytes(
    body: &str,
    format: &str,
    encoding: &str,
    eol: &str,
    checksum: &str,
) -> Result<Vec<u8>, String> {
    if body.len() > MAX_BYTES * 4 {
        return Err("command too large".into());
    }
    let mut bytes = match format.to_ascii_lowercase().as_str() {
        "hex" => hex(body)?,
        "ascii" | "text" | "" | "escaped" => {
            let enc = match encoding
                .to_ascii_lowercase()
                .replace(['-', '_'], "")
                .as_str()
            {
                "" | "utf8" => encoding_rs::UTF_8,
                "gbk" => encoding_rs::GBK,
                "gb18030" => encoding_rs::GB18030,
                "big5" => encoding_rs::BIG5,
                "shiftjis" | "sjis" => encoding_rs::SHIFT_JIS,
                _ => return Err("unknown encoding".into()),
            };
            let mut out = Vec::new();
            let mut rest = body;
            let mut offset = 0;
            while !rest.is_empty() {
                let n = if format.eq_ignore_ascii_case("escaped") {
                    rest.find('\\').unwrap_or(rest.len())
                } else {
                    rest.len()
                };
                let (part, _, bad) = enc.encode(&rest[..n]);
                if bad {
                    let at = rest[..n]
                        .char_indices()
                        .find(|(_, c)| enc.encode(&c.to_string()).2)
                        .map_or(0, |(i, _)| i);
                    return Err(format!("encoding at byte {}", offset + at));
                }
                out.extend(part.iter().copied());
                rest = &rest[n..];
                offset += n;
                if rest.is_empty() {
                    break;
                }
                let (b, len) = match rest.as_bytes().get(1) {
                    Some(b'n') => (10, 2),
                    Some(b'r') => (13, 2),
                    Some(b't') => (9, 2),
                    Some(b'\\') => (92, 2),
                    Some(b'x')
                        if rest
                            .get(2..4)
                            .is_some_and(|v| v.bytes().all(|b| b.is_ascii_hexdigit())) =>
                    {
                        (hex(&rest[2..4])?[0], 4)
                    }
                    _ => return Err(format!("invalid escape at byte {offset}")),
                };
                out.push(b);
                rest = &rest[len..];
                offset += len;
            }
            out
        }
        _ => return Err("unsupported format".into()),
    };
    match eol.to_ascii_lowercase().as_str() {
        "" | "none" => {}
        "cr" => bytes.push(13),
        "lf" => bytes.push(10),
        "crlf" => bytes.extend([13, 10]),
        _ => return Err("invalid line ending".into()),
    }
    match checksum.to_ascii_lowercase().as_str() {
        "" | "none" => {}
        "xor" | "xor8" => bytes.push(bytes.iter().fold(0, |a, b| a ^ b)),
        "sum8" => bytes.push(bytes.iter().copied().fold(0u8, u8::wrapping_add)),
        "crc16" | "crc16/modbus" | "modbus" => {
            let mut crc = 0xffffu16;
            for b in &bytes {
                crc ^= *b as u16;
                for _ in 0..8 {
                    crc = if crc & 1 == 1 {
                        (crc >> 1) ^ 0xa001
                    } else {
                        crc >> 1
                    }
                }
            }
            bytes.extend(crc.to_le_bytes());
        }
        _ => return Err("invalid checksum".into()),
    }
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err("invalid payload size".into());
    }
    Ok(bytes)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Step {
    Send(Vec<u8>),
    Wait(u64),
    Expect {
        mode: String,
        pattern: String,
        timeout_ms: u64,
    },
    Label(String),
    Repeat {
        label: String,
        total: u32,
    },
}
pub fn compile_sequence(steps: &[Step]) -> Result<Vec<Step>, String> {
    if steps.is_empty() || steps.len() > 256 {
        return Err("invalid step count".into());
    }
    let mut labels = HashMap::new();
    let mut closed = HashSet::new();
    let mut out = Vec::new();
    let mut budget = 0usize;
    for (index, step) in steps.iter().enumerate() {
        match step {
            Step::Label(name) => {
                if name.trim().is_empty()
                    || name.len() > 1024
                    || labels.insert(name, (out.len(), budget, 0usize)).is_some()
                {
                    return Err("invalid label".into());
                }
            }
            Step::Repeat { label, total } => {
                let &(start, before, depth) = labels.get(label).ok_or("missing label")?;
                if closed.contains(label) || *total == 0 || depth >= 4 || start == out.len() {
                    return Err("invalid loop".into());
                }
                let extra = (*total - 1) as usize;
                let length = out.len() - start;
                if extra > (10000 - out.len()) / length {
                    return Err("expanded sequence too long".into());
                }
                budget = budget.saturating_add((budget - before).saturating_mul(extra));
                if budget > 8 * 1024 * 1024 {
                    return Err("sequence too large".into());
                }
                let mut inside = false;
                for s in &steps[..index] {
                    if let Step::Label(n) = s {
                        if n == label {
                            inside = true
                        }
                        if inside {
                            closed.insert(n);
                        } else if let Some(v) = labels.get_mut(n) {
                            v.2 = v.2.max(depth + 1);
                        }
                    }
                }
                for _ in 0..extra {
                    out.extend_from_within(start..start + length);
                }
            }
            _ => {
                match step {
                    Step::Send(bytes) if !bytes.is_empty() && bytes.len() <= MAX_BYTES => {
                        budget += bytes.len()
                    }
                    Step::Wait(1..=600000) => {}
                    Step::Expect {
                        mode,
                        pattern,
                        timeout_ms: 1..=600000,
                    } => {
                        Matcher::new(mode, pattern)?;
                        budget += pattern.len() + mode.len();
                    }
                    _ => return Err("invalid step".into()),
                }
                if out.len() >= 10000 || budget > 8 * 1024 * 1024 {
                    return Err("sequence exceeds budget".into());
                }
                out.push(step.clone());
            }
        }
    }
    if out.is_empty() {
        return Err("empty sequence".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
