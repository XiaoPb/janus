//! Offline utilities. All conversions return fresh results; malformed input
//! never falls back to an earlier result.
use std::time::{Duration, Instant};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    TextToHex,
    HexToText,
    CrcAscii,
    CrcHex,
    Baud,
    Base64,
    FromBase64,
}
use Operation::*;
const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
fn encode(input: &[u8]) -> String {
    let mut out = String::new();
    for block in input.chunks(3) {
        let mut buf = 0u32;
        for j in 0..3 {
            buf = buf << 8 | block.get(j).copied().unwrap_or_default() as u32;
        }
        for j in 0..4 {
            out.push(if j > block.len() {
                '='
            } else {
                TABLE[((buf >> (18 - 6 * j)) & 63) as usize] as char
            });
        }
    }
    out
}
fn decode(input: &str) -> Result<Vec<u8>, &'static str> {
    let err = "Base64 格式或填充错误。";
    if !input.len().is_multiple_of(4) {
        return Err(err);
    }
    let mut bytes = Vec::new();
    for block in input.as_bytes().as_chunks::<4>().0 {
        let mut buf = 0u32;
        for c in block {
            let value = if *c == b'=' {
                0
            } else {
                TABLE.iter().position(|v| v == c).ok_or(err)? as u32
            };
            buf = buf << 6 | value;
        }
        bytes.extend_from_slice(&buf.to_be_bytes()[1..]);
        if block[3] == b'=' {
            bytes.pop();
        }
        if block[2] == b'=' {
            bytes.pop();
        }
    }
    if encode(&bytes) != input {
        return Err(err);
    }
    Ok(bytes)
}
fn hex(s: &str) -> Result<Vec<u8>, &'static str> {
    let input: String = s.split_ascii_whitespace().collect();
    if input.is_empty()
        || !input.len().is_multiple_of(2)
        || !input.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("请输入完整的 HEX 字节对。");
    }
    (0..input.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&input[i..i + 2], 16).map_err(|_| "无效 HEX 字符。"))
        .collect()
}
fn crc(bytes: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for &value in bytes {
        crc ^= u16::from(value);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            }
        }
    }
    crc
}
pub(super) fn checksum(op: Operation, s: &str) -> Result<u16, &'static str> {
    if s.is_empty() || s.len() > 4096 {
        return Err("请输入 1–4096 字节。");
    }
    let bytes = if op == CrcHex {
        hex(s)?
    } else if s.is_ascii() {
        s.as_bytes().to_vec()
    } else {
        return Err("ASCII 模式只接受 ASCII 字符。");
    };
    Ok(crc(&bytes))
}
pub fn calculate(op: Operation, s: &str) -> Result<String, &'static str> {
    if s.is_empty() || s.len() > 4096 {
        return Err("请输入 1–4096 字节。");
    }
    match op {
        TextToHex => Ok(s
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ")),
        HexToText | FromBase64 => {
            String::from_utf8(if op == HexToText { hex(s)? } else { decode(s)? })
                .map_err(|_| "结果不是有效 UTF-8。")
        }
        Base64 => Ok(encode(s.as_bytes())),
        CrcAscii | CrcHex => {
            let value = checksum(op, s)?;
            let [lo, hi] = value.to_le_bytes();
            Ok(format!("0x{value:04X}   ·   发送序 {lo:02X} {hi:02X}"))
        }
        Baud => {
            let values: Vec<_> = s
                .split_ascii_whitespace()
                .map(str::parse::<u32>)
                .collect::<Result<_, _>>()
                .map_err(|_| "时钟、分频与目标波特率必须为正整数。")?;
            let [hz, div, target] = values.as_slice() else {
                return Err("输入时钟 Hz、分频、目标速率，以空格分隔。");
            };
            if values.contains(&0) {
                return Err("参数不能为零。");
            }
            let baud = f64::from(*hz) / f64::from(*div);
            let error = (baud / f64::from(*target) - 1.) * 100.;
            Ok(format!("{baud:.2} baud   ·   误差 {error:+.2}%"))
        }
    }
}
#[derive(Default)]
pub struct Stopwatch {
    elapsed: Duration,
    start: Option<Instant>,
}
impl Stopwatch {
    pub fn running(&self) -> bool {
        self.start.is_some()
    }
    pub fn toggle(&mut self, now: Instant) {
        if let Some(then) = self.start.take() {
            self.elapsed += now.saturating_duration_since(then)
        } else {
            self.start = Some(now)
        }
    }
    pub fn elapsed(&self, now: Instant) -> Duration {
        self.elapsed
            + self
                .start
                .map_or(Duration::ZERO, |t| now.saturating_duration_since(t))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tool_vectors_and_replay() {
        assert_eq!(calculate(TextToHex, "Hi").unwrap(), "48 69");
        assert_eq!(calculate(HexToText, "48 69").unwrap(), "Hi");
        assert_eq!(
            calculate(CrcAscii, "123456789").unwrap(),
            "0x4B37   ·   发送序 37 4B"
        );
        assert_eq!(calculate(CrcAscii, "Hi"), calculate(CrcHex, "48 69"));
        assert_eq!(
            calculate(Baud, "8000000 69 115200").unwrap(),
            "115942.03 baud   ·   误差 +0.64%"
        );
        assert_eq!(calculate(Base64, "Hi").unwrap(), "SGk=");
        for s in ["Hi", "🪶", "输入", "x", "123"] {
            assert_eq!(
                calculate(FromBase64, &calculate(Base64, s).unwrap()).unwrap(),
                s
            );
        }
        for s in ["SGk", "SGk===", "SGk=SGk=", "=", "SGn="] {
            assert!(calculate(FromBase64, s).is_err())
        }
        for s in ["0", "AAA", "ZZ", "FF", "0x11", "+1"] {
            assert!(calculate(HexToText, s).is_err())
        }
        assert!(calculate(Baud, "8000000 0 9600").is_err());
    }
    #[test]
    fn paused_clock_does_not_tick() {
        let mut clock = Stopwatch::default();
        let now = Instant::now();
        let sec = Duration::from_secs(1);
        clock.toggle(now);
        clock.toggle(now + sec);
        assert_eq!(clock.elapsed(now + sec * 4), sec);
        clock.toggle(now + sec * 6);
        assert_eq!(clock.elapsed(now + sec * 7), sec * 2);
    }
}
