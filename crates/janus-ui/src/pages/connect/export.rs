use super::*;
use janus_services::{
    Direction, MqttMessage,
    recording::{MAX_TERMINAL_EXPORT, write_terminal_export},
};
use std::{fmt::Write as _, sync::Arc};

type Rows = Arc<Vec<Arc<MqttMessage>>>;
enum Snapshot {
    Text(String),
    Mqtt(Rows),
}
#[derive(Default, PartialEq, Eq)]
pub(super) enum State {
    #[default]
    Idle,
    Saving,
    Saved(Instant),
    Exists,
    TooLarge,
    Failed,
}
impl DeviceWorkspace {
    pub(crate) fn with_export_status(&self, kind: &str, normal: String, en: bool) -> String {
        let Some(id) = self.active_terminal_id(kind) else {
            return normal;
        };
        let normal = if let Some(s) = self.mock.sessions.get(&id) {
            format!("{normal}    {}", s.effective_encoding().label())
        } else {
            normal
        };
        let Some(f) = self.fields.get(&id) else {
            return normal;
        };
        let label = match (&f.tools.export, en) {
            (State::Idle, _) => return normal,
            (State::Saving, true) => "Exporting",
            (State::Saving, false) => "正在导出",
            (State::Saved(at), _) if at.elapsed() > Duration::from_secs(5) => return normal,
            (State::Saved(_), true) => "Exported",
            (State::Saved(_), false) => "已导出",
            (State::Exists, true) => "File exists; choose a new name",
            (State::Exists, false) => "文件已存在，请更换名称",
            (State::TooLarge, true) => "Export exceeds 32 MiB; narrow the filter",
            (State::TooLarge, false) => "导出超过 32 MiB，请缩小筛选范围",
            (State::Failed, true) => "Export failed; check the local .txt destination",
            (State::Failed, false) => "导出失败，请检查本地 .txt 保存路径",
        };
        format!("{label} · {normal}")
    }
}
fn snapshot_text(snapshot: Snapshot) -> Option<String> {
    let rows = match snapshot {
        Snapshot::Text(s) => return (s.len() <= MAX_TERMINAL_EXPORT).then_some(s),
        Snapshot::Mqtt(rows) => rows,
    };
    let mut out = String::new();
    for m in rows.iter() {
        let dir = if m.direction == Direction::Rx {
            "RX"
        } else {
            "TX"
        };
        let body = match std::str::from_utf8(&m.payload) {
            Ok(s) => s
                .replace('\\', "\\\\")
                .replace('\r', "\\r")
                .replace('\n', "\\n")
                .replace('\t', "\\t"),
            Err(_) => m.payload.iter().map(|b| format!("{b:02X} ")).collect(),
        };
        let topic = m
            .topic
            .replace('\\', "\\\\")
            .replace('\r', "\\r")
            .replace('\n', "\\n")
            .replace('\t', "\\t");
        let qos = match m.mqtt_qos {
            Some(janus_services::mqtt::MqttQos::AtMostOnce) => "0",
            Some(janus_services::mqtt::MqttQos::AtLeastOnce) => "1",
            Some(janus_services::mqtt::MqttQos::ExactlyOnce) => "2",
            None => "?",
        };
        let flags = format!("{qos}{}", if m.retain { " R" } else { "" });
        writeln!(
            &mut out,
            "{}\t{dir}\t{topic}\t{flags}\t{}\t{body}",
            m.timestamp_ms,
            m.payload.len()
        )
        .ok()?;
        if out.len() > MAX_TERMINAL_EXPORT {
            return None;
        }
    }
    Some(out)
}

type InlineOrigin = ((u64, u64), gpui_kit::AnyWindowHandle);

