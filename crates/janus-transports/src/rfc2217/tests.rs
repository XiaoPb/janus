use super::*;
const FF: u8 = 255;
fn decode(bytes: &[u8], chunk: usize) -> Vec<Event> {
    let mut decoder = Decoder::default();
    let mut events = vec![];
    for part in bytes.chunks(chunk) {
        decoder.feed(part, |event| events.push(event));
    }
    assert!(decoder.finish());
    events
}
#[test]
fn telnet_data_preserves_literal_ff_and_null_across_chunks() {
    let mut frame = encode_data(&[FF, 0]);
    frame.extend(encode_subnegotiation(COM_PORT, &[0, FF, 240, 0]).unwrap());
    frame.extend([FF, 251, COM_PORT, 7]);
    for len in 1..=frame.len() {
        assert_eq!(
            decode(&frame, len),
            [
                Event::Data(FF),
                Event::Data(0),
                Event::Subnegotiation {
                    option: COM_PORT,
                    data: vec![0, FF, 240, 0]
                },
                Event::Option {
                    verb: Verb::Will,
                    option: COM_PORT
                },
                Event::Data(7)
            ]
        );
    }
}
#[test]
fn bounded_subnegotiation_never_leaks_discarded_payload() {
    let mut overflow = vec![FF, 250, COM_PORT];
    overflow.extend([b'x'; MAX_SUBNEGOTIATION + 1]);
    // A literal escaped FF followed by SE-like data cannot end discard.
    overflow.extend([FF, FF, 240, b'b', FF, 240, 3]);
    assert_eq!(decode(&overflow, 1), [Event::Malformed, Event::Data(3)]);
    let malformed = [FF, 250, COM_PORT, 5, FF, 251, 0, 1, FF, 240, 2];
    assert_eq!(decode(&malformed, 1), [Event::Malformed, Event::Data(2)]);
    let mut d = Decoder::default();
    d.feed(&[FF, 250, COM_PORT, 1], |_| panic!("incomplete SB"));
    assert!(!d.finish());
    assert!(d.finish());
}
fn accept(n: &mut Negotiation, bytes: &[u8]) -> Vec<u8> {
    let mut replies = vec![];
    for event in decode(bytes, 1) {
        let Event::Option { verb, option } = event else {
            panic!("not an option")
        };
        replies.extend(n.receive(verb, option));
    }
    replies
}
#[test]
fn passive_and_simultaneous_negotiation_are_idempotent() {
    for simultaneously in [false, true] {
        let mut client = Negotiation::new(Role::Client);
        let mut server = Negotiation::new(Role::Server);
        let a = client.start();
        let b = if simultaneously {
            server.start()
        } else {
            vec![]
        };
        let c = accept(&mut server, &a);
        let d = accept(&mut client, &b);
        let e = accept(&mut client, &c);
        let f = accept(&mut server, &d);
        assert_eq!((e, f), (vec![], vec![]));
        assert!(client.ready() && server.ready());
        assert!(accept(&mut server, &a).is_empty());
        assert!(accept(&mut client, &b).is_empty());
    }
    let mut n = Negotiation::new(Role::Client);
    n.start();
    assert_eq!(n.receive(Verb::Will, 99), [FF, 254, 99]);
    assert!(n.receive(Verb::Will, 99).is_empty());
    assert!(n.receive(Verb::Dont, COM_PORT).is_empty());
    assert!(n.refused());
    assert!(!n.ready());
}
#[test]
fn high_baud_rate_uses_full_u32_wire_and_exact_ack() {
    for rate in [4_000_001_u32, 12_000_000, u32::MAX] {
        let request = Command::Baud(rate);
        let mut decoded = vec![1];
        decoded.extend_from_slice(&rate.to_be_bytes());
        assert_eq!(Command::decode(Role::Server, &decoded), Ok(request.clone()));
        assert_eq!(request.check_config_reply(&Command::Baud(rate)), Ok(()));
        assert_eq!(
            request.check_config_reply(&Command::Baud(rate - 1)),
            Err(WireError::Refused)
        );
        let bytes = request.encode(Role::Client).unwrap();
        if rate == u32::MAX {
            assert_eq!(
                bytes,
                [
                    FF, 250, COM_PORT, 1, FF, FF, FF, FF, FF, FF, FF, FF, FF, 240
                ]
            );
        }
    }
}

#[test]
fn actual_framing_response_and_wire_roles() {
    let request = Command::Baud(0x0000_ff00);
    let bytes = request.encode(Role::Client).unwrap();
    assert_eq!(bytes, [FF, 250, COM_PORT, 1, 0, 0, FF, FF, 0, FF, 240]);
    assert_eq!(
        Command::decode(Role::Server, &[1, 0, 0, FF, 0]),
        Ok(request.clone())
    );
    assert!(Command::decode(Role::Client, &[1, 0, 0, FF, 0]).is_err());
    assert!(Command::decode(Role::Client, &[102, 4]).is_err());
    assert!(Command::decode(Role::Client, &[105]).is_err());
    assert_eq!(
        request.check_config_reply(&Command::Baud(115_200)),
        Err(WireError::Refused)
    );
    assert_eq!(
        request.check_config_reply(&Command::StopSize(1)),
        Err(WireError::UnexpectedReply)
    );
    assert_eq!(
        Command::Baud(0).check_config_reply(&Command::Baud(115_200)),
        Ok(())
    );
    assert_eq!(
        Command::Baud(0).check_config_reply(&Command::Baud(0)),
        Err(WireError::Refused)
    );
    assert_eq!(
        Command::decode(Role::Client, &[104, 3]),
        Ok(Command::StopSize(3))
    );
    assert!(encode_subnegotiation(COM_PORT, &[0; MAX_SUBNEGOTIATION + 1]).is_err());
}
