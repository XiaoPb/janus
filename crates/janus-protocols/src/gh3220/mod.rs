//! GH3220 µProtocol streaming codec; one decoder per session epoch.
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

pub mod data;
mod labels;
mod projection;
pub use labels::field_label;

pub fn encode_command(command: u8, payload: &[u8]) -> Result<Vec<u8>, crate::CodecError> {
    if payload.len() > 233 {
        return Err(crate::CodecError::FrameTooLong);
    }
    let mut bytes = vec![0xaa, 0x11, command, payload.len() as u8];
    bytes.extend_from_slice(payload);
    bytes.push(crc(&bytes));
    Ok(bytes)
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedFrame {
    pub kind: FrameKind,
    pub records: Vec<Sample>,
    /// Report id followed by big-endian event code. Never acknowledged automatically.
    pub event: Option<(u8, u16)>,
    pub payload: Vec<u8>,
}

/// ComBridge src-tauri/src/gh3220/types.rs::function_name.
/// These are function labels, not channel units or physiological measurements.
pub fn function_name(id: u8) -> Option<&'static str> {
    const LABELS: [&str; 20] = [
        "ADT",
        "HR",
        "HRV",
        "HSM",
        "FPBP",
        "PWA",
        "SPO2",
        "ECG",
        "PWTT",
        "SOFT_ADT_GREEN",
        "BT",
        "RESP",
        "AF",
        "TEST1",
        "TEST2",
        "SOFT_ADT_IR",
        "RS0",
        "RS1",
        "RS2",
        "LEAD_DET",
    ];
    LABELS.get(usize::from(id)).copied()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub header: data::PacketHeader,
    pub function_id: u8,
    pub frame_id: u8,
    pub slot_cfg: Option<i32>,
    pub flags: [u32; 5],
    pub flags_present: u8,
    /// Ordinal, not physical slot. This format carries no sample clock.
    pub fields: Vec<(String, f64)>,
    // FIFO id and packed AGC words form one contiguous metadata span.
    metadata: std::ops::Range<usize>,
}
impl Sample {
    pub fn function_name(&self) -> Option<&'static str> {
        function_name(self.function_id)
    }
    pub fn is_plottable(&self, index: usize) -> bool {
        index < self.fields.len() && !self.metadata.contains(&index)
    }
    /// Packed AGC words are diagnostics, not RAW or FIFO data.
    pub fn is_agc(&self, index: usize) -> bool {
        self.header.has_agc()
            && self.metadata.contains(&index)
            && !(self.header.fifo_package() && index == 0)
    }
    pub fn signal_fields(&self) -> impl Iterator<Item = &(String, f64)> {
        self.fields
            .iter()
            .enumerate()
            .filter_map(|(index, field)| self.is_plottable(index).then_some(field))
    }
    fn map(header: data::PacketHeader, rec: data::Record) -> Self {
        let mut fields = vec![];
        let first_meta = if header.fifo_package() {
            0
        } else {
            rec.raw.len()
        };
        let end_meta = rec.raw.len() + if header.has_agc() { rec.agc.len() } else { 0 };
        let prefix = format!("f{}.", rec.function_id);
        for (key, values) in [
            (
                if header.fifo_package() {
                    "fifo_id"
                } else {
                    "raw"
                },
                Some(rec.raw.as_slice()),
            ),
            ("agc", header.has_agc().then_some(rec.agc.as_slice())),
            ("amb", header.has_amb().then_some(rec.amb.as_slice())),
            ("cap", rec.cap.as_ref().map(|a| a.as_slice())),
            ("temp", rec.temp.as_ref().map(|a| a.as_slice())),
        ] {
            if let Some(values) = values {
                for (i, v) in values.iter().enumerate() {
                    fields.push((format!("{prefix}{key}[{i}]"), f64::from(*v)));
                }
            }
        }
        for (key, axes) in [("gs", rec.gs), ("gyro", rec.gyro)] {
            if let Some(axes) = axes {
                for (axis, v) in ["x", "y", "z"].into_iter().zip(axes) {
                    fields.push((format!("{prefix}{key}[{axis}]"), f64::from(v)));
                }
            }
        }
        for (id, v) in rec.algo {
            fields.push((format!("{prefix}algo[{id}]"), f64::from(v)));
        }
        Self {
            header,
            function_id: rec.function_id,
            frame_id: rec.frame_id,
            slot_cfg: rec.slot_cfg,
            flags: rec.flags,
            flags_present: rec.flags_present,
            metadata: first_meta..end_meta,
            fields,
        }
    }
}

#[derive(Default)]
pub struct Decoder {
    data: data::DataDecoder,
    pending: Vec<u8>,
    pub crc_errors: u64,
    pub bad_lengths: u64,
}

impl Decoder {
    /// Reassemble split frames and coalesced notifications. At most 243 bytes
    /// of input are buffered, regardless of the notification stream size.
    pub fn push(&mut self, input: &[u8]) -> Vec<FrameKind> {
        // Legacy monitor accepts the firmware's wider receive bound.
        self.scan(input, 238, |_, cmd, bytes| classify(cmd, bytes))
            .into_iter()
            .flatten()
            .collect()
    }

    pub fn finish(&mut self) -> Result<(), crate::CodecError> {
        let incomplete = !self.pending.is_empty() || self.data.incomplete();
        self.pending.clear();
        self.data.reset();
        if incomplete {
            Err(crate::CodecError::IncompleteFrame)
        } else {
            Ok(())
        }
    }

    pub fn stats(&self) -> data::DataStats {
        self.data.stats
    }
    pub fn push_decoded(&mut self, input: &[u8]) -> Vec<DecodedFrame> {
        self.push_results(input).into_iter().flatten().collect()
    }
    /// Ordered envelope errors. Invalid payloads keep their Malformed kind.
    pub fn push_results(&mut self, input: &[u8]) -> Vec<Result<DecodedFrame, crate::CodecError>> {
        self.scan(input, 233, |decoder, cmd, payload| {
            let mut kind = classify(cmd, payload);
            let event = if kind == FrameKind::Event {
                Some((payload[2], u16::from_be_bytes([payload[0], payload[1]])))
            } else {
                None
            };
            let mut records = vec![];
            if cmd == 11 {
                match (data::PacketHeader::parse(payload), decoder.feed(payload)) {
                    (Ok(header), Ok(rows)) => {
                        records = rows.into_iter().map(|r| Sample::map(header, r)).collect()
                    }
                    _ => kind = FrameKind::Malformed(cmd),
                }
            }
            DecodedFrame {
                kind,
                event,
                records,
                payload: payload.to_vec(),
            }
        })
    }
    fn scan<T>(
        &mut self,
        input: &[u8],
        max: usize,
        mut receive: impl FnMut(&mut data::DataDecoder, u8, &[u8]) -> T,
    ) -> Vec<Result<T, crate::CodecError>> {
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
                if len > max {
                    frames.push(Err(crate::CodecError::FrameTooLong));
                    self.data.reset();
                    self.bad_lengths = self.bad_lengths.saturating_add(1);
                    buf.remove(0);
                    continue;
                }
                let end = 4 + len;
                if buf.len() <= end {
                    break;
                }
                if crc(&buf[..end]) != buf[end] {
                    frames.push(Err(crate::CodecError::InvalidFrame));
                    self.data.reset();
                    self.data.stats.crc_errors += 1;
                    self.crc_errors = self.crc_errors.saturating_add(1);
                    buf.remove(0);
                    continue;
                }
                frames.push(Ok(receive(&mut self.data, buf[2], &buf[4..end])));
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

#[cfg(test)]
mod samples;
