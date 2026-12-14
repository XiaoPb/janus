use super::*;

fn wire(dtype: u8, mask: u8, mode: u8, body: &[u8]) -> Vec<u8> {
    let mut payload = vec![1, dtype, 0, 0, 0, mask, mode, body.len() as u8];
    payload.extend_from_slice(body);
    encode_command(11, &payload).unwrap()
}

#[test]
fn plain_reference_field_order_and_splits() {
    // gh-uprotocol/src/data/mod.rs::plain_record, noncontiguous two-channel mask.
    let body = [
        7, 0, 1, 0, 2, 0, 3, 0, 1, 2, 3, 0, 4, 5, 6, 15, 0, 0, 0, 0, 18, 0, 0, 0,
    ];
    let frame = wire(7, 0x11, 0, &body);
    for split in 0..=frame.len() {
        let mut d = Decoder::default();
        let mut out = d.push_decoded(&frame[..split]);
        out.extend(d.push_decoded(&frame[split..]));
        assert_eq!(out.len(), 1);
        let row = &out[0].records[0];
        assert_eq!(row.frame_id, 7);
        assert_eq!(row.header.channel_mask, 0x11);
        assert_eq!(
            row.fields,
            [
                ("f1.raw[0]".into(), 66051.),
                ("f1.raw[1]".into(), 263430.),
                ("f1.agc[0]".into(), 15.),
                ("f1.agc[1]".into(), 4608.),
                ("f1.gs[x]".into(), 1.),
                ("f1.gs[y]".into(), 2.),
                ("f1.gs[z]".into(), 3.)
            ]
        );
        d.finish().unwrap();
    }
}

#[test]
fn delta_wrap_loss_crc_and_reseed() {
    // gh-uprotocol/src/data/zip.rs::decode_doc_example.
    let seed = wire(0, 3, 3, &[255, 0, 0, 3, 232, 0, 0, 7, 208, 0]);
    let delta = wire(0, 3, 1, &[0, 3, 0, 5, 26, 0]);
    let mut d = Decoder::default();
    assert_eq!(d.push_decoded(&delta)[0].kind, FrameKind::Malformed(11));
    let out = d.push_decoded(&[seed.clone(), delta.clone()].concat());
    assert_eq!(
        out[1].records[0].fields,
        [("f1.raw[0]".into(), 1005.), ("f1.raw[1]".into(), 1990.)]
    );
    assert_eq!(d.stats().lost_frames, 0);
    assert_eq!(
        d.push_decoded(&wire(0, 3, 1, &[2, 3, 0, 5, 26, 0]))[0].kind,
        FrameKind::Malformed(11)
    );
    d.push_decoded(&seed);
    let mut bad = delta.clone();
    bad[6] ^= 1;
    assert!(d.push_decoded(&bad).is_empty());
    assert_eq!(d.crc_errors, 1);
    assert_eq!(d.push_decoded(&delta)[0].kind, FrameKind::Malformed(11));
    assert_eq!(d.push_decoded(&seed)[0].records.len(), 1);
}

#[test]
fn splice_sequence_recovery_and_signed_result() {
    let first = wire(2, 1, 8, &[9, 0, 0]);
    let last = wire(
        2,
        1,
        0x30,
        &[0, 42, 10, 3, 1, 0, 0, 0, 0x85, 255, 255, 255, 255],
    );
    let mut d = Decoder::default();
    assert_eq!(d.push_decoded(&last)[0].kind, FrameKind::Malformed(11));
    assert!(d.push_decoded(&first)[0].records.is_empty());
    assert_eq!(d.push_decoded(&first)[0].kind, FrameKind::Malformed(11));
    d.push_decoded(&first);
    assert_eq!(d.finish(), Err(crate::CodecError::IncompleteFrame));
    let out = d.push_decoded(&[first, last].concat());
    let r = &out[1].records[0];
    assert_eq!(r.flags[3], 1);
    assert_eq!(
        r.fields,
        [("f1.raw[0]".into(), 42.), ("f1.algo[5]".into(), -1.)]
    );
    d.finish().unwrap();
}

