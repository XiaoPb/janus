use super::*;
use janus_services::GhRpcCommand;

fn stage_allowed(row: &str, count: Option<usize>) -> bool {
    match row {
        "download" => count != Some(0),
        "reg_list" => matches!(count, Some(0..=299)),
        _ => count.is_none(),
    }
}
pub(super) fn allowed(
    q: &Queries,
    r: &CommandRow,
    p: &Profile,
    gate: bool,
    count: Option<usize>,
) -> bool {
    gate && stage_allowed(&r.id, count)
        && p.protocol == "gh-rpc"
        && ((r.state == RowState::Preview
            && r.capability.as_deref() == Some("gh3036.version")
            && q.eligible(r, p))
            || (r.state == RowState::RpcAction
                && p.commands
                    .iter()
                    .any(|spec| Some(&spec.id) == r.capability.as_ref())))
}

pub(super) fn draft(
    q: &Queries,
    r: &CommandRow,
    en: bool,
    cx: &Context<JanusApp>,
    count: Option<usize>,
    resolve: impl FnOnce(&[u8]) -> Option<u32>,
) -> Result<GhRpcCommand, String> {
    let invalid = || {
        tr(
            en,
            "请检查参数范围或功能选择",
            "Check the value range and function selection",
        )
    };
    let text = |name: &str| {
        q.inputs
            .get(&format!("{}.{}", r.id, name))
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default()
    };
    let word = |name: &str| register_form::word(&text(name)).ok_or_else(invalid);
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
        "download" if count.is_none() => GhRpcCommand::DownloadBegin,
        "download" if matches!(count, Some(1..=300)) => GhRpcCommand::DownloadEnd,
        "reg_list" => GhRpcCommand::RegList {
            regs: device_form::batch(&text("regs"))
                .filter(|v| {
                    count.is_some_and(|n| n + v.len() <= 300) && v.iter().all(|(a, _)| *a < 0xfffe)
                })
                .ok_or_else(|| {
                    tr(
                        en,
                        "每批 1–50 组，总计最多 300 组；地址须小于 FFFE。",
                        "Use 1–50 pairs, total up to 300. Addresses must be below FFFE.",
                    )
                })?,
        },
        "version" => GhRpcCommand::Version {
            kind: option("kind")?,
        },
        "reg_read" => GhRpcCommand::RegRead {
            addr: word("reg_addr")?,
            count: text("read_len")
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|n| (1..=200).contains(n))
                .ok_or_else(invalid)?,
        },
        "reg_write" => GhRpcCommand::RegWrite {
            regs: vec![(word("reg_addr")?, word("reg_val")?)],
        },
        "link_status" => GhRpcCommand::LinkStatus {
            kind: option("link_type")?,
        },
        "factory_get" => GhRpcCommand::FactoryGet {
            mode: option("test_mode")?,
        },
        "factory_set" => GhRpcCommand::FactorySet {
            mode: option("test_mode")?,
        },
        "chip_ctrl" => GhRpcCommand::ChipCtrl {
            ctrl: option("ctrl_type")?,
        },
        "switch" => GhRpcCommand::Switch {
            mask: resolve(
                q.functions
                    .get("switch.target_func_mode")
                    .ok_or_else(invalid)?,
            )
            .filter(|v| *v != 0)
            .ok_or_else(invalid)?,
            on: option("ctrl_type")? == 0,
        },
        _ => return Err(invalid()),
    })
}
pub(super) fn output(row: &str, bytes: &[u8], en: bool) -> Option<String> {
    match (row, bytes) {
        ("link_status", [0]) => Some(tr(en, "芯片 ID 匹配", "Chip ID matched")),
        ("link_status", [1]) => Some(tr(en, "芯片 ID 不匹配", "Chip ID mismatch")),
        ("reg_read" | "factory_get", data) if !data.is_empty() && data.len().is_multiple_of(2) => {
            Some(
                data.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| {
                        let n = u16::from_le_bytes(*b);
                        if row == "reg_read" {
                            format!("0x{n:04X}")
                        } else {
                            n.to_string()
                        }
                    })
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
    fn rpc_pairs_only_no_cross_profile_reuse() {
        let schema = command_schema::builtin("gh-rpc").unwrap();
        let mut p = janus_services::profile::builtin("gh-rpc").unwrap();
        let q = Queries::default();
        let rows: Vec<_> = schema
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .filter(|r| allowed(&q, r, &p, true, None))
            .collect();
        assert_eq!(rows.len(), 9);
        assert!(!stage_allowed("download", Some(0)));
        assert!(stage_allowed("download", Some(300)));
        assert!(stage_allowed("reg_list", Some(0)));
        assert!(!stage_allowed("reg_list", Some(300)));
        assert!(!stage_allowed("version", Some(1)));
        assert!(rows.iter().all(|r| !allowed(&q, r, &p, false, None)));
        p.commands.clear();
        assert!(rows.iter().all(|r| !allowed(&q, r, &p, true, None)));
    }
    #[test]
    fn rpc_returns_are_typed() {
        assert_eq!(
            output("reg_read", &[0x34, 0x12], true).as_deref(),
            Some("0x1234")
        );
        assert_eq!(output("factory_get", &[40, 0], true).as_deref(), Some("40"));
        assert!(output("reg_read", &[1], true).is_none());
        assert!(output("link_status", &[2], true).is_none());
    }
}
