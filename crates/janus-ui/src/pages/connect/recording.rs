//! A deterministic recording fixture. No file handles, wall timers or hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Phase {
    #[default]
    Idle,
    Live,
    Waiting,
    Draining,
    Stopped,
    Failed,
}
#[derive(Clone, Default, Debug)]
pub(super) struct Sink {
    pub selected: bool,
    pub bytes: u64,
    pub synced: u64,
    pub failure: Option<&'static str>,
    pub segment: u32,
}
#[derive(Debug)]
pub(super) struct Recording {
    pub phase: Phase,
    pub sinks: [Sink; 2],
    pub folder: String,
    pub serial: u64,
    pub preflight: usize,
    pub close_requested: bool,
    pub sync_fault: bool,
}
impl Default for Recording {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            sinks: [
                Sink {
                    selected: true,
                    ..Sink::default()
                },
                Sink::default(),
            ],
            folder: r"D:\Janus\Records".into(),
            serial: 0,
            preflight: 0,
            close_requested: false,
            sync_fault: false,
        }
    }
}
impl Recording {
    pub fn locked(&self) -> bool {
        matches!(self.phase, Phase::Live | Phase::Waiting | Phase::Draining) || self.sync_fault
    }
    pub fn preflight_label(&self) -> &'static str {
        [
            "预检：就绪",
            "预检：不可写",
            "预检：容量不足",
            "预检：文件冲突",
        ][self.preflight]
    }
    pub fn start(&mut self, connected: bool) -> Result<(), &'static str> {
        if !connected || self.locked() {
            return Err("未连接或仍在收尾");
        }
        if !self.sinks.iter().any(|s| s.selected) {
            return Err("至少选择一种格式");
        }
        let raw = self.folder.trim().as_bytes();
        if !matches!(raw,[a,b':', b'\\'| b'/',..] if a.is_ascii_alphabetic())
            || raw[2..].iter().any(|b| b"<>:|?*\"".contains(b))
        {
            return Err("请填写完整的 Windows 模拟目录");
        }
        if self.preflight > 0 {
            return Err(self.preflight_label());
        }
        if self
            .folder
            .split(['/', '\\'])
            .any(|part| part == ".." || part.chars().any(char::is_control))
        {
            return Err("目录不能含上级跳转或控制字符");
        }
        self.serial += 1;
        for s in &mut self.sinks {
            *s = Sink {
                selected: s.selected,
                segment: u32::from(s.selected),
                ..Sink::default()
            }
        }
        self.phase = Phase::Live;
        self.close_requested = false;
        Ok(())
    }
    pub fn accept(&mut self, seq: u64, binary: usize, text: usize) {
        if self.phase != Phase::Live {
            return;
        }
        for (s, n) in self.sinks.iter_mut().zip([binary, text]) {
            if s.selected && s.failure.is_none() {
                s.bytes += n as u64;
                s.synced = seq;
            }
        }
    }
    pub fn fail(&mut self, i: Option<usize>, why: &'static str) {
        if self.phase != Phase::Live {
            return;
        }
        for (j, s) in self.sinks.iter_mut().enumerate() {
            if s.selected && i.is_none_or(|v| v == j) && s.failure.is_none() {
                s.failure = Some(why)
            }
        }
        if !self.sinks.iter().any(|s| s.selected && s.failure.is_none()) {
            self.phase = Phase::Failed
        }
    }
    pub fn interrupted(&mut self) {
        if self.phase == Phase::Live {
            self.phase = Phase::Waiting
        }
    }
    pub fn resume_same_target(&mut self) {
        if self.phase == Phase::Waiting {
            for s in &mut self.sinks {
                if s.selected && s.failure.is_none() {
                    s.segment += 1
                }
            }
            self.phase = Phase::Live
        }
    }
    pub fn stop(&mut self) {
        if self.locked() {
            self.phase = Phase::Draining
        }
    }
    pub fn flush(&mut self, success: bool) {
        if self.phase != Phase::Draining {
            return;
        }
        self.sync_fault = !success;
        self.phase = if success {
            Phase::Stopped
        } else {
            Phase::Failed
        };
    }
    pub fn summary(&self, en: bool) -> String {
        use super::presentation::tr;
        let state = match self.phase {
            Phase::Idle => "未记录",
            Phase::Live => "记录中",
            Phase::Waiting => "等待重连",
            Phase::Draining => "排空中",
            Phase::Stopped => "已停止",
            Phase::Failed => "记录异常",
        };
        let mut label = tr(en, state).to_owned();
        if self.phase != Phase::Idle {
            for (s, tag) in self.sinks.iter().zip(["BIN", "TXT"]) {
                if s.selected {
                    label.push_str(&format!(
                        "  {tag} {}",
                        s.failure
                            .map(|reason| tr(en, reason).to_string())
                            .unwrap_or_else(|| format!("{:.2} KiB", s.bytes as f64 / 1024.))
                    ))
                }
            }
        }
        if self.sync_fault {
            label.push_str(tr(en, " · 同步失败，请重试"))
        }
        label
    }
}
