//! Packed records only: no native alignment and no implicit host endianness.
use super::{LIMIT, Row, channel};
pub(super) struct Layout {
    pub sync: Vec<u8>,
    pub size: usize,
    fields: Vec<(usize, u8, bool, usize)>,
}
impl Layout {
    pub fn new(spec: &str, sync: &str) -> Option<Self> {
        if spec.len() > 256 || sync.len() > 64 || !sync.is_ascii() {
            return None;
        }
        let hex: String = sync.split_ascii_whitespace().collect();
        if hex.len() > 32
            || !hex.len().is_multiple_of(2)
            || !hex.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        let sync = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
            .collect::<Option<Vec<_>>>()?;
        let mut size = sync.len();
        let mut fields = vec![];
        let mut repeat = None;
        let mut big = false;
        for tag in spec.bytes() {
            if tag.is_ascii_digit() {
                let n = repeat.unwrap_or(0) * 10 + usize::from(tag - b'0');
                if n > 256 {
                    return None;
                }
                repeat = Some(n);
                continue;
            }
            if matches!(tag, b'<' | b'>' | b'!') {
                if repeat.is_some() {
                    return None;
                }
                big = tag != b'<';
                continue;
            }
            let width = match tag {
                b'b' | b'B' | b'x' => 1,
                b'h' | b'H' => 2,
                b'i' | b'I' | b'l' | b'L' | b'f' => 4,
                b'q' | b'Q' | b'd' => 8,
                _ => return None,
            };
            let n = repeat.take().unwrap_or(1);
            if n == 0 || size - sync.len() + n * width > 256 {
                return None;
            }
            for _ in 0..n {
                if tag != b'x' {
                    if fields.len() == LIMIT {
                        return None;
                    }
                    fields.push((size, tag, big, width));
                }
                size += width;
            }
        }
        if repeat.is_some() || fields.is_empty() {
            return None;
        }
        Some(Self { sync, size, fields })
    }
    pub fn decode(&self, bytes: &[u8]) -> Row {
        self.fields
            .iter()
            .enumerate()
            .map(|(i, &(offset, tag, big, width))| {
                let mut raw = [0; 8];
                raw[..width].copy_from_slice(&bytes[offset..offset + width]);
                if big {
                    raw[..width].reverse()
                }
                let n = u64::from_le_bytes(raw);
                let v = match tag {
                    b'f' => f32::from_bits(n as u32) as f64,
                    b'd' => f64::from_bits(n),
                    b'b' | b'h' | b'i' | b'l' | b'q' => {
                        let shift = 64 - width * 8;
                        (((n << shift) as i64) >> shift) as f64
                    }
                    _ => n as f64,
                };
                (channel(i), v)
            })
            .collect()
    }
}
