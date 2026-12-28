//! GH3036 serial validation lane. Wire support is not target authorization.
//! Keep normal CALLs single-flight by key at L2: no invoke byte is sent.
use super::*;
use crate::rpc::RpcFrame;
use legacy_gh_rpc::commands as c;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhRpcCommand {
    DownloadBegin,
    DownloadEnd,
    RegList {
        regs: Vec<(u16, u16)>,
    },
    Version {
        kind: u8,
    },
    RegRead {
        addr: u16,
        count: u8,
    },
    LinkStatus {
        kind: u8,
    },
    FactoryGet {
        mode: u8,
    },
    RegWrite {
        regs: Vec<(u16, u16)>,
    },
    BitWrite {
        addr: u16,
        msb: u8,
        lsb: u8,
        value: u16,
    },
    ChipCtrl {
        ctrl: u8,
    },
    WorkMode {
        mode: u8,
    },
    /// Factory task only. Acknowledgement does not prove sampling stopped.
    StopAll,
    Switch {
        mask: u32,
        on: bool,
    },
    FactorySet {
        mode: u8,
    },
    LowPower {
        mask: u32,
        ctrl: u8,
    },
}
use GhRpcCommand::*;
impl GhRpcCommand {
    pub fn id(&self) -> &'static str {
        match self {
            DownloadBegin | DownloadEnd => "gh3036.download",
            RegList { .. } => "gh3036.reg_list",
            Version { .. } => "gh3036.version",
            RegRead { .. } => "gh3036.reg_read",
            LinkStatus { .. } => "gh3036.link_status",
            FactoryGet { .. } => "gh3036.factory_get",
            RegWrite { .. } => "gh3036.reg_write",
            BitWrite { .. } => "gh3036.bit_write",
            ChipCtrl { .. } => "gh3036.chip_ctrl",
            WorkMode { .. } => "gh3036.work_mode",
            Switch { .. } | StopAll => "gh3036.switch",
            FactorySet { .. } => "gh3036.factory_set",
            LowPower { .. } => "gh3036.low_power",
        }
    }
    pub fn is_call(&self) -> bool {
        matches!(
            self,
            Version { .. } | RegRead { .. } | LinkStatus { .. } | FactoryGet { .. }
        )
    }
    pub fn expects_reply(&self) -> bool {
        !matches!(self, LowPower { .. })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RpcResponse {
    key: &'static str,
    cmd: GhRpcCommand,
    invoke: Option<u8>,
}

impl RpcResponse {
    pub(super) fn expects_reply(&self) -> bool {
        self.cmd.expects_reply()
    }
    fn params<'a>(&self, m: &'a BinaryMessage) -> Option<&'a [u8]> {
        fin_params(self.key, m)
    }
    fn control(&self, m: &BinaryMessage) -> Option<u8> {
        secure_control_code(self.key, self.invoke?, m)
    }
    pub(super) fn decode(&self, m: &BinaryMessage) -> Option<DecodedReply> {
        if !self.expects_reply() {
            return None;
        }
        if !self.cmd.is_call() {
            return (self.control(m) == Some(2)).then(|| DecodedReply { value: vec![] });
        }
        let wire = self.params(m)?;
        // The firmware emits a bare same-key FIN before measurement data is
        // available. A zero-length array and a missing response are distinct.
        if matches!(self.cmd, FactoryGet { .. }) && wire.is_empty() {
            return Some(DecodedReply { value: Vec::new() });
        }
        let params = gh_rpc::unpack(wire).ok()?;
        let [p] = params.as_slice() else { return None };
        if !p.array {
            return None;
        }
        let value = match (&self.cmd, p.width_bits, &p.values) {
            (Version { .. }, 8, Values::Unsigned(v)) if (1..=150).contains(&v.len()) => {
                v.iter().map(|x| *x as u8).collect()
            }
            (LinkStatus { .. }, 8, Values::Signed(v)) if matches!(v.as_slice(), [0 | 1]) => {
                vec![v[0] as u8]
            }
            (RegRead { count, .. }, 16, Values::Unsigned(v)) if v.len() == usize::from(*count) => {
                words(v)
            }
            (FactoryGet { .. }, 16, Values::Unsigned(v)) if (1..=20).contains(&v.len()) => words(v),
            _ => return None,
        };
        Some(DecodedReply { value })
    }
}
fn fin_params<'a>(key: &str, m: &'a BinaryMessage) -> Option<&'a [u8]> {
    let BinaryMessage::Rpc(f) = m else {
        return None;
    };
    (f.key == key.as_bytes() && f.type_key == 0x9e && f.invoke.is_none() && f.index.is_none())
        .then_some(&f.params)
}

