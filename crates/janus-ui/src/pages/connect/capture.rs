//! Hardware recorder controls. Only the service observes wire bytes and writes files.
use super::*;
use crate::pages::resolve_recording_root as resolve;
use janus_services::{AppService, RecordingStatus as Status};
use std::path::PathBuf;

#[derive(Debug)]
pub(super) struct Capture {
    port: String,
    directory: Option<PathBuf>,
    selected: [bool; 2],
    segment: Option<PathBuf>,
    status: Option<Status>,
    request_error: Option<String>,
}

impl Capture {
    pub(super) fn new(port: &str, folder: &str, raw: bool, text: bool) -> Self {
        Self {
            port: port.to_owned(),
            directory: resolve(folder, std::env::home_dir()),
            selected: [raw, text],
            segment: None,
            status: None,
            request_error: None,
        }
    }
    fn locked(&self) -> bool {
        matches!(
            self.status,
            Some(Status::Starting | Status::Active | Status::Draining)
        )
    }
    pub(super) fn has_attempt(&self) -> bool {
        self.segment.is_some() || self.request_error.is_some()
    }
    fn enabled(&self) -> bool {
        if self.locked() {
            return self.status == Some(Status::Active);
        }
        self.directory.is_some() && self.selected.contains(&true)
    }
    fn poll(&mut self, id: u64, service: &AppService) -> bool {
        if !self.locked() {
            return false;
        }
        let next = service.recording_status(id);
        if next == self.status || next.is_none() {
            return false;
        }
        self.status = next;
        true
    }
    pub(super) fn dispatch(&mut self, id: u64, a: Action, service: &mut AppService) {
        match a {
            Action::Choose(i) if !self.locked() && i < self.selected.len() => {
                self.selected[i] = !self.selected[i];
            }
            Action::Record if self.enabled() => {
                let result = if self.locked() {
                    service
                        .stop_recording(id)
                        .map(|_| self.status = Some(Status::Draining))
                } else {
                    let Some(dir) = &self.directory else { return };
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos();
                    let path = dir.join(format!("uart-{id}-{now}"));
                    let [raw, text] = self.selected;
                    service.start_recording(id, &path, raw, text).map(|_| {
                        self.segment = Some(path);
                        self.status = Some(Status::Starting);
                    })
                };
                self.request_error = result.err().map(|e| e.to_string());
            }
            _ => {}
        }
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
    pub(super) fn summary(&self, t: &Tokens, en: bool) -> Div {
        let mut info = col().gap_1().child(text(
            format!("{} · {} · RX + TX", self.port, self.label(en)),
            t.ink,
        ));
        if let Some(path) = self.segment.as_ref().or(self.directory.as_ref()) {
            info = info.child(text(path.display().to_string(), t.ink_muted));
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
        if let Some(Status::Failed(err)) = &self.status {
            info = info.child(text(err, t.danger));
        }
        if let Some(err) = &self.request_error {
            info = info.child(text(err, t.danger));
        }
        info
    }
    pub(super) fn panel(&self, s: &Session, t: &Tokens, en: bool, cx: &mut Cx<'_>) -> Div {
        let (id, epoch) = (s.id, s.epoch);
        let mut content = col().gap_3().child(self.summary(t, en)).child(text(
            if en {
                "Writes RX and TX to disk, including potentially sensitive data."
            } else {
                "收发数据将写入磁盘，可能包含敏感内容。"
            },
            t.warn,
        ));
        for (i, label) in [
            if en {
                "Raw binary · capture.bin + capture.idx"
            } else {
                "原始二进制 · capture.bin + capture.idx"
            },
            if en {
                "UTF-8 text · capture.txt"
            } else {
                "字符串（UTF-8）· capture.txt"
            },
        ]
        .into_iter()
        .enumerate()
        {
            content = content.child(
                Checkbox::new(format!("capture-{id}-{i}"))
                    .checked(self.selected[i])
                    .disabled(self.locked())
                    .label(label)
                    .on_change(cx.listener(move |app, _, w, cx| {
                        app.console_action(id, epoch, Action::Choose(i), w, cx);
                        cx.notify();
                    })),
            );
        }
        content.child(
            line()
                .child(action(s, Action::Dismiss, tr(en, "返回会话"), false, cx))
                .child(
                    action(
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
                        !self.enabled(),
                        cx,
                    )
                    .with_variant(ButtonVariant::Primary),
                ),
        )
    }
}

impl JanusApp {
    pub(crate) fn update_recording_folder(&mut self, folder: &str) {
        let directory = resolve(folder, std::env::home_dir());
        for fields in self.devices_ui.fields.values_mut() {
            if let Some(capture) = &mut fields.capture {
                // The open segment owns its original path. Only new starts use this one.
                capture.directory.clone_from(&directory);
            }
        }
    }

    pub(crate) fn poll_captures(&mut self) -> bool {
        let ui = &mut self.devices_ui;
        let mut changed = false;
        for (&id, f) in &mut ui.fields {
            if let Some(r) = &mut f.capture {
                changed |= r.poll(id, &self.service);
            }
        }
        for (&id, r) in &mut ui.detached {
            changed |= r.poll(id, &self.service);
        }
        // Keep recent summaries on the connection page, never evict pending drains.
        let mut finished = 0;
        let mut expired = Vec::new();
        for (&id, r) in ui.detached.iter().rev() {
            if !r.locked() {
                finished += 1;
                if finished > 3 {
                    expired.push(id);
                }
            }
        }
        for id in expired {
            ui.detached.remove(&id);
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recording_resolves_portable_explicit_and_documents_paths() {
        let expected = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("data");
        assert_eq!(resolve("data", None).as_ref(), Some(&expected));
        let rec = Capture::new("fixture", "data", true, false);
        assert_eq!(rec.directory, Some(expected));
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
    fn capture_selection_and_locks_do_not_fabricate_a_session() {
        let mut service = AppService::with_mode(janus_services::ServiceMode::Mock);
        let mut rec = Capture::new("fixture", "Documents/Janus", true, false);
        rec.directory = Some(std::env::temp_dir());
        rec.dispatch(7, Action::Choose(0), &mut service);
        assert!(!rec.enabled());
        rec.dispatch(7, Action::Record, &mut service);
        assert!(!rec.has_attempt());
        rec.dispatch(7, Action::Choose(1), &mut service);
        assert_eq!(rec.selected, [false, true]);
        rec.dispatch(7, Action::Choose(0), &mut service);
        assert_eq!(rec.selected, [true, true]);
        rec.status = Some(Status::Active);
        assert!(rec.enabled());
        rec.dispatch(7, Action::Choose(0), &mut service);
        assert_eq!(rec.selected, [true, true]);
        for status in [Status::Starting, Status::Draining] {
            rec.status = Some(status);
            assert!(!rec.enabled());
        }
        rec.status = Some(Status::Failed("disk".into()));
        assert_eq!(rec.label(true), "Recording error");
        assert!(rec.enabled());
    }
}
