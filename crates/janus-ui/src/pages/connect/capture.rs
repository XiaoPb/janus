//! Hardware recorder controls. Only the service observes wire bytes and writes files.
use super::*;
use crate::pages::resolve_recording_root as resolve;
use janus_services::{AppService, RecordingStatus as Status};
use std::path::PathBuf;

fn safe_label(value: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut len = 0;
    for ch in value.trim().chars() {
        let ch = if ch.is_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            ch
        } else {
            '_'
        };
        len += ch.len_utf16();
        if len > limit {
            break;
        }
        out.push(ch);
    }
    out.trim_matches(['.', '-', '_']).to_owned()
}

fn ble_label(name: Option<&str>, mac: Option<&str>) -> String {
    let name = safe_label(name.unwrap_or_default(), 64);
    let mac = mac.and_then(|address| {
        let parts = address.split(':').collect::<Vec<_>>();
        (parts.len() == 6
            && parts
                .iter()
                .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit())))
        .then(|| parts.concat().to_ascii_uppercase())
    });
    match (name.is_empty(), mac) {
        (false, Some(mac)) => format!("{name}-{mac}"),
        (true, Some(mac)) => mac,
        (true, None) => "BLE".into(),
        (false, None) => name,
    }
}

fn endpoint_label(host: &str, port: &str, fallback: &str) -> String {
    let host = host.trim().trim_matches(['[', ']']);
    let (ip, scope) = host.split_once('%').unwrap_or((host, ""));
    let mut label = if let Ok(ip) = ip.parse::<std::net::Ipv6Addr>() {
        let mut label = format!("ipv6-{}", ip.to_string().replace(':', "_"));
        let scope = safe_label(scope, 32);
        if !scope.is_empty() {
            label.push_str("-scope-");
            label.push_str(&scope);
        }
        label
    } else {
        safe_label(host, 120)
    };
    if label.is_empty() {
        label.push_str(fallback);
    }
    if let Ok(port) = port.trim().parse::<u16>() {
        label.push_str(&format!("_{port}"));
    }
    label
}

fn terminal_stamp(at: jiff::Zoned) -> String {
    at.strftime("%Y%m%d-%H%M%S-%3f").to_string()
}

fn terminal_dir(kind: &str, folder: &str) -> Option<PathBuf> {
    if !matches!(kind, "uart" | "ble" | "tcp" | "rtt" | "mqtt" | "udp") {
        return None;
    }
    Some(
        resolve(folder, std::env::home_dir())?
            .join("log")
            .join(kind),
    )
}
fn failure_hint(reason: &str, en: bool) -> &'static str {
    let reason = reason.to_ascii_lowercase();
    if reason.contains("queue full") {
        if en {
            "Recording interrupted. Reduce the data rate and restart recording."
        } else {
            "记录队列已满，请降低数据速率后重新记录。"
        }
    } else if [
        "permission denied",
        "access is denied",
        "os error 5)",
        "拒绝访问",
        "read-only",
    ]
    .iter()
    .any(|needle| reason.contains(needle))
    {
        if en {
            "Choose a writable folder in settings."
        } else {
            "请在设置中选择有写入权限的目录。"
        }
    } else if reason.contains("disk full")
        || reason.contains("os error 112)")
        || reason.contains("no space")
    {
        if en {
            "Free disk space and restart recording."
        } else {
            "请释放磁盘空间后重新记录。"
        }
    } else if en {
        "Check the save folder and connection, then try again."
    } else {
        "请检查保存目录和设备连接后重试。"
    }
}

fn v2_capture_path(prefix: &std::path::Path) -> PathBuf {
    // Endpoint names may contain dots; append rather than replacing a suffix.
    let mut file = prefix.as_os_str().to_os_string();
    file.push(".jcap");
    PathBuf::from(file)
}

#[derive(Debug)]
pub(super) struct Capture {
    kind: &'static str,
    port: String,
    directory: Option<PathBuf>,
    selected: [bool; 2],
    v2: bool,
    segment: Option<PathBuf>,
    status: Option<Status>,
    request_error: Option<String>,
    owner: Option<janus_services::SessionKey>,
    notified_request: Option<String>,
    notified_failure: Option<String>,
}