// Legacy rpc/core.rs secure_control_frame_with_data: the envelope is
// ordinary FIN; the invoke lives in the second typed scalar, not the header.
fn secure_control_code(key: &str, expected_invoke: u8, m: &BinaryMessage) -> Option<u8> {
    let [0x19, code, 0x19, invoke] = fin_params(key, m)? else {
        return None;
    };
    (*invoke == expected_invoke).then_some(*code)
}

fn words(v: &[u64]) -> Vec<u8> {
    v.iter().flat_map(|x| (*x as u16).to_le_bytes()).collect()
}
impl ReplyMatcher {
    pub fn rejection(&self, m: &BinaryMessage) -> Option<Vec<u8>> {
        let code = self.rpc.as_ref()?.control(m)?;
        matches!(code, 1 | 3).then(|| vec![code])
    }
}
pub fn preview_gh_rpc(
    profile: &Profile,
    cmd: &GhRpcCommand,
    invoke: u8,
) -> Result<TypedRequest, String> {
    if profile.chip != Chip::Gh3036 || profile.protocol != profile.chip.protocol() {
        return Err("wrong RPC profile".into());
    }
    let spec = profile
        .commands
        .iter()
        .find(|s| s.id == cmd.id())
        .ok_or("missing RPC capability")?;
    let valid = |mask| mask != 0 && crate::function_mask::selected(profile.protocol, mask).1 == 0;
    let (fmt, raw) = match *cmd {
        DownloadBegin => (c::FMT_DOWNLOAD_CONFIG, vec![0]),
        DownloadEnd => (c::FMT_DOWNLOAD_CONFIG, vec![1]),
        // One acknowledged SEND per batch. The service owns begin/end
        // ordering and the target-wide 300 pair cap, not this stateless codec.
        RegList { ref regs }
            if (1..=50).contains(&regs.len()) && regs.iter().all(|(addr, _)| *addr < 0xfffe) =>
        {
            let mut raw = ((regs.len() * 2) as u16).to_le_bytes().to_vec();
            for (addr, value) in regs {
                raw.extend(addr.to_le_bytes());
                raw.extend(value.to_le_bytes());
            }
            (c::FMT_GH3X_REGS_LIST_WRITE_CMD, raw)
        }
        // ComBridge GH3036 version catalog: algorithm versions 32 through 36.
        Version { kind }
            if matches!(kind, 1 | 3..=10 | 32..=36) && spec.options.contains(&kind) =>
        {
            (c::FMT_GH3X_GET_VERSION, vec![kind])
        }
        LinkStatus { kind: 0 } => (c::FMT_GET_CHIP_LINK_STATUS, vec![0]),
        RegRead {
            addr,
            count: count @ 1..=200,
        } if addr
            .checked_add(u16::from(count) - 1)
            .is_some_and(|v| v < 0xfffe) =>
        {
            let mut v = addr.to_le_bytes().to_vec();
            v.extend(i32::from(count).to_le_bytes());
            (c::FMT_GH3X_REGS_READ_CMD, v)
        }
        RegWrite { ref regs } if regs.len() == 1 && regs[0].0 < 0xfffe => {
            let (addr, value) = regs[0];
            let mut v = 2u16.to_le_bytes().to_vec();
            v.extend(addr.to_le_bytes());
            v.extend(value.to_le_bytes());
            (c::FMT_GH3X_REGS_WRITE_CMD, v)
        }
        BitWrite {
            addr,
            lsb,
            msb,
            value,
        } if addr < 0xfffe
            && lsb <= msb
            && msb < 16
            && u32::from(value) < (1u32 << (msb - lsb + 1)) =>
        {
            let mut v = addr.to_le_bytes().to_vec();
            v.extend([lsb, msb]);
            v.extend(value.to_le_bytes());
            (c::FMT_GH3X_REG_BIT_FIELD_WRITE_CMD, v)
        }
        ChipCtrl {
            ctrl: ctrl @ (0xc0 | 0xc2..=0xc4),
        } => (c::FMT_GH3X_CHIP_CTRL, vec![ctrl]),
        WorkMode { mode: mode @ 0..=2 } => (c::FMT_GH_SET_WORK_MODE_CMD, vec![mode]),
        StopAll => (c::FMT_GH3X_SW_FUNCTION_CMD, vec![0, 0, 0, 0, 1]),
        Switch { mask, on } if valid(mask) => {
            let mut v = mask.to_le_bytes().to_vec();
            v.push(u8::from(!on));
            (c::FMT_GH3X_SW_FUNCTION_CMD, v)
        }
        LowPower { mask, ctrl } if valid(mask) => {
            let mut v = mask.to_le_bytes().to_vec();
            v.push(ctrl);
            (c::FMT_GH_LOW_POWER_CMD, v)
        }
        FactorySet {
            mode: mode @ (1 | 2 | 4 | 8 | 16 | 32),
        } => (c::FMT_F_SET_MODE, vec![mode]),
        FactoryGet {
            mode: mode @ (1 | 2 | 4 | 8 | 16 | 32),
        } => (c::FMT_F_GET_MODE, vec![mode]),
        _ => return Err("invalid RPC parameters".into()),
    };
    let key = catalog(Chip::Gh3036)
        .into_iter()
        .find(|s| s.id == cmd.id() && s.wire == spec.wire)
        .ok_or("invalid RPC key")?
        .wire;
    let invoke = (!cmd.is_call() && cmd.expects_reply()).then_some(invoke);
    if invoke == Some(0) {
        return Err("zero secure invoke".into());
    }
    let params = legacy_rpc::Package::pack(fmt, &raw).map_err(|_| "invalid RPC layout")?;
    let bytes = RpcFrame::command(key.as_bytes(), invoke, None, &params)
        .and_then(|f| f.encode())
        .map_err(|_| "invalid RPC frame")?;
    Ok(TypedRequest {
        bytes,
        matcher: ReplyMatcher {
            rpc: Some(RpcResponse {
                key,
                cmd: cmd.clone(),
                invoke,
            }),
            operation: None,
            op: 0,
            kind: None,
            invoke: None,
        },
        timeout_ms: 2000,
    })
}

