//! Local process history for completed engineering runs. No transport operations.
use super::*;
use janus_services::factory_mpt::{Fault, Recovery};

#[derive(Clone, Copy)]
enum Format {
    Json,
    Csv,
}
impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
        }
    }
}

pub(in super::super) fn available(hardware: bool) -> bool {
    cfg!(feature = "factory-engineering") && hardware
}

fn export(
    app: &mut JanusApp,
    run_id: u64,
    format: Format,
    window: &Window,
    cx: &mut Context<JanusApp>,
) {
    // Identical trust boundary as the online Engineering UI. In mock mode
    // and in ordinary builds there is no history/export action.
    if !available(!app.is_mock())
        || app.route != crate::Route::Tools
        || app.toolbox.active != Factory
        || app.toolbox.factory.history_picker.is_some()
    {
        return;
    }
    let en = app.language == janus_services::Language::English;
    let origin = window.window_handle();
    let failure = word(en, "无法导出产测记录", "Could not export factory record");
    // Freeze exact selected terminal snapshot before the native picker. A
    // later run, tab close, device disconnect or retention eviction cannot
    // affect which run the chosen output contains.
    let Some(bytes) = app.service.factory_history_report(run_id) else {
        operation_failure(app, origin, ("产测历史", "Factory history"), failure, None);
        return;
    };
    let Some(dir) = crate::platform_paths::export_start_dir(None, || Some(".".into())) else {
        operation_failure(app, origin, ("产测历史", "Factory history"), failure, None);
        return;
    };
    let name = format!(
        "factory-{}-{}.{}",
        janus_core::time::unix_now_ms(),
        run_id,
        format.extension()
    );
    let picker = cx.prompt_for_new_path(&dir, Some(&name));
    let ticket = Rc::new(());
    app.toolbox.factory.history_picker = Some(ticket.clone());
    cx.notify();
    cx.spawn(async move |this, cx| {
        let failed = match picker.await {
            Ok(Ok(Some(path))) => {
                cx.background_spawn(async move {
                    let data = match format {
                        Format::Json => bytes,
                        Format::Csv => match janus_services::FactoryTask::engineering_csv(&bytes) {
                            Some(csv) => csv,
                            None => return true,
                        },
                    };
                    crate::pages::protocols::publish_local(&path, &data, format.extension())
                        .is_err()
                })
                .await
            }
            Ok(Ok(None)) => false,
            _ => true,
        };
        let _ = this.update(cx, |app, cx| {
            if app
                .toolbox
                .factory
                .history_picker
                .as_ref()
                .is_some_and(|p| Rc::ptr_eq(p, &ticket))
            {
                app.toolbox.factory.history_picker = None;
                if failed {
                    operation_failure(app, origin, ("产测历史", "Factory history"), failure, None);
                }
                cx.notify();
            }
        });
    })
    .detach();
}

fn recovery_label(value: Recovery, en: bool) -> &'static str {
    match value {
        Recovery::NotEntered => word(en, "未进入", "Not entered"),
        Recovery::Required => word(en, "需要恢复", "Recovery required"),
        Recovery::Unknown => word(en, "恢复未确认", "Unconfirmed"),
        Recovery::Confirmed => word(en, "已确认", "Confirmed"),
    }
}
fn state_label(fault: Option<Fault>, en: bool) -> &'static str {
    match fault {
        Some(Fault::Cancelled) => word(en, "已取消", "Cancelled"),
        Some(_) => word(en, "异常结束", "Ended with fault"),
        None => word(en, "已结束", "Finished"),
    }
}

pub(in super::super) fn view(
    page: &Workspace,
    service: &janus_services::AppService,
    t: Tokens,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = |z, e| word(en, z, e);
    let records = service.factory_history();
    let mut body = div().flex().flex_col().gap(px(space::SM)).child(
        div().text_sm().text_color(rgb(t.ink_muted)).child(w(
            "仅本次应用运行，保留最近 32 轮工程记录，不代表产品放行。导出包含原始 UID，请妥善保管。",
            "Current application process only; latest 32 engineering records. Not a release verdict. Exports include raw UID.",
        )),
    );
    if records.is_empty() {
        body = body.child(
            div()
                .text_color(rgb(t.ink_muted))
                .child(w("没有已结束的产测记录", "No completed factory records")),
        );
    }
    for record in records {
        let run_id = record.run_id;
        let mut row = div()
            .flex()
            .w_full()
            .items_center()
            .flex_wrap()
            .gap(px(space::SM))
            .child(div().child(format!("#{run_id} · {}", record.source)))
            .child(div().child(state_label(record.fault, en)))
            .child(div().child(format!(
                "{}: {}",
                w("恢复", "Recovery"),
                recovery_label(record.recovery, en)
            )))
            .child(div().child(format!(
                "{}: {}/{}",
                w("测项", "Items"),
                record.rows,
                record.planned_rows
            )));
        if let Some(fault) = record.fault {
            row = row.child(div().text_color(rgb(t.warn)).child(format!("{fault:?}")));
        }
        if let Some(cleanup) = record.cleanup_error {
            row = row.child(
                div()
                    .text_color(rgb(t.warn))
                    .child(format!("{}: {cleanup:?}", w("清理", "Cleanup"))),
            );
        }
        for format in [Format::Json, Format::Csv] {
            let ext = format.extension();
            row = row.child(
                regular_button(Button::new(format!("factory-history-{run_id}-{ext}")))
                    .label(match format {
                        Format::Json => w("导出 JSON", "Export JSON"),
                        Format::Csv => w("导出 CSV", "Export CSV"),
                    })
                    .neutral_outline()
                    .disabled(page.history_picker.is_some())
                    .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                        export(app, run_id, format, window, cx)
                    })),
            );
        }
        body = body.child(row.border_b_1().border_color(rgb(t.line)).py(px(space::XS)));
    }
    card(
        &t,
        Some(w("工程产测历史", "Engineering factory history").into()),
        body.into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn completion_and_recovery_are_independent_and_never_claim_release() {
        assert!(!available(false));
        assert_eq!(available(true), cfg!(feature = "factory-engineering"));
        assert_eq!(state_label(None, true), "Finished");
        assert_eq!(state_label(Some(Fault::Cancelled), true), "Cancelled");
        assert_eq!(
            state_label(Some(Fault::Threshold), true),
            "Ended with fault"
        );
        assert_eq!(recovery_label(Recovery::Unknown, true), "Unconfirmed");
        assert_eq!(recovery_label(Recovery::Confirmed, true), "Confirmed");
    }
}