impl Capture {
    pub(super) fn new(kind: &'static str, port: &str, folder: &str, raw: bool, text: bool) -> Self {
        Self {
            kind,
            port: port.to_owned(),
            directory: terminal_dir(kind, folder),
            selected: [raw, text],
            v2: kind == "udp",
            segment: None,
            status: None,
            request_error: None,
            owner: None,
            notified_request: None,
            notified_failure: None,
        }
    }
    fn locked(&self) -> bool {
        matches!(
            self.status,
            Some(Status::Starting | Status::Active | Status::Draining)
        )
    }
    pub(super) fn belongs_to(&self, kind: &str) -> bool {
        self.kind == kind || self.kind == "udp" && kind == "tcp"
    }
    pub(super) fn has_attempt(&self) -> bool {
        self.status.is_some() || self.request_error.is_some()
    }
    fn enabled(&self, online: bool) -> bool {
        if self.locked() {
            return self.status == Some(Status::Active);
        }
        online && self.directory.is_some() && (self.v2 || self.selected.contains(&true))
    }
    fn checked_formats(&self) -> [bool; 3] {
        [
            !self.v2 && self.selected[0],
            !self.v2 && self.selected[1],
            self.v2,
        ]
    }
    fn choose_format(&mut self, i: usize) {
        if self.locked() || self.kind == "udp" {
            return;
        }
        match i {
            2 => self.v2 = !self.v2,
            0 | 1 if self.v2 => {
                self.v2 = false;
                self.selected = [i == 0, i == 1];
            }
            0 | 1 => self.selected[i] = !self.selected[i],
            _ => {}
        }
    }
    fn poll(&mut self, id: u64, service: &AppService) -> bool {
        if !self.locked()
            || self.owner.is_some_and(|owner| {
                service
                    .session_key(id)
                    .is_some_and(|current| current != owner)
            })
        {
            return false;
        }
        let next = service.recording_status(id);
        let path = service
            .terminal_recording_path(id)
            .map(std::path::Path::to_owned);
        let path_changed = path != self.segment;
        let status_changed = next.is_some() && next != self.status;
        self.segment = path;
        if status_changed {
            self.status = next;
        }
        path_changed || status_changed
    }
    pub(super) fn dispatch(&mut self, session: &Session, a: Action, service: &mut AppService) {
        if !session.hardware || session.kind != self.kind || session.panel != Some(Panel::Recorder)
        {
            return;
        }
        let id = session.id;
        match a {
            Action::Choose(i) => self.choose_format(i),
            Action::Record if self.enabled(session.online && !session.disconnect_after_flush) => {
                let stopping = self.locked();
                if !stopping {
                    self.owner = service.session_key(id);
                }
                self.notified_request = None;
                let result = if stopping {
                    service
                        .stop_recording(id)
                        .map(|_| self.status = Some(Status::Draining))
                } else {
                    let Some(dir) = &self.directory else { return };
                    let label = match self.kind {
                        "ble" => {
                            let (name, mac) = session
                                .network
                                .as_ref()
                                .map_or((None, None), |link| link.advertised_ble_identity());
                            ble_label(name, mac)
                        }
                        "udp" => safe_label(&session.name(), 64),
                        "tcp" | "rtt" | "mqtt" => {
                            endpoint_label(&session.profile.host, &session.profile.port, self.kind)
                        }
                        _ => safe_label(&self.port, 64),
                    };
                    let label = if label.is_empty() { self.kind } else { &label };
                    // The stem before the first dot must not be a reserved
                    // Windows device name (e.g. a BLE name like AUX.sensor).
                    let name = format!("{label}-{}", terminal_stamp(janus_core::time::local_now()));
                    let mut path = dir.join(&name);
                    if !janus_services::recording::valid_terminal_prefix(&path) {
                        path = dir.join(format!("_{name}"));
                    }
                    let result = if self.v2 {
                        service.start_capture_v2(id, &v2_capture_path(&path))
                    } else {
                        let [raw, text] = self.selected;
                        service.start_terminal_recording(id, &path, raw, text)
                    };
                    result.map(|_| {
                        self.segment = None;
                        self.status = Some(Status::Starting);
                        self.notified_failure = None;
                    })
                };
                let operation = if stopping {
                    janus_core::diagnostic::Operation::CaptureStop
                } else {
                    janus_core::diagnostic::Operation::CaptureStart
                };
                self.request_error = result.err().map(|e| {
                    use janus_core::diagnostic::{self as d, Domain, Incident, Severity};
                    let incident = Incident::new(
                        Domain::Capture,
                        operation,
                        d::reason_from_io(e.kind()),
                        Severity::Error,
                    )
                    .with_session(janus_core::SessionKey {
                        session_id: id,
                        epoch: session.epoch,
                    })
                    .with_io(e.kind(), e.raw_os_error());
                    d::reported_io(incident, e).to_string()
                });
            }
            _ => {}
        }
    }
    fn take_notices(&mut self, en: bool) -> Vec<String> {
        let mut notices = Vec::new();
        let failure = match &self.status {
            Some(Status::Failed(err)) => Some(err.clone()),
            _ => None,
        };
        for (error, seen) in [
            (&self.request_error, &mut self.notified_request),
            (&failure, &mut self.notified_failure),
        ] {
            if let Some(error) = error.as_ref().filter(|error| seen.as_ref() != Some(*error)) {
                *seen = Some(error.clone());
                let mut notice = failure_hint(error, en).to_owned();
                // Preserve only the existing typed diagnostic suffix, not
                // unstructured OS errors or private paths.
                if let Some((_, suffix)) = error.rsplit_once(" [J")
                    && let Some((process, sequence)) =
                        suffix.strip_suffix(']').and_then(|s| s.split_once('-'))
                    && let (Ok(process), Ok(sequence)) = (process.parse(), sequence.parse())
                    && let Some(id) =
                        janus_core::diagnostic::DiagnosticId::from_parts(process, sequence)
                {
                    notice.push_str(&format!(" [{id}]"));
                }
                notices.push(notice);
            }
        }
        notices
    }
    pub(super) fn label(&self, en: bool) -> &'static str {
        if self.request_error.is_some() || self.directory.is_none() {
            return tr(en, "记录异常");
        }
        match &self.status {
            None => tr(en, "记录"),
            Some(Status::Starting) => {
                if en {
                    "Starting"
                } else {
                    "启动中"
                }
            }
            Some(Status::Active) => tr(en, "记录中"),
            Some(Status::Draining) => tr(en, "排空中"),
            Some(Status::Failed(_)) => tr(en, "记录异常"),
            Some(Status::Finished) => tr(en, "已停止"),
        }
    }
    pub(super) fn toolbar_variant(&self) -> ButtonVariant {
        if self.status == Some(Status::Active) && self.request_error.is_none() {
            ButtonVariant::Success
        } else {
            ButtonVariant::Default
        }
    }
    pub(super) fn toolbar_button(&self, s: &Session, en: bool, cx: &mut Cx<'_>) -> Button {
        let button = action(s, Action::Recorder, self.label(en), false, cx);
        if self.toolbar_variant() == ButtonVariant::Success {
            button.success()
        } else {
            button.ghost()
        }
    }
    fn status_text(&self, en: bool) -> String {
        format!("{} · {} · RX + TX", self.port, self.label(en))
    }

    fn partial_recovery_hint(&self, en: bool) -> Option<&'static str> {
        if !matches!(&self.status, Some(Status::Failed(_)))
            || !self.segment.as_ref().is_some_and(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".jcap.partial"))
            })
        {
            return None;
        }
        Some(if en {
            "Incomplete capture retained. Try opening it in Recording and replay."
        } else {
            "已保留未完成的采集文件，可尝试在记录与回放中打开。"
        })
    }

    fn status_detail(&self, en: bool) -> String {
        let mut lines = vec![self.status_text(en)];
        if let Some(path) = self.segment.as_ref().or(self.directory.as_ref()) {
            lines.push(path.display().to_string());
        }
        if let Some(reason) = self.request_error.as_deref().or(match &self.status {
            Some(Status::Failed(err)) => Some(err.as_str()),
            _ => None,
        }) {
            lines.push(failure_hint(reason, en).to_owned());
        }
        if let Some(hint) = self.partial_recovery_hint(en) {
            lines.push(hint.to_owned());
        }
        lines.join("\n")
    }

    pub(super) fn summary(&self, t: &Tokens, en: bool) -> Div {
        let mut info = col().gap(px(space::XS)).child(text(
            self.status_text(en),
            if self.toolbar_variant() == ButtonVariant::Success {
                t.ok
            } else {
                t.ink
            },
        ));
        if let Some(path) = self.segment.as_ref().or(self.directory.as_ref()) {
            info = info.child(
                crate::pages::settings::path_readout(
                    t,
                    &format!("capture-path-{}", self.port),
                    Some(path.display().to_string()),
                    en,
                    false,
                )
                .w_full(),
            );
        } else {
            info = info.child(text(
                if en {
                    "Check the save directory in settings."
                } else {
                    "请检查设置中的保存目录。"
                },
                t.danger,
            ));
        }
        if let Some(hint) = self.partial_recovery_hint(en) {
            info = info.child(text(hint, t.warn));
        }
        info
    }
    pub(super) fn panel(&self, s: &Session, t: &Tokens, en: bool, cx: &mut Cx<'_>) -> Div {
        let (id, epoch) = (s.id, s.epoch);
        let mut content = col()
            .gap(px(space::MD))
            .child(self.summary(t, en))
            .child(text(
                if en {
                    "Writes RX and TX to disk, including potentially sensitive data."
                } else {
                    "收发数据将写入磁盘，可能包含敏感内容。"
                },
                t.warn,
            ));
        for (i, label) in [
            if en {
                "Binary · .dat"
            } else {
                "原始二进制 · .dat"
            },
            if en {
                "ASCII · .log"
            } else {
                "文本（ASCII）· .log"
            },
            if en {
                "Capture and replay · .jcap"
            } else {
                "采集与回放 · .jcap"
            },
        ]
        .into_iter()
        .enumerate()
        {
            if self.kind == "udp" && i != 2 {
                continue;
            }
            let inline_peer = s.hidden_tcp_peer;
            let stamp = s.network.as_ref().and_then(|link| link.inline_selection);
            content = content.child(
                Checkbox::new(format!("capture-{id}-{i}"))
                    .h(px(control::FORM))
                    .checked(self.checked_formats()[i])
                    .disabled(self.locked() || self.kind == "udp")
                    .label(label)
                    .on_change(crate::JanusApp::window_listener(
                        cx,
                        move |app, _, w, cx| {
                            if inline_peer
                                && !stamp.is_some_and(|stamp| {
                                    app.inline_tcp_terminal_origin_current(
                                        id,
                                        stamp,
                                        w.window_handle(),
                                    )
                                })
                            {
                                return;
                            }
                            app.console_action(id, epoch, Action::Choose(i), w, cx);
                            cx.notify();
                        },
                    )),
            );
        }
        if self.v2 {
            content = content.child(text(
                if en {
                    "Keeps packet boundaries and routes for offline replay."
                } else {
                    "保留数据包边界和通道，用于离线回放。"
                },
                t.ink_muted,
            ));
        }
        content.child(
            line()
                .child(crate::ui::regular_button(action(
                    s,
                    Action::Dismiss,
                    tr(en, "返回会话"),
                    false,
                    cx,
                )))
                .child(
                    crate::ui::regular_button(action_with_icon(
                        s,
                        Action::Record,
                        tr(
                            en,
                            if self.locked() {
                                "停止记录"
                            } else {
                                "开始记录"
                            },
                        ),
                        !self.enabled(s.online && !s.disconnect_after_flush),
                        Some(if self.locked() {
                            IconId::RecordStop
                        } else {
                            IconId::Record
                        }),
                        cx,
                    ))
                    .with_variant(ButtonVariant::Primary),
                ),
        )
    }
}

