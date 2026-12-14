//! Passive host-side facts. Never synthesize an RPC or a firmware measurement.
use super::*;

const GH: &str = "gh-uprotocol";

pub(super) fn supported(protocol: &str, row: &CommandRow) -> bool {
    if protocol == GH && row.state == RowState::Receive && row.id == "function_info" {
        return true;
    }
    protocol == GH
        && row.state == RowState::Local
        && matches!(
            row.id.as_str(),
            "get_status"
                | "get_stats"
                | "get_capture_status"
                | "get_version_types"
                | "get_command_codes"
        )
}

fn catalog(id: &str, en: bool) -> Option<String> {
    let mut rows = command_schema::builtin(GH)
        .ok()?
        .pages
        .iter()
        .flat_map(|p| &p.rows);
    let entries = match id {
        "get_version_types" => rows
            .find(|r| r.id == "version")?
            .controls
            .iter()
            .find(|c| c.id == "kind")?
            .options
            .iter()
            .map(|v| format!("{:02X} {}", v.value, tr(en, &v.label, &v.label_en)))
            .collect::<Vec<_>>(),
        "get_command_codes" => rows
            .filter_map(|r| {
                let code = r.wire.as_deref()?;
                (code.len() == 2 && code.bytes().all(|b| b.is_ascii_hexdigit()))
                    .then(|| format!("{code} {}", tr(en, &r.label, &r.label_en)))
            })
            .collect(),
        _ => return None,
    };
    (!entries.is_empty()).then(|| {
        format!(
            "{} · {}",
            tr(en, "内置目录 (HEX)", "Built-in catalog (HEX)"),
            entries.join(" · ")
        )
    })
}

pub(super) fn value(app: &JanusApp, tab: &Tab, row: &CommandRow, en: bool) -> Option<String> {
    let binding = tab.lease.binding;
    if !supported(binding.protocol.id, row) || !tab.lease.valid(app) {
        return None;
    }
    match row.id.as_str() {
        "function_info" => {
            let info = app.service.gh3220_function_info(binding)?;
            let raw = hex(&info.payload);
            Some(match info.summary() {
                Some((name, n)) => format!("{name} · {n} {} · {raw}", tr(en, "通道", "channels")),
                None => raw,
            })
        }
        "get_status" => Some(tr(en, "本地会话已连接", "Local session connected")),
        "get_stats" => app
            .service
            .devices_stats(binding.device_id)
            .map(|(rx, tx)| {
                format!(
                    "{} · RX {rx} B · TX {tx} B",
                    tr(en, "本机会话", "Host session")
                )
            }),
        "get_capture_status" => Some(format!(
            "{} · {}",
            tr(en, "本地", "Local"),
            csv_text(
                app.service.protocol_csv_status(binding).as_ref(),
                app.language
            )
        )),
        id => catalog(id, en),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_passive_readouts_and_only_on_gh3220() {
        let rows = command_schema::builtin(GH)
            .unwrap()
            .pages
            .iter()
            .flat_map(|p| &p.rows);
        let mut count = 0;
        for row in rows {
            assert!(!supported("gh-rpc", row));
            if supported(GH, row) {
                if row.id == "function_info" {
                    assert_eq!(row.state, RowState::Receive);
                } else {
                    assert_eq!(row.state, RowState::Local);
                }
                assert!(row.controls.iter().all(|c| c.widget == Widget::ReadOnly));
                count += 1;
            }
        }
        assert_eq!(count, 6);
    }

    #[test]
    fn catalog_keeps_shared_opcodes_but_not_composite_workflows() {
        let codes = catalog("get_command_codes", false).unwrap();
        assert!(codes.contains("03 读取寄存器"));
        assert!(codes.contains("03 写入寄存器"));
        assert!(!codes.contains("设备概览"));
        assert!(!codes.contains("开始采集"));
        assert!(
            catalog("get_version_types", true)
                .unwrap()
                .contains("01 Firmware")
        );
        assert!(catalog("clear_stats", false).is_none());
    }
}
