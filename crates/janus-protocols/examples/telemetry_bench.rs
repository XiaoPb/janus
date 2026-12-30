//! CPU-only L1 framing/decoding benchmark using production structured decoders.
//! Run in Release. No device, UI, network, CSV, or drawing performance claim.
use janus_protocols::{
    line_rules::{LineField, LineKind, LineRule, LineSource},
    session::{Session, SessionRegistry, StructuredEvent},
};
use std::time::Instant;

const FIELD_COUNTS: [usize; 3] = [1, 4, 32];
const CHUNKS: [usize; 3] = [64, 1024, 8192];

#[derive(Clone, Copy, Debug)]
enum Format {
    WaveText,
    Delimited,
    FixedBinary,
    JustFloat,
    CobsMessagePack,
    SlipTlv,
}

fn value(frame: usize, channel: usize) -> u16 {
    ((frame % 256) + channel) as u16
}

fn decoder(format: Format, fields: usize) -> Session {
    let rule = match format {
        Format::WaveText | Format::JustFloat => None,
        Format::Delimited => Some(LineRule::comma(
            (0..fields)
                .map(|i| LineField {
                    source: LineSource::Column(i),
                    alias: format!("CH{}", i + 1),
                    kind: LineKind::Number,
                })
                .collect(),
        )),
        Format::FixedBinary => Some(LineRule::WaveBinary {
            layout: format!(">{fields}H"),
            sync: "AA 55".into(),
        }),
        Format::CobsMessagePack => Some(LineRule::NativeFrame {
            framing: "cobs".into(),
            mapping: format!(
                "msgpack{}",
                (0..fields)
                    .map(|i| format!(";[{i}]:CH{}", i + 1))
                    .collect::<String>()
            ),
        }),
        Format::SlipTlv => Some(LineRule::NativeFrame {
            framing: "slip".into(),
            mapping: format!(
                "tlv-be{}",
                (0..fields)
                    .map(|i| format!(";{}/u16:CH{}", i + 1, i + 1))
                    .collect::<String>()
            ),
        }),
    };
    SessionRegistry::open_config(
        match format {
            Format::WaveText => "wave-text",
            Format::Delimited => "line-delimited",
            Format::FixedBinary => "wave-binary",
            Format::JustFloat => "justfloat",
            _ => "native-frame",
        },
        1,
        rule,
    )
    .unwrap()
}

fn cobs(payload: &[u8], out: &mut Vec<u8>) {
    let mut code_index = out.len();
    out.push(0);
    let mut code = 1u8;
    for &b in payload {
        if b == 0 {
            out[code_index] = code;
            code_index = out.len();
            out.push(0);
            code = 1;
        } else {
            out.push(b);
            code += 1;
            if code == 0xff {
                out[code_index] = code;
                code_index = out.len();
                out.push(0);
                code = 1;
            }
        }
    }
    out[code_index] = code;
    out.push(0);
}

fn bytes(format: Format, frames: usize, fields: usize) -> Vec<u8> {
    let mut wire = Vec::new();
    let mut payload = Vec::new();
    for frame in 0..frames {
        payload.clear();
        match format {
            Format::WaveText | Format::Delimited => {
                use std::io::Write;
                for channel in 0..fields {
                    if channel > 0 {
                        wire.push(b',');
                    }
                    write!(wire, "{}", value(frame, channel)).unwrap();
                }
                wire.push(b'\n');
            }
            Format::FixedBinary => {
                wire.extend_from_slice(&[0xaa, 0x55]);
                for channel in 0..fields {
                    wire.extend_from_slice(&value(frame, channel).to_be_bytes());
                }
            }
            Format::JustFloat => {
                for channel in 0..fields {
                    wire.extend_from_slice(&(value(frame, channel) as f32).to_le_bytes());
                }
                wire.extend_from_slice(&[0, 0, 0x80, 0x7f]);
            }
            Format::CobsMessagePack => {
                if fields <= 15 {
                    payload.push(0x90 | fields as u8);
                } else {
                    payload.extend_from_slice(&[0xdc, 0, fields as u8]);
                }
                for channel in 0..fields {
                    let v = value(frame, channel);
                    if v < 128 {
                        payload.push(v as u8);
                    } else {
                        payload.push(0xcd);
                        payload.extend_from_slice(&v.to_be_bytes());
                    }
                }
                cobs(&payload, &mut wire);
            }
            Format::SlipTlv => {
                for channel in 0..fields {
                    payload.extend_from_slice(&[(channel + 1) as u8, 2]);
                    payload.extend_from_slice(&value(frame, channel).to_be_bytes());
                }
                for &b in &payload {
                    match b {
                        0xc0 => wire.extend_from_slice(&[0xdb, 0xdc]),
                        0xdb => wire.extend_from_slice(&[0xdb, 0xdd]),
                        _ => wire.push(b),
                    }
                }
                wire.push(0xc0);
            }
        }
    }
    wire
}