#[test]
fn strict_lengths_fifo_and_event_no_ack() {
    let mut d = Decoder::default();
    assert!(encode_command(11, &[0; 234]).is_err());
    assert!(d.push_decoded(&[0xaa, 0x11, 11, 234]).is_empty());
    assert_eq!(d.bad_lengths, 1);
    for bad in [
        wire(0, 1, 0, &[0, 0]),
        wire(0, 1, 0, &[0, 0, 0, 0, 1, 1, 0]),
        encode_command(11, &[1, 0, 0, 0, 0, 1, 0, 8, 9, 0, 0, 0, 2, 0]).unwrap(),
    ] {
        assert_eq!(d.push_decoded(&bad)[0].kind, FrameKind::Malformed(11));
    }
    let frames = d.push_decoded(
        &[
            wire(0, 1, 4, &[8, 19, 0]),
            encode_command(22, &[1, 2, 3]).unwrap(),
        ]
        .concat(),
    );
    assert_eq!(frames[0].records[0].fields, [("f1.fifo_id[0]".into(), 19.)]);
    assert_eq!(frames[1].event, Some((3, 258)));
    assert_eq!(encode_command(25, &[1]).unwrap(), version_query());
}

#[test]
fn compressed_agc_padding_and_invalid_layout() {
    let mut d = Decoder::default();
    let seed = wire(4, 1, 3, &[8, 0, 0, 0, 12, 50, 0, 0, 0, 0]);
    let delta = wire(4, 1, 1, &[9, 2, 0, 2, 2, 0x12, 0, 0]);
    let frames = d.push_decoded(&[seed.clone(), delta.clone()].concat());
    assert_eq!(
        frames[1].records[0].fields,
        [("f1.raw[0]".into(), 14.), ("f1.agc[0]".into(), 48.)]
    );
    d.push_decoded(&seed);
    assert_eq!(
        d.push_decoded(&wire(4, 2, 1, &[9, 2, 0, 2, 2, 0x12, 0, 0]))[0].kind,
        FrameKind::Malformed(11)
    );
    assert_eq!(d.push_decoded(&delta)[0].kind, FrameKind::Malformed(11));
}

#[test]
fn mixed_envelopes_preserve_error_order() {
    let event = encode_command(22, &[1, 2, 3]).unwrap();
    let mut corrupt = event.clone();
    corrupt[4] ^= 1;
    let out = Decoder::default()
        .push_results(&[event.clone(), corrupt, vec![0xaa, 0x11, 11, 234], event].concat());
    assert!(matches!(
        &out[..],
        [
            Ok(_),
            Err(crate::CodecError::InvalidFrame),
            Err(crate::CodecError::FrameTooLong),
            Ok(_)
        ]
    ));
}

#[test]
fn plotted_channels_exclude_identifiers_and_register_words() {
    let mut d = Decoder::default();
    let fifo = wire(4, 1, 4, &[0, 19, 2, 0, 0, 0, 0]);
    let data = wire(4, 1, 0, &[0, 0, 0, 0, 19, 2, 0, 0, 0, 0]);
    let events = d.push_decoded(&[fifo, data].concat());
    let fifo = &events[0].records[0];
    assert_eq!(fifo.fields.len(), 2);
    assert_eq!(fifo.signal_fields().count(), 0);
    let raw = &events[1].records[0];
    assert_eq!(
        raw.signal_fields().cloned().collect::<Vec<_>>(),
        [("f1.raw[0]".to_owned(), 19.)]
    );
    assert!(!raw.is_plottable(2));
    assert_eq!(raw.function_name(), Some("HR"));
    assert_eq!(function_name(200), None);
}

#[test]
fn loss_on_one_function_does_not_poison_another_baseline() {
    let mut d = Decoder::default();
    let seed = |id, v| {
        encode_command(
            11,
            &[id, 0, 0, 0, 0, 3, 3, 10, 255, 0, 0, 0, v, 0, 0, 0, v, 0],
        )
        .unwrap()
    };
    let delta =
        |id, frame| encode_command(11, &[id, 0, 0, 0, 0, 3, 1, 6, frame, 3, 0, 5, 26, 0]).unwrap();
    let frames = d.push_decoded(
        &[
            seed(1, 50),
            seed(6, 100),
            delta(1, 1),
            delta(6, 0),
            delta(1, 2),
            seed(1, 60),
            delta(6, 1),
        ]
        .concat(),
    );
    assert_eq!(frames[2].kind, FrameKind::Malformed(11));
    assert_eq!(
        frames[3].records[0].fields,
        [("f6.raw[0]".into(), 105.), ("f6.raw[1]".into(), 90.)]
    );
    assert_eq!(frames[4].kind, FrameKind::Malformed(11));
    assert_eq!(frames[5].records[0].fields[0].1, 60.);
    assert_eq!(
        frames[6].records[0].fields,
        [("f6.raw[0]".into(), 110.), ("f6.raw[1]".into(), 80.)]
    );
}

