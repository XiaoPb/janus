//! Deterministic, in-memory device scenarios consumed only by the v3 workspace.
use super::profiles::Profile;
use super::recording::{Phase, Recording};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Target {
    pub name: &'static str,
    pub detail: &'static str,
    pub failure: Option<&'static str>,
}
const fn entry(name: &'static str, detail: &'static str, failure: Option<&'static str>) -> Target {
    Target {
        name,
        detail,
        failure,
    }
}
const UART: [Target; 4] = [
    entry("COM3", "FTDI · 0403:6001 · 115200 / 8N1", None),
    entry("COM7", "CP210x · 10C4:EA60 · 57600 / 8E1", None),
    entry(
        "COM5",
        "CH340 · 1A86:7523",
        Some("端口已占用，请刷新后重试"),
    ),
    entry("COM9", "USB UART", Some("权限不足，检查设备访问权限")),
];
const BLE: [Target; 4] = [
    entry("Sensor A", "C8:41:52:00:03:1A · −45 dBm", None),
    entry("BLE UART", "D2:26:1A:47:38:93 · −62 dBm", None),
    entry(
        "Sensor B",
        "E0:30:72:45:33:B4 · −87 dBm",
        Some("连接超时，请靠近设备重试"),
    ),
    entry("AT · COM5", "AT 模块 · 115200 / 8N1", None),
];
const TCP: [Target; 4] = [
    entry("Bench TCP", "客户端 · 192.0.2.24:9000", None),
    entry("本地监听", "服务端 · 127.0.0.1:9000", None),
    entry("Local Echo", "客户端 · 127.0.0.1:9001", None),
    entry(
        "超时示例",
        "客户端 · 192.0.2.10:9000",
        Some("连接超时，核对地址和端口"),
    ),
];
const MQTT: [Target; 3] = [
    entry("Bench MQTT", "broker.example.org:8883 · TLS · 5.0", None),
    entry("QA Broker", "qa.example.org:8883 · TLS · 5.0", None),
    entry(
        "旧证书示例",
        "legacy.example.org:8883",
        Some("TLS 证书校验失败，未发送凭据"),
    ),
];
pub(super) fn targets(kind: &str) -> &'static [Target] {
    match kind {
        "uart" => &UART,
        "ble" => &BLE,
        "tcp" => &TCP,
        "mqtt" => &MQTT,
        _ => &[],
    }
}
#[derive(Default, Debug)]
pub(super) struct Landing {
    pub selected: usize,
    pub pending: Option<(u64, usize)>,
    pub scan: bool,
    pub scan_gen: u64,
    pub results: usize,
    pub recent: Vec<(usize, Profile)>,
    pub query: String,
    pub empty: bool,
    pub message: &'static str,
    pub active: Option<u64>,
}
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub(super) enum Panel {
    Recorder,
    Config,
}
#[derive(Debug, Clone)]
pub(super) struct Line {
    pub seq: u64,
    pub tx: bool,
    pub data: Vec<u8>,
    pub route: String,
    pub time: u64,
}
#[derive(Debug)]
pub(super) struct Session {
    pub id: u64,
    pub kind: &'static str,
    pub target: usize,
    pub epoch: u64,
    pub online: bool,
    pub lines: VecDeque<Line>,
    pub history: VecDeque<String>,
    pub rx: u64,
    pub tx: u64,
    pub seq: u64,
    pub dropped: u64,
    pub paused: Option<Vec<Line>>,
    pub display_hex: bool,
    pub send_hex: bool,
    pub eol: usize,
    pub extras: bool,
    pub stamp: bool,
    pub panel: Option<Panel>,
    pub recording: Recording,
    pub error: &'static str,
    pub route: usize,
    pub notify: bool,
    pub qos: u8,
    pub retain: bool,
    pub applied: String,
    pub config_epoch: u64,
    pub discard: bool,
    pub disconnect_after_flush: bool,
    pub expanded: bool,
    pub profile: Profile,
    pub staged: Profile,
    pub scroll: bool,
    pub wrap: bool,
    pub font: u8,
    pub max_lines: usize,
    pub max_bytes: usize,
    pub buffered: usize,
}
impl Session {
    pub fn new(id: u64, kind: &'static str, target: usize) -> Self {
        let applied = match (kind, target) {
            ("uart", 1) => "57600",
            ("uart", _) => "115200",
            ("tcp", 2) => "9001",
            ("tcp", _) => "9000",
            ("mqtt", 1) => "qa/A/cmd",
            ("mqtt", _) => "lab/A/cmd",
            ("ble", 3) => "115200",
            ("ble", _) => "10",
            _ => "",
        };
        Self {
            id,
            kind,
            target,
            epoch: 1,
            online: true,
            lines: VecDeque::new(),
            history: VecDeque::new(),
            rx: 0,
            tx: 0,
            seq: 0,
            dropped: 0,
            paused: None,
            display_hex: false,
            send_hex: false,
            eol: match (kind, target) {
                ("mqtt", _) => 0,
                ("ble", 3) => 3,
                ("ble", _) => 0,
                _ => 1,
            },
            extras: false,
            stamp: true,
            panel: None,
            recording: Recording::default(),
            error: "",
            route: 0,
            notify: false,
            qos: 1,
            retain: false,
            applied: applied.into(),
            config_epoch: 1,
            discard: false,
            disconnect_after_flush: false,
            expanded: false,
            profile: Profile::sample(kind, target),
            staged: Profile::sample(kind, target),
            scroll: true,
            wrap: true,
            font: 14,
            max_lines: 2000,
            max_bytes: 64 * 1024 * 1024,
            buffered: 0,
        }
    }
    pub fn configure(&mut self, profile: Profile) {
        self.applied = match self.kind {
            "tcp" => profile.port.clone(),
            "mqtt" => self.applied.clone(),
            _ if self.native_ble() => profile.seconds.clone(),
            _ => profile.baud.clone(),
        };
        self.staged = profile.clone();
        self.profile = profile;
    }
    pub fn name(&self) -> &'static str {
        targets(self.kind)[self.target].name
    }
    pub fn listener(&self) -> bool {
        self.kind == "tcp" && self.target == 1
    }
    pub fn native_ble(&self) -> bool {
        self.kind == "ble" && self.target != 3
    }
    pub fn route_label(&self) -> String {
        if self.listener() {
            return ["无对端", "127.0.0.1:50822", "127.0.0.1:50826"][self.route].into();
        }
        if self.native_ble() {
            return match (self.target, self.route) {
                (_, 0) => "等待 GATT",
                (1, 1) => "FFE0 / FFE2",
                (1, _) => "FFE0 / FFE3",
                (_, 1) => "FFF0 / FFF2",
                _ => "FFF0 / FFF3",
            }
            .into();
        }
        if self.kind == "mqtt" {
            return format!(
                "{} · QoS {}{}",
                self.applied,
                self.qos,
                if self.retain { " · retain" } else { "" }
            );
        }
        "stream".into()
    }
    pub fn can_send(&self) -> bool {
        self.online
            && !self.disconnect_after_flush
            && self.panel.is_none()
            && (!(self.native_ble() || self.listener()) || self.route > 0)
    }
    pub fn apply(&mut self, v: &str) -> Result<(), &'static str> {
        if !self.online || self.epoch != self.config_epoch {
            return Err("会话已变化，请重新打开参数");
        }
        let v = v.trim();
        if self.kind == "mqtt" {
            if v.is_empty() || v.contains(['+', '#', '\0']) {
                return Err("发布主题不能为空或包含通配符");
            }
        } else {
            let limit = if self.native_ble() {
                120
            } else if self.kind == "tcp" {
                65535
            } else {
                4_000_000
            };
            if !matches!(v.parse::<u32>(),Ok(x) if x>0&&x<=limit) {
                return Err("数值超出允许范围，请检查参数");
            }
        }
        self.applied = v.into();
        self.panel = None;
        self.error = "";
        Ok(())
    }
    pub fn ingest(&mut self, epoch: u64, tx: bool, data: Vec<u8>, time: u64, route: String) {
        if self.epoch != epoch || !self.online {
            return;
        }
        self.seq += 1;
        if tx {
            self.tx += data.len() as u64
        } else {
            self.rx += data.len() as u64
        }
        self.recording.accept(
            self.seq,
            data.len(),
            String::from_utf8_lossy(&data).len() + 24,
        );
        self.buffered += data.len();
        while self.lines.len() >= self.max_lines || self.buffered > self.max_bytes {
            let Some(old) = self.lines.pop_front() else {
                self.buffered = 0;
                self.dropped += 1;
                return;
            };
            self.buffered -= old.data.len();
            self.dropped += 1;
        }

        self.lines.push_back(Line {
            seq: self.seq,
            tx,
            data,
            time,
            route,
        });
    }
    pub fn pause(&mut self) {
        self.paused = if self.paused.is_some() {
            None
        } else {
            Some(self.lines.iter().cloned().collect())
        }
    }
    pub fn clear(&mut self) {
        self.lines.clear();
        self.buffered = 0;
        self.dropped = 0;
        if let Some(view) = &mut self.paused {
            view.clear()
        }
    }
    pub fn send(&mut self, epoch: u64, text: &str, now: u64) -> Result<(), &'static str> {
        if epoch != self.epoch || !self.can_send() {
            return Err("会话或发送目标未就绪");
        }
        if text.len() > 4096 {
            return Err("单次模拟发送最多 4096 字节");
        }
        let bytes = if self.send_hex {
            let mut v = Vec::new();
            let mut hi = None;
            for c in text.chars().filter(|x| !x.is_ascii_whitespace()) {
                let n = c.to_digit(16).ok_or("HEX 包含非法字符")? as u8;
                if let Some(a) = hi.take() {
                    v.push(a * 16 + n)
                } else {
                    hi = Some(n)
                }
            }
            if hi.is_some() {
                return Err("HEX 需要完整字节");
            }
            v
        } else if text.is_empty() {
            vec![]
        } else {
            [text.as_bytes(), [&b""[..], b"\n", b"\r", b"\r\n"][self.eol]].concat()
        };
        if bytes.is_empty() {
            return Err("内容为空");
        }
        self.ingest(epoch, true, bytes, now, self.route_label());
        if self.history.back().is_none_or(|v| v != text) {
            if self.history.len() == 10 {
                self.history.pop_front();
            }
            self.history.push_back(text.into())
        }
        self.error = "";
        Ok(())
    }
    pub fn lost(&mut self) {
        self.online = false;
        self.notify = false;
        self.route = 0;
        self.recording.interrupted()
    }
    pub fn disconnect(&mut self) {
        if self.recording.locked() {
            self.recording.stop();
            self.disconnect_after_flush = true
        } else {
            self.lost()
        }
    }
    pub fn reconnect(&mut self) {
        if !self.online && !self.disconnect_after_flush {
            self.online = true;
            self.epoch += 1;
            self.error = "";
            self.recording.resume_same_target()
        }
    }
    pub fn tick(&mut self, time: u64) {
        if self.recording.phase == Phase::Draining {
            self.recording.flush(true);
            if self.disconnect_after_flush {
                self.disconnect_after_flush = false;
                self.lost()
            }
        }
        if !self.online
            || ((self.native_ble() || self.kind == "mqtt") && !self.notify)
            || (self.listener() && self.route == 0)
        {
            return;
        }
        let (route, value) = match self.kind {
            "mqtt" => (
                if self.target == 1 {
                    "qa/A/temp"
                } else {
                    "lab/A/temp"
                }
                .to_string(),
                format!("temperature={:.2}", 23.0 + (time % 10000) as f32 / 10000.),
            ),
            "ble" if self.native_ble() => (
                (if self.target == 1 { "FFE1" } else { "FFF1" }).into(),
                format!("notify {:04}", self.seq),
            ),
            "ble" => ("event".into(), "EVENT +STATE:READY".into()),
            _ => (self.route_label(), format!("TEMP=25.{:02}", self.seq % 100)),
        };
        self.ingest(self.epoch, false, value.into_bytes(), time, route)
    }
}
#[derive(Default)]
pub(super) struct Mock {
    pub land: BTreeMap<String, Landing>,
    pub sessions: BTreeMap<u64, Session>,
    pub next: u64,
    pub open_profiles: BTreeMap<u64, Profile>,
    pub released: u64,
    pub time: u64,
}
impl Mock {
    #[cfg(test)]
    pub fn begin(&mut self, k: &'static str) -> Option<u64> {
        let i = self.land.get(k).map_or(0, |l| l.selected);
        self.begin_profile(k, &Profile::sample(k, i))
    }
    pub fn begin_profile(&mut self, k: &'static str, profile: &Profile) -> Option<u64> {
        let land = self.land.entry(k.into()).or_default();
        if let Err(e) = profile.verify(k, land.selected) {
            land.message = e;
            return None;
        }
        if land.empty || land.pending.is_some() {
            return None;
        }
        if let Some(s) = self
            .sessions
            .values()
            .find(|s| s.kind == k && profile.same_endpoint(&s.profile, k, land.selected, s.target))
        {
            land.active = Some(s.id);
            return None;
        }
        self.next += 1;
        land.pending = Some((self.next, land.selected));
        self.open_profiles.insert(self.next, profile.clone());
        land.message = "";
        Some(self.next)
    }
    pub fn complete(&mut self, k: &'static str, id: u64) {
        let land = self.land.entry(k.into()).or_default();
        let config = self.open_profiles.remove(&id);
        let Some((request, target)) = land.pending else {
            self.released += 1;
            return;
        };
        if request != id {
            self.released += 1;
            return;
        }
        land.pending = None;
        if let Some(err) = targets(k)[target].failure {
            land.message = err;
            return;
        }
        let mut s = Session::new(id, k, target);
        if let Some(profile) = config {
            land.recent
                .retain(|(i, p)| !(*i == target && *p == profile));
            land.recent.insert(0, (target, profile.clone()));
            land.recent.truncate(5);
            s.configure(profile)
        }
        s.tick(self.time);
        self.sessions.insert(id, s);
        land.active = Some(id)
    }
    pub fn close(&mut self, k: &str, id: u64) -> bool {
        let Some(s) = self.sessions.get_mut(&id).filter(|s| s.kind == k) else {
            return false;
        };
        let land = self.land.entry(k.into()).or_default();
        if s.recording.locked() {
            s.recording.close_requested = true;
            s.panel = Some(Panel::Recorder);
            land.active = Some(id);
            return false;
        }
        self.sessions.remove(&id);
        if land.active == Some(id) {
            land.active = self
                .sessions
                .values()
                .filter(|s| s.kind == k)
                .min_by_key(|s| s.id.abs_diff(id))
                .map(|s| s.id)
        }
        true
    }
}

pub(super) fn matches_query(t: &Target, query: &str) -> bool {
    let haystack = format!("{} {}", t.name, t.detail).to_lowercase();
    query
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
}
pub(super) fn should_send(expanded: bool, secondary: bool, shift: bool, composing: bool) -> bool {
    !composing && !shift && expanded == secondary
}

impl Landing {
    pub fn toggle_scan(&mut self) {
        self.scan_gen += 1;
        self.scan = !self.scan;
        if self.scan {
            self.results = 0;
            self.empty = false;
            self.message = "扫描中…"
        } else {
            self.message = "扫描已停止，保留发现结果"
        }
    }
    pub fn discovered(&mut self, generation: u64) -> bool {
        if !self.scan || generation != self.scan_gen || self.results >= BLE.len() {
            return false;
        }
        self.results += 1;
        if self.results == BLE.len() {
            self.scan = false;
            self.message = "扫描完成"
        }
        true
    }
}
