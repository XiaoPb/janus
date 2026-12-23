use janus_protocols::modbus::{Mode, ReadFunction::*, ReadRequest, Reply, ReplyDecoder};

fn request(function: janus_protocols::modbus::ReadFunction, quantity: u16) -> ReadRequest {
    ReadRequest {
        unit: 1,
        function,
        address: 0,
        quantity,
    }
}
fn tcp(id: u16, unit: u8, pdu: &[u8]) -> Vec<u8> {
    let mut f = id.to_be_bytes().to_vec();
    f.extend([0, 0]);
    f.extend(((pdu.len() + 1) as u16).to_be_bytes());
    f.push(unit);
    f.extend(pdu);
    f
}
fn rtu(payload: &[u8]) -> Vec<u8> {
    let mut f = payload.to_vec();
    let mut crc = 0xffffu16;
    for b in payload {
        crc ^= *b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            };
        }
    }
    f.extend(crc.to_le_bytes());
    f
}
#[test]
fn request_wire_and_limits() {
    let q = request(HoldingRegisters, 10);
    assert_eq!(
        q.encode(Mode::Rtu, 0xcafe).unwrap(),
        [1, 3, 0, 0, 0, 10, 0xc5, 0xcd]
    );
    assert_eq!(
        q.encode(Mode::Tcp, 0xcafe).unwrap(),
        [0xca, 0xfe, 0, 0, 0, 6, 1, 3, 0, 0, 0, 10]
    );
    for (f, max, code) in [
        (Coils, 2000, 1),
        (DiscreteInputs, 2000, 2),
        (HoldingRegisters, 125, 3),
        (InputRegisters, 125, 4),
    ] {
        assert_eq!(f.code(), code);
        assert!(request(f, max).validate(Mode::Rtu).is_ok());
        assert!(request(f, max + 1).validate(Mode::Tcp).is_err());
        assert!(request(f, 0).validate(Mode::Rtu).is_err());
    }
    let mut q = request(Coils, 1);
    q.address = u16::MAX;
    assert!(q.validate(Mode::Tcp).is_ok());
    q.quantity = 2;
    assert!(q.validate(Mode::Tcp).is_err());
    q.quantity = 1;
    for unit in [0, 248, 254] {
        q.unit = unit;
        assert!(q.validate(Mode::Tcp).is_err());
        assert!(q.validate(Mode::Rtu).is_err());
    }
    q.unit = 255;
    assert!(q.validate(Mode::Tcp).is_ok());
    assert!(q.validate(Mode::Rtu).is_err());
}
#[test]
fn tcp_fragmented_stale_and_exact_words() {
    let req = request(InputRegisters, 2);
    let stale = tcp(7, 1, &[4, 4, 0, 1, 0, 2]);
    let actual = tcp(8, 1, &[4, 4, 0x80, 1, 0xff, 0xff]);
    let mut stream = stale.repeat(100);
    stream.extend(&actual);
    let mut d = ReplyDecoder::new(Mode::Tcp, req, 8).unwrap();
    let last = stream.pop().unwrap();
    assert_eq!(d.push(&stream).unwrap(), None);
    assert_eq!(
        d.push(&[last]).unwrap(),
        Some(Reply::Registers(vec![0x8001, 0xffff]))
    );
    assert!(d.push(&actual).is_err());
}
#[test]
fn tcp_header_and_matching_validation() {
    let req = request(Coils, 9);
    let good = tcp(1, 1, &[1, 2, 0x81, 1]);
    let mut d = ReplyDecoder::new(Mode::Tcp, req, 1).unwrap();
    for byte in &good[..good.len() - 1] {
        assert_eq!(d.push(&[*byte]).unwrap(), None);
    }
    assert_eq!(
        d.push(&good[good.len() - 1..]).unwrap(),
        Some(Reply::Bits(vec![
            true, false, false, false, false, false, false, true, true
        ]))
    );
    let mut bad_proto = good.clone();
    bad_proto[3] = 1;
    let mut zero_len = good.clone();
    zero_len[5] = 0;
    let mut big_len = good.clone();
    big_len[4] = 1;
    for bad in [
        bad_proto,
        zero_len,
        big_len,
        tcp(1, 2, &[1, 2, 0x81, 1]),
        tcp(1, 1, &[2, 2, 0x81, 1]),
        tcp(1, 1, &[1, 2, 0x81, 3]),
        tcp(1, 1, &[1, 1, 0x81]),
        tcp(1, 1, &[1, 2, 0x81, 1, 0]),
        tcp(1, 1, &[0x81, 2, 0]),
    ] {
        let mut d = ReplyDecoder::new(Mode::Tcp, req, 1).unwrap();
        assert!(d.push(&bad).is_err(), "{bad:?}");
        assert!(d.push(&good).is_err());
    }
    let mut d = ReplyDecoder::new(Mode::Tcp, req, 1).unwrap();
    assert_eq!(
        d.push(&tcp(1, 1, &[0x81, 2])).unwrap(),
        Some(Reply::Exception(2))
    );
}
#[test]
fn rtu_fragmentation_errors_and_exception() {
    let req = request(HoldingRegisters, 2);
    let good = rtu(&[1, 3, 4, 0xab, 0xcd, 0x12, 0x34]);
    let mut d = ReplyDecoder::new(Mode::Rtu, req, 44).unwrap();
    for b in &good[..good.len() - 1] {
        assert_eq!(d.push(&[*b]).unwrap(), None);
    }
    assert_eq!(
        d.push(&good[good.len() - 1..]).unwrap(),
        Some(Reply::Registers(vec![0xabcd, 0x1234]))
    );
    let mut bad_crc = good.clone();
    bad_crc[4] ^= 1;
    for bad in [
        bad_crc,
        rtu(&[2, 3, 4, 0xab, 0xcd, 0x12, 0x34]),
        rtu(&[1, 4, 4, 0xab, 0xcd, 0x12, 0x34]),
        rtu(&[1, 3, 2, 0xab, 0xcd]),
        good.repeat(2),
        rtu(&[1, 0x83, 2, 0]),
    ] {
        let mut d = ReplyDecoder::new(Mode::Rtu, req, 0).unwrap();
        assert!(d.push(&bad).is_err(), "{bad:?}");
    }
    let mut d = ReplyDecoder::new(Mode::Rtu, req, 0).unwrap();
    assert_eq!(
        d.push(&rtu(&[1, 0x83, 2])).unwrap(),
        Some(Reply::Exception(2))
    );
}
#[test]
fn bit_padding_and_maximal_reply() {
    let req = request(DiscreteInputs, 2000);
    let mut pdu = vec![2, 250];
    pdu.extend([0xff; 250]);
    let mut d = ReplyDecoder::new(Mode::Tcp, req, 1).unwrap();
    assert_eq!(
        d.push(&tcp(1, 1, &pdu)).unwrap(),
        Some(Reply::Bits(vec![true; 2000]))
    );
    let mut body = vec![1];
    body.extend(pdu);
    let mut d = ReplyDecoder::new(Mode::Rtu, req, 1).unwrap();
    assert_eq!(
        d.push(&rtu(&body)).unwrap(),
        Some(Reply::Bits(vec![true; 2000]))
    );
    let mut d = ReplyDecoder::new(Mode::Rtu, request(Coils, 1), 0).unwrap();
    assert!(d.push(&rtu(&[1, 1, 1, 0xff])).is_err());
}

