//! Completed engineering runs and explicitly selected archives. No transport operations.
use super::*;
use janus_services::factory_mpt::{Fault, Recovery};
use janus_services::{
    FactoryTask,
    factory::archive::{ArchiveSummary, Provenance, Recovery as ArchivedRecovery, ReportSource},
};

pub(super) struct State {
    directory: PathBuf,
    records: Vec<ArchiveSummary>,
}

#[derive(Clone, Copy)]
enum ArchivedAction {
    Export(Format),
    Daily,
    Sync,
}

fn enabled(app: &JanusApp) -> bool {
    available(!app.is_mock())
        && app.route == crate::Route::Tools
        && app.toolbox.active == Factory
        && app.toolbox.factory.history_picker.is_none()
}

fn archivable(source: &str) -> bool {
    matches!(
        source,
        "engineering_mpt" | "engineering_rpc_mcu" | "engineering_rpc_app"
    )
}

fn begin(app: &mut JanusApp, cx: &mut Context<JanusApp>) -> Rc<()> {
    let ticket = Rc::new(());
    app.toolbox.factory.history_picker = Some(ticket.clone());
    cx.notify();
    ticket
}

fn finish(
    app: &mut JanusApp,
    cx: &mut Context<JanusApp>,
    ticket: &Rc<()>,
    window: AnyWindowHandle,
    result: Result<Option<State>, ()>,
) {
    let page = &mut app.toolbox.factory;
    if !page
        .history_picker
        .as_ref()
        .is_some_and(|p| Rc::ptr_eq(p, ticket))
    {
        return;
    }
    page.history_picker = None;
    match result {
        Ok(Some(state)) => page.history_archive = Some(state),
        Ok(None) => {}
        Err(()) => operation_failure(
            app,
            window,
            ("工程归档", "Engineering archive"),
            word(
                app.language == janus_services::Language::English,
                "无法处理工程归档",
                "Could not process engineering archive",
            ),
            None,
        ),
    }
    cx.notify();
}

fn choose(
    app: &mut JanusApp,
    window: &Window,
    cx: &mut Context<JanusApp>,
    save: Option<(u64, Provenance)>,
) {
    if !enabled(app) {
        return;
    }
    let origin = window.window_handle();
    let ticket = begin(app, cx);
    let snapshot = match save {
        Some((run_id, provenance)) => {
            match app.service.factory_archive_snapshot(run_id, provenance) {
                Ok(snapshot) => Some(snapshot),
                Err(_) => return finish(app, cx, &ticket, origin, Err(())),
            }
        }
        None => None,
    };
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
    });
    cx.spawn(async move |this, cx| {
        let result = match picker.await {
            Ok(Ok(None)) => Ok(None),
            Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                let directory = paths.remove(0);
                cx.background_spawn(async move {
                    if let Some(snapshot) = snapshot {
                        FactoryTask::archive_save(&directory, &snapshot).map_err(|_| ())?;
                    }
                    let records = FactoryTask::archive_history(&directory).map_err(|_| ())?;
                    Ok(Some(State { directory, records }))
                })
                .await
            }
            _ => Err(()),
        };
        let _ = this.update(cx, |app, cx| finish(app, cx, &ticket, origin, result));
    })
    .detach();
}

