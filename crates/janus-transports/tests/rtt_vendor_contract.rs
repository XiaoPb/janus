//! Synthetic vendor contract. Does not link or load any actual vendor DLL.
#[path = "../src/rtt_vendor_contract.rs"]
mod contract;
use contract::{
    Catalog, Channel, Config, Error, Evidence, Frame, MAX_FRAME, MAX_IO, Opcode, OpenRequest,
    Sequence, Stage, Vendor, open,
};
struct Mock {
    calls: Vec<Stage>,
    fail: Vec<Stage>,
    fail_at: Option<usize>,
    catalog: Result<Catalog, i32>,
    rx: i32,
    tx: i32,
    received: Vec<(u8, Vec<u8>)>,
}
impl Default for Mock {
    fn default() -> Self {
        Self {
            calls: vec![],
            fail: vec![],
            fail_at: None,
            catalog: Ok(Catalog {
                up: vec![Channel {
                    number: 0,
                    name: "Terminal".into(),
                    capacity: 1024,
                }],
                down: vec![Channel {
                    number: 1,
                    name: "Command".into(),
                    capacity: 128,
                }],
            }),
            rx: 0,
            tx: 0,
            received: vec![],
        }
    }
}
impl Vendor for Mock {
    fn action(&mut self, stage: Stage, _: &Config) -> Result<(), ()> {
        self.calls.push(stage);
        if self.fail.contains(&stage) || self.fail_at == Some(self.calls.len() - 1) {
            Err(())
        } else {
            Ok(())
        }
    }
    fn catalog(&mut self) -> Result<Catalog, i32> {
        self.calls.push(Stage::Catalog);
        self.catalog.clone()
    }
    fn read(&mut self, channel: u8, buf: &mut [u8]) -> i32 {
        assert_eq!(channel, 0);
        for (dest, src) in buf.iter_mut().zip([0, 255, 0x55]) {
            *dest = src;
        }
        self.rx
    }
    fn write(&mut self, channel: u8, buf: &[u8]) -> i32 {
        self.received.push((channel, buf.to_vec()));
        self.tx
    }
}
fn config() -> Config {
    Config {
        serial: 123456789,
        device: "TEST_M4".into(),
        speed_khz: 1000,
        address: 0x20000100,
        up: Some(0),
        additional_up: vec![],
        inspect_only: false,
        down: None,
    }
}
fn evidence() -> Evidence {
    Evidence {
        distribution_permission: true,
        abi_verified: true,
        pre_open_firmware_safe: true,
        attach_nonintrusive: true,
        close_preserves_state: true,
    }
}
const ORDER: [Stage; 19] = [
    Stage::Resolve,
    Stage::DisableFirmwareUpgrade,
    Stage::ForceAttach,
    Stage::InhibitRetries,
    Stage::DisableStopMode,
    Stage::PreserveRunState,
    Stage::SelectProbe,
    Stage::OpenProbe,
    Stage::DisableFirmwareUpgrade,
    Stage::ForceAttach,
    Stage::InhibitRetries,
    Stage::DisableStopMode,
    Stage::PreserveRunState,
    Stage::VerifyFirmware,
    Stage::InterfaceAndRate,
    Stage::SelectDevice,
    Stage::Connect,
    Stage::SetAddress,
    Stage::StartRtt,
];
#[test]
fn every_required_safety_claim_is_independent_and_denies_before_any_call() {
    let e = evidence();
    for candidate in [
        Evidence {
            distribution_permission: false,
            ..e
        },
        Evidence {
            abi_verified: false,
            ..e
        },
        Evidence {
            pre_open_firmware_safe: false,
            ..e
        },
        Evidence {
            attach_nonintrusive: false,
            ..e
        },
        Evidence {
            close_preserves_state: false,
            ..e
        },
    ] {
        let mut m = Mock::default();
        assert_eq!(
            open(&mut m, &config(), candidate).unwrap_err(),
            Error::Unverified
        );
        assert!(m.calls.is_empty());
    }
}
#[test]
fn verified_mock_orders_safety_before_open_and_device_selection() {
    let mut m = Mock::default();
    let mut s = open(&mut m, &config(), evidence()).unwrap();
    assert_eq!(s.read(&mut [0; 16]), Err(Error::NotReady));
    assert_eq!(s.catalog().unwrap().up[0].name, "Terminal");
    assert_eq!(s.close(), Ok(()));
    assert_eq!(s.close(), Ok(()));
    assert_eq!(s.read(&mut [0; 16]), Err(Error::Closed));
    drop(s);
    let mut expected = ORDER.to_vec();
    expected.extend([Stage::Catalog, Stage::StopRtt, Stage::CloseProbe]);
    assert_eq!(m.calls, expected);
}
#[test]
fn each_failed_stage_aborts_without_further_attach_and_releases_partial_state() {
    for (index, failure) in ORDER.into_iter().enumerate() {
        let mut m = Mock {
            fail_at: Some(index),
            ..Default::default()
        };
        assert_eq!(
            open(&mut m, &config(), evidence()).unwrap_err(),
            Error::StageFailed(failure)
        );
        let mut calls = ORDER[..=index].to_vec();
        if failure == Stage::StartRtt {
            calls.push(Stage::StopRtt);
        }
        if index >= 7 {
            calls.push(Stage::CloseProbe);
        }
        assert_eq!(m.calls, calls, "{failure:?}");
    }
}
#[test]
fn cleanup_errors_not_erased_and_no_repeated_cleanup() {
    let mut m = Mock {
        fail: vec![Stage::StartRtt, Stage::StopRtt, Stage::CloseProbe],
        ..Default::default()
    };
    assert_eq!(
        open(&mut m, &config(), evidence()).unwrap_err(),
        Error::CleanupFailed {
            operation: Stage::StartRtt,
            cleanup: Stage::CloseProbe
        }
    );
    assert_eq!(
        &m.calls[m.calls.len() - 2..],
        &[Stage::StopRtt, Stage::CloseProbe]
    );
    let mut m = Mock {
        fail: vec![Stage::StopRtt],
        ..Default::default()
    };
    let mut s = open(&mut m, &config(), evidence()).unwrap();
    assert_eq!(s.close(), Err(Stage::StopRtt));
    assert_eq!(s.close(), Err(Stage::StopRtt));
    drop(s);
    assert_eq!(
        &m.calls[m.calls.len() - 2..],
        &[Stage::StopRtt, Stage::CloseProbe]
    );
}
#[test]
fn invalid_input_rejected_prior_to_symbol_or_probe_access() {
    let base = config();
    for invalid in [
        Config {
            serial: 0,
            ..base.clone()
        },
        Config {
            device: "\nconnect".into(),
            ..base.clone()
        },
        Config {
            address: 3,
            ..base.clone()
        },
        Config {
            address: u32::MAX - 3,
            ..base.clone()
        },
        Config {
            speed_khz: 0,
            ..base.clone()
        },
        Config {
            up: Some(16),
            ..base.clone()
        },
        Config {
            down: Some(16),
            ..base.clone()
        },
    ] {
        let mut m = Mock::default();
        assert_eq!(
            open(&mut m, &invalid, evidence()).unwrap_err(),
            Error::InvalidConfig
        );
        assert!(m.calls.is_empty());
    }
}
#[test]
fn verified_catalog_and_direction_preserve_binary_and_exact_partial_count() {
    let mut m = Mock {
        rx: 3,
        tx: 2,
        ..Default::default()
    };
    let selected = Config {
        down: Some(1),
        ..config()
    };
    let mut s = open(&mut m, &selected, evidence()).unwrap();
    assert_eq!(s.write(&[1]), Err(Error::NotReady));
    s.catalog().unwrap();
    let mut bytes = [0; 16];
    let n = s.read(&mut bytes).unwrap();
    assert_eq!(&bytes[..n], &[0, 255, 0x55]);
    assert_eq!(s.write(&[255, 0, 3]), Ok(2));
    assert_eq!(s.write(&vec![0; MAX_IO + 1]), Err(Error::InvalidCount));
    drop(s);
    assert_eq!(m.received, vec![(1, vec![255, 0, 3])]);
    let mut m = Mock::default();
    let mut s = open(&mut m, &config(), evidence()).unwrap();
    s.catalog().unwrap();
    assert_eq!(s.write(&[1]), Err(Error::DownDisabled));
    drop(s);
    assert!(m.received.is_empty());
}
#[test]
fn start_is_not_ready_and_catalog_failure_never_enables_payload() {
    let mut m = Mock {
        catalog: Err(-2),
        ..Default::default()
    };
    let mut s = open(&mut m, &config(), evidence()).unwrap();
    assert_eq!(s.catalog(), Err(Error::NotReady));
    assert_eq!(s.read(&mut [0; 4]), Err(Error::NotReady));
    drop(s);
    let mut m = Mock::default();
    m.catalog.as_mut().unwrap().up.push(Channel {
        number: 0,
        name: "duplicate".into(),
        capacity: 1,
    });
    let mut s = open(&mut m, &config(), evidence()).unwrap();
    assert_eq!(s.catalog(), Err(Error::InvalidCatalog));
    assert_eq!(s.read(&mut [0; 4]), Err(Error::InvalidCatalog));
}
#[test]
fn impossible_driver_count_and_negative_codes_never_claim_success() {
    for (n, expected) in [
        (17, Error::InvalidCount),
        (-2, Error::NotReady),
        (-257, Error::Vendor(-257)),
    ] {
        let mut m = Mock {
            rx: n,
            ..Default::default()
        };
        let mut s = open(&mut m, &config(), evidence()).unwrap();
        s.catalog().unwrap();
        assert_eq!(s.read(&mut [0; 16]), Err(expected));
    }
}
#[test]
fn pipe_binary_roundtrip_and_rejections_before_unbounded_allocation() {
    let frame = Frame {
        seq: 1,
        reply: false,
        opcode: Opcode::Write,
        payload: vec![0, 255, 0x55],
    };
    let mut bytes = vec![];
    frame.put(&mut bytes).unwrap();
    assert_eq!(Frame::get(bytes.as_slice()).unwrap(), frame);
    for (at, val) in [(0, 0), (4, 1), (5, 2), (6, 99), (7, 1), (8, 0)] {
        let mut invalid = bytes.clone();
        invalid[at] = val;
        assert!(Frame::get(invalid.as_slice()).is_err());
    }
    let mut huge = bytes.clone();
    huge[12..16].copy_from_slice(&((MAX_FRAME + 1) as u32).to_le_bytes());
    huge.truncate(16);
    assert!(Frame::get(huge.as_slice()).is_err());
    assert!(Frame::get(&bytes[..bytes.len() - 1]).is_err());
    let invalid = Frame {
        seq: 1,
        reply: false,
        opcode: Opcode::Read,
        payload: vec![0, 0, 0, 0, 0],
    };
    assert!(invalid.put(Vec::new()).is_err());
    assert!(
        Frame {
            opcode: Opcode::Close,
            ..frame
        }
        .put(Vec::new())
        .is_err()
    );
}
#[test]
fn pipe_sequence_rejects_mismatch_duplicate_and_abandon_no_retry() {
    let mut seq = Sequence::default();
    let req = seq.request(Opcode::Write, vec![0, 255]).unwrap();
    assert!(seq.request(Opcode::Catalog, vec![]).is_err());
    let reply = Frame {
        seq: req.seq,
        reply: true,
        opcode: req.opcode,
        payload: vec![0, 1, 0, 0, 0],
    };
    seq.reply(&reply).unwrap();
    assert_eq!(seq.request(Opcode::Catalog, vec![]).unwrap().seq, 2);
    assert!(seq.reply(&reply).is_err());
    assert!(seq.request(Opcode::Close, vec![]).is_err());
    let mut seq = Sequence::default();
    seq.request(Opcode::Write, vec![3]).unwrap();
    seq.abandon();
    assert!(seq.request(Opcode::Write, vec![3]).is_err());
}