pub(super) fn terminal(
    app: &mut JanusApp,
    id: u64,
    epoch: u64,
    origin: Option<InlineOrigin>,
    cx: &mut Cx<'_>,
) {
    let Some(fields) = app.devices_ui.fields.get(&id) else {
        return;
    };
    // Use the actual read-only projection, including a held selection and viewport truncation.
    let text = fields.log.editor.read(cx).value().to_string();
    if !text.is_empty() {
        save(app, id, epoch, Snapshot::Text(text), origin, cx);
    }
}
pub(super) fn mqtt(app: &mut JanusApp, id: u64, epoch: u64, rows: Rows, cx: &mut Cx<'_>) {
    if !rows.is_empty() {
        save(app, id, epoch, Snapshot::Mqtt(rows), None, cx);
    }
}
fn save(
    app: &mut JanusApp,
    id: u64,
    epoch: u64,
    snapshot: Snapshot,
    origin: Option<InlineOrigin>,
    cx: &mut Cx<'_>,
) {
    let kind = app.route.key();
    if app.searching
        || app.is_mock()
        || app.devices_ui.active_terminal_id(kind) != Some(id)
        || !app
            .devices_ui
            .mock
            .sessions
            .get(&id)
            .is_some_and(|s| s.hardware && s.kind == kind && s.epoch == epoch && s.panel.is_none())
    {
        return;
    }
    let Some(f) = app.devices_ui.fields.get_mut(&id) else {
        return;
    };
    if f.tools.export == State::Saving {
        return;
    }
    let Some(dir) = crate::platform_paths::export_start_dir(None, || {
        Some(std::env::current_exe().ok()?.parent()?.to_owned())
    }) else {
        f.tools.export = State::Failed;
        cx.notify();
        return;
    };
    let filename = format!("{kind}-{id}.txt");
    let picker = cx.prompt_for_new_path(&dir, Some(&filename));
    f.tools.export = State::Saving;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let outcome = match picker.await {
            Ok(Ok(Some(_)))
                if origin.is_some_and(|(stamp, handle)| {
                    !this
                        .update(cx, |app, _| {
                            app.inline_tcp_terminal_origin_current(id, stamp, handle)
                        })
                        .unwrap_or(false)
                }) =>
            {
                State::Idle
            }
            Ok(Ok(Some(mut path))) => {
                cx.background_spawn(async move {
                    if path.extension().is_none() {
                        path.set_extension("txt");
                    }
                    let Some(text) = snapshot_text(snapshot) else {
                        return State::TooLarge;
                    };
                    match write_terminal_export(&path, &text) {
                        Ok(()) => State::Saved(Instant::now()),
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => State::Exists,
                        _ => State::Failed,
                    }
                })
                .await
            }
            Ok(Ok(None)) => State::Idle,
            _ => State::Failed,
        };
        let _ = this.update(cx, |app, cx| {
            if app
                .devices_ui
                .mock
                .sessions
                .get(&id)
                .is_some_and(|s| s.kind == kind && s.epoch == epoch)
                && let Some(f) = app.devices_ui.fields.get_mut(&id)
                && f.tools.export == State::Saving
            {
                f.tools.export = outcome;
                cx.notify();
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_snapshot_keeps_terminal_projection_and_whole_mqtt_payloads() {
        let mut s = Session::new(1, "uart", 0);
        s.lines.clear();
        s.ingest(s.epoch, false, b"match".to_vec(), 12, "a".into());
        s.ingest(s.epoch, true, b"match-send".to_vec(), 13, "a".into());
        s.ingest(s.epoch, false, b"other".to_vec(), 14, "a".into());
        s.rx_only = true;
        s.display_hex = false;
        s.paused = Some(s.lines.iter().cloned().collect());
        s.lines.clear();
        let shown = live_log::log_text(&s, "match", true, |n| n.to_string()).text;
        assert!(shown.contains("match") && !shown.contains("send") && !shown.contains("other"));
        assert_eq!(snapshot_text(Snapshot::Text(shown.clone())).unwrap(), shown);
        let long = "a".repeat(300);
        let msg = Arc::new(MqttMessage {
            sequence: 1,
            timestamp_ms: 8,
            direction: Direction::Tx,
            topic: "a/b".into(),
            retain: true,
            mqtt_qos: Some(janus_services::mqtt::MqttQos::AtLeastOnce),
            payload: long.as_bytes().into(),
        });
        let output = snapshot_text(Snapshot::Mqtt(Arc::new(vec![msg]))).unwrap();
        assert_eq!(output, format!("8\tTX\ta/b\t1 R\t300\t{long}\n"));
    }
}
