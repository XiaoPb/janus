//! Host-side readouts and a tab-local display baseline. No device commands.
use super::*;

const GH: &str = "gh-uprotocol";

fn displayed_bytes(q: &Queries, lease: &Lease, totals: (u64, u64)) -> (u64, u64) {
    let Some((owner, (rx, tx))) = q.stats_baseline.as_ref() else {
        return totals;
    };
    if owner != lease || totals.0 < *rx || totals.1 < *tx {
        return totals;
    }
    (totals.0 - rx, totals.1 - tx)
}

fn clear_row(protocol: &str, row: &CommandRow) -> bool {
    protocol == GH
        && row.state == RowState::Local
        && row.id == "clear_stats"
        && row.capability.is_none()
        && row.wire.is_none()
        && matches!(row.controls.as_slice(), [c] if c.id == "clear" && c.widget == Widget::Button)
}

fn preference_row(protocol: &str, row: &CommandRow) -> bool {
    protocol == GH
        && row.state == RowState::Local
        && row.id == "update_preferences"
        && row.capability.is_none()
        && row.wire.is_none()
        && matches!(row.controls.as_slice(), [c] if c.id == "auto_csv" && c.widget == Widget::Button)
}

pub(super) fn local_action(
    form: &Form<'_>,
    row: &'static CommandRow,
    control: &Control,
    cx: &Context<JanusApp>,
) -> Option<Button> {
    let lease = form.tab.lease.clone();
    let protocol = lease.binding.protocol.id;
    let preference = preference_row(protocol, row);
    if !preference && !clear_row(protocol, row) {
        return None;
    }
    let id = form.tab.id;
    let enabled = preference
        .then(|| form.app.gh3220_auto_csv().ok())
        .flatten();
    let label = match enabled {
        Some(true) => tr(form.en, "关闭", "Disable"),
        Some(false) => tr(form.en, "开启", "Enable"),
        None => tr(form.en, &control.label, &control.label_en),
    };
    let note = tr(form.en, row.note.as_deref()?, row.note_en.as_deref()?);
    Some(
        regular_button(Button::new(format!("local-{id}-{}", row.id)))
            .neutral_outline()
            .label(label)
            .tooltip(note)
            .min_w(px(ACTION_MIN_WIDTH))
            .disabled(!lease.valid(form.app) || (preference && enabled.is_none()))
            .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                let desk = &app.protocol_panel.live.desk;
                let Some(tab) = desk.current().filter(|tab| {
                    app.route == Route::Protocols
                        && tab.id == id
                        && tab.lease == lease
                        && lease.valid(app)
                        && current(tab).is_some_and(|page| {
                            page.rows.iter().any(|other| std::ptr::eq(other, row))
                        })
                }) else {
                    return;
                };
                if preference {
                    let Some(old) = enabled else { return };
                    if app.gh3220_auto_csv() != Ok(old) {
                        return;
                    }
                    let failed = app.set_gh3220_auto_csv(!old).is_err();
                    if let Some(tab) = app.protocol_panel.live.desk.lookup(id) {
                        tab.queries.csv_preference_failed = failed;
                    }
                    cx.notify();
                    return;
                }
                let Some(bytes) = app.service.devices_stats(tab.lease.binding.device_id) else {
                    return;
                };
                if let Some(tab) = app.protocol_panel.live.desk.lookup(id) {
                    tab.queries.stats_baseline = Some((lease.clone(), bytes));
                    cx.notify();
                }
            })),
    )
}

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
                | "get_preferences"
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
        "get_preferences" => {
            let mut value = match app.gh3220_auto_csv() {
                Ok(true) => tr(en, "已开启", "Enabled"),
                Ok(false) => tr(en, "已关闭", "Disabled"),
                Err(()) => return Some(tr(en, "无法读取偏好设置", "Cannot read preferences")),
            };
            if tab.queries.csv_preference_failed {
                value.push_str(&tr(en, " · 保存失败", " · Save failed"));
            }
            if let Some(root) =
                capture_root(&app.preferences.applied().path, std::env::home_dir(), None)
            {
                value.push_str(&format!(" · {}", root.display()));
            }
            Some(value)
        }
        "get_stats" => app.service.devices_stats(binding.device_id).map(|totals| {
            let (rx, tx) = displayed_bytes(&tab.queries, &tab.lease, totals);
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
    fn preference_is_an_explicit_local_action_only() {
        let rows = command_schema::builtin(GH)
            .unwrap()
            .pages
            .iter()
            .flat_map(|p| &p.rows);
        let row = rows.clone().find(|r| r.id == "update_preferences").unwrap();
        assert_eq!(row.controls[0].widget, Widget::Button);
        assert!(row.capability.is_none() && row.wire.is_none());
        assert!(preference_row(GH, row));
        assert!(!preference_row("gh-rpc", row));
        let mut changed = row.clone();
        changed.wire = Some("0C".into());
        assert!(!preference_row(GH, &changed));
        let read = rows.clone().find(|r| r.id == "get_preferences").unwrap();
        assert!(supported(GH, read));
        assert!(!supported(GH, row));
    }

    #[test]
    fn gh3220_clear_is_local_only() {
        let row = command_schema::builtin(GH)
            .unwrap()
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .find(|r| r.id == "clear_stats")
            .unwrap();
        assert_eq!(row.state, RowState::Local);
        assert!(row.capability.is_none() && row.wire.is_none());
        assert_eq!(row.controls.len(), 1);
        assert_eq!(row.controls[0].widget, Widget::Button);
        assert!(!supported(GH, row));
        assert!(clear_row(GH, row));
        assert!(!clear_row("gh-rpc", row));
        let mut altered = row.clone();
        altered.capability = Some("gh3220.version".into());
        assert!(!clear_row(GH, &altered));
    }

    #[test]
    fn displayed_bytes_reset_only_for_the_exact_tab_and_lease() {
        let protocol = janus_services::AppService::default()
            .protocol_catalog()
            .iter()
            .find(|p| p.id == GH)
            .copied()
            .unwrap();
        let lease = Lease {
            binding: StreamBinding {
                device_id: 28,
                transport: janus_services::TransportType::Tcp,
                protocol,
                generation: 4,
            },
            session: SessionKey {
                session_id: 28,
                epoch: 9,
            },
            route: "tcp/rx".into(),
        };
        let mut q = Queries::default();
        let totals = (123, 78);
        assert_eq!(displayed_bytes(&q, &lease, totals), totals);
        q.stats_baseline = Some((lease.clone(), totals));
        assert_eq!(displayed_bytes(&q, &lease, totals), (0, 0));
        assert_eq!(displayed_bytes(&q, &lease, (128, 91)), (5, 13));
        assert_eq!(displayed_bytes(&Queries::default(), &lease, totals), totals);
        let mut changed = lease.clone();
        changed.binding.generation += 1;
        assert_eq!(displayed_bytes(&q, &changed, totals), totals);
        changed = lease.clone();
        changed.session.epoch += 1;
        assert_eq!(displayed_bytes(&q, &changed, totals), totals);
        changed = lease.clone();
        changed.route = "other/rx".into();
        assert_eq!(displayed_bytes(&q, &changed, totals), totals);
        assert_eq!(displayed_bytes(&q, &lease, (5, 1)), (5, 1));
    }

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
        assert_eq!(count, 7);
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
