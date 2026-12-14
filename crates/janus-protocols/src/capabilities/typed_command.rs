use super::*;
use crate::profile::builtin;
use crate::session::{Session, SessionRegistry, StructuredEvent};
fn decode(id: &str, wire: &[u8]) -> Vec<StructuredEvent> {
    let Session::Structured(mut d) = SessionRegistry::open(id, 1, None).unwrap() else {
        panic!()
    };
    wire.chunks(2).flat_map(|p| d.feed(p)).collect()
}
// Golden bytes generated offline by compiling the old gh-uprotocol
// cmd.rs Request constructors with the original frame.rs and crc8.rs.
#[test]
fn typed_command_golden_queries_and_strict_returns() {
    let p = builtin("gh-uprotocol").unwrap();
    for (id, kind, expected, response, invalid) in [
        (
            "max_len",
            None,
            [170, 17, 160, 1, 0, 59],
            vec![233],
            vec![233, 0],
        ),
        (
            "opened_func",
            None,
            [170, 17, 37, 1, 0, 240],
            vec![233, 1, 2, 3, 4],
            vec![233, 1, 2, 3],
        ),
        (
            "debug_status",
            Some(16),
            [170, 17, 162, 1, 16, 157],
            vec![16, 4, 1, 2, 3, 4],
            vec![16, 5, 1, 2, 3, 4],
        ),
    ] {
        let request = preview(&p, &format!("gh3220.{id}"), kind, 1).unwrap();
        assert_eq!(request.bytes, expected);
        let msg = |payload| BinaryMessage::UProtocol {
            cmd: expected[2],
            payload,
        };
        assert!(request.matcher.matches(&msg(invalid)).is_none());
        assert!(
            request
                .matcher
                .matches(&msg(expected[4..5].into()))
                .is_none()
        );
        let mut wire = gh3220::encode_command(expected[2], &response).unwrap();
        let events = decode("gh-uprotocol", &wire);
        let [StructuredEvent::Reply(reply)] = &events[..] else {
            panic!()
        };
        assert!(request.matcher.matches(reply).is_some());
        wire[4] ^= 1;
        assert!(matches!(
            decode("gh-uprotocol", &wire).as_slice(),
            [StructuredEvent::Diagnostic(_)]
        ));
    }
}
#[test]
fn typed_command_disabled_references_are_not_send_capabilities() {
    let p = builtin("gh-uprotocol").unwrap();
    for (id, wire) in [
        ("reg_read", &[170, 17, 3, 4, 0, 2, 18, 52, 107][..]),
        ("reg_write", &[170, 17, 3, 6, 1, 1, 18, 52, 86, 120, 73]),
        ("load_reg_list", &[170, 17, 161, 4, 52, 18, 120, 86, 227]),
        ("work_mode", &[170, 17, 16, 5, 1, 120, 86, 52, 18, 21]),
        ("start", &[170, 17, 12, 7, 0, 0, 1, 120, 86, 52, 18, 138]),
        ("stop", &[170, 17, 12, 7, 1, 0, 0, 120, 86, 52, 18, 55]),
        ("mpt_enter", &[170, 17, 16, 1, 7, 196]),
        ("mpt_result", &[170, 17, 129, 1, 0, 19]),
        ("mpt_stop", &[170, 17, 130, 1, 0, 174]),
        ("mpt_status", &[170, 17, 131, 1, 0, 197]),
    ] {
        let full = format!("gh3220.{id}");
        let spec = p.commands.iter().find(|c| c.id == full).unwrap();
        assert_eq!(u8::from_str_radix(spec.wire, 16).unwrap(), wire[2]);
        assert!(spec.disabled_reason.is_some());
        let packet = gh3220::Decoder::default()
            .push_results(wire)
            .pop()
            .unwrap()
            .unwrap();
        assert_eq!(packet.payload, &wire[4..wire.len() - 1]);
        assert!(preview(&p, &full, None, 1).is_err());
    }
}
#[test]
fn typed_command_rpc_returns_need_final_direction_invoke_type_and_count() {
    let p = builtin("gh-rpc").unwrap();
    let q = preview(&p, "gh3036.version", Some(1), 5).unwrap();
    let key = b"GH3X_GetVersion";
    let response = |params: &[u8], invoke| {
        RpcFrame::command(key, invoke, None, params)
            .unwrap()
            .encode()
            .unwrap()
    };
    for bad in [
        q.bytes.clone(),
        response(&[25, 2, 25, 5, 93, 2, 1], None),
        response(&[25, 2, 25, 5, 94, 1, 1], None),
        response(&[25, 2, 25, 5, 93, 1, 1], Some(5)),
        response(&[25, 2, 25, 6, 93, 1, 1], None),
        response(&[25, 3, 25, 5, 93, 1, 1], None),
    ] {
        assert!(
            decode("gh-rpc", &bad)
                .iter()
                .all(|e| !matches!(e,StructuredEvent::Reply(m) if q.matcher.matches(m).is_some()))
        );
    }
    let first = RpcFrame::command(key, None, Some(0), &[25, 2, 25])
        .unwrap()
        .encode()
        .unwrap();
    let last = response(&[5, 93, 1, 1], None);
    let events = decode("gh-rpc", &[first, last].concat());
    let [StructuredEvent::Reply(reply)] = &events[..] else {
        panic!("{events:?}")
    };
    assert_eq!(q.matcher.matches(reply).unwrap().value, [1]);
}

