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
