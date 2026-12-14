//! GH3220 µProtocol envelope metadata; one decoder per session epoch.
//! No transport, automatic queries, ACKs or interpretation of sensor values.
//! Wire format: ComBridge docs/protocols/gh3220/uprotocol-reference.md §4.2
//! and libs/gh-uprotocol/src/{frame,crc8,cmd}.rs.

/// Explicit GET_VER(FW). Some firmware rejects zero-length requests.
pub const fn version_query() -> [u8; 6] {
    [0xaa, 0x11, 0x19, 1, 1, 0xec]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Version {
        kind: u8,
        len: u8,
    },
    /// 0x0b envelope only, not evidence of valid samples.
    Data,
    Event,
    Other(u8),
    Malformed(u8),
}

fn classify(cmd: u8, payload: &[u8]) -> FrameKind {
    match (cmd, payload) {
        (0x19, [kind, len, value @ ..]) if *len != 0 && *len as usize == value.len() => {
            FrameKind::Version {
                kind: *kind,
                len: *len,
            }
        }
        (0x0b, [_, ..]) => FrameKind::Data,
        (0x16, [_, _, _]) => FrameKind::Event,
        (0x19 | 0x0b | 0x16, _) => FrameKind::Malformed(cmd),
        _ => FrameKind::Other(cmd),
    }
}

fn crc(bytes: &[u8]) -> u8 {
    let mut c = 0xffu8;
    for byte in bytes {
        c ^= *byte;
        for _ in 0..8 {
            c = (c << 1) ^ if c & 0x80 == 0 { 0 } else { 7 };
        }
    }
    c
}

#[derive(Default)]
pub struct Decoder {
    pending: Vec<u8>,
    pub crc_errors: u64,
    pub bad_lengths: u64,
}

impl Decoder {
    /// Reassemble split frames and coalesced notifications. At most 243 bytes
    /// of input are buffered, regardless of the notification stream size.
    pub fn push(&mut self, input: &[u8]) -> Vec<FrameKind> {
        let mut frames = Vec::new();
        let buf = &mut self.pending;
        for &byte in input {
            buf.push(byte);
            while !buf.is_empty() {
                if buf[0] != 0xaa || (buf.len() > 1 && buf[1] != 0x11) {
                    buf.remove(0);
                    continue;
                }
                if buf.len() < 4 {
                    break;
                }
                let len = usize::from(buf[3]);
                if len > 238 {
                    self.bad_lengths = self.bad_lengths.saturating_add(1);
                    buf.remove(0);
                    continue;
                }
                let end = 4 + len;
                if buf.len() <= end {
                    break;
                }
                if crc(&buf[..end]) != buf[end] {
                    self.crc_errors = self.crc_errors.saturating_add(1);
                    buf.remove(0);
                    continue;
                }
                frames.push(classify(buf[2], &buf[4..end]));
                buf.drain(..=end);
            }
        }
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(cmd: u8, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![0xaa, 0x11, cmd, payload.len() as u8];
        p.extend_from_slice(payload);
        p.push(crc(&p));
        p
    }

    #[test]
    fn explicit_read_is_not_a_reply() {
        assert_eq!(packet(0x19, &[1]), version_query());
        assert_eq!(
            Decoder::default().push(&version_query()),
            [FrameKind::Malformed(0x19)]
        );
        for bad in [&[1, 0][..], &[1, 2, 65], &[1, 1, 65, 66]] {
            assert_eq!(
                Decoder::default().push(&packet(0x19, bad)),
                [FrameKind::Malformed(0x19)]
            );
        }
    }

    #[test]
    fn all_splits_and_coalescing() {
        let bytes = [
            packet(11, &[1, 2]),
            packet(0x16, &[1, 2, 3]),
            packet(0x19, &[1, 2, 65, 66]),
        ]
        .concat();
        for split in 0..=bytes.len() {
            let mut d = Decoder::default();
            let mut got = d.push(&bytes[..split]);
            got.extend(d.push(&bytes[split..]));
            assert_eq!(
                got,
                [
                    FrameKind::Data,
                    FrameKind::Event,
                    FrameKind::Version { kind: 1, len: 2 }
                ]
            );
        }
    }

    #[test]
    fn noise_bad_length_crc_and_back_to_back_traffic() {
        let mut d = Decoder::default();
        assert!(
            d.push(&[9, 0xaa, 0xaa, 0x11, 0, 239, 0xaa, 0x11, 0x19, 0, 0x90])
                .is_empty()
        );
        assert_eq!((d.bad_lengths, d.crc_errors), (1, 1));
        assert_eq!(
            d.push(&packet(11, &[0; 238]).repeat(1000)),
            vec![FrameKind::Data; 1000]
        );
        assert!(d.pending.is_empty());
    }
}
