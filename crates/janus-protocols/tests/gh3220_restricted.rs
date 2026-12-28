use janus_protocols::{
    capabilities::preview,
    command_schema::{self, RowState, Widget},
    gh3220::encode_command,
    profile,
    session::{BinaryMessage, Session, SessionRegistry, StructuredEvent},
};

#[test]
fn restricted_rows_cannot_become_queries_by_editing_profile_metadata() {
    let schema = command_schema::builtin("gh-uprotocol").unwrap();
    let mut profile = profile::builtin("gh-uprotocol").unwrap();
    for (name, wire, state) in [
        ("ecg_classification", "14", RowState::Unavailable),
        ("bp_transfer", "2B", RowState::Unavailable),
        ("function_info", "2C", RowState::Receive),
        ("conn_status", "1A", RowState::Unavailable),
    ] {
        let id = format!("gh3220.{name}");
        let row = schema
            .pages
            .iter()
            .flat_map(|page| &page.rows)
            .find(|row| row.id == name)
            .unwrap();
        assert_eq!(row.capability.as_deref(), Some(id.as_str()));
        assert_eq!(row.wire.as_deref(), Some(wire));
        assert_eq!(row.state, state);
        assert_eq!(
            row.controls.iter().any(|c| c.widget == Widget::Button),
            name == "conn_status"
        );
        let spec = profile.commands.iter_mut().find(|c| c.id == id).unwrap();
        assert_eq!(spec.wire, wire);
        assert!(spec.disabled_reason.is_some());
        spec.disabled_reason = None;
        assert!(preview(&profile, &id, None, 1).is_err());
        assert!(preview(&profile, &id, Some(0), 1).is_err());
    }
}

#[test]
fn restricted_frames_cannot_satisfy_a_pending_version_query() {
    let profile = profile::builtin("gh-uprotocol").unwrap();
    let query = preview(&profile, "gh3220.version", Some(1), 1).unwrap();
    let Session::Structured(mut decoder) = SessionRegistry::open("gh-uprotocol", 1, None).unwrap()
    else {
        panic!("expected structured decoder")
    };
    let mut stream = Vec::new();
    // The zero 1A status is byte-for-byte identical to the legacy query.
    for (op, bytes) in [
        (0x14, &[1, 1, b'v'][..]),
        (0x2b, &[0]),
        (0x1a, &[0]),
        (0x1a, &[1]),
    ] {
        let message = BinaryMessage::UProtocol {
            cmd: op,
            payload: bytes.to_vec(),
        };
        assert!(query.matcher.matches(&message).is_none());
        stream.extend(encode_command(op, bytes).unwrap());
    }
    let info = [255, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 7];
    stream.extend(encode_command(0x2c, &info).unwrap());
    stream.extend(encode_command(0x19, &[1, 1, b'v']).unwrap());
    let events = stream
        .chunks(3)
        .flat_map(|chunk| decoder.feed(chunk))
        .collect::<Vec<_>>();
    let [
        StructuredEvent::Unknown(BinaryMessage::UProtocol { cmd: 0x14, .. }),
        StructuredEvent::Unknown(BinaryMessage::UProtocol { cmd: 0x2b, .. }),
        StructuredEvent::Unknown(BinaryMessage::UProtocol {
            cmd: 0x1a,
            payload: zero,
        }),
        StructuredEvent::Unknown(BinaryMessage::UProtocol {
            cmd: 0x1a,
            payload: nonzero,
        }),
        StructuredEvent::GhFunctionInfo(received),
        StructuredEvent::Reply(reply),
    ] = events.as_slice()
    else {
        panic!("unexpected event classification: {events:?}")
    };
    assert_eq!(zero, &[0]);
    assert_eq!(nonzero, &[1]);
    assert_eq!(received.payload, info);
    assert_eq!(received.summary(), None);
    assert_eq!(query.matcher.matches(reply).unwrap().value, b"v");
}
