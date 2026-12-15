use super::*;
use janus_services::Gh3220Command;

pub(super) fn allowed(r: &CommandRow, p: &Profile, session: bool) -> bool {
    session
        && r.state == RowState::Sampling
        && p.protocol == "gh-uprotocol"
        && p.commands
            .iter()
            .any(|spec| Some(&spec.id) == r.capability.as_ref())
        && matches!(
            r.capability.as_deref(),
            Some("gh3220.start" | "gh3220.work_mode" | "gh3220.stop")
        )
}
pub(super) fn draft(
    q: &Queries,
    r: &CommandRow,
    en: bool,
    resolve: impl FnOnce(&[u8]) -> Option<u32>,
) -> Result<Gh3220Command, String> {
    let invalid = || {
        tr(
            en,
            "请选择有效的功能、模式和槽位",
            "Select valid functions, mode and slots",
        )
    };
    let ids = |name: &str| {
        q.functions
            .get(&format!("{}.{}", r.id, name))
            .map_or(&[][..], Vec::as_slice)
    };
    let mask = resolve(ids("func_mask"))
        .filter(|v| *v != 0)
        .ok_or_else(invalid)?;
    match r.id.as_str() {
        "stop" => Ok(Gh3220Command::Stop { mask }),
        "start" => {
            let slot_en = ids("slot_en")
                .iter()
                .try_fold(0u8, |bits, id| {
                    1u8.checked_shl((*id).into()).map(|bit| bits | bit)
                })
                .ok_or_else(invalid)?;
            Ok(Gh3220Command::Start { mask, slot_en })
        }
        "work_mode" => {
            let mode = q
                .choice(r, &r.controls[0])
                .filter(|v| *v <= 6)
                .ok_or_else(invalid)? as u8;
            Ok(Gh3220Command::WorkMode { mode, mask })
        }
        _ => Err(invalid()),
    }
}
pub(super) fn guidance(
    row: &CommandRow,
    applied: Option<(u8, u32)>,
    draft: Option<(u8, u32)>,
    start: u32,
    rejected: bool,
    en: bool,
) -> String {
    let Some((mode, mask)) = applied else {
        return tr(
            en,
            "启动前请在工作模式勾选全部所需功能并点「设置」。设置会重置采样。",
            "Select all required functions in Work mode and click Set before starting. Set resets sampling.",
        );
    };
    let name = row.controls[0]
        .options
        .iter()
        .find(|o| o.value == u32::from(mode))
        .map(|o| tr(en, &o.label, &o.label_en))
        .unwrap_or_else(|| mode.to_string());
    let label = tr(en, "上次确认", "Last confirmed");
    let summary = |bits| function_picker::summary("gh-uprotocol", bits, en);
    let mut text = format!("{label}: {name} · {}", summary(mask));
    let missing = start & !mask;
    if missing != 0 {
        let list = summary(missing);
        text.push_str(&tr(
            en,
            &format!("。请将 {list} 加入工作模式并点「设置」，再启动。"),
            &format!(". Include {list} in Work mode and click Set before starting."),
        ));
    } else if rejected {
        text.push_str(&tr(
            en,
            "。启动被拒绝，请检查设备工作模式和所选功能。",
            ". Start rejected. Check the device mode and selected functions.",
        ));
    } else if draft != applied {
        text.push_str(&tr(en, "。当前选择尚未应用。", ". Selection not applied."));
    }
    text.push_str(&tr(en, " 设置会重置采样。", " Set resets sampling."));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn start_uses_slot_bits_stop_uses_its_own_selection() {
        let schema = command_schema::builtin("gh-uprotocol").unwrap();
        let row = |name: &str| {
            schema
                .pages
                .iter()
                .flat_map(|p| &p.rows)
                .find(|r| r.id == name)
                .unwrap()
        };
        let mode = row("work_mode");
        let msg =
            |mask, start, rejected| guidance(mode, mask, Some((1, 67)), start, rejected, true);
        assert!(msg(None, 64, false).contains("Set before starting"));
        assert!(msg(Some((1, 3)), 64, false).contains("SPO2"));
        assert!(msg(Some((1, 3)), 2, false).contains("Selection not applied"));
        assert!(msg(Some((1, 67)), 64, true).contains("Start rejected"));
        assert!(!msg(Some((1, 67)), 64, false).contains("not applied"));
        let mut q = Queries::default();
        q.functions.insert("start.func_mask".into(), vec![1, 6]);
        q.functions.insert("start.slot_en".into(), vec![0, 7]);
        assert_eq!(
            draft(&q, row("start"), true, |ids| (ids == [1, 6])
                .then_some(0x42))
            .unwrap(),
            Gh3220Command::Start {
                slot_en: 129,
                mask: 0x42
            }
        );
        assert!(draft(&q, row("stop"), true, |_| None).is_err());
        q.functions.insert("stop.func_mask".into(), vec![1]);
        assert_eq!(
            draft(&q, row("stop"), true, |ids| (ids == [1]).then_some(2)).unwrap(),
            Gh3220Command::Stop { mask: 2 }
        );

        assert!(draft(&q, row("work_mode"), true, |_| Some(0)).is_err());
        q.functions.insert("start.slot_en".into(), vec![8]);
        assert!(draft(&q, row("start"), true, |_| Some(2)).is_err());
    }
}
