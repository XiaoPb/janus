use super::*;
use janus_services::Gh3220Command;

pub(super) fn allowed(
    r: &CommandRow,
    p: &Profile,
    gate: bool,
    started: Option<u32>,
    factory: bool,
) -> bool {
    gate && r.state == RowState::Factory
        && p.protocol == "gh-uprotocol"
        && started.is_none()
        && p.commands
            .iter()
            .any(|spec| Some(&spec.id) == r.capability.as_ref())
        && (r.id == "mpt_enter") != factory
}
pub(super) fn draft(q: &Queries, r: &CommandRow, en: bool) -> Result<Gh3220Command, String> {
    let invalid = || tr(en, "请选择有效的产测项目", "Select a valid factory test");
    Ok(match r.id.as_str() {
        "mpt_enter" => Gh3220Command::MptEnter,
        "mpt_exit" => Gh3220Command::MptExit,
        "mpt_result" => Gh3220Command::MptResult,
        "mpt_status" => Gh3220Command::MptStatus,
        "mpt_stop" => Gh3220Command::MptStop,
        "mpt_start" => Gh3220Command::MptStart {
            item: q
                .choice(r, &r.controls[0])
                .filter(|v| *v <= 5)
                .ok_or_else(invalid)? as u8,
        },
        _ => return Err(invalid()),
    })
}
pub(super) fn feedback(
    q: &Queries,
    r: &CommandRow,
    last: Option<&TypedStatus>,
    language: Language,
) -> Option<&'static str> {
    let status = last?;
    let (request_id, kind) = q.output.get(&r.id)?;
    (r.state == RowState::Factory
        && status.request_id == *request_id
        && *kind == q.kind(r)
        && r.capability.as_ref() == Some(&status.id)
        && matches!(
            status.phase,
            TypedPhase::Rejected | TypedPhase::TimedOut | TypedPhase::Failed
        ))
    .then(|| phase(&status.phase, language))
}
pub(super) fn output(row: &str, field: &str, bytes: &[u8], en: bool) -> Option<String> {
    match (row, field, bytes) {
        ("mpt_status" | "mpt_result", "item", [0xff, 0]) => Some(tr(en, "无", "None")),
        ("mpt_status", "item", [id @ 0..=5, 0 | 1]) | ("mpt_result", "item", [id @ 0..=5, ..]) => {
            Some(id.to_string())
        }
        ("mpt_status", "running", [0..=5, 1]) => Some(tr(en, "运行中", "Running")),
        ("mpt_status", "running", [0..=5 | 0xff, 0]) => Some(tr(en, "已停止", "Stopped")),
        ("mpt_result", "values", [0..=5, n, values @ ..])
            if values.len() == 2 * usize::from(*n) && *n != 0 =>
        {
            Some(
                values
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|v| u16::from_le_bytes([v[0], v[1]]).to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        }
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_refusal_is_scoped_to_the_latest_matching_command() {
        let row = command_schema::builtin("gh-uprotocol")
            .unwrap()
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .find(|r| r.id == "mpt_stop")
            .unwrap();
        let mut q = Queries::default();
        let mut s = TypedStatus {
            id: "gh3220.mpt_stop".into(),
            request_id: 17,
            phase: TypedPhase::Rejected,
            elapsed_ms: 12,
            value: Some(vec![1]),
        };
        let message = |q: &Queries, s: &TypedStatus| feedback(q, row, Some(s), Language::English);
        assert_eq!(message(&q, &s), None);
        q.output.insert(row.id.clone(), (17, None));
        assert_eq!(message(&q, &s), Some("Device rejected"));
        s.phase = TypedPhase::Matched;
        assert_eq!(message(&q, &s), None);
        s.phase = TypedPhase::TimedOut;
        assert_eq!(message(&q, &s), Some("Timed out"));
        s.request_id = 18;
        assert_eq!(message(&q, &s), None);
        s.request_id = 17;
        s.id = "gh3220.mpt_start".into();
        assert_eq!(message(&q, &s), None);
    }
    #[test]
    fn factory_reads_are_little_endian_and_session_scoped() {
        assert_eq!(
            output("mpt_result", "values", &[2, 1, 40, 0], false).as_deref(),
            Some("40")
        );
        assert_eq!(output("mpt_result", "values", &[2, 2, 40, 0], false), None);
        let p = janus_services::profile::builtin("gh-uprotocol").unwrap();
        let schema = command_schema::builtin(p.protocol).unwrap();
        let rows: Vec<_> = schema
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .filter(|r| r.state == RowState::Factory)
            .collect();
        assert_eq!(rows.len(), 6);
        for r in rows {
            assert_eq!(allowed(r, &p, true, None, false), r.id == "mpt_enter");
            assert_eq!(allowed(r, &p, true, None, true), r.id != "mpt_enter");
            assert!(!allowed(r, &p, true, Some(2), false));
            assert!(!allowed(r, &p, false, None, true));
        }
    }
    #[test]
    fn idle_is_stopped_in_both_languages_and_invalid_flags_have_no_readout() {
        let row = command_schema::builtin("gh-uprotocol")
            .unwrap()
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .find(|r| r.id == "mpt_status")
            .unwrap();
        let running = row.controls.iter().find(|c| c.id == "running").unwrap();
        for en in [false, true, false] {
            assert_eq!(
                output("mpt_status", "running", &[255, 0], en),
                Some(tr(en, "已停止", "Stopped"))
            );
            assert_eq!(
                output("mpt_status", "item", &[255, 0], en),
                Some(tr(en, "无", "None"))
            );
            assert_eq!(
                output("mpt_status", "running", &[5, 1], en),
                Some(tr(en, "运行中", "Running"))
            );
            assert_eq!(
                output("mpt_status", "running", &[0, 0], en),
                Some(tr(en, "已停止", "Stopped"))
            );
        }
        assert_eq!((&*running.label, &*running.label_en), ("状态", "Status"));
        for payload in [&[255, 1][..], &[6, 0], &[1, 2], &[1], &[255, 0, 1]] {
            assert_eq!(output("mpt_status", "running", payload, false), None);
            assert_eq!(output("mpt_status", "item", payload, false), None);
        }
    }
    #[test]
    fn uid_readout_keeps_all_sixteen_words_for_tooltip_and_copy() {
        let mut bytes = vec![1, 16, 1, 3, 1, 2, 240, 0];
        bytes.resize(34, 0);
        let value = output("mpt_result", "values", &bytes, true).unwrap();
        assert_eq!(
            value,
            "769, 513, 240, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0"
        );
    }
}