fn archived(
    app: &mut JanusApp,
    window: &Window,
    cx: &mut Context<JanusApp>,
    selected: ArchiveSummary,
    action: ArchivedAction,
) {
    if !enabled(app) {
        return;
    }
    let Some(state) = &app.toolbox.factory.history_archive else {
        return;
    };
    if !state.records.contains(&selected) {
        return;
    }
    let directory = state.directory.clone();
    let origin = window.window_handle();
    let ticket = begin(app, cx);
    cx.spawn(async move |this, cx| {
        let data = cx
            .background_spawn(async move {
                match action {
                    ArchivedAction::Sync => {
                        FactoryTask::archive_sync_daily(&directory, &selected).map_err(|_| ())?;
                        Ok(None)
                    }
                    ArchivedAction::Daily => FactoryTask::archive_daily_csv(&directory, &selected)
                        .map(Some)
                        .map_err(|_| ()),
                    ArchivedAction::Export(format) => {
                        let bytes =
                            FactoryTask::archive_read(&directory, &selected).map_err(|_| ())?;
                        let bytes = match format {
                            Format::Json => bytes,
                            Format::Csv => FactoryTask::engineering_csv(&bytes).ok_or(())?,
                        };
                        let name = format!("factory-{}.{}", selected.key.id(), format.extension());
                        Ok(Some((name, bytes)))
                    }
                }
            })
            .await;
        let result = match data {
            Ok(Some((name, bytes))) => {
                let Some(dir) = crate::platform_paths::export_start_dir(None, || Some(".".into()))
                else {
                    let _ = this.update(cx, |app, cx| finish(app, cx, &ticket, origin, Err(())));
                    return;
                };
                let ext = match action {
                    ArchivedAction::Export(format) => format.extension(),
                    _ => "csv",
                };
                let picker = this.update(cx, |app, cx| {
                    app.toolbox
                        .factory
                        .history_picker
                        .as_ref()
                        .filter(|p| Rc::ptr_eq(p, &ticket))
                        .map(|_| cx.prompt_for_new_path(&dir, Some(&name)))
                });
                let Ok(Some(picker)) = picker else { return };
                match picker.await {
                    Ok(Ok(Some(path))) => {
                        cx.background_spawn(async move {
                            crate::pages::protocols::publish_local(&path, &bytes, ext)
                                .map(|_| None)
                                .map_err(|_| ())
                        })
                        .await
                    }
                    Ok(Ok(None)) => Ok(None),
                    _ => Err(()),
                }
            }
            Ok(None) => Ok(None),
            Err(()) => Err(()),
        };
        let _ = this.update(cx, |app, cx| {
            if matches!(action, ArchivedAction::Sync)
                && result.is_ok()
                && app
                    .toolbox
                    .factory
                    .history_picker
                    .as_ref()
                    .is_some_and(|p| Rc::ptr_eq(p, &ticket))
            {
                use crate::operation_notice::{Notice, NoticeKind, NoticeScope};
                let en = app.language == janus_services::Language::English;
                app.enqueue_notice(
                    Notice::new(
                        NoticeKind::Success,
                        word(en, "工程归档", "Engineering archive"),
                        word(en, "每日 CSV 已同步", "Daily CSV synchronized"),
                    )
                    .scope(NoticeScope::Window(origin)),
                );
            }
            finish(app, cx, &ticket, origin, result)
        });
    })
    .detach();
}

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
    if !enabled(app) {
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
    let ticket = begin(app, cx);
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

fn live_fault(fault: Fault) -> &'static str {
    match fault {
        Fault::Cancelled => "cancelled",
        Fault::Disconnected => "disconnected",
        Fault::Rejected => "rejected",
        Fault::Transport => "transport",
        Fault::InvalidReply => "invalid_reply",
        Fault::IdleTimeout => "idle_timeout",
        Fault::EnvironmentTimeout => "environment_timeout",
        Fault::Unpublished => "unpublished",
        Fault::Initialization => "initialization",
        Fault::EmptyUid => "empty_uid",
        Fault::Threshold => "threshold",
    }
}

fn fault_label(fault: &str, en: bool) -> &'static str {
    let w = |z, e| word(en, z, e);
    match fault {
        "cancelled" => w("已取消", "Cancelled"),
        "disconnected" => w("已断开", "Disconnected"),
        "rejected" => w("设备拒绝", "Device rejected"),
        "transport" => w("通信异常", "Communication error"),
        "invalid_reply" => w("响应无效", "Invalid response"),
        "idle_timeout" => w("等待超时", "Timeout"),
        "environment_timeout" => w("环境确认超时", "Environment confirmation timed out"),
        "unpublished" => w("结果未发布", "Result unavailable"),
        "initialization" => w("初始化失败", "Initialization failed"),
        "empty_uid" => w("标识为空", "Empty UID"),
        "threshold" => w("阈值", "Threshold"),
        _ => w("异常结束", "Ended with fault"),
    }
}

fn source_label(source: &str, en: bool) -> &'static str {
    match source {
        "engineering_mpt" => "GH3220 MCU",
        "engineering_rpc_mcu" => "GH3036 MCU",
        "engineering_rpc_app" => "GH3036 App",
        "engineering_rpc_sample" => word(en, "GH3036 试采", "GH3036 trial capture"),
        _ => word(en, "工程产测历史", "Engineering factory history"),
    }
}