#[test]
fn tcp_stale_validation_and_trailing_frames() {
    let req = request(HoldingRegisters, 1);
    let matching = tcp(3, 1, &[3, 2, 0x12, 0x34]);
    let stale = tcp(2, 1, &[3, 2, 0xaa, 0xbb]);
    let mut combined = matching.clone();
    combined.extend(&stale);
    let mut d = ReplyDecoder::new(Mode::Tcp, req, 3).unwrap();
    assert_eq!(
        d.push(&combined).unwrap(),
        Some(Reply::Registers(vec![0x1234]))
    );
    for malformed in [
        tcp(2, 1, &[3, 1, 0xff]),
        tcp(2, 1, &[3, 2, 0xff]),
        tcp(2, 1, &[0x83, 1, 2]),
        tcp(2, 0, &[3, 2, 0, 0]),
    ] {
        let mut stream = malformed;
        stream.extend(&matching);
        let mut d = ReplyDecoder::new(Mode::Tcp, req, 3).unwrap();
        assert!(d.push(&stream).is_err());
    }
    for extra in [&matching[..], &stale[..5]] {
        let mut stream = matching.clone();
        stream.extend(extra);
        let mut d = ReplyDecoder::new(Mode::Tcp, req, 3).unwrap();
        assert!(d.push(&stream).is_err());
    }
}

#[test]
fn tcp_future_or_zero_tid_fails_closed_even_with_current_reply() {
    let req = request(HoldingRegisters, 1);
    let matching = tcp(3, 1, &[3, 2, 0x12, 0x34]);
    assert!(ReplyDecoder::new(Mode::Tcp, req, 0).is_err());
    for tid in [0, 4, u16::MAX] {
        let foreign = tcp(tid, 1, &[3, 2, 0xaa, 0xbb]);
        let mut stream = foreign.clone();
        stream.extend(&matching);
        let mut d = ReplyDecoder::new(Mode::Tcp, req, 3).unwrap();
        assert!(d.push(&stream).is_err(), "unissued transaction {tid}");
        assert!(d.push(&matching).is_err());
        let mut stream = matching.clone();
        stream.extend(&foreign);
        let mut d = ReplyDecoder::new(Mode::Tcp, req, 3).unwrap();
        assert!(
            d.push(&stream).is_err(),
            "trailing unissued transaction {tid}"
        );
    }
}