#[test]
fn impossible_write_ack_abandons_pipe_without_success() {
    let mut seq = Sequence::default();
    let req = seq.request(Opcode::Write, vec![0, 255]).unwrap();
    let invalid = Frame {
        seq: req.seq,
        reply: true,
        opcode: req.opcode,
        payload: vec![0, 3, 0, 0, 0],
    };
    assert!(seq.reply(&invalid).is_err());
    assert!(seq.request(Opcode::Write, vec![1]).is_err());
}

#[test]
fn fatal_driver_result_disables_all_new_calls_until_close() {
    let mut m = Mock {
        rx: -257,
        ..Default::default()
    };
    let mut s = open(&mut m, &config(), evidence()).unwrap();
    s.catalog().unwrap();
    assert_eq!(s.read(&mut [0; 16]), Err(Error::Vendor(-257)));
    assert!(s.catalog().is_err());
    assert!(s.read(&mut [0; 16]).is_err());
    s.close().unwrap();
    drop(s);
    assert_eq!(m.calls.iter().filter(|s| **s == Stage::Catalog).count(), 1);
}

#[test]
fn wire_catalog_shape_and_read_response_are_exact() {
    let mut seq = Sequence::default();
    let req = seq.request(Opcode::Catalog, vec![]).unwrap();
    let mut payload = vec![0, 1, 1]; // success, one up, one down
    for channel in [0, 1] {
        payload.push(channel);
        payload.extend(128u32.to_le_bytes());
        payload.push(1);
        payload.push(b'x');
    }
    let valid = Frame {
        seq: req.seq,
        reply: true,
        opcode: Opcode::Catalog,
        payload: payload.clone(),
    };
    let mut bytes = vec![];
    valid.put(&mut bytes).unwrap();
    assert_eq!(Frame::get(bytes.as_slice()).unwrap(), valid);
    seq.reply(&valid).unwrap();
    let req = seq.request(Opcode::Read, vec![0, 2, 0, 0, 0]).unwrap();
    let oversized = Frame {
        seq: req.seq,
        reply: true,
        opcode: Opcode::Read,
        payload: vec![0, 0, 255, 1],
    };
    assert!(seq.reply(&oversized).is_err());
    let mut duplicate = payload;
    duplicate[1] = 2;
    duplicate[2] = 0;
    duplicate[10] = 0;
    assert!(
        Frame {
            payload: duplicate,
            ..valid.clone()
        }
        .put(Vec::new())
        .is_err()
    );
    let mut malformed = valid.payload.clone();
    malformed.push(0);
    assert!(
        Frame {
            payload: malformed,
            ..valid.clone()
        }
        .put(Vec::new())
        .is_err()
    );
    assert!(
        Frame {
            payload: vec![1, 0, 0, 0, 0],
            ..valid
        }
        .put(Vec::new())
        .is_err()
    );
}