// Test-only typed contracts, never reachable through preview()/a YAML profile.
// No permitted address or live sampling state is inferred from these vectors.
enum Locked<'a> {
    Read(u16, u8),
    Write(u16, &'a [u16]),
    Table(&'a [(u16, u16)]),
    Start { slots: u8, mask: u32 },
    Stop { started_mask: u32 },
    WorkMode(u8, u32),
    Factory(bool),
}
impl Locked<'_> {
    fn encode(&self) -> Option<Vec<u8>> {
        let mut bytes = vec![];
        let op = match *self {
            Self::Read(addr, count) if (1..=16).contains(&count) => {
                bytes.extend([0, count]);
                bytes.extend(addr.to_be_bytes());
                3
            }
            Self::Write(addr, values) if (1..=114).contains(&values.len()) => {
                bytes.extend([1, values.len() as u8]);
                bytes.extend(addr.to_be_bytes());
                for value in values {
                    bytes.extend(value.to_be_bytes());
                }
                3
            }
            Self::Table(pairs) if (1..=50).contains(&pairs.len()) => {
                for (addr, value) in pairs {
                    bytes.extend(addr.to_le_bytes());
                    bytes.extend(value.to_le_bytes());
                }
                0xa1
            }
            Self::Start { slots, mask } if mask != 0 => {
                bytes.extend([0, 0, slots]);
                bytes.extend(mask.to_le_bytes());
                12
            }
            Self::Stop { started_mask } if started_mask != 0 => {
                bytes.extend([1, 0, 0]);
                bytes.extend(started_mask.to_le_bytes());
                12
            }
            Self::WorkMode(mode, mask) => {
                bytes.push(mode);
                bytes.extend(mask.to_le_bytes());
                16
            }
            Self::Factory(enter) => {
                bytes.push(if enter { 7 } else { 3 });
                16
            }
            _ => return None,
        };
        gh3220::encode_command(op, &bytes).ok()
    }
    fn read_values(&self, wire: &[u8]) -> Option<Vec<u16>> {
        let Self::Read(addr, count) = *self else {
            return None;
        };
        let request = self.encode()?;
        if wire.len() != 9 + 2 * usize::from(count) || wire.get(2) != Some(&3) {
            return None;
        }
        let mut d = gh3220::Decoder::default();
        let mut frames = d.push_results(wire);
        let f = frames.pop()?.ok()?;
        if !frames.is_empty()
            || d.finish().is_err()
            || f.payload.len() != wire.len() - 5
            || f.payload[..4] != request[4..8]
        {
            return None;
        }
        debug_assert_eq!(&f.payload[2..4], &addr.to_be_bytes());
        Some(
            f.payload[4..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_be_bytes([p[0], p[1]]))
                .collect(),
        )
    }
}
#[test]
fn typed_command_locked_exact_legacy_endianness_and_dual_modes() {
    use Locked::*;
    let mask = 0x12345678;
    // Reference: cmd::Request::{reg_read,reg_write,load_reg_list,start_ctrl,
    // work_mode,mpt_work_mode} + frame().encode() from the old crate.
    for (contract, golden) in [
        (Read(0x1234, 2), &[170, 17, 3, 4, 0, 2, 18, 52, 107][..]),
        (
            Write(0x1234, &[0x5678, 0x0123]),
            &[170, 17, 3, 8, 1, 2, 18, 52, 86, 120, 1, 35, 172],
        ),
        (
            Table(&[(0x1234, 0x5678), (0x9abc, 0xfedc)]),
            &[170, 17, 161, 8, 52, 18, 120, 86, 188, 154, 220, 254, 144],
        ),
        (
            Start { slots: 1, mask },
            &[170, 17, 12, 7, 0, 0, 1, 120, 86, 52, 18, 138],
        ),
        (
            Stop { started_mask: mask },
            &[170, 17, 12, 7, 1, 0, 0, 120, 86, 52, 18, 55],
        ),
        (WorkMode(1, mask), &[170, 17, 16, 5, 1, 120, 86, 52, 18, 21]),
        (Factory(true), &[170, 17, 16, 1, 7, 196]),
        (Factory(false), &[170, 17, 16, 1, 3, 216]),
    ] {
        assert_eq!(contract.encode().unwrap(), golden);
    }
    for bad in [
        Read(1, 0),
        Read(1, 17),
        Write(1, &[]),
        Write(1, &[0; 115]),
        Table(&[]),
        Stop { started_mask: 0 },
        Start { slots: 1, mask: 0 },
    ] {
        assert!(bad.encode().is_none());
    }
}
#[test]
fn typed_command_register_read_checks_echo_direction_length_and_crc() {
    let read = Locked::Read(0x1234, 2);
    let mut reply = [170, 17, 3, 8, 0, 2, 18, 52, 86, 120, 0, 0, 67];
    assert_eq!(read.read_values(&reply), Some(vec![0x5678, 0]));
    assert!(Locked::Read(0x3412, 2).read_values(&reply).is_none());
    assert!(Locked::Read(0x1234, 1).read_values(&reply).is_none());
    assert!(read.read_values(&reply[..12]).is_none());
    assert!(
        read.read_values(&Locked::Write(0x1234, &[0x5678, 0]).encode().unwrap())
            .is_none()
    );
    reply[12] ^= 1;
    assert!(read.read_values(&reply).is_none());
}
#[test]
fn typed_command_register_table_is_bounded_by_legacy_fifty_pair_batches() {
    let table: Vec<_> = (0..51).map(|i| (0x1200 + i, 0x5a00 + i)).collect();
    assert!(Locked::Table(&table).encode().is_none());
    let batches = table
        .chunks(50)
        .map(|b| Locked::Table(b).encode().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[0].len(), 205);
    assert_eq!(&batches[0][..8], &[170, 17, 161, 200, 0, 18, 0, 90]);
    assert_eq!(&batches[0][200..], &[49, 18, 49, 90, 119]);
    assert_eq!(batches[1], [170, 17, 161, 4, 50, 18, 50, 90, 106]);
}

#[test]
fn opened_functions_accepts_sdk_zero_prefix_but_not_query_echo() {
    let p = builtin("gh-uprotocol").unwrap();
    let q = preview(&p, "gh3220.opened_func", None, 1).unwrap();
    let reply = |payload| BinaryMessage::UProtocol { cmd: 0x25, payload };
    let data = vec![0, 0, 0, 0, 3];
    assert_eq!(q.matcher.matches(&reply(data.clone())).unwrap().value, data);
    assert!(q.matcher.matches(&reply(vec![0])).is_none());
    assert!(q.matcher.matches(&reply(vec![0; 6])).is_none());
}