#[test]
fn all_declared_groups_keep_sparse_ordinals_and_omit_unreported_fields() {
    // Independent table for reference §5.2: all optional sections, mask
    // 0x33 means 4 raw channels, not 6 and not the total # of signals.
    let mut body = vec![47];
    for axis in [-3i16, 1, 2, -4, 5, 6] {
        body.extend(axis.to_be_bytes());
    }
    for i in 1..=8 {
        body.extend([0, 1, i]);
    }
    for i in 0..4 {
        body.extend([0xa0, 3, 0, i]);
    }
    for i in 0..4 {
        body.extend([i, 0, 0, 2]);
    }
    for i in 0..4 {
        body.extend([0x80, 1, i]);
    }
    body.extend([5, 0x81, 0xff, 0xff, 0xff, 0xff]);
    let packet = wire(0x7f, 0x33, 0, &body);
    let mut d = Decoder::default();
    let out = d.push_decoded(&packet);
    let row = &out[0].records[0];
    assert_eq!(row.header.channel_mask.count_ones(), 4);
    assert_eq!(row.signal_fields().count(), 4 + 4 + 4 + 4 + 3 + 3 + 1);
    assert_eq!((0..row.fields.len()).filter(|&i| row.is_agc(i)).count(), 4);
    for (name, value) in [
        ("f1.raw[3]", 196611.),
        ("f1.agc[3]", 33554435.),
        ("f1.gs[x]", -3.),
        ("f1.gyro[x]", -4.),
        ("f1.cap[3]", 260.),
        ("f1.temp[0]", 261.),
        ("f1.amb[3]", 8388867.),
        ("f1.algo[1]", -1.),
    ] {
        assert!(row.fields.contains(&(name.into(), value)));
    }
    assert!(!row.fields.iter().any(|(k, _)| k == "f1.algo[0]"));
    assert_eq!(
        d.push_decoded(&wire(0x7f, 0x33, 0, &body[..body.len() - 9]))[0].kind,
        FrameKind::Malformed(11)
    );
}

#[test]
fn zipped_ambient_is_absolute_and_agc_delta_is_not_raw() {
    let seed = wire(12, 1, 3, &[47, 0, 0, 0, 30, 10, 0, 0, 0, 0, 0, 250, 0]);
    let delta = wire(12, 1, 1, &[48, 2, 0, 0x11, 2, 0x05, 0, 0, 0, 1, 0]);
    let out = Decoder::default().push_decoded(&[seed, delta].concat());
    let row = &out[1].records[0];
    assert_eq!(
        row.fields,
        [
            ("f1.raw[0]".into(), 29.),
            ("f1.agc[0]".into(), 15.),
            ("f1.amb[0]".into(), 1.)
        ]
    );
    assert!(row.is_agc(1));
    assert!(!row.is_agc(0));
    assert!(!row.is_agc(2));
}

#[test]
fn soft_agc_flag_is_only_metadata_for_compressed_non_ecg() {
    for (function, mode, expected) in [(1, 3, 42), (1, 0, 0), (7, 3, 0)] {
        let packet = encode_command(
            11,
            &[
                function, 0, 0, 0, 0, 1, mode, 11, 7, 0, 0, 0, 2, 5, 0, 42, 0, 0, 0,
            ],
        )
        .unwrap();
        let out = Decoder::default().push_decoded(&packet);
        let row = &out[0].records[0];
        assert_eq!(row.flags[0], expected);
        assert_eq!(row.fields.len(), 1);
    }
}

#[test]
fn alternate_absolute_delta_packets_reseed_without_changing_layout() {
    let seed = |frame, value| wire(0, 1, 3, &[frame, 0, 0, 0, value, 0]);
    let delta = |frame| wire(0, 1, 1, &[frame, 2, 0, 5, 0]);
    let mut d = Decoder::default();
    let frames = d.push_decoded(&[seed(254, 20), delta(255), seed(0, 100), delta(1)].concat());
    assert_eq!(
        frames
            .iter()
            .map(|f| f.records[0].fields[0].1)
            .collect::<Vec<_>>(),
        [20., 25., 100., 105.]
    );
    assert_eq!(d.stats().lost_frames, 0);
    // Different absolute bit between fragments of a *single* packet must fail.
    let first = wire(0, 1, 0x0b, &[2, 0, 0]);
    let last = wire(0, 1, 0x31, &[0, 22, 0]);
    assert!(d.push_decoded(&first)[0].records.is_empty());
    assert_eq!(d.push_decoded(&last)[0].kind, FrameKind::Malformed(11));
    assert_eq!(d.push_decoded(&delta(2))[0].kind, FrameKind::Malformed(11));
}
