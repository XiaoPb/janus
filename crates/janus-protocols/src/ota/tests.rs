use super::*;
fn image(p: Protocol) -> Vec<u8> {
    let mut data = vec![0; 4096];
    match p {
        Protocol::Smp => {
            data[..4].copy_from_slice(&[61, 184, 243, 150]);
            data[8] = 32;
            data[12..16].copy_from_slice(&4064u32.to_le_bytes());
        }
        Protocol::GoodixNormal => {
            data[4048..4050].copy_from_slice(b"DG");
            data[4052..4056].copy_from_slice(&4048u32.to_le_bytes());
        }
    }
    data
}
#[test]
fn both_drivers_cancel_before_send_and_after_first_ack() {
    for p in [Protocol::Smp, Protocol::GoodixNormal] {
        let img = Image::parse(p, image(p)).unwrap();
        let cancel = AtomicBool::new(true);
        let mut peer = simulator::Peer::new(p);
        assert_eq!(
            img.transfer(&mut peer, &cancel, |_| panic!()),
            Err(OtaError::Cancelled)
        );
        cancel.store(false, Ordering::Release);
        let mut chunks = 0;
        assert_eq!(
            img.transfer(&mut peer, &cancel, |_| {
                chunks += 1;
                cancel.store(true, Ordering::Release)
            }),
            Err(OtaError::Cancelled)
        );
        assert_eq!(chunks, 1);
        assert!(peer.verify(&img).is_err());
    }
}
struct Fault(Result<Vec<u8>, OtaError>, usize);
impl Exchange for Fault {
    fn exchange(&mut self, _: &[u8], timeout: Duration) -> Result<Vec<u8>, OtaError> {
        assert_eq!(timeout, Duration::from_secs(10));
        self.1 += 1;
        self.0.clone()
    }
}
#[test]
fn timeout_corruption_and_wrong_ack_never_advance_or_retry() {
    for p in [Protocol::Smp, Protocol::GoodixNormal] {
        let img = Image::parse(p, image(p)).unwrap();
        let wrong = match p {
            Protocol::Smp => smp::frame(3, 1, &serde_json::json!({"off":384})).unwrap(),
            Protocol::GoodixNormal => goodix::frame(0x24, &[1]),
        };
        for reply in [Err(OtaError::Io), Ok(vec![]), Ok(wrong)] {
            let mut peer = Fault(reply, 0);
            assert!(
                img.transfer(&mut peer, &AtomicBool::new(false), |_| panic!())
                    .is_err()
            );
            assert_eq!(peer.1, 1);
        }
    }
}
#[test]
fn invalid_offsets_failure_codes_and_mismatched_hash_rejected() {
    let img = Image::parse(Protocol::Smp, image(Protocol::Smp)).unwrap();
    for body in [
        serde_json::json!({"off":385}),
        serde_json::json!({"off":384,"rc":1}),
        serde_json::json!({"off":384,"match":false}),
    ] {
        let mut peer = Fault(smp::frame(3, 0, &body), 0);
        assert!(
            img.transfer(&mut peer, &AtomicBool::new(false), |_| panic!())
                .is_err()
        );
    }
}
#[test]
fn goodix_normal_wire_vector_and_address_overflow() {
    let mut ack = goodix::frame(0x23, &[1]);
    assert_eq!(ack, [0x44, 0x47, 0x23, 0, 1, 0, 1, 0x25, 0]);
    ack[6] = 0;
    assert_eq!(goodix::decode(&ack), Err(OtaError::Integrity));
    let mut data = image(Protocol::GoodixNormal);
    data[4060..4064].fill(255);
    assert!(Image::parse(Protocol::GoodixNormal, data).is_err());
}
#[test]
fn mcuboot_tlv_digest_covers_header_payload_and_protected_fields() {
    let mut data = image(Protocol::Smp);
    data[10] = 9;
    data.extend([8, 0x69, 9, 0, 0x50, 0, 1, 0, 5]);
    let digest = Sha256::digest(&data);
    data.extend([7, 0x69, 40, 0, 0x10, 0, 32, 0]);
    data.extend(digest);
    assert!(smp::parse(&data).is_ok());
    data[4104] ^= 1;
    assert_eq!(smp::parse(&data), Err(OtaError::Integrity));
    data[4104] ^= 1;
    data.push(1);
    assert!(smp::parse(&data).is_err());
}
#[test]
fn goodix_legacy_whole_file_size_and_signed_marker_supported() {
    for (trailer, kind) in [(48, 0), (904, 16), (904, 32)] {
        let mut data = vec![0xaa; 1024 + trailer];
        let total = data.len() as u32;
        data[1024..1026].copy_from_slice(b"DG");
        data[1028..1032].copy_from_slice(&total.to_le_bytes());
        if kind == 16 {
            data[1144..1148].copy_from_slice(b"SIGN")
        }
        assert_eq!(goodix::parse(&data).unwrap().kind, kind);
        let image = Image::parse(Protocol::GoodixNormal, data).unwrap();
        image.simulate(&AtomicBool::new(false), |_| {}).unwrap();
    }
}
#[test]
fn goodix_rejected_end_never_reports_completion() {
    struct RejectEnd(simulator::Peer);
    impl Exchange for RejectEnd {
        fn exchange(&mut self, request: &[u8], timeout: Duration) -> Result<Vec<u8>, OtaError> {
            if goodix::decode(request)?.0 == goodix::END {
                return Ok(goodix::frame(goodix::END, &[0]));
            }
            self.0.exchange(request, timeout)
        }
    }
    let p = Protocol::GoodixNormal;
    let img = Image::parse(p, image(p)).unwrap();
    let mut peer = RejectEnd(simulator::Peer::new(p));
    let mut sent = 0;
    assert_eq!(
        img.transfer(&mut peer, &AtomicBool::new(false), |event| {
            assert!(event.sent < event.total);
            sent = event.sent
        }),
        Err(OtaError::Protocol)
    );
    assert_eq!(sent, 3072);
}
#[test]
fn unsigned_mcuboot_structural_inspection_is_not_authentication() {
    let p = Protocol::Smp;
    let mut bytes = image(p);
    let original = Image::parse(p, bytes.clone()).unwrap();
    bytes[32] ^= 1;
    let changed = Image::parse(p, bytes).unwrap();
    assert_ne!(original.sha256(), changed.sha256());
}
