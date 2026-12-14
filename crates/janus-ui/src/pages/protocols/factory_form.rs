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
pub(super) fn output(row: &str, field: &str, bytes: &[u8], en: bool) -> Option<String> {
    match (row, field, bytes) {
        (_, "item", [0xff, ..]) => Some(tr(en, "无", "None")),
        (_, "item", [id @ 0..=5, ..]) => Some(id.to_string()),
        ("mpt_status", "running", [0..=5, flag @ 0..=1]) => Some(if *flag == 1 {
            tr(en, "运行中", "Running")
        } else {
            tr(en, "已停止", "Stopped")
        }),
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
    fn factory_reads_are_little_endian_and_session_scoped() {
        assert_eq!(
            output("mpt_result", "values", &[2, 1, 40, 0], false).as_deref(),
            Some("40")
        );
        assert_eq!(output("mpt_result", "values", &[2, 2, 40, 0], false), None);
        assert_eq!(output("mpt_status", "running", &[255, 0], false), None);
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
}