impl GhRpcCommand {
    pub fn preview_factory_stop_all(profile: &Profile, invoke: u8) -> Result<TypedRequest, String> {
        preview_gh_rpc(profile, &StopAll, invoke)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::builtin;
    fn run(cmd: GhRpcCommand) -> TypedRequest {
        preview_gh_rpc(&builtin("gh-rpc").unwrap(), &cmd, 7).unwrap()
    }
    fn incoming(key: &str, params: &[u8]) -> BinaryMessage {
        let bytes = RpcFrame::command(key.as_bytes(), None, None, params)
            .unwrap()
            .encode()
            .unwrap();
        let frame = gh_rpc::GhRpcDecoder::default()
            .feed(&bytes)
            .pop()
            .unwrap()
            .unwrap();
        assert!(!frame.is_unknown());
        BinaryMessage::Rpc(frame.frame)
    }
    fn check(cmd: GhRpcCommand, expected: &[u8], invoke: Option<u8>) -> ReplyMatcher {
        let req = run(cmd);
        let f = crate::rpc::RpcDecoder::default()
            .feed(&req.bytes)
            .pop()
            .unwrap()
            .unwrap();
        assert_eq!(f.params, expected);
        assert_eq!(f.invoke, invoke);
        assert!(req.matcher.matches(&BinaryMessage::Rpc(f)).is_none());
        req.matcher
    }
    #[test]
    fn factory_empty_fin_is_no_data_not_a_missing_response() {
        use crate::session::{Session, SessionRegistry, StructuredEvent};
        let wire = [
            0xaa, 0x11, 0x0b, 0x9e, 9, 0x46, 0x5f, 0x47, 0x65, 0x74, 0x4d, 0x6f, 0x64, 0x65, 0xf1,
        ];
        let Session::Structured(mut decoder) = SessionRegistry::open("gh-rpc", 1, None).unwrap()
        else {
            panic!()
        };
        let events = decoder.feed(&wire);
        let [StructuredEvent::Reply(reply)] = events.as_slice() else {
            panic!("{events:?}")
        };
        for mode in [4, 8, 16, 32] {
            let matcher = run(FactoryGet { mode }).matcher;
            assert_eq!(matcher.matches(reply).map(|r| r.value), Some(Vec::new()));
            assert_eq!(
                matcher
                    .matches(&incoming(c::KEY_F_GET_MODE, &[0x65, 1, 0, 0]))
                    .unwrap()
                    .value,
                [0, 0]
            );
            for (key, bytes) in [
                (c::KEY_GH3X_REGS_READ_CMD, &[][..]),
                (c::KEY_F_GET_MODE, &[0x65, 0]),
                (c::KEY_F_GET_MODE, &[0x65, 1, 0]),
            ] {
                let f = RpcFrame::command(key.as_bytes(), None, None, bytes).unwrap();
                assert!(matcher.matches(&BinaryMessage::Rpc(f)).is_none());
            }
        }
        assert!(
            run(RegRead { addr: 0, count: 1 })
                .matcher
                .matches(reply)
                .is_none()
        );
        let mut corrupt = wire;
        corrupt[14] ^= 1;
        assert!(
            !decoder
                .feed(&corrupt)
                .iter()
                .any(|e| matches!(e, StructuredEvent::Reply(_)))
        );
    }
    #[test]
    fn factory_stop_preview_is_not_a_normal_switch() {
        let p = builtin("gh-rpc").unwrap();
        for on in [true, false] {
            assert!(preview_gh_rpc(&p, &Switch { mask: 0, on }, 7).is_err());
        }
        assert!(GhRpcCommand::preview_factory_stop_all(&p, 0).is_err());
        let request = GhRpcCommand::preview_factory_stop_all(&p, 7).unwrap();
        let f = crate::rpc::RpcDecoder::default()
            .feed(&request.bytes)
            .pop()
            .unwrap()
            .unwrap();
        assert_eq!(f.invoke, Some(7));
        assert_eq!(f.params, [0x29, 0, 0, 0, 0, 0x59, 1]);
        let key = "GH3X_SwFunctionCmd";
        assert!(
            request
                .matcher
                .matches(&incoming(key, &[25, 2, 25, 7]))
                .is_some()
        );
        assert!(
            request
                .matcher
                .matches(&incoming(key, &[25, 2, 25, 6]))
                .is_none()
        );
        check(WorkMode { mode: 2 }, &[0x59, 2], Some(7));
    }
    #[test]
    fn algorithm_version_queries_share_the_bounded_version_contract() {
        let profile = builtin("gh-rpc").unwrap();
        let schema = crate::command_schema::builtin("gh-rpc").unwrap();
        let options = &schema
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .find(|r| r.id == "version")
            .unwrap()
            .controls
            .iter()
            .find(|c| c.id == "kind")
            .unwrap()
            .options;
        let key = c::KEY_GH3X_GET_VERSION;
        // Exercise malformed envelopes at the matcher boundary even if the
        // production stream decoder would discard them earlier.
        let raw = |key: &str, params: &[u8]| {
            BinaryMessage::Rpc(RpcFrame::command(key.as_bytes(), None, None, params).unwrap())
        };
        for kind in 32..=36 {
            let typed = check(Version { kind }, &[0x59, kind], None);
            assert!(options.iter().any(|o| o.value == u32::from(kind)));
            let secure = preview(&profile, "gh3036.version", Some(kind), 7).unwrap();
            let frame = crate::rpc::RpcDecoder::default()
                .feed(&secure.bytes)
                .pop()
                .unwrap()
                .unwrap();
            assert_eq!(frame.params, [0x59, kind]);
            assert_eq!(frame.invoke, Some(7));
            assert_eq!(
                typed
                    .matches(&incoming(key, &[0x5d, 2, b'A', b'1']))
                    .unwrap()
                    .value,
                b"A1"
            );
            assert_eq!(
                secure
                    .matcher
                    .matches(&incoming(key, &[25, 2, 25, 7, 0x5d, 2, b'A', b'1']))
                    .unwrap()
                    .value,
                b"A1"
            );
            for payload in [&[][..], &[0x5d, 0][..], &[0x5d, 2, b'A'][..]] {
                assert!(typed.matches(&raw(key, payload)).is_none());
                let secure_payload = [&[25, 2, 25, 7][..], payload].concat();
                assert!(secure.matcher.matches(&raw(key, &secure_payload)).is_none());
            }
            let maximum = [&[0x5d, 150][..], &[b'X'; 150]].concat();
            assert_eq!(
                typed.matches(&raw(key, &maximum)).unwrap().value,
                [b'X'; 150]
            );
            let secure_payload = [&[25, 2, 25, 7][..], &maximum].concat();
            assert_eq!(
                secure
                    .matcher
                    .matches(&raw(key, &secure_payload))
                    .unwrap()
                    .value,
                [b'X'; 150]
            );
            let oversized = [&[0x5d, 151][..], &[b'X'; 151]].concat();
            assert!(typed.matches(&raw(key, &oversized)).is_none());
            let secure_payload = [&[25, 2, 25, 7][..], &oversized].concat();
            assert!(secure.matcher.matches(&raw(key, &secure_payload)).is_none());
            assert!(
                typed
                    .matches(&raw(c::KEY_F_GET_MODE, &[0x5d, 1, b'A']))
                    .is_none()
            );
        }
        for kind in [0, 2, 11, 31, 37, 255] {
            assert!(preview_gh_rpc(&profile, &Version { kind }, 7).is_err());
            assert!(preview(&profile, "gh3036.version", Some(kind), 7).is_err());
        }
    }

    #[test]
    fn call_replies_are_strict_arrays() {
        let v = check(Version { kind: 1 }, &[0x59, 1], None);
        assert_eq!(
            v.matches(&incoming(c::KEY_GH3X_GET_VERSION, &[0x5d, 2, 65, 66]))
                .unwrap()
                .value,
            b"AB"
        );
        let r = check(
            RegRead {
                addr: 0x1234,
                count: 2,
            },
            &[0x21, 0x34, 0x12, 0x6a, 2, 0, 0, 0],
            None,
        );
        let key = c::KEY_GH3X_REGS_READ_CMD;
        assert_eq!(
            r.matches(&incoming(key, &[0x65, 2, 1, 2, 3, 4]))
                .unwrap()
                .value,
            [1, 2, 3, 4]
        );
        for m in [
            incoming(key, &[0x65, 1, 0, 0]),
            incoming(key, &[0x66, 2, 1, 2, 3, 4]),
            incoming(c::KEY_F_GET_MODE, &[0x65, 2, 1, 2, 3, 4]),
        ] {
            assert!(r.matches(&m).is_none())
        }
        let l = check(LinkStatus { kind: 0 }, &[0x59, 0], None);
        assert!(
            l.matches(&incoming(c::KEY_GET_CHIP_LINK_STATUS, &[0x5e, 1, 0]))
                .is_some()
        );
        assert!(
            l.matches(&incoming(c::KEY_GET_CHIP_LINK_STATUS, &[0x5e, 1, 2]))
                .is_none()
        );
    }
    #[test]
    fn secure_reply_is_not_ack_or_error() {
        let m = check(
            RegWrite {
                regs: vec![(0x1234, 0xabcd)],
            },
            &[0x65, 2, 0x34, 0x12, 0xcd, 0xab],
            Some(7),
        );
        let key = c::KEY_GH3X_REGS_WRITE_CMD;
        let good = incoming(key, &[25, 2, 25, 7]);
        assert_eq!(m.matches(&good).unwrap().value, Vec::<u8>::new());
        for code in [1, 3] {
            let error = incoming(key, &[25, code, 25, 7]);
            assert_eq!(m.rejection(&error), Some(vec![code]));
            assert!(m.matches(&error).is_none());
        }
        for other in [
            incoming(key, &[25, 0, 25, 7, 0x59, 0]),
            incoming(key, &[25, 2, 25, 8]),
            incoming(c::KEY_GH3X_CHIP_CTRL, &[25, 2, 25, 7]),
            incoming(key, &[25, 3, 25, 8]),
        ] {
            assert!(m.matches(&other).is_none() && m.rejection(&other).is_none());
        }
        check(
            Switch { mask: 2, on: true },
            &[0x29, 2, 0, 0, 0, 0x59, 0],
            Some(7),
        );
        assert!(
            !check(
                LowPower { mask: 2, ctrl: 1 },
                &[0x29, 2, 0, 0, 0, 0x59, 1],
                None
            )
            .expects_reply()
        );
    }
    #[test]
    fn invalid_requests_never_encode() {
        let p = builtin("gh-rpc").unwrap();
        for cmd in [
            RegRead {
                addr: 0xfffd,
                count: 2,
            },
            RegRead {
                addr: 0,
                count: 201,
            },
            RegWrite {
                regs: vec![(0xfffe, 0)],
            },
            RegWrite {
                regs: vec![(1, 2), (3, 4)],
            },
            Switch {
                mask: 0x200,
                on: true,
            },
            ChipCtrl { ctrl: 0xc1 },
            Version { kind: 2 },
            BitWrite {
                addr: 1,
                lsb: 3,
                msb: 4,
                value: 4,
            },
        ] {
            assert!(preview_gh_rpc(&p, &cmd, 7).is_err());
        }
        assert!(preview_gh_rpc(&p, &ChipCtrl { ctrl: 0xc3 }, 0).is_err());
        assert!(
            preview_gh_rpc(&builtin("gh-uprotocol").unwrap(), &Version { kind: 1 }, 1).is_err()
        );
    }
    #[test]
    fn config_batch_is_one_frame_and_requires_its_own_return() {
        let begin = check(DownloadBegin, &[0x59, 0], Some(7));
        check(DownloadEnd, &[0x59, 1], Some(7));
        let batch = check(
            RegList {
                regs: vec![(0x1234, 0xabcd), (2, 3)],
            },
            &[0x65, 4, 52, 18, 205, 171, 2, 0, 3, 0],
            Some(7),
        );
        let reply = incoming(c::KEY_GH3X_REGS_LIST_WRITE_CMD, &[25, 2, 25, 7]);
        assert!(batch.matches(&reply).is_some() && begin.matches(&reply).is_none());
        let max = run(RegList {
            regs: vec![(4, 5); 50],
        });
        assert!(max.bytes.len() <= crate::rpc::MAX_TX_BYTES);
        for regs in [vec![], vec![(4, 5); 51], vec![(0xfffe, 1)]] {
            assert!(preview_gh_rpc(&builtin("gh-rpc").unwrap(), &RegList { regs }, 7).is_err());
        }
    }
}

#[cfg(test)]
#[path = "clock_contract.rs"]
mod clock_contract;
