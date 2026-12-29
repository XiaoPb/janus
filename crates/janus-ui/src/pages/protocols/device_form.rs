use super::*;
use janus_services::Gh3220Command;

pub(super) fn allowed(
    r: &CommandRow,
    p: &Profile,
    gate: bool,
    started: Option<u32>,
    idle_confirmed: impl FnOnce() -> bool,
) -> bool {
    gate && r.state == RowState::DeviceAction
        && p.protocol == "gh-uprotocol"
        && p.commands
            .iter()
            .any(|spec| Some(&spec.id) == r.capability.as_ref())
        && match r.id.as_str() {
            "conn_status" | "load_reg_list" => started.is_none() && idle_confirmed(),
            "chip_ctrl" => started.is_none(),
            _ => true,
        }
}
fn packet(raw: &str) -> Option<Vec<u8>> {
    let hex = raw
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .take(465)
        .collect::<String>();
    if hex.is_empty() || hex.len() > 464 || !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        return None;
    }
    hex.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| {
            u8::from_str_radix(std::str::from_utf8(b).ok()?, 16)
                .ok()
                .filter(|_| b.iter().all(u8::is_ascii_hexdigit))
        })
        .collect()
}
pub(super) fn batch(raw: &str) -> Option<Vec<(u16, u16)>> {
    let regs = raw
        .trim()
        .split([',', '，', ';', '；', '\n'])
        .take(51)
        .map(|pair| {
            let (a, v) = pair.split_once('=')?;
            Some((register_form::word(a)?, register_form::word(v)?))
        })
        .collect::<Option<Vec<_>>>()?;
    (1..=50).contains(&regs.len()).then_some(regs)
}
fn events(ids: &[u8]) -> Option<u16> {
    ids.iter().try_fold(0u16, |mask, id| match id {
        0..=2 | 4..=6 | 8..=14 => Some(mask | (1 << id)),
        _ => None,
    })
}
pub(super) fn draft(
    q: &Queries,
    r: &CommandRow,
    en: bool,
    cx: &Context<JanusApp>,
    resolve: impl FnOnce(&[u8]) -> Option<u32>,
) -> Result<Gh3220Command, String> {
    let invalid = || {
        tr(
            en,
            "请检查参数范围或功能选择",
            "Check the value range and function selection",
        )
    };
    let ids = |name: &str| {
        q.functions
            .get(&format!("{}.{}", r.id, name))
            .map_or(&[][..], Vec::as_slice)
    };
    let text = |name: &str| {
        q.inputs
            .get(&format!("{}.{}", r.id, name))
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default()
    };
    let option = |name: &str| {
        r.controls
            .iter()
            .find(|c| c.id == name)
            .and_then(|c| {
                q.choice(r, c)
                    .filter(|n| c.options.iter().any(|o| o.value == *n))
            })
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(invalid)
    };
    Ok(match r.id.as_str() {
        "conn_status" => Gh3220Command::LinkCheck,
        "load_reg_list" => Gh3220Command::LoadRegList {
            regs: batch(&text("regs")).ok_or_else(|| {
                tr(
                    en,
                    "请输入 1–50 组十六进制地址和值，如 1234=ABCD,1235=0001",
                    "Use 1–50 hexadecimal pairs, e.g. 1234=ABCD,1235=0001",
                )
            })?,
        },
        "chip_ctrl" => Gh3220Command::ChipCtrl {
            ctrl: option("ctrl")?,
        },
        "report_event" => Gh3220Command::ReportEvent {
            mask: events(ids("mask")).ok_or_else(invalid)?,
        },
        "ecg_cascade" => {
            let (op, value) = match option("operation")? {
                0 => (1, 0),
                1 => (1, 1),
                2 => (2, 0),
                3 => (3, 0),
                _ => return Err(invalid()),
            };
            Gh3220Command::EcgCascade { op, value }
        }
        "package_test" => Gh3220Command::PackageTest {
            data: packet(&text("data")).ok_or_else(|| {
                tr(
                    en,
                    "请填写 1–232 个十六进制字节，如 0A FF",
                    "Use 1–232 hex bytes, e.g. 0A FF",
                )
            })?,
        },
        "fifo_thr" => Gh3220Command::FifoThr {
            thr: text("thr")
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|v| (3..=800).contains(v))
                .ok_or_else(invalid)?,
        },
        "switch_slot_func" => Gh3220Command::SwitchSlotFunc {
            slot: text("slot").trim().parse::<u8>().map_err(|_| invalid())?,
            extra: register_form::word(&text("extra"))
                .and_then(|v| v.try_into().ok())
                .ok_or_else(invalid)?,
            mask: resolve(ids("func_mask"))
                .filter(|v| *v != 0)
                .ok_or_else(invalid)?,
            on: option("on")? == 1,
        },
        _ => return Err(invalid()),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lists_are_atomic_and_bounded() {
        assert_eq!(
            batch("0x1234=abcd，1235=0"),
            Some(vec![(0x1234, 0xabcd), (0x1235, 0)])
        );
        assert!(batch("1234=1,2=10000").is_none());
        assert!(batch(&["31=2"; 51].join(",")).is_none());
        assert_eq!(events(&[0, 4, 14]), Some(0x4011));
        assert_eq!(packet("0A ff"), Some(vec![10, 255]));
        assert!(packet("F").is_none());
        assert!(packet(&"ff".repeat(233)).is_none());
        assert_eq!(events(&[]), Some(0));
        for n in [3, 7, 15, 255] {
            assert_eq!(events(&[n]), None);
        }
    }
}
