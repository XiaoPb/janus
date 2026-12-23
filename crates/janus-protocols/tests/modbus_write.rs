use janus_protocols::modbus::{
    Mode, Operation, Reply, ReplyDecoder, WriteAck, WriteRequest, WriteValues::*,
};

fn req(values: janus_protocols::modbus::WriteValues) -> WriteRequest {
    WriteRequest {
        unit: 1,
        address: 0x1234,
        values,
    }
}
fn tcp(id: u16, pdu: &[u8]) -> Vec<u8> {
    let mut b = id.to_be_bytes().to_vec();
    b.extend([0, 0]);
    b.extend(((pdu.len() + 1) as u16).to_be_bytes());
    b.push(1);
    b.extend(pdu);
    b
}
fn rtu(pdu: &[u8]) -> Vec<u8> {
    let mut b = vec![1];
    b.extend(pdu);
    let mut crc = 0xffffu16;
    for octet in &b {
        crc ^= u16::from(*octet);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            };
        }
    }
    b.extend(crc.to_le_bytes());
    b
}
#[test]
fn exact_requests_and_ack_all_functions() {
    for (values, pdu, echo) in [
        (SingleCoil(true), vec![5, 0x12, 0x34, 0xff, 0], 0xff00),
        (SingleCoil(false), vec![5, 0x12, 0x34, 0, 0], 0),
        (
            SingleRegister(0xffff),
            vec![6, 0x12, 0x34, 0xff, 0xff],
            0xffff,
        ),
        (
            MultipleCoils(vec![
                true, false, false, false, false, false, false, true, true,
            ]),
            vec![15, 0x12, 0x34, 0, 9, 2, 0x81, 1],
            9,
        ),
        (
            MultipleRegisters(vec![0x8001, 0xabcd]),
            vec![16, 0x12, 0x34, 0, 2, 4, 0x80, 1, 0xab, 0xcd],
            2,
        ),
    ] {
        let q = req(values);
        assert_eq!(q.function(), pdu[0]);
        let op = Operation::Write(q.clone());
        assert_eq!(op.unit(), 1);
        assert_eq!(op.address(), 0x1234);
        assert_eq!(op.function(), pdu[0]);
        assert_eq!(op.encode(Mode::Tcp, 7).unwrap(), tcp(7, &pdu));
        assert_eq!(op.encode(Mode::Rtu, 0).unwrap(), rtu(&pdu));
        let ack = &pdu[..5];
        for (mode, frame) in [(Mode::Tcp, tcp(7, ack)), (Mode::Rtu, rtu(ack))] {
            for split in 0..frame.len() {
                let mut d = ReplyDecoder::new_operation(mode, op.clone(), 7).unwrap();
                assert_eq!(d.push(&frame[..split]).unwrap(), None);
                assert_eq!(
                    d.push(&frame[split..]).unwrap(),
                    Some(Reply::WriteAck(WriteAck {
                        function: pdu[0],
                        address: 0x1234,
                        echo
                    }))
                );
                assert!(d.push(&frame).is_err());
            }
        }
    }
}
#[test]
fn limits_and_no_address_wrap() {
    for (values, max) in [
        (MultipleCoils(vec![true; 1968]), 1968),
        (MultipleRegisters(vec![0xffff; 123]), 123),
    ] {
        let mut q = req(values);
        assert_eq!(q.quantity(), max);
        assert!(q.encode(Mode::Tcp, 7).unwrap().len() <= 260);
        assert!(q.encode(Mode::Rtu, 0).unwrap().len() <= 256);
        q.address = (65536 - max) as u16;
        assert!(q.validate(Mode::Rtu).is_ok());
        q.address += 1;
        assert!(q.validate(Mode::Rtu).is_err());
    }
    for values in [
        MultipleCoils(vec![]),
        MultipleRegisters(vec![]),
        MultipleCoils(vec![false; 1969]),
        MultipleRegisters(vec![0; 124]),
    ] {
        assert!(req(values).validate(Mode::Tcp).is_err());
    }
    let mut q = req(SingleCoil(false));
    q.address = u16::MAX;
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
fn exact_ack_rejects_mismatch_and_noise() {
    let op = Operation::Write(req(MultipleRegisters(vec![1, 2])));
    let good = [16, 0x12, 0x34, 0, 2];
    for bad in [
        vec![16, 0x12, 0x35, 0, 2],
        vec![16, 0x12, 0x34, 0, 1],
        vec![15, 0x12, 0x34, 0, 2],
        vec![16, 0x12, 0x34, 0, 2, 0],
    ] {
        for (mode, frame) in [(Mode::Tcp, tcp(7, &bad)), (Mode::Rtu, rtu(&bad))] {
            let mut d = ReplyDecoder::new_operation(mode, op.clone(), 7).unwrap();
            assert!(d.push(&frame).is_err(), "{frame:?}");
        }
    }
    let mut badcrc = rtu(&good);
    badcrc[7] ^= 1;
    for frame in [badcrc, rtu(&good).repeat(2)] {
        let mut d = ReplyDecoder::new_operation(Mode::Rtu, op.clone(), 7).unwrap();
        assert!(d.push(&frame).is_err());
    }
    for (mode, frame) in [
        (Mode::Tcp, tcp(7, &[0x90, 2])),
        (Mode::Rtu, rtu(&[0x90, 2])),
    ] {
        let mut d = ReplyDecoder::new_operation(mode, op.clone(), 7).unwrap();
        assert_eq!(d.push(&frame).unwrap(), Some(Reply::Exception(2)));
    }
}
#[test]
fn stale_write_ack_shapes_checked() {
    let op = Operation::Write(req(SingleRegister(0xabcd)));
    let matched = tcp(7, &[6, 0x12, 0x34, 0xab, 0xcd]);
    for stale in [
        tcp(6, &[5, 0, 1, 0xff, 0]),
        tcp(6, &[15, 0, 1, 0, 1]),
        tcp(6, &[0x90, 2]),
        tcp(6, &[3, 2, 0, 1]),
    ] {
        let mut bytes = stale;
        bytes.extend(&matched);
        let mut d = ReplyDecoder::new_operation(Mode::Tcp, op.clone(), 7).unwrap();
        assert_eq!(
            d.push(&bytes).unwrap(),
            Some(Reply::WriteAck(WriteAck {
                function: 6,
                address: 0x1234,
                echo: 0xabcd
            }))
        );
    }
    for stale in [
        tcp(6, &[5, 0, 1, 0, 1]),
        tcp(6, &[15, 0, 1, 0, 0]),
        tcp(6, &[16, 0xff, 0xff, 0, 2]),
        tcp(0, &[6, 0, 1, 0, 1]),
        tcp(8, &[6, 0, 1, 0, 1]),
    ] {
        let mut bytes = stale;
        bytes.extend(&matched);
        let mut d = ReplyDecoder::new_operation(Mode::Tcp, op.clone(), 7).unwrap();
        assert!(d.push(&bytes).is_err());
    }
}
