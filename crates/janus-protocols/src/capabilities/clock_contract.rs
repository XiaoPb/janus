//! Offline GH3036 clock wire contracts, intentionally excluded from runtime.
//! The firmware wrapper and older manager verify parameter widths and secure
//! SEND framing only. Epoch, units, supported offset domain and readback are
//! not established; no host clock conversion or device dispatch is provided.
use super::*;

#[derive(Clone, Copy)]
enum ClockFixture {
    Timestamp(u32),
    Time { timestamp: u32, hour_offset: i8 },
}

impl ClockFixture {
    fn key(self) -> &'static str {
        match self {
            Self::Timestamp(_) => c::KEY_GH_TIMESTAMP_SET,
            Self::Time { .. } => c::KEY_GH_TIME_SET,
        }
    }

    fn encode(self, invoke: u8) -> Result<Vec<u8>, &'static str> {
        if invoke == 0 {
            return Err("zero secure invoke");
        }
        let (format, raw) = match self {
            Self::Timestamp(timestamp) => {
                (c::FMT_GH_TIMESTAMP_SET, timestamp.to_le_bytes().to_vec())
            }
            Self::Time {
                timestamp,
                hour_offset,
            } => {
                let mut raw = timestamp.to_le_bytes().to_vec();
                raw.push(hour_offset.to_le_bytes()[0]);
                (c::FMT_GH_TIME_SET, raw)
            }
        };
        let params = legacy_rpc::Package::pack(format, &raw).map_err(|_| "invalid RPC layout")?;
        RpcFrame::command(self.key().as_bytes(), Some(invoke), None, &params)
            .and_then(|f| f.encode())
            .map_err(|_| "invalid RPC frame")
    }
}

fn decode(wire: &[u8]) -> BinaryMessage {
    let mut decoder = crate::rpc::RpcDecoder::default();
    let results = decoder.feed(wire);
    assert_eq!(results.len(), 1);
    BinaryMessage::Rpc(results.into_iter().next().unwrap().unwrap())
}

#[test]
fn clock_fixture_preserves_exact_wire_for_timestamp_and_signed_offset() {
    // Independent literal vectors: secure FIN header 0xde, key length,
    // invoke 7, u32 little endian, signed i8, additive body checksum.
    let ts = ClockFixture::Timestamp(0x12345678);
    let tm = ClockFixture::Time {
        timestamp: 0x12345678,
        hour_offset: -5,
    };
    assert_eq!(
        ts.encode(7).unwrap(),
        [
            0xaa, 0x11, 0x18, 0xde, 0x10, 0x67, 0x68, 0x5f, 0x74, 0x69, 0x6d, 0x65, 0x73, 0x74,
            0x61, 0x6d, 0x70, 0x5f, 0x73, 0x65, 0x74, 0x07, 0x69, 0x78, 0x56, 0x34, 0x12, 0x1f,
        ]
    );
    assert_eq!(
        tm.encode(7).unwrap(),
        [
            0xaa, 0x11, 0x15, 0xde, 0x0b, 0x67, 0x68, 0x5f, 0x74, 0x69, 0x6d, 0x65, 0x5f, 0x73,
            0x65, 0x74, 0x07, 0x29, 0x78, 0x56, 0x34, 0x12, 0x5a, 0xfb, 0x0a,
        ]
    );
    // These are representation limits, not approved operating values.
    for timestamp in [0, u32::MAX] {
        for hour_offset in [i8::MIN, -1, 0, 1, i8::MAX] {
            let cmd = ClockFixture::Time {
                timestamp,
                hour_offset,
            };
            let BinaryMessage::Rpc(frame) = decode(&cmd.encode(255).unwrap()) else {
                panic!()
            };
            let params = gh_rpc::unpack(&frame.params).unwrap();
            assert_eq!(params[0].width_bits, 32);
            assert_eq!(
                params[0].values,
                Values::Unsigned(vec![u64::from(timestamp)])
            );
            assert_eq!(params[1].width_bits, 8);
            assert_eq!(
                params[1].values,
                Values::Signed(vec![i64::from(hour_offset)])
            );
            assert!(cmd.encode(0).is_err());
        }
    }
    assert!(ts.encode(0).is_err());
}