fn decode(
    format: Format,
    wire: &[u8],
    frames: usize,
    fields: usize,
    chunk: usize,
    timed: bool,
) -> (f64, f64, f64) {
    let Session::Structured(mut d) = decoder(format, fields) else {
        panic!("expected structured decoder");
    };
    // JustFloat may attach in the middle of a stream. Its initial delimiter
    // is synchronization, not a sample. Prime before measurement so identical
    // complete payloads are measured across formats.
    if matches!(format, Format::JustFloat) {
        d.feed_into(&[0, 0, 0x80, 0x7f], |event| {
            panic!("unexpected JustFloat sync event: {event:?}")
        });
    }
    let mut count = 0usize;
    let mut field_count = 0usize;
    let mut sum = 0u64;
    let mut latencies = Vec::with_capacity(wire.len().div_ceil(chunk));
    let start = Instant::now();
    for part in wire.chunks(chunk) {
        let t = Instant::now();
        d.feed_into(part, |event| {
            let values = match event {
                StructuredEvent::Line { fields, text } => {
                    assert!(text.is_empty());
                    fields
                }
                StructuredEvent::Record(fields) => fields,
                other => panic!("{format:?} unexpected event {other:?}"),
            };
            assert_eq!(values.len(), fields);
            for (i, (name, v)) in values.iter().enumerate() {
                if !timed {
                    assert_eq!(name, &format!("CH{}", i + 1));
                }
                // Verify the data and ordering in every measured iteration.
                // Name formatting is checked during the untimed preflight only.
                assert_eq!(*v, f64::from(value(count, i)));
                sum += *v as u64;
            }
            field_count += values.len();
            count += 1;
        });
        latencies.push(t.elapsed().as_secs_f64() * 1e6);
    }
    let elapsed = start.elapsed().as_secs_f64();
    assert_eq!(count, frames);
    assert_eq!(field_count, frames * fields);
    let expected: u64 = (0..frames)
        .map(|frame| (0..fields).map(|i| u64::from(value(frame, i))).sum::<u64>())
        .sum();
    assert_eq!(sum, expected);
    assert!(d.finish().is_none());
    latencies.sort_by(f64::total_cmp);
    let percentile = |p: usize| latencies[(latencies.len() * p).div_ceil(100) - 1];
    (elapsed, percentile(95), percentile(99))
}

fn main() {
    let frames = std::env::args()
        .nth(1)
        .map(|arg| arg.parse::<usize>().expect("frame count"))
        .unwrap_or(50_000);
    assert!(
        (1_000..=500_000).contains(&frames),
        "frame count must be 1000..=500000"
    );
    println!(
        "format,fields,wire_bytes,frames,chunk_bytes,repeat,frames_per_s,fields_per_s,mib_per_s,chunk_p95_us,chunk_p99_us"
    );
    for format in [
        Format::WaveText,
        Format::Delimited,
        Format::FixedBinary,
        Format::JustFloat,
        Format::CobsMessagePack,
        Format::SlipTlv,
    ] {
        for fields in FIELD_COUNTS {
            let trial = bytes(format, 1_000, fields);
            // Every field checked exactly, including zero and escaped byte values.
            decode(format, &trial, 1_000, fields, 7, false);
            let wire = bytes(format, frames, fields);
            for chunk in CHUNKS {
                for repeat in 1..=3 {
                    let (seconds, p95, p99) = decode(format, &wire, frames, fields, chunk, true);
                    println!(
                        "{format:?},{fields},{},{frames},{chunk},{repeat},{:.0},{:.0},{:.2},{p95:.3},{p99:.3}",
                        wire.len(),
                        frames as f64 / seconds,
                        (frames * fields) as f64 / seconds,
                        wire.len() as f64 / (1024. * 1024. * seconds)
                    );
                }
            }
        }
    }
}
