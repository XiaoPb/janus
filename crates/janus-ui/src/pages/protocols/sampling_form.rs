use super::*;
use janus_services::Gh3220Command;

pub(super) fn allowed(r: &CommandRow, p: &Profile, session: bool, started: Option<u32>) -> bool {
    session
        && r.state == RowState::Sampling
        && p.protocol == "gh-uprotocol"
        && p.commands
            .iter()
            .any(|spec| Some(&spec.id) == r.capability.as_ref())
        && match r.capability.as_deref() {
            Some("gh3220.start" | "gh3220.work_mode") => started.is_none(),
            Some("gh3220.stop") => started.is_some(),
            _ => false,
        }
}
pub(super) fn draft(
    q: &Queries,
    r: &CommandRow,
    en: bool,
    started: Option<u32>,
    resolve: impl FnOnce(&[u8]) -> Option<u32>,
) -> Result<Gh3220Command, String> {
    let invalid = || {
        tr(
            en,
            "请选择有效的功能、模式和槽位",
            "Select valid functions, mode and slots",
        )
    };
    if r.id == "stop" {
        return started
            .map(|mask| Gh3220Command::Stop { mask })
            .ok_or_else(invalid);
    }
    let ids = |name: &str| {
        q.functions
            .get(&format!("{}.{}", r.id, name))
            .map_or(&[][..], Vec::as_slice)
    };
    let mask = resolve(ids("func_mask"))
        .filter(|v| *v != 0)
        .ok_or_else(invalid)?;
    match r.id.as_str() {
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
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn start_uses_slot_bits_stop_uses_only_matched_start() {
        let schema = command_schema::builtin("gh-uprotocol").unwrap();
        let row = |name: &str| {
            schema
                .pages
                .iter()
                .flat_map(|p| &p.rows)
                .find(|r| r.id == name)
                .unwrap()
        };
        let mut q = Queries::default();
        q.functions.insert("start.func_mask".into(), vec![1, 6]);
        q.functions.insert("start.slot_en".into(), vec![0, 7]);
        assert_eq!(
            draft(&q, row("start"), true, None, |ids| (ids == [1, 6])
                .then_some(0x42))
            .unwrap(),
            Gh3220Command::Start {
                slot_en: 129,
                mask: 0x42
            }
        );
        assert_eq!(
            draft(&q, row("stop"), true, Some(2), |_| unreachable!()).unwrap(),
            Gh3220Command::Stop { mask: 2 }
        );
        assert!(draft(&q, row("stop"), true, None, |_| unreachable!()).is_err());
        assert!(draft(&q, row("work_mode"), true, None, |_| Some(0)).is_err());
        q.functions.insert("start.slot_en".into(), vec![8]);
        assert!(draft(&q, row("start"), true, None, |_| Some(2)).is_err());
    }
}
