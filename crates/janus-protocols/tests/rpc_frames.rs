use janus_protocols::rpc::{FrameError, RpcDecoder, RpcFrame};

// Frozen ComBridge libs/protocol_rust/rpc/src/frame.rs parser test inputs,
// with expected wrapping sums written out independently of Janus.
const G: &[u8] = &[0xaa, 0x11, 2, 0x80, b'G', 0xc7];
const TEST: &[u8] = &[0xaa, 0x11, 6, 0x84, 4, b'T', b'e', b's', b't', 0x28];
const PART: &[u8] = &[0xaa, 0x11, 6, 0x40, b'G', 5, 10, 1, 2, 0x99];
const LAST: &[u8] = &[0xaa, 0x11, 5, 0xc0, b'G', 5, 1, 2, 0x0f];

#[test]
fn legacy_vectors_at_every_split() {
    for (wire, key, invoke, index, params) in [
        (G, b"G".as_slice(), None, None, &[][..]),
        (TEST, b"Test", None, None, &[]),
        (PART, b"G", Some(5), Some(10), &[1, 2]),
        (LAST, b"G", Some(5), None, &[1, 2]),
    ] {
        for split in 0..=wire.len() {
            let mut decoder = RpcDecoder::default();
            let mut events = decoder.feed(&wire[..split]);
            events.extend(decoder.feed(&wire[split..]));
            assert_eq!(events.len(), 1);
            let frame = events.pop().unwrap().unwrap();
            assert_eq!(frame.key, key);
            assert_eq!(frame.params, params);
            assert_eq!((frame.invoke, frame.index), (invoke, index));
            assert_eq!(frame.encode().unwrap(), wire);
            decoder.finish().unwrap();
        }
    }
}

#[test]
fn checksum_and_layout_errors_recover_without_swallowing_next_header() {
    let mut decoder = RpcDecoder::default();
    let bad = &[0xaa, 0x11, 2, 0x80, b'G', 0xff][..];
    let missing_index = &[0xaa, 0x11, 2, 0x40, b'G', 0x87][..];
    let long_key = &[0xaa, 0x11, 2, 0x84, 32, 0xa4][..];
    // Corrupted length consumes first byte of next header.
    let overlap = &[0xaa, 0x11, 2, 0x80, b'G'][..];
    let events = decoder.feed(
        &[
            &[0, 1, 0xaa][..],
            bad,
            missing_index,
            long_key,
            overlap,
            G,
            TEST,
        ]
        .concat(),
    );
    assert_eq!(events.len(), 6);
    assert_eq!(events[0], Err(FrameError::BadChecksum));
    assert_eq!(events[1], Err(FrameError::InvalidLayout));
    assert_eq!(events[2], Err(FrameError::InvalidKey));
    assert_eq!(events[3], Err(FrameError::BadChecksum));
    assert_eq!(events[4].as_ref().unwrap().key, b"G");
    assert_eq!(events[5].as_ref().unwrap().key, b"Test");
    decoder.finish().unwrap();
}

#[test]
fn independent_streams_and_gaps() {
    let mut a = RpcDecoder::default();
    let mut b = RpcDecoder::default();
    assert!(a.feed(&PART[..5]).is_empty());
    assert!(b.feed(&PART[5..]).is_empty());
    b.finish().unwrap();
    assert_eq!(a.finish(), Err(FrameError::Truncated));
    assert!(a.feed(&PART[5..]).is_empty());
    assert_eq!(a.feed(G).len(), 1);
}

#[test]
fn builder_defaults_and_wire_limits() {
    let cmd = RpcFrame::command(b"G", None, None, &[]).unwrap();
    assert_eq!(cmd.encode().unwrap(), [0xaa, 0x11, 2, 0x9a, b'G', 0xe1]);
    let mut nested = RpcFrame::command(b"Test", Some(1), Some(2), PART).unwrap();
    assert_eq!(nested.type_key, 0x5e);
    assert_eq!(
        RpcDecoder::default().feed(&nested.encode().unwrap()),
        [Ok(nested.clone())]
    );
    nested.index = None;
    assert_eq!(nested.encode(), Err(FrameError::InvalidLayout));
    assert_eq!(
        RpcFrame::command(&[], None, None, &[]),
        Err(FrameError::InvalidKey)
    );
    assert_eq!(
        RpcFrame::command(&[1; 32], None, None, &[]),
        Err(FrameError::InvalidKey)
    );
    assert_eq!(
        RpcFrame::command(b"G", None, None, &[0; 234])
            .unwrap()
            .encode()
            .unwrap()
            .len(),
        240
    );
    assert_eq!(
        RpcFrame::command(b"G", None, None, &[0; 235]),
        Err(FrameError::TooLong)
    );
    let mut wire = vec![0xaa, 0x11, 255, 0x80, b'G'];
    wire.resize(258, 0);
    wire.push(0xc7);
    let mut decoder = RpcDecoder::default();
    let frames = decoder.feed(&wire.repeat(32));
    assert_eq!(frames.len(), 32);
    for frame in frames {
        assert_eq!(frame.unwrap().params.len(), 253);
    }
    decoder.finish().unwrap();
}