#[test]
fn close_retires_the_pipe_even_when_the_worker_reports_failure() {
    for payload in [vec![0], vec![1, 255, 255, 255, 255]] {
        let mut seq = Sequence::default();
        let req = seq.request(Opcode::Close, vec![]).unwrap();
        seq.reply(&Frame {
            seq: req.seq,
            reply: true,
            opcode: req.opcode,
            payload,
        })
        .unwrap();
        assert!(seq.request(Opcode::Read, vec![0, 1, 0, 0, 0]).is_err());
        assert!(seq.request(Opcode::Close, vec![]).is_err());
    }
}

#[test]
fn open_wire_is_bounded_and_no_raw_command_or_path_is_accepted() {
    let request = OpenRequest {
        profile_id: 1,
        expected_digest: [7; 32],
        expected_file: [8; 24],
        explicit: true,
        vendor: 0x1366,
        product: 1,
        interface: Some(2),
        usb_serial: "123456789".into(),
        config: config(),
    };
    let payload = request.encode().unwrap();
    assert_eq!(OpenRequest::decode(&payload).unwrap(), request);
    let mut wrong = payload.clone();
    wrong[0] = 0;
    assert!(OpenRequest::decode(&wrong).is_err());
    for n in 0..payload.len() {
        assert!(OpenRequest::decode(&payload[..n]).is_err());
    }
    let mut extra = payload.clone();
    extra.push(0);
    assert!(OpenRequest::decode(&extra).is_err());
    let mut unknown = request.clone();
    unknown.expected_file = [0; 24];
    assert!(unknown.encode().is_err());
    let mut changed = payload.clone();
    changed[60..84].fill(0);
    assert!(OpenRequest::decode(&changed).is_err());
    let mut bad_mode = payload.clone();
    bad_mode[84] = 2;
    assert!(OpenRequest::decode(&bad_mode).is_err());
    let mut old_payload = payload.clone();
    old_payload.remove(84);
    assert!(OpenRequest::decode(&old_payload).is_err());
    let mut auto = request.clone();
    auto.explicit = false;
    assert_eq!(OpenRequest::decode(&auto.encode().unwrap()).unwrap(), auto);
    let mut bad = request.clone();
    bad.config.device = "Device=bad/path".into();
    assert!(bad.encode().is_err());
    let mut bad = request.clone();
    bad.config.additional_up = vec![0];
    assert!(bad.encode().is_err());
    let frame = Frame {
        seq: 1,
        reply: false,
        opcode: Opcode::Open,
        payload,
    };
    let mut wire = vec![];
    frame.put(&mut wire).unwrap();
    assert_eq!(Frame::get(wire.as_slice()).unwrap(), frame);
}

#[test]
fn inspection_and_unselected_read_channel_are_not_data_authorization() {
    let mut m = Mock::default();
    let mut cfg = config();
    cfg.inspect_only = true;
    cfg.up = None;
    let mut s = open(&mut m, &cfg, evidence()).unwrap();
    s.catalog().unwrap();
    assert_eq!(s.read_channel(0, &mut [0; 3]), Err(Error::InvalidConfig));
    assert_eq!(s.write(&[1]), Err(Error::DownDisabled));
    s.close().unwrap();
    drop(s);
    let mut s = open(&mut m, &config(), evidence()).unwrap();
    s.catalog().unwrap();
    assert_eq!(s.read_channel(1, &mut [0; 3]), Err(Error::InvalidConfig));
}