impl JanusApp {
    pub(crate) fn update_recording_folder(&mut self, folder: &str) {
        for fields in self.devices_ui.fields.values_mut() {
            if let Some(capture) = &mut fields.capture {
                // The open segment owns its original path. Only new starts use this one.
                capture.directory = terminal_dir(capture.kind, folder);
            }
        }
    }

    pub(crate) fn capture_footer(&self, kind: &str, en: bool) -> Option<(String, String)> {
        if let Some(id) = self.devices_ui.active_terminal_id(kind) {
            let recording = self.devices_ui.fields.get(&id)?.capture.as_ref()?;
            return recording
                .has_attempt()
                .then(|| (recording.status_text(en), recording.status_detail(en)));
        }
        let mut recordings = self
            .devices_ui
            .detached
            .values()
            .rev()
            .filter(|r| r.belongs_to(kind));
        let latest = recordings.next()?;
        let detail = std::iter::once(latest)
            .chain(recordings)
            .map(|r| r.status_detail(en))
            .collect::<Vec<_>>()
            .join("\n\n");
        Some((latest.status_text(en), detail))
    }

    pub(crate) fn poll_captures(&mut self) -> bool {
        let ui = &mut self.devices_ui;
        let en = self.language == Language::English;
        let mut changed = false;
        let mut notices = Vec::new();
        for (&id, f) in &mut ui.fields {
            if let Some(r) = &mut f.capture {
                changed |= r.poll(id, &self.service);
                let route = crate::Route::ALL
                    .into_iter()
                    .find(|route| route.key() == if r.kind == "udp" { "tcp" } else { r.kind });
                let scope = route.map_or(crate::operation_notice::NoticeScope::Primary, |route| {
                    crate::operation_notice::NoticeScope::Tab(route, id)
                });
                notices.extend(r.take_notices(en).into_iter().map(|notice| (scope, notice)));
            }
        }
        for (&id, r) in &mut ui.detached {
            changed |= r.poll(id, &self.service);
            notices.extend(
                r.take_notices(en)
                    .into_iter()
                    .map(|notice| (crate::operation_notice::NoticeScope::Primary, notice)),
            );
        }
        // Keep recent summaries on the connection page, never evict pending drains.
        let mut finished = BTreeMap::new();
        let mut expired = Vec::new();
        for (&id, r) in ui.detached.iter().rev() {
            if !r.locked() {
                let count = finished.entry(r.kind).or_insert(0);
                *count += 1;
                if *count > 3 {
                    expired.push(id);
                }
            }
        }
        for id in expired {
            ui.detached.remove(&id);
            changed = true;
        }
        for (scope, notice) in notices {
            self.report_operation_error(scope, notice);
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_capture_failure_is_reported_once_without_raw_path() {
        let mut rec = Capture::new("uart", "fixture", "data", true, false);
        rec.request_error = Some(r"Permission denied C:\private [J123-4]".into());
        let first = rec.take_notices(true);
        assert_eq!(first.len(), 1);
        assert!(first[0].contains("[J123-4]") && !first[0].contains("private"));
        assert!(rec.take_notices(true).is_empty());
        rec.status = Some(Status::Failed("recording worker stopped [J123-5]".into()));
        assert!(rec.take_notices(true)[0].contains("[J123-5]"));
        assert!(rec.take_notices(true).is_empty());
    }

    #[test]
    fn recording_resolves_platform_explicit_and_documents_paths() {
        let expected = crate::platform_paths::default_recording_root().unwrap();
        assert_eq!(resolve("data", None).as_ref(), Some(&expected));
        assert_eq!(resolve("", None).as_ref(), Some(&expected));
        assert_eq!(resolve(" ", None).as_ref(), Some(&expected));
        assert_eq!(
            resolve("Documents/Janus", Some(PathBuf::from("relative"))),
            None
        );
        for kind in ["uart", "ble", "tcp", "mqtt"] {
            let rec = Capture::new(kind, "fixture", "data", true, false);
            assert_eq!(rec.directory, Some(expected.join("log").join(kind)));
            assert_eq!(
                terminal_dir(kind, expected.to_str().unwrap()),
                Some(expected.join("log").join(kind))
            );
        }
        assert_eq!(terminal_dir("../other", "data"), None);
        assert!(resolve("data/../private", None).is_none());
        let home = std::env::temp_dir();
        assert_eq!(
            resolve("Documents/Janus", Some(home.clone())),
            Some(home.join("Documents/Janus"))
        );
        assert_eq!(resolve(home.to_str().unwrap(), None), Some(home));
        assert_eq!(resolve("Documents/../private", None), None);
        assert_eq!(resolve("logs", Some(std::env::temp_dir())), None);
    }
    #[test]
    fn terminal_labels_and_local_stamp_are_readable() {
        assert_eq!(safe_label("COM9", 64), "COM9");
        assert_eq!(
            ble_label(Some("血氧/AUX"), Some("aa:bb:cc:dd:ee:ff")),
            "血氧_AUX-AABBCCDDEEFF"
        );
        assert_eq!(
            ble_label(Some("GH3220_Nordic"), Some("native-id")),
            "GH3220_Nordic"
        );
        assert_eq!(ble_label(None, None), "BLE");
        assert_eq!(
            endpoint_label("broker.emqx.io", "8883", "mqtt"),
            "broker.emqx.io_8883"
        );
        assert_eq!(endpoint_label("[::1]", "9000", "tcp"), "ipv6-__1_9000");
        let local = "2026-12-15T13:45:06.128+08:00[Asia/Shanghai]"
            .parse()
            .unwrap();
        assert_eq!(terminal_stamp(local), "20261215-134506-128");
    }

    #[test]
    fn recording_errors_present_actions_not_internal_diagnostics() {
        assert!(
            failure_hint("recording queue full; capture interrupted", true).contains("data rate")
        );
        assert!(failure_hint("拒绝访问。 (os error 5)", false).contains("权限"));
        assert!(failure_hint("disk full", true).contains("disk space"));
        assert!(!failure_hint("internal diagnostic", true).contains("internal"));
    }
    #[test]
    fn terminal_recorder_dispatches_both_sinks_over_local_tcp() {
        use std::{
            fs,
            io::{Read, Write},
            net::{Ipv4Addr, TcpListener},
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut service = AppService::new();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut session = Session::new(id, "tcp", 0);
        session.hardware = true;
        session.profile.host = "127.0.0.1".into();
        session.profile.port = listener.local_addr().unwrap().port().to_string();
        let mut recorder = Capture::new("tcp", "loopback", "data", true, true);
        recorder.directory = Some(std::env::temp_dir());
        recorder.dispatch(&session, Action::Record, &mut service);
        assert!(!recorder.has_attempt());
        session.panel = Some(Panel::Recorder);
        recorder.dispatch(&session, Action::Record, &mut service);
        let deadline = Instant::now() + Duration::from_secs(5);
        let wait = |service: &mut AppService, recorder: &mut Capture, status| {
            while recorder.status.as_ref() != Some(&status) {
                assert!(Instant::now() < deadline, "{recorder:?}");
                service.pump();
                recorder.poll(id, service);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&mut service, &mut recorder, Status::Active);
        let events = service.subscribe(janus_services::EventFilter::all());
        service.send(id, b"tx\n").unwrap();
        let mut bytes = [0; 3];
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, *b"tx\n");
        peer.write_all(b"rx\n").unwrap();
        // Transport counters can advance before the dispatcher delivers the bytes.
        let mut delivered = 0;
        while delivered < 6 {
            assert!(Instant::now() < deadline);
            service.pump();
            for event in events.try_iter() {
                if let janus_services::AppEvent::FrameReceived { frame, .. } = event {
                    delivered += frame.raw.len();
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        recorder.dispatch(&session, Action::Record, &mut service);
        wait(&mut service, &mut recorder, Status::Finished);
        let base = recorder.segment.unwrap();
        let name = base.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with(&format!("127.0.0.1_{}-", session.profile.port)),
            "{name}"
        );
        let file = |ext| base.with_file_name(format!("{name}.{ext}"));
        let raw = fs::read(file("dat")).unwrap();
        let log = fs::read_to_string(file("log")).unwrap();
        let mut replay = janus_services::raw_replay::RawReplay::open(&file("dat")).unwrap();
        assert_eq!(replay.next_frame().unwrap().unwrap().bytes, b"tx\n");
        drop(replay);
        for extension in ["log", "dat", "idx"] {
            fs::remove_file(file(extension)).unwrap();
        }
        assert_eq!(raw, b"tx\nrx\n");
        assert!(log.contains("tx") && log.contains("rx"), "{log}");
    }
    #[test]
    fn terminal_v2_choice_captures_real_loopback_without_legacy_files() {
        use janus_services::{Boundary, Direction, Route, TransportType, capture_v2};
        use std::{
            fs,
            io::{Read, Write},
            net::{Ipv4Addr, TcpListener},
            sync::atomic::AtomicBool,
        };
        let dir = std::env::temp_dir().join(format!(
            "janus-ui-v2-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut service = AppService::new();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut session = Session::new(id, "tcp", 0);
        session.hardware = true;
        session.panel = Some(Panel::Recorder);
        session.profile.host = "127.0.0.1".into();
        session.profile.port = listener.local_addr().unwrap().port().to_string();
        let mut recorder = Capture::new("tcp", "loopback", "data", true, true);
        recorder.directory = Some(dir.clone());
        recorder.dispatch(&session, Action::Choose(2), &mut service);
        assert!(!recorder.has_attempt());
        recorder.dispatch(&session, Action::Record, &mut service);
        let deadline = Instant::now() + Duration::from_secs(10);
        let wait = |service: &mut AppService, recorder: &mut Capture, status| {
            while recorder.status.as_ref() != Some(&status) {
                assert!(Instant::now() < deadline, "{recorder:?}");
                service.pump();
                recorder.poll(id, service);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&mut service, &mut recorder, Status::Active);
        let events = service.subscribe(janus_services::EventFilter::all());
        service.send(id, b"tx\x00\xff").unwrap();
        let mut bytes = [0; 4];
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, *b"tx\x00\xff");
        peer.write_all(b"rx\x00\xff").unwrap();
        let mut delivered = 0;
        while delivered < 8 {
            assert!(Instant::now() < deadline);
            service.pump();
            for event in events.try_iter() {
                if let janus_services::AppEvent::FrameReceived { frame, .. } = event {
                    delivered += frame.raw.len();
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        recorder.dispatch(&session, Action::Record, &mut service);
        wait(&mut service, &mut recorder, Status::Finished);
        let path = recorder.segment.unwrap();
        assert_eq!(path.extension().and_then(|ext| ext.to_str()), Some("jcap"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let mut reader = capture_v2::Reader::open(&path, &AtomicBool::new(false)).unwrap();
        assert_eq!(reader.header().transport, TransportType::Tcp);
        assert_eq!(reader.status(), capture_v2::Status::Complete);
        let (mut rx, mut tx) = (Vec::new(), Vec::new());
        while let Some(record) = reader.next_record().unwrap() {
            assert_eq!(record.route, Route::Default);
            assert_eq!(record.boundary, Boundary::Stream);
            match record.direction {
                Direction::Rx => rx.extend_from_slice(&record.bytes),
                Direction::Tx => tx.extend_from_slice(&record.bytes),
            }
        }
        assert_eq!(rx, b"rx\x00\xff");
        assert_eq!(tx, b"tx\x00\xff");
        drop(reader);
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn recording_footer_detail_preserves_segment_path() {
        let mut recorder = Capture::new("uart", "COM19", ".", true, false);
        recorder.directory = Some(std::path::PathBuf::from("recordings"));
        recorder.segment = Some(std::path::PathBuf::from("recordings/device-trace.dat"));
        recorder.status = Some(Status::Finished);
        let label = recorder.status_text(true);
        assert!(label.contains("COM19"));
        assert!(label.contains("Stopped"));
        assert!(!label.contains(".dat"));
        assert!(recorder.status_detail(true).contains("device-trace.dat"));
        recorder.status = Some(Status::Failed("queue full".into()));
        assert!(recorder.partial_recovery_hint(true).is_none());
        recorder.segment = Some(PathBuf::from("recordings/device-trace.jcap.partial"));
        assert!(
            recorder
                .status_detail(true)
                .contains("Incomplete capture retained")
        );
        assert!(recorder.partial_recovery_hint(false).is_some());
        recorder.status = Some(Status::Active);
        assert!(recorder.partial_recovery_hint(true).is_none());
    }

    #[test]
    fn capture_highlight_only_marks_an_active_recording() {
        let mut rec = Capture::new("ble", "fixture", "data", true, false);
        for status in [
            None,
            Some(Status::Starting),
            Some(Status::Active),
            Some(Status::Draining),
            Some(Status::Finished),
            Some(Status::Failed("disk".into())),
        ] {
            let active = status == Some(Status::Active);
            rec.status = status;
            assert_eq!(rec.toolbar_variant() == ButtonVariant::Success, active);
        }
        rec.status = Some(Status::Active);
        rec.request_error = Some("device disconnected".into());
        assert_eq!(rec.toolbar_variant(), ButtonVariant::Default);
    }

    #[test]
    fn v2_capture_is_explicit_exclusive_and_locked_during_recording() {
        let mut service = AppService::with_mode(janus_services::ServiceMode::Mock);
        let mut session = Session::new(7, "uart", 0);
        session.hardware = true;
        session.panel = Some(Panel::Recorder);
        let mut rec = Capture::new("uart", "fixture", "data", true, true);
        rec.directory = Some(std::env::temp_dir());
        assert_eq!(rec.checked_formats(), [true, true, false]);
        rec.dispatch(&session, Action::Choose(2), &mut service);
        assert_eq!(rec.checked_formats(), [false, false, true]);
        assert!(rec.enabled(true));
        assert!(!rec.has_attempt());
        rec.dispatch(&session, Action::Choose(2), &mut service);
        assert_eq!(rec.checked_formats(), [true, true, false]);
        rec.dispatch(&session, Action::Choose(2), &mut service);
        rec.dispatch(&session, Action::Choose(0), &mut service);
        assert_eq!(rec.checked_formats(), [true, false, false]);
        rec.dispatch(&session, Action::Choose(2), &mut service);
        for state in [Status::Starting, Status::Active, Status::Draining] {
            rec.status = Some(state);
            for i in 0..3 {
                rec.dispatch(&session, Action::Choose(i), &mut service);
                assert_eq!(rec.checked_formats(), [false, false, true]);
            }
        }
        rec.status = Some(Status::Finished);
        rec.dispatch(&session, Action::Choose(2), &mut service);
        assert_eq!(rec.checked_formats(), [true, false, false]);
        assert_eq!(
            v2_capture_path(&PathBuf::from("broker.emqx.io-1")),
            PathBuf::from("broker.emqx.io-1.jcap")
        );
    }

    #[test]
    fn capture_selection_and_locks_do_not_fabricate_a_session() {
        let mut service = AppService::with_mode(janus_services::ServiceMode::Mock);
        let mut session = Session::new(7, "uart", 0);
        session.hardware = true;
        session.panel = Some(Panel::Recorder);
        let mut rec = Capture::new("uart", "fixture", "Documents/Janus", true, false);
        rec.directory = Some(std::env::temp_dir());
        rec.dispatch(&session, Action::Choose(0), &mut service);
        assert!(!rec.enabled(true));
        rec.dispatch(&session, Action::Record, &mut service);
        assert!(!rec.has_attempt());
        rec.dispatch(&session, Action::Choose(1), &mut service);
        assert_eq!(rec.selected, [false, true]);
        rec.dispatch(&session, Action::Choose(0), &mut service);
        assert_eq!(rec.selected, [true, true]);
        assert!(!rec.enabled(false));
        session.online = false;
        rec.dispatch(&session, Action::Record, &mut service);
        assert!(!rec.has_attempt());
        rec.status = Some(Status::Active);
        assert!(rec.enabled(true));
        rec.dispatch(&session, Action::Choose(0), &mut service);
        assert_eq!(rec.selected, [true, true]);
        for status in [Status::Starting, Status::Draining] {
            rec.status = Some(status);
            assert!(!rec.enabled(true));
        }
        rec.status = Some(Status::Failed("disk".into()));
        assert_eq!(rec.label(true), "Recording error");
        assert!(rec.enabled(true));
    }
}
