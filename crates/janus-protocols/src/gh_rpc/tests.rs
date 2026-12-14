use super::*;
// Generated independently using ComBridge rpc::Package::pack and
// FrameBuilder::build_frame(key, &packed, true, true, 5, 0).
const G: &[u8] = &[
    170, 17, 20, 218, 71, 5, 93, 15, 142, 5, 2, 20, 2, 3, 6, 2, 4, 5, 200, 1, 0, 14, 4, 44,
];
const FW: &[u8] = &[
    170, 17, 14, 222, 2, 70, 87, 5, 33, 52, 18, 26, 255, 93, 2, 1, 2, 100,
];
const VERSION: &[u8] = &[
    170, 17, 18, 222, 15, 71, 72, 51, 88, 95, 71, 101, 116, 86, 101, 114, 115, 105, 111, 110, 5,
    113,
];
#[test]
fn legacy_fixtures() {
    for wire in [G, FW, VERSION] {
        for i in 0..=wire.len() {
            let mut d = GhRpcDecoder::default();
            let mut output = d.feed(&wire[..i]);
            output.extend(d.feed(&wire[i..]));
            assert_eq!(output.len(), 1);
            let m = output.pop().unwrap().unwrap();
            assert_eq!(m.frame.invoke, Some(5));
            assert_eq!(m.frame.encode().unwrap(), wire);
            assert!(!m.is_unknown());
            let p = m.parameters.unwrap();
            if wire == G {
                let s = &m.samples[0];
                assert_eq!((s.id, s.frame_cnt, s.timestamp), (Some(2), 7, Some(100)));
                assert_eq!(s.rawdata, [10]);
                assert_eq!(s.ipd_pa, [-2]);
                assert_eq!(s.gs, [1, 2, -3]);
                assert_eq!(s.fields().len(), 5);
            } else if wire == FW {
                assert_eq!(p[0].values, Values::Unsigned(vec![4660]));
                assert_eq!(p[1].values, Values::Signed(vec![-1]));
                assert_eq!(p[2].values, Values::Unsigned(vec![1, 2]));
            } else {
                assert!(p.is_empty())
            }
        }
    }
}
fn wire(id: u8, i: Option<u8>, data: &[u8]) -> Vec<u8> {
    RpcFrame::command(b"FW", Some(id), i, data)
        .unwrap()
        .encode()
        .unwrap()
}
#[test]
fn groups() {
    let mut d = GhRpcDecoder::default();
    for id in [1, 2] {
        assert!(d.feed(&wire(id, Some(0), &[93, 2, id])).is_empty());
    }
    for id in [2, 1] {
        let m = d.feed(&wire(id, None, &[42])).pop().unwrap().unwrap();
        assert_eq!(m.frame.params, [93, 2, id, 42]);
        assert_eq!(m.indices, [0]);
    }
    for i in [0, 2] {
        assert!(d.feed(&wire(1, Some(0), &[])).is_empty());
        assert_eq!(d.feed(&wire(1, Some(i), &[])), [Err(FragmentOrder)]);
    }
    let t = Instant::now();
    for id in 0..16 {
        assert!(d.feed_at(&wire(id, Some(0), &[]), t).is_empty())
    }
    assert_eq!(d.feed_at(&wire(16, Some(0), &[]), t), [Err(Limit)]);
    assert_eq!(
        d.feed_at(&[], t + Duration::from_secs(5)),
        vec![Err(Expired); 16]
    );
    d.finish().unwrap();
}
#[test]
fn validation() {
    let mut d = GhRpcDecoder::default();
    let mut bad = G.to_vec();
    bad[6] ^= 1;
    assert_eq!(d.feed(&bad), [Err(Frame(FrameError::BadChecksum))]);
    assert_eq!(
        RpcFrame::command(&[0; 32], None, None, &[]),
        Err(FrameError::InvalidKey)
    );
    for bad in [
        &[93, 4, 1][..],
        &[0x9d, 1, 2],
        &[26, 0],
        &[0x9d, 1, 1, 0x5e, 1, 1],
    ] {
        assert!(unpack(bad).is_err());
    }
    assert_eq!(
        unpack(&[0x9d, 1, 2, 93, 1, 3]).unwrap()[0].values,
        Values::Unsigned(vec![2, 3])
    );
    for bad in [
        &[0x80, 0x80, 0x80, 0x80, 16][..],
        &[0],
        &[2, 66],
        &[8, 14],
        &[32, 66],
        &[0x80],
    ] {
        assert!(samples::decode(bad).is_err());
    }
    let s = samples::decode(&[2, 2, 20, 0, 2, 2, 3, 2]).unwrap();
    assert_eq!(s[1].rawdata, [8]);
}

#[test]
fn indexed_chain_wraps_but_is_bounded() {
    let mut d = GhRpcDecoder::default();
    let t = Instant::now();
    for i in (0..=255).cycle().take(MAX_INDEXED_FRAGMENTS) {
        assert!(d.feed_at(&wire(1, Some(i), &[]), t).is_empty());
    }
    assert_eq!(d.feed_at(&wire(1, Some(0), &[]), t), [Err(FragmentOrder)]);
    assert_eq!(d.feed_at(&wire(1, None, &[]), t), [Err(FragmentOrder)]);
    assert!(d.feed_at(&wire(1, None, &[]), t)[0].is_ok());
}

#[test]
fn orphan_tail_blocked_across_chunks() {
    let tail = wire(1, None, &[93, 1, 42]);
    for cause in 0..3 {
        for cut in 0..=tail.len() {
            let mut d = GhRpcDecoder::default();
            let mut t = Instant::now();
            assert!(d.feed_at(&wire(1, Some(0), &[]), t).is_empty());
            match cause {
                0 => {
                    t += Duration::from_secs(5);
                    assert_eq!(d.feed_at(&[], t), [Err(Expired)]);
                }
                1 => assert_eq!(d.feed_at(&wire(1, Some(2), &[]), t), [Err(FragmentOrder)]),
                _ => {
                    let mut bad = wire(1, Some(1), &[]);
                    *bad.last_mut().unwrap() ^= 1;
                    assert_eq!(d.feed_at(&bad, t), [Err(Frame(FrameError::BadChecksum))]);
                }
            }
            assert!(d.feed_at(&wire(2, None, &[]), t)[0].is_ok());
            let mut got = d.feed_at(&tail[..cut], t);
            assert!(d.feed_at(&[], t).is_empty());
            got.extend(d.feed_at(&tail[cut..], t));
            assert_eq!(got, [Err(FragmentOrder)]);
            assert!(d.feed_at(&tail, t)[0].is_ok());
        }
    }
}
#[test]
fn poisoned_routes_bounded_and_reset() {
    let mut d = GhRpcDecoder::default();
    for id in 0..=MAX_BLOCKED as u8 {
        assert_eq!(d.feed(&wire(id, Some(1), &[])), [Err(FragmentOrder)]);
    }
    assert_eq!(d.blocked.routes.len(), MAX_BLOCKED);
    assert_eq!(d.feed(&wire(0, None, &[])), [Err(Limit)]);
    assert!(d.finish().is_err());
    assert!(d.feed(&wire(0, None, &[]))[0].is_ok());
}
