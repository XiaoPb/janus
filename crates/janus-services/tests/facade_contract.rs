use janus_services::{AppFacade, CodecError, DecodeEvent, MockFacade, decode_hex};

#[test]
fn preview_is_stateless_and_accepts_equivalent_hex_and_utf8_inputs() {
    let facade: &dyn AppFacade = &MockFacade::default();
    let catalog = facade.protocols();
    assert_eq!(catalog.len(), 1);
    assert_eq!((catalog[0].id, catalog[0].version), ("plain-text", 1));
    assert_eq!(
        facade.preview_text(b"x=1"),
        [DecodeEvent::Diagnostic(CodecError::IncompleteFrame)]
    );
    assert_eq!(facade.preview_text(b"2\n"), [DecodeEvent::Text("2".into())]);
    let hex = decode_hex("78 3D 3235 0a").unwrap();
    assert_eq!(facade.preview_text(&hex), facade.preview_text(b"x=25\n"));
    assert_eq!(
        facade.preview_text(&hex),
        [DecodeEvent::Sample {
            channel: "x".into(),
            value: 25.0
        }]
    );
    assert_eq!(facade.preview_command("PING").unwrap(), b"PING\n");
    assert_eq!(
        facade.preview_command("one\ntwo"),
        Err(CodecError::MultipleCommands)
    );
}

#[test]
fn malformed_hex_never_returns_a_prefix() {
    for invalid in ["", "   ", "A", "0 1", "A2 F", "A2 XX", "AA 中文", "🪐"] {
        assert_eq!(decode_hex(invalid), Err(CodecError::InvalidHex));
    }
    assert_eq!(decode_hex("00Aa \tff\n12"), Ok(vec![0, 170, 255, 18]));
}