#[test]
fn clock_fixture_matches_only_ack_for_exact_key_and_invoke() {
    for cmd in [
        ClockFixture::Timestamp(0),
        ClockFixture::Time {
            timestamp: 0,
            hour_offset: 0,
        },
    ] {
        let key = cmd.key();
        let ordinary_fin = |key: &str, payload: &[u8], invoke, index| {
            decode(
                &RpcFrame::command(key.as_bytes(), invoke, index, payload)
                    .unwrap()
                    .encode()
                    .unwrap(),
            )
        };
        let response = |code| ordinary_fin(key, &[0x19, code, 0x19, 7], None, None);
        // 2 acknowledges the invocation only; it is not a clock readback.
        for code in [1, 2, 3] {
            assert_eq!(secure_control_code(key, 7, &response(code)), Some(code));
        }
        let other_key = if key == c::KEY_GH_TIME_SET {
            c::KEY_GH_TIMESTAMP_SET
        } else {
            c::KEY_GH_TIME_SET
        };
        for message in [
            decode(&cmd.encode(7).unwrap()),
            ordinary_fin(other_key, &[0x19, 2, 0x19, 7], None, None),
            ordinary_fin(key, &[0x19, 2, 0x19, 8], None, None),
            ordinary_fin(key, &[0x19, 2, 0x19], None, None),
            ordinary_fin(key, &[0x19, 2, 0x19, 7, 0x59, 1], None, None),
            ordinary_fin(key, &[0x59, 2, 0x19, 7], None, None),
            ordinary_fin(key, &[0x19, 2, 0x19, 7], Some(7), None),
            ordinary_fin(key, &[0x19, 2, 0x19, 7], None, Some(0)),
        ] {
            assert!(secure_control_code(key, 7, &message).is_none());
        }
    }
}

#[test]
fn disabled_clock_contract_cannot_be_dispatched_from_catalog_or_schema() {
    let profile = crate::profile::builtin("gh-rpc").unwrap();
    let schema = crate::command_schema::builtin("gh-rpc").unwrap();
    for id in ["timestamp", "time"] {
        let capability = format!("gh3036.{id}");
        let spec = profile
            .commands
            .iter()
            .find(|c| c.id == capability)
            .unwrap();
        assert!(spec.disabled_reason.is_some());
        assert!(preview(&profile, &capability, None, 7).is_err());
        assert!(preview(&profile, &capability, Some(0), 7).is_err());
        let row = schema
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .find(|r| r.id == id)
            .unwrap();
        assert_eq!(row.state, crate::command_schema::RowState::Unavailable);
    }
}

#[test]
fn bit_write_and_low_power_remain_unavailable_in_catalog_and_schema() {
    let profile = crate::profile::builtin("gh-rpc").unwrap();
    let schema = crate::command_schema::builtin("gh-rpc").unwrap();
    for id in ["bit_write", "low_power"] {
        let capability = format!("gh3036.{id}");
        assert!(preview(&profile, &capability, None, 7).is_err());
        let row = schema
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .find(|r| r.id == id)
            .unwrap();
        assert_eq!(row.state, crate::command_schema::RowState::Unavailable);
    }
    // GH3036 wrapper expects addr, lsb, msb, value in that order.
    let bit_write = |addr, lsb, msb, value| GhRpcCommand::BitWrite {
        addr,
        lsb,
        msb,
        value,
    };
    let req = preview_gh_rpc(&profile, &bit_write(0x1234, 3, 4, 3), 7).unwrap();
    let BinaryMessage::Rpc(frame) = decode(&req.bytes) else {
        panic!()
    };
    assert_eq!(
        frame.params,
        [0x21, 0x34, 0x12, 0x19, 3, 0x19, 4, 0x61, 3, 0]
    );
    assert!(req.matcher.expects_reply());
    for bad in [
        bit_write(0xfffe, 0, 0, 0),
        bit_write(0, 2, 1, 0),
        bit_write(0, 0, 16, 0),
        bit_write(0, 3, 4, 4),
    ] {
        assert!(preview_gh_rpc(&profile, &bad, 7).is_err());
    }
    // The reference manager publishes P without requesting a secure return;
    // the control enum and intended device state are still unverified.
    let publish =
        preview_gh_rpc(&profile, &GhRpcCommand::LowPower { mask: 2, ctrl: 1 }, 7).unwrap();
    let BinaryMessage::Rpc(frame) = decode(&publish.bytes) else {
        panic!()
    };
    assert_eq!(frame.invoke, None);
    assert_eq!(frame.params, [0x29, 2, 0, 0, 0, 0x59, 1]);
    assert!(!publish.matcher.expects_reply());
}
