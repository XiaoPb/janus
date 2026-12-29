//! GH3220 operations beyond the production query allow-list. Encoding does not
//! authorize execution: the caller must separately enforce route and session.
use super::*;
use gh_uprotocol::{cmd::Request, mpt};
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gh3220Command {
    LinkCheck,
    RegRead {
        addr: u16,
        count: u8,
    },
    RegWrite {
        addr: u16,
        values: Vec<u16>,
    },
    LoadRegList {
        regs: Vec<(u16, u16)>,
    },
    WorkMode {
        mode: u8,
        mask: u32,
    },
    Start {
        slot_en: u8,
        mask: u32,
    },
    Stop {
        mask: u32,
    },
    SwitchSlotFunc {
        slot: u8,
        extra: u8,
        mask: u32,
        on: bool,
    },
    FifoThr {
        thr: u16,
    },
    ReportEvent {
        mask: u16,
    },
    ChipCtrl {
        ctrl: u8,
    },
    EcgCascade {
        op: u8,
        value: u8,
    },
    PackageTest {
        data: Vec<u8>,
    },
    MptEnter,
    MptExit,
    MptStart {
        item: u8,
    },
    MptResult,
    MptStop,
    MptStatus,
}
impl Gh3220Command {
    pub fn id(&self) -> &'static str {
        use Gh3220Command::*;
        match self {
            LinkCheck => "gh3220.conn_status",
            RegRead { .. } => "gh3220.reg_read",
            RegWrite { .. } => "gh3220.reg_write",
            LoadRegList { .. } => "gh3220.load_reg_list",
            WorkMode { .. } => "gh3220.work_mode",
            Start { .. } => "gh3220.start",
            Stop { .. } => "gh3220.stop",
            SwitchSlotFunc { .. } => "gh3220.switch_slot_func",
            FifoThr { .. } => "gh3220.fifo_thr",
            ReportEvent { .. } => "gh3220.report_event",
            ChipCtrl { .. } => "gh3220.chip_ctrl",
            EcgCascade { .. } => "gh3220.ecg_cascade",
            PackageTest { .. } => "gh3220.package_test",
            MptEnter => "gh3220.mpt_enter",
            MptExit => "gh3220.mpt_exit",
            MptStart { .. } => "gh3220.mpt_start",
            MptResult => "gh3220.mpt_result",
            MptStop => "gh3220.mpt_stop",
            MptStatus => "gh3220.mpt_status",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Response {
    Read { addr: u16, count: u8 },
    EchoOnly,
    Status,
    MptAck,
    Data(Vec<u8>),
    Result,
    Running,
}
impl ReplyMatcher {
    pub fn expects_reply(&self) -> bool {
        !matches!(self.operation, Some(Response::EchoOnly))
            && self.rpc.as_ref().is_none_or(|r| r.expects_reply())
    }
    pub fn is_echo_measurement(&self) -> bool {
        matches!(self.operation, Some(Response::Data(_)))
    }
    pub fn is_status(&self) -> bool {
        matches!(self.operation, Some(Response::Status | Response::MptAck))
    }
    /// A same-opcode MPT error belongs to this transaction, not the next one.
    pub fn invalid_mpt_reply(&self, message: &BinaryMessage, item: Option<u8>) -> bool {
        let BinaryMessage::UProtocol { cmd, payload } = message else {
            return false;
        };
        if *cmd != self.op {
            return false;
        }
        match &self.operation {
            Some(response @ (Response::MptAck | Response::Running | Response::Result)) => {
                response.decode(self.op, message).is_none()
                    || (matches!(response, Response::Result)
                        && payload.first() != Some(&0xff)
                        && payload.first().copied() != item)
            }
            _ => false,
        }
    }
}
impl Response {
    pub(super) fn decode(&self, op: u8, message: &BinaryMessage) -> Option<DecodedReply> {
        let BinaryMessage::UProtocol { cmd, payload } = message else {
            return None;
        };
        if *cmd != op {
            return None;
        }
        let p = payload.as_slice();
        let value = match (self, p) {
            (Self::Read { addr, count }, [0, n, h, l, values @ ..])
                if n == count
                    && u16::from_be_bytes([*h, *l]) == *addr
                    && values.len() == usize::from(*n) * 2 =>
            {
                values
            }
            (Self::Status, [0 | 1]) => p,
            (Self::Status, [0xff]) if !matches!(op, 0x1a | 0xa1) => p,
            (Self::MptAck, [_]) => p,
            (Self::Data(data), _) if data == p => p,
            (Self::Result, [0xff, 0]) => p,
            (Self::Result, [id @ 0..=5, n, values @ ..])
                if *n == [1, 16, 4, 24, 24, 24][usize::from(*id)]
                    && values.len() == usize::from(*n) * 2 =>
            {
                p
            }
            (Self::Running, [0..=5, 0 | 1] | [0xff, 0]) => p,
            _ => return None,
        };
        Some(DecodedReply {
            value: value.to_vec(),
        })
    }
}
// Old SDK reference, ?4.2: 233 payload bytes less the four-byte
// register header. ComBridge manager splits A1 transfers every 50 pairs.
pub fn preview_gh3220(profile: &Profile, cmd: &Gh3220Command) -> Result<TypedRequest, String> {
    use Gh3220Command::*;
    if profile.chip != Chip::Gh3220
        || profile.protocol != Chip::Gh3220.protocol()
        || !profile.commands.iter().any(|v| v.id == cmd.id())
    {
        return Err("command not in GH3220 profile".into());
    }
    let valid =
        |mask: u32| mask != 0 && crate::function_mask::selected(profile.protocol, mask).1 == 0;
    let mut response = Response::Status;
    let req = match *cmd {
        // The SDK requires a nonempty frame but ignores this byte. Keep
        // request echo disjoint from both legal responses.
        LinkCheck => Request::new(0x1a, vec![0xff]),
        RegRead {
            addr,
            count: count @ 1..=114,
        } => {
            response = Response::Read { addr, count };
            Request::reg_read(addr, count)
        }
        RegWrite { addr, ref values } if (1..=114).contains(&values.len()) => {
            // The specified write reply is identical to TX; only a separate read
            // can verify the value. Never accept a local echo as a write receipt.
            response = Response::EchoOnly;
            Request::reg_write(addr, values)
        }
        LoadRegList { ref regs } if (1..=50).contains(&regs.len()) => {
            // GH3220 SDK GH3X2X_UprotocolHandleLoadRegListCmd swaps each
            // network-order word before reading STGh3x2xReg on Nordic LE.
            // The frozen helper writes LE16. Adapt A1 only, before framing.
            let mut request = Request::load_reg_list(regs);
            for word in request.payload.as_chunks_mut::<2>().0 {
                word.swap(0, 1);
            }
            request
        }
        WorkMode {
            mode: mode @ 0..=6,
            mask,
        } if valid(mask) => Request::work_mode(mode, mask),
        Start { slot_en, mask } if valid(mask) => Request::start_ctrl(true, 0, slot_en, mask),
        Stop { mask } if valid(mask) => Request::start_ctrl(false, 0, 0, mask),
        SwitchSlotFunc {
            slot,
            extra,
            mask,
            on,
        } if valid(mask) => Request::switch_slot_func(slot, extra, mask, on),
        // gh_drv_control.h:255-258: reject instead of silently clamping.
        FifoThr { thr: thr @ 3..=800 } => Request::fifo_thr(thr),
        // gh3220Functions.ts:160: omit extension FAST_RECOVERY. These are selectable IRQs,
        // not guaranteed emissions (gh_demo_protocol.c:623 filters the demo reports).
        ReportEvent { mask } if mask & !0x7f77 == 0 => Request::report_event_set(mask),
        ChipCtrl {
            ctrl: ctrl @ (0x5a | 0xc2..=0xc4),
        } => Request::chip_ctrl(ctrl),
        PackageTest { ref data } if (1..=232).contains(&data.len()) => {
            // gh_uprotocol.c:1041 returns n bytes from payload start, including n itself.
            let req = Request::package_test(data);
            response = Response::Data(req.payload[..data.len()].to_vec());
            req
        }
        // gh_uprotocol.c:1079: op 1 toggles cascade, 2/3 select chip 0/1. No ACK.
        EcgCascade { op, value } if matches!((op, value), (1, 0..=1) | (2..=3, 0)) => {
            response = Response::EchoOnly;
            Request::new(gh_uprotocol::command::SET_ECG_CASCADE, vec![op, value])
        }
        MptEnter => Request::mpt_work_mode(mpt::WORK_MODE_ENTER),
        MptExit => Request::mpt_work_mode(mpt::WORK_MODE_EXIT),
        MptStart { item: item @ 0..=5 } => Request::mpt_set_item(item),
        MptResult => {
            response = Response::Result;
            Request::mpt_get_result()
        }
        MptStatus => {
            response = Response::Running;
            Request::mpt_get_status()
        }
        MptStop => Request::mpt_stop_item(),
        _ => return Err("invalid GH3220 command parameters".into()),
    };
    if matches!(cmd, MptEnter | MptExit | MptStart { .. } | MptStop) {
        response = Response::MptAck;
    }
    Ok(TypedRequest {
        bytes: gh3220::encode_command(req.cmd, &req.payload).map_err(|_| "invalid payload")?,
        matcher: ReplyMatcher {
            op: req.cmd,
            kind: None,
            invoke: None,
            rpc: None,
            operation: Some(response),
        },
        timeout_ms: match cmd {
            MptStart { .. } => 10000,
            MptStatus | MptResult => 1000,
            _ => 2000,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{Gh3220Command::*, *};
    fn run(cmd: Gh3220Command) -> TypedRequest {
        preview_gh3220(&crate::profile::builtin("gh-uprotocol").unwrap(), &cmd).unwrap()
    }
    fn msg(cmd: u8, p: &[u8]) -> BinaryMessage {
        BinaryMessage::UProtocol {
            cmd,
            payload: p.to_vec(),
        }
    }
    #[test]
    fn link_ignores_echo_and_requires_binary_status() {
        let r = run(LinkCheck);
        assert_eq!(r.bytes, gh3220::encode_command(0x1a, &[0xff]).unwrap());
        for byte in 0..=255 {
            assert_eq!(r.matcher.matches(&msg(0x1a, &[byte])).is_some(), byte < 2);
        }
        assert!(r.matcher.matches(&msg(0x1a, &[0, 0])).is_none());
        assert!(r.matcher.matches(&msg(0xa1, &[0])).is_none());
    }
    #[test]
    fn register_wire_and_evidence() {
        let r = run(RegRead {
            addr: 0x1234,
            count: 2,
        });
        assert_eq!(r.bytes, [170, 17, 3, 4, 0, 2, 18, 52, 107]);
        let p = [0, 2, 18, 52, 86, 120, 0, 0];
        assert_eq!(
            r.matcher.matches(&msg(3, &p)).unwrap().value,
            [86, 120, 0, 0]
        );
        for i in 0..4 {
            let mut bad = p;
            bad[i] ^= 1;
            assert!(r.matcher.matches(&msg(3, &bad)).is_none());
        }
        assert!(r.matcher.matches(&msg(3, &p[..7])).is_none());
        assert!(r.matcher.matches(&msg(3, &p[..4])).is_none());
        let w = run(RegWrite {
            addr: 0x1234,
            values: vec![0x5678, 0x0123],
        });
        assert_eq!(w.bytes, [170, 17, 3, 8, 1, 2, 18, 52, 86, 120, 1, 35, 172]);
        assert!(!w.matcher.expects_reply());
        assert!(w.matcher.matches(&msg(3, &w.bytes[4..12])).is_none());
        let t = run(LoadRegList {
            regs: vec![(0x1234, 0x5678), (0x9abc, 0xfedc)],
        });
        assert_eq!(
            t.bytes,
            [170, 17, 161, 8, 18, 52, 86, 120, 154, 188, 254, 220, 163]
        );
        assert!(t.matcher.is_status());
        assert!(t.matcher.matches(&msg(0xa1, &[0xff])).is_none());
        assert_eq!(t.matcher.matches(&msg(0xa1, &[1])).unwrap().value, [1]);
        assert!(t.matcher.matches(&msg(0xa1, &[0, 0])).is_none());
    }
    #[test]
    fn operations_reject_cross_profile_and_bad_lengths() {
        let mut p = crate::profile::builtin("gh-uprotocol").unwrap();
        let original = p.clone();
        assert!(preview_gh3220(&p, &MptEnter).is_ok());
        assert_eq!(p, original);
        p.commands.retain(|v| v.id != "gh3220.mpt_enter");
        assert!(preview_gh3220(&p, &MptEnter).is_err());
        assert!(preview_gh3220(&p, &MptExit).is_ok());
        for c in [
            RegRead { addr: 0, count: 0 },
            RegRead {
                addr: 0,
                count: 115,
            },
            RegWrite {
                addr: 0,
                values: vec![0; 115],
            },
            LoadRegList {
                regs: vec![(0, 0); 51],
            },
            Start {
                mask: 1 << 16,
                slot_en: 0,
            },
            Stop { mask: 0 },
            ChipCtrl { ctrl: 0x5b },
            MptStart { item: 6 },
            PackageTest { data: vec![0; 233] },
        ] {
            assert!(preview_gh3220(&p, &c).is_err());
        }
        p.commands.clear();
        assert!(preview_gh3220(&p, &MptEnter).is_err());
        assert!(preview_gh3220(&crate::profile::builtin("gh-rpc").unwrap(), &MptEnter).is_err());
    }
    #[test]
    fn event_fifo_and_cascade_limits() {
        let p = crate::profile::builtin("gh-uprotocol").unwrap();
        for i in 0..16 {
            let mask = 1 << i;
            assert_eq!(
                preview_gh3220(&p, &ReportEvent { mask }).is_ok(),
                mask & 0x7f77 != 0
            );
        }
        assert_eq!(
            &run(ReportEvent { mask: 0x7f77 }).bytes[4..6],
            &[0x7f, 0x77]
        );
        for thr in [0, 2, 3, 800, 801, 65535] {
            assert_eq!(
                preview_gh3220(&p, &FifoThr { thr }).is_ok(),
                (3..=800).contains(&thr)
            );
        }
        for (op, value) in [(1, 0), (1, 1), (2, 0), (3, 0)] {
            let req = run(EcgCascade { op, value });
            assert_eq!(&req.bytes[2..6], &[0x26, 2, op, value]);
            assert!(!req.matcher.expects_reply());
        }
        assert!(preview_gh3220(&p, &EcgCascade { op: 2, value: 1 }).is_err());
    }
    #[test]
    fn mpt_receipts_and_results_follow_item_contract() {
        for (cmd, timeout) in [(MptStart { item: 0 }, 10000), (MptStop, 2000)] {
            let req = run(cmd);
            assert!(req.matcher.expects_reply(), "{:?} requires ACK", req.bytes);
            assert_eq!(req.timeout_ms, timeout);
            assert_eq!(
                req.matcher
                    .matches(&msg(req.bytes[2], &[42]))
                    .unwrap()
                    .value,
                [42]
            );
        }
        assert!(
            run(MptStatus)
                .matcher
                .matches(&msg(0x83, &[255, 1]))
                .is_none()
        );
        let result = run(MptResult);
        for (item, n) in [1, 16, 4, 24, 24, 24].into_iter().enumerate() {
            let mut payload = vec![item as u8, n];
            payload.resize(2 + 2 * usize::from(n), 0);
            assert!(result.matcher.matches(&msg(0x81, &payload)).is_some());
            assert!(
                result
                    .matcher
                    .matches(&msg(0x81, &[item as u8, 0]))
                    .is_none()
            );
        }
    }
    #[test]
    fn mode_and_sampling_formats_are_distinct() {
        assert_eq!(run(MptEnter).bytes, [170, 17, 16, 1, 7, 196]);
        assert_eq!(run(MptExit).bytes, [170, 17, 16, 1, 3, 216]);
        let s = run(Start {
            slot_en: 1,
            mask: 0x42,
        });
        assert_eq!(&s.bytes[2..11], &[12, 7, 0, 0, 1, 66, 0, 0, 0]);
        assert!(s.matcher.matches(&msg(0x10, &[0])).is_none());
        assert!(s.matcher.matches(&msg(12, &[0])).is_some());
        assert_eq!(
            &run(Stop { mask: 0x42 }).bytes[4..11],
            &[1, 0, 0, 66, 0, 0, 0]
        );
        assert_eq!(
            &run(WorkMode {
                mode: 1,
                mask: 0x42
            })
            .bytes[4..9],
            &[1, 66, 0, 0, 0]
        );
        let m = run(MptStart { item: 3 });
        for status in [0, 1, 255] {
            assert_eq!(
                m.matcher.matches(&msg(0x80, &[status])).unwrap().value,
                [status]
            );
        }
        assert_eq!(m.matcher.matches(&msg(0x80, &[3])).unwrap().value, [3]);
        let e = run(PackageTest { data: vec![12, 45] });
        assert!(e.matcher.is_echo_measurement());
        assert!(e.matcher.matches(&msg(5, &[2, 12, 45])).is_none());
        assert!(e.matcher.matches(&msg(5, &[12, 45])).is_none());
        assert!(e.matcher.matches(&msg(5, &[2, 12])).is_some());
        let f = run(MptResult);
        assert!(f.matcher.matches(&msg(0x81, &[3, 1, 10, 12])).is_none());
        assert!(f.matcher.matches(&msg(0x81, &[3, 2, 10, 12])).is_none());
    }
}