fn archive_view(
    page: &Workspace,
    t: Tokens,
    en: bool,
    utc: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = |z, e| word(en, z, e);
    let pending = page.history_picker.is_some();
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(div().text_sm().text_color(rgb(t.ink_muted)).child(w(
            "仅选择本机私有目录。记录含原始 UID。",
            "Choose a private local folder. Records include raw UID.",
        )))
        .child(
            regular_button(Button::new("factory-archive-open"))
                .label(w("打开工程归档", "Open engineering archive"))
                .neutral_outline()
                .disabled(pending)
                .on_click(JanusApp::window_listener(cx, |app, _, window, cx| {
                    choose(app, window, cx, None)
                })),
        );
    let Some(state) = &page.history_archive else {
        return body;
    };
    body = body.child(div().child(state.directory.display().to_string()));
    if state.records.is_empty() {
        body = body.child(div().child(w("没有已结束的产测记录", "No completed factory records")));
    }
    for record in &state.records {
        let id = record.key.id();
        let source = match record.source {
            ReportSource::Mpt => source_label("engineering_mpt", en),
            ReportSource::RpcMcu => source_label("engineering_rpc_mcu", en),
            ReportSource::RpcApp => source_label("engineering_rpc_app", en),
        };
        let provenance = match record.provenance {
            Provenance::Simulator => w("仿真", "Simulator"),
            Provenance::EngineeringUnverified => w("未核实", "Unverified"),
        };
        let recovery = match record.recovery {
            ArchivedRecovery::Confirmed => Recovery::Confirmed,
            ArchivedRecovery::Unknown => Recovery::Unknown,
            ArchivedRecovery::NotEntered => Recovery::NotEntered,
        };
        let time = if utc {
            janus_core::time::utc_zoned_unix_ms(record.started_unix_ms)
        } else {
            janus_core::time::system_zoned_unix_ms(record.started_unix_ms)
        }
        .map(|t| t.strftime("%Y-%m-%d %H:%M:%S%.3f %:z").to_string())
        .unwrap_or_default();
        let mut row = div()
            .flex()
            .w_full()
            .items_center()
            .flex_wrap()
            .gap(px(space::SM))
            .child(div().child(format!("{source} · {provenance} · {time} · #{id}")))
            .child(div().child(format!(
                "{}: {}",
                w("恢复", "Recovery"),
                recovery_label(recovery, en)
            )));
        if let Some(fault) = &record.fault {
            row = row.child(div().text_color(rgb(t.warn)).child(fault_label(fault, en)));
        }
        if let Some(cleanup) = &record.cleanup_error {
            row = row.child(div().text_color(rgb(t.warn)).child(format!(
                "{}: {}",
                w("清理", "Cleanup"),
                fault_label(cleanup, en)
            )));
        }
        for (action, name, label) in [
            (
                ArchivedAction::Export(Format::Json),
                "json",
                w("导出 JSON", "Export JSON"),
            ),
            (
                ArchivedAction::Export(Format::Csv),
                "csv",
                w("导出 CSV", "Export CSV"),
            ),
            (
                ArchivedAction::Daily,
                "daily",
                w("导出每日 CSV", "Export daily CSV"),
            ),
            (
                ArchivedAction::Sync,
                "sync",
                w("同步每日 CSV", "Sync daily CSV"),
            ),
        ] {
            let record = record.clone();
            row = row.child(
                regular_button(Button::new(format!("factory-archive-{id}-{name}")))
                    .label(label)
                    .neutral_outline()
                    .disabled(pending)
                    .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                        archived(app, window, cx, record.clone(), action)
                    })),
            );
        }
        body = body.child(row.border_b_1().border_color(rgb(t.line)).py(px(space::XS)));
    }
    body
}

pub(in super::super) fn view(
    page: &Workspace,
    service: &janus_services::AppService,
    t: Tokens,
    en: bool,
    utc: bool,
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
            .child(div().child(format!("#{run_id} · {}", source_label(record.source, en))))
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
            row = row.child(
                div()
                    .text_color(rgb(t.warn))
                    .child(fault_label(live_fault(fault), en)),
            );
        }
        if let Some(cleanup) = record.cleanup_error {
            row = row.child(div().text_color(rgb(t.warn)).child(format!(
                "{}: {}",
                w("清理", "Cleanup"),
                fault_label(live_fault(cleanup), en)
            )));
        }
        for format in [Format::Json, Format::Csv] {
            if matches!(format, Format::Csv) && !archivable(record.source) {
                continue;
            }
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
        for (origin, name, label) in [
            (
                Provenance::Simulator,
                "simulator",
                w("归档（仿真）", "Archive (simulator)"),
            ),
            (
                Provenance::EngineeringUnverified,
                "unverified",
                w("归档（未核实）", "Archive (unverified)"),
            ),
        ]
        .into_iter()
        .filter(|_| archivable(record.source))
        {
            row = row.child(
                regular_button(Button::new(format!("factory-save-{run_id}-{name}")))
                    .label(label)
                    .neutral_outline()
                    .disabled(page.history_picker.is_some())
                    .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                        choose(app, window, cx, Some((run_id, origin)))
                    })),
            );
        }
        body = body.child(row.border_b_1().border_color(rgb(t.line)).py(px(space::XS)));
    }
    body = body.child(archive_view(page, t, en, utc, cx));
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
        assert!(archivable("engineering_mpt"));
        assert!(archivable("engineering_rpc_mcu"));
        assert!(archivable("engineering_rpc_app"));
        assert!(!archivable("engineering_rpc_sample"));
        assert_eq!(source_label("engineering_rpc_sample", false), "GH3036 试采");
        assert_eq!(
            source_label("engineering_rpc_sample", true),
            "GH3036 trial capture"
        );
        assert_eq!(
            fault_label(live_fault(Fault::InvalidReply), false),
            "响应无效"
        );
        assert_eq!(fault_label("invalid_reply", true), "Invalid response");
        assert_eq!(fault_label("invalid_reply", false), "响应无效");
        assert!(!archivable("offline"));
    }
}
