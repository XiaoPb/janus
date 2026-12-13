use janus_services::{
    AppFacade, DecodeEvent, MockFacade,
    protocol_mock::{ActionError::*, CommandState, Field, Scope},
};

#[test]
fn protocol_revision_and_route() {
    let mut scope = Scope::default();
    assert!(scope.plot_sources().is_empty());
    assert_eq!(scope.apply(0, true, Field::Temperature), Ok(1));
    let original = scope.plot_sources()[0].clone();
    assert_eq!(scope.apply(0, false, Field::Voltage), Err(StaleBinding));
    assert_eq!(
        scope.plot_sources().as_slice(),
        std::slice::from_ref(&original)
    );
    assert_eq!(scope.apply(1, false, Field::HeartRate), Ok(2));
    assert_eq!(scope.rollback(2), Ok(3));
    let replacement = scope.plot_sources()[0].clone();
    assert_eq!(replacement.channel, original.channel);
    assert_ne!(replacement.revision, original.revision);
    assert_eq!(scope.clear(3), Ok(4));
    assert!(scope.plot_sources().is_empty());
    assert_eq!(scope.apply(0, false, Field::Voltage), Err(StaleBinding));
    assert_eq!(scope.rollback(4), Ok(5));
}

#[test]
fn plot_consumes_only_current_route_and_revision() {
    let mut scope = Scope::default();
    for i in [3, 4] {
        assert!(scope.select(i));
        assert_eq!(scope.apply(0, true, Field::Temperature), Err(ReadOnlyRoute));
        scope.apply(0, false, Field::Temperature).unwrap();
        assert_eq!(scope.preview("STATUS?"), Err(ReadOnlyRoute));
    }
    let before = scope.plot_sources();
    let a = &before[0];
    let b = &before[1];
    assert_eq!(a.session, b.session);
    assert_eq!(a.channel, b.channel);
    assert_eq!(a.route, "lab/a/data");
    assert_eq!(b.route, "lab/b/data");
    let preview = MockFacade::default().preview_text(b"temp=bad\ntemp=25\n");
    assert!(matches!(
        preview[..],
        [
            DecodeEvent::Diagnostic(_),
            DecodeEvent::Sample { value: 25., .. }
        ]
    ));
    assert_eq!(scope.plot_sources(), before);
    scope.select(3);
    scope.apply(a.revision, false, Field::Voltage).unwrap();
    let after = scope.plot_sources();
    assert!(!after.contains(a));
    assert!(after.contains(b));
    assert_eq!(after[0].channel, "voltage");
    scope.clear(after[0].revision).unwrap();
    assert_eq!(scope.plot_sources().as_slice(), std::slice::from_ref(&b));
}

#[test]
fn no_id_commands_require_preview_confirmation_and_timeout_resync() {
    let mut scope = Scope::default();
    assert_eq!(scope.preview("STATUS?"), Err(Unbound));
    scope.apply(0, true, Field::Temperature).unwrap();
    for invalid in ["", "RATE=0", "RATE=1001", "RATE=1.5", "RATE=45\nRESET"] {
        assert_eq!(scope.preview(invalid), Err(InvalidCommand));
    }
    let p = scope.preview("RATE=100").unwrap();
    assert_eq!(p.bytes, b"RATE=100\n");
    assert_eq!(scope.state(), CommandState::Idle);
    assert_eq!(scope.confirm(&p, "RATE=200"), Err(StaleBinding));
    scope.select(1);
    scope.apply(0, true, Field::Temperature).unwrap();
    assert_eq!(scope.confirm(&p, "RATE=100"), Err(StaleBinding));
    scope.select(0);
    let ticket = scope.confirm(&p, "RATE=100").unwrap();
    assert_eq!(scope.confirm(&p, "RATE=100"), Err(Busy));
    assert_eq!(scope.clear(1), Err(Busy));
    assert!(!scope.resolve(ticket, 1, 99, false));
    assert!(scope.resolve(ticket, 1, 100, false));
    assert!(!scope.resolve(ticket, 1, 101, true));
    assert_eq!(scope.confirm(&p, "RATE=100"), Err(UnknownResult));
    let rev = scope.apply(1, true, Field::Temperature).unwrap();
    assert_eq!(scope.confirm(&p, "RATE=100"), Err(StaleBinding));
    let p2 = scope.preview("STATUS?").unwrap();
    let next = scope.confirm(&p2, "STATUS?").unwrap();
    assert_eq!(next, ticket + 1);
    assert!(!scope.resolve(ticket, 1, 1, true));
    assert!(scope.resolve(next, rev, 1, true));
    assert_eq!(scope.state(), CommandState::Replied { ticket: next });
}
