//! Deterministic, in-memory device scenarios consumed only by the v3 workspace.
use super::profiles::Profile;
use super::recording::{Phase, Recording};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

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
        Some("COM5 打开失败：访问被拒绝。请检查权限和占用情况。"),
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
    pub show_tls_check: bool,
    pub scan: bool,
    pub scan_gen: u64,
    // Only the staged screenshot fixture holds a scan until the first user action.
    pub hold_scan: bool,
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
    Certificate,
    Config,
    Gatt,
    Subscriptions,
}
#[derive(Debug)]
pub(super) struct Line {
    pub seq: u64,
    pub tx: bool,
    pub data: Vec<u8>,
    pub route: String,
    pub gatt: Option<janus_services::ble::Path>,
    pub time: u64,
}
#[derive(Debug)]
pub(super) struct Session {
    pub hardware: bool,
    pub(super) listener_name: Option<String>,
    pub(super) hidden_tcp_peer: bool,
    pub(super) initial_sidebar_open: bool,
    pub network: Option<super::workspace::network::Link>,
    pub id: u64,
    pub kind: &'static str,
    pub target: usize,
    pub epoch: u64,
    pub online: bool,
    pub lines: VecDeque<Arc<Line>>,
    pub history: VecDeque<String>,
    pub rx: u64,
    pub rx_messages: u64,
    pub tx_packets: u64,
    retained_rx: usize,
    pub tx: u64,
    pub seq: u64,
    pub dropped: u64,
    pub paused: Option<Vec<Arc<Line>>>,
    pub display_hex: bool,
    pub send_hex: bool,
    pub eol: usize,
    pub stamp: bool,
    pub ansi: bool,
    pub(super) screen: Option<Box<super::workspace::terminal_screen::TerminalScreen>>,
    pub(super) encoding: super::workspace::TerminalEncoding,
    pub rx_only: bool,
    pub panel: Option<Panel>,
    pub recording: Recording,
    pub error: &'static str,
    pub route: usize,
    // Live mock peers are independent of the optional send destination (route 1 or 2).
    connected_peers: [bool; 2],
    pub notify: bool,
    pub command: bool,
    pub indicate: bool,
    pub subscriptions: Vec<Subscription>,
    at_scan_event: Option<usize>,
    pub simulate_timeout: bool,
    pub receipt: &'static str,
    pub history_idx: Option<usize>,
    pub saved_draft: String,
    pub publish_qos: u8,
    pub request_qos: u8,
    pub retain: bool,
    pub applied: String,
    pub config_epoch: u64,
    pub config_error: &'static str,
    pub discard: bool,
    pub disconnect_after_flush: bool,
    pub profile: Profile,
    pub staged: Profile,
    pub scroll: bool,
    pub wrap: bool,
    pub max_lines: usize,
    pub max_bytes: usize,
    pub buffered: usize,
    rx_tail: Vec<u8>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Subscription {
    pub filter: String,
    pub requested: u8,
    pub granted: Option<u8>,
    pub pending: bool,
}
impl Subscription {
    pub fn status(&self) -> &'static str {
        if self.pending {
            "等待 SUBACK"
        } else {
            match self.granted {
                Some(q) if q < self.requested => "已降级",
                Some(_) => "已确认",
                None => "未授权",
            }
        }
    }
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
            hardware: false,
            listener_name: None,
            hidden_tcp_peer: false,
            initial_sidebar_open: false,
            network: None,
            epoch: 1,
            online: true,
            lines: VecDeque::new(),
            history: VecDeque::new(),
            rx: 0,
            rx_messages: 0,
            tx_packets: 0,
            retained_rx: 0,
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
            stamp: true,
            ansi: false,
            screen: None,
            encoding: Default::default(),
            rx_only: false,
            panel: None,
            recording: Recording::default(),
            error: "",
            route: 0,
            connected_peers: [kind == "tcp" && target == 1; 2],
            notify: false,
            command: false,
            indicate: false,
            subscriptions: Vec::new(),
            at_scan_event: None,
            simulate_timeout: false,
            receipt: "",
            history_idx: None,
            saved_draft: String::new(),
            publish_qos: 1,
            request_qos: 1,
            retain: false,
            applied: applied.into(),
            config_epoch: 1,
            config_error: "",
            discard: false,
            disconnect_after_flush: false,
            profile: Profile::sample(kind, target),
            staged: Profile::sample(kind, target),
            scroll: true,
            wrap: true,
            max_lines: 2000,
            max_bytes: 64 * 1024 * 1024,
            buffered: 0,
            rx_tail: Vec::new(),
        }
    }
    pub fn configure(&mut self, profile: Profile) {
        self.applied = match self.kind {
            "tcp" => profile.port.clone(),
            "mqtt" => self.applied.clone(),
            _ if self.native_ble() => profile.seconds.clone(),
            _ => profile.baud.clone(),
        };
        if self.profile.line_rx != profile.line_rx {
            self.rx_tail.clear();
        }
        self.staged = profile.clone();
        self.profile = profile;
    }
    /// Navigation grouping only. Transport identity remains `udp`, not TCP.
    pub(crate) fn workspace_kind(&self) -> &'static str {
        if self.kind == "udp" { "tcp" } else { self.kind }
    }
    pub fn name(&self) -> &str {
        if let Some(name) = &self.listener_name {
            return name;
        }
        if let Some(link) = &self.network {
            return &link.label;
        }
        if self.kind == "mqtt" && targets(self.kind)[self.target].failure.is_some() {
            return "TLS · 校验失败";
        }
        if self.kind == "udp" {
            return "UDP";
        }
        targets(self.kind)[self.target].name
    }
    /// Rejection belongs to the endpoint, not to transient modal validation.
    pub fn uart_open_failure(&self) -> Option<&'static str> {
        if self.kind == "uart" && !self.online {
            targets("uart")[self.target].failure
        } else {
            None
        }
    }
    /// Only the synthetic rejected hostname fixture has certificate diagnostics.
    pub fn mqtt_tls_failure(&self) -> Option<&'static str> {
        (self.kind == "mqtt"
            && !self.online
            && self.target == 2
            && self.profile.tls
            && self.profile.host == "broker.example.org")
            .then_some("TLS 主机名校验失败：证书与 broker.example.org 不匹配，未发送凭据。")
    }
    pub fn listener(&self) -> bool {
        self.kind == "tcp" && self.target == 1
    }
    pub fn native_ble(&self) -> bool {
        self.kind == "ble" && self.target != 3
    }
    pub fn route_label(&self) -> String {
        if self.hardware && self.native_ble() {
            return self
                .network
                .as_ref()
                .and_then(|l| l.ble_route.clone())
                .unwrap_or_else(|| "GATT".into());
        }
        if self.kind == "udp" {
            return self
                .network
                .as_ref()
                .and_then(|l| l.udp_peer())
                .map(|p| p.to_string())
                .unwrap_or_default();
        }
        self.route_option(self.route)
    }
    pub fn route_option(&self, route: usize) -> String {
        if self.listener() {
            return ["无对端", "127.0.0.1:50822", "127.0.0.1:50826"][route].into();
        }
        if self.native_ble() {
            return match (self.target, route) {
                (_, 0) => "等待 GATT",
                (_, 3) => "180F / 2A19 · 只读",
                (1, 1) => "FFE0 / FFE2 #1",
                (1, _) => "FFE0 / FFE2 #2",
                (_, 1) => "FFF0 / FFF2 #1",
                _ => "FFF0 / FFF2 #2",
            }
            .into();
        }
        if self.kind == "mqtt" {
            return format!(
                "{} · QoS {}{}",
                self.applied,
                self.publish_qos,
                if self.retain { " · retain" } else { "" }
            );
        }
        if self.kind == "ble" {
            return "AT".into();
        }
        "stream".into()
    }
    pub fn can_send(&self) -> bool {
        self.online
            && !self.disconnect_after_flush
            && !self
                .network
                .as_ref()
                .is_some_and(|link| link.rtt_read_only || link.ble_read_only)
            && (self.kind != "udp" || self.network.as_ref().and_then(|l| l.udp_peer()).is_some())
            && self.panel.is_none()
            && !(self.native_ble() && self.route == 3)
            && (!self.native_ble() || self.route > 0)
            && (!self.listener() || self.peer_connected(self.route))
    }
    pub fn config_notice(&self) -> Option<&'static str> {
        if !self.config_error.is_empty() {
            return Some(self.config_error);
        }
        self.uart_open_failure().or_else(|| self.mqtt_tls_failure())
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
                u32::MAX
            };
            if !matches!(v.parse::<u32>(),Ok(x) if x>0&&x<=limit) {
                return Err("数值超出允许范围，请检查参数");
            }
        }
        self.applied = v.into();
        self.panel = None;
        self.config_error = "";
        self.discard = false;
        Ok(())
    }
    pub fn ingest(&mut self, epoch: u64, tx: bool, data: Vec<u8>, time: u64, route: String) {
        self.ingest_routed(epoch, tx, data, time, (route, None));
    }
    pub(super) fn ingest_routed(
        &mut self,
        epoch: u64,
        tx: bool,
        data: Vec<u8>,
        time: u64,
        route: (String, Option<janus_services::ble::Path>),
    ) {
        if self.epoch != epoch || !self.online {
            return;
        }
        self.seq += 1;
        if tx {
            self.tx += data.len() as u64;
            self.tx_packets = self.tx_packets.saturating_add(1);
        } else {
            self.ingest_screen(epoch, &data);
            self.rx_messages = self.rx_messages.saturating_add(1);
            self.rx += data.len() as u64
        }
        self.recording.accept(
            self.seq,
            data.len(),
            String::from_utf8_lossy(&data).len() + 24,
        );
        self.push_line(tx, data, time, route);
    }
    pub(super) fn ingest_rtt_monitor(&mut self, data: Vec<u8>, time: u64, route: String) {
        self.seq += 1;
        self.rx += data.len() as u64;
        self.rx_messages = self.rx_messages.saturating_add(1);
        self.push_line(false, data, time, (route, None));
    }

    fn ingest_screen(&mut self, epoch: u64, bytes: &[u8]) {
        let encoding = self.effective_encoding();
        if let Some(screen) = &mut self.screen {
            screen.feed(epoch, encoding, bytes);
        }
    }

    pub(super) fn screen_route(&self) -> Option<crate::Route> {
        match self.kind {
            "uart" => Some(crate::Route::Uart),
            "rtt" => Some(crate::Route::Rtt),
            _ => None,
        }
    }

    pub(super) fn screen_visible(&self) -> bool {
        self.screen.is_some() && !self.display_hex
    }

    pub(super) fn reset_screen(&mut self) {
        let encoding = self.effective_encoding();
        if let Some(screen) = &mut self.screen {
            screen.reset(self.epoch, encoding);
        }
    }
    // Count and record wire bytes before optional display framing. Keep the LF
    // in the stored payload, flush at 4096 B, and never join different epochs.
    pub(super) fn receive_chunk(&mut self, epoch: u64, bytes: &[u8], time: u64) {
        if epoch != self.epoch || !self.online || bytes.is_empty() {
            return;
        }
        let route = self.route_label();
        if !self.profile.line_rx {
            self.ingest(epoch, false, bytes.to_vec(), time, route);
            return;
        }
        self.ingest_screen(epoch, bytes);
        self.rx += bytes.len() as u64;
        self.recording.accept(
            self.seq + 1,
            bytes.len(),
            String::from_utf8_lossy(bytes).len() + 24,
        );
        for &b in bytes {
            self.rx_tail.push(b);
            if b == b'\n' || self.rx_tail.len() == 4096 {
                let frame = std::mem::take(&mut self.rx_tail);
                self.seq += 1;
                self.push_line(false, frame, time, (route.clone(), None));
            }
        }
    }
    fn push_line(
        &mut self,
        tx: bool,
        data: Vec<u8>,
        time: u64,
        (route, gatt): (String, Option<janus_services::ble::Path>),
    ) {
        self.buffered += data.len();
        while self.lines.len() >= self.max_lines || self.buffered > self.max_bytes {
            let Some(old) = self.lines.pop_front() else {
                self.buffered = 0;
                self.dropped += 1;
                return;
            };
            self.buffered -= old.data.len();
            if !old.tx {
                self.retained_rx -= if self.kind == "mqtt" {
                    1
                } else {
                    old.data.len()
                };
            }
            self.dropped += 1;
        }

        if !tx {
            self.retained_rx += if self.kind == "mqtt" { 1 } else { data.len() };
        }
        self.lines.push_back(Arc::new(Line {
            seq: self.seq,
            tx,
            data,
            time,
            route,
            gatt,
        }));
    }
    // The unfinished RX line is retained once, not again in paused/filtered copies.
    pub fn cached_rx(&self) -> usize {
        self.retained_rx
            + if self.kind == "mqtt" {
                0
            } else {
                self.rx_tail.len()
            }
    }
    pub fn pause(&mut self) {
        self.paused = if self.paused.is_some() {
            None
        } else {
            // Freeze membership and order, not another copy of each row's data.
            Some(self.lines.iter().cloned().collect())
        }
    }
    pub fn clear(&mut self) {
        self.reset_screen();
        self.rx_tail.clear();
        self.lines.clear();
        self.retained_rx = 0;
        self.buffered = 0;
        self.dropped = 0;
        if let Some(view) = &mut self.paused {
            view.clear()
        }
    }
    // The editor and the dispatch boundary use exactly the same HEX rules.
    pub fn hex_error(&self, text: &str) -> Option<&'static str> {
        if self.send_hex {
            self.payload(text).err()
        } else {
            None
        }
    }

    pub(super) fn effective_encoding(&self) -> super::workspace::TerminalEncoding {
        if self.kind == "mqtt"
            && self
                .network
                .as_ref()
                .is_some_and(|link| link.json_payload())
        {
            super::workspace::TerminalEncoding::Utf8
        } else {
            self.encoding
        }
    }

    fn payload(&self, text: &str) -> Result<Vec<u8>, &'static str> {
        let udp = self.kind == "udp";
        let limit = if udp {
            janus_services::MAX_UDP_PAYLOAD
        } else {
            4096
        };
        let too_large = if udp {
            "单个 UDP 数据报最多 65507 字节"
        } else {
            "单次发送最多 4096 字节"
        };
        let input_limit = if udp {
            limit * if self.send_hex { 3 } else { 4 }
        } else if self.send_hex {
            4096
        } else {
            4096 * 4
        };
        if text.len() > input_limit {
            return Err(too_large);
        }
        let bytes = if self.send_hex {
            crate::pages::terminal::terminal_hex_bytes(text)
        } else if text.is_empty() {
            vec![]
        } else {
            let mut bytes = self.effective_encoding().encode(text)?;
            bytes.extend_from_slice([&b""[..], b"\n", b"\r", b"\r\n"][self.eol]);
            bytes
        };
        if bytes.len() > limit {
            return Err(too_large);
        }
        if bytes.is_empty() {
            return Err("内容为空");
        }
        // The sample MTU belongs only to simulated devices. Native writes
        // are validated by the connected GATT backend and report failures.
        if !self.hardware && self.native_ble() && bytes.len() > self.mtu() - 3 {
            return Err("超出当前 MTU 的单次写入上限，未发送");
        }
        Ok(bytes)
    }

    pub(super) fn validated_payload(
        &self,
        epoch: u64,
        text: &str,
    ) -> Result<Vec<u8>, &'static str> {
        self.validated_payload_for_topic(epoch, text, &self.applied)
    }

    pub(super) fn validated_payload_for_topic(
        &self,
        epoch: u64,
        text: &str,
        topic: &str,
    ) -> Result<Vec<u8>, &'static str> {
        if epoch != self.epoch || !self.can_send() {
            return Err("会话或发送目标未就绪");
        }
        if self.kind == "mqtt" && (topic.is_empty() || topic.contains(['+', '#', '\0'])) {
            return Err("发布主题不能为空或包含通配符");
        }
        self.payload(text)
    }

    pub fn send(&mut self, epoch: u64, text: &str, now: u64) -> Result<(), &'static str> {
        if self.hardware {
            return Err("Hardware requires AppService");
        }
        let bytes = self.validated_payload(epoch, text)?;
        let mut route = self.route_label();
        if self.native_ble() {
            route.push_str(if self.command {
                " · Command"
            } else {
                " · Request"
            })
        }
        self.ingest(epoch, true, bytes, now, route);
        self.receipt = if self.simulate_timeout {
            "确认超时 · 结果未知，不自动重发"
        } else if self.kind == "mqtt" {
            [
                "已提交 · QoS 0 无确认",
                "已收到 PUBACK · 非业务应答",
                "已收到 PUBCOMP · 非业务应答",
            ][self.publish_qos as usize]
        } else if self.native_ble() && !self.command {
            "ATT 写响应 · 非业务应答"
        } else if self.kind == "ble" && self.target == 3 {
            // Offline fixture only: distinguish immediate replies from subsequent scan events.
            if !self.send_hex {
                match text.trim() {
                    "AT+SCAN" => self.at_scan_event = Some(0),
                    "AT+STATE?" => {
                        let state = if self.at_scan_event.is_some() {
                            "+STATE: SCANNING"
                        } else {
                            "+STATE: IDLE"
                        };
                        self.ingest(epoch, false, state.as_bytes().to_vec(), now, "RSP".into());
                    }
                    _ => {}
                }
            }
            self.ingest(epoch, false, b"OK".to_vec(), now, "RSP".into());
            "AT 应答 · OK"
        } else {
            "已写入 · 业务结果未知"
        };
        self.remember_sent(text);
        Ok(())
    }
    pub(super) fn remember_sent(&mut self, text: &str) {
        self.history_idx = None;
        self.saved_draft.clear();
        if self.history.back().is_none_or(|v| v != text) {
            if self.history.len() == 10 {
                self.history.pop_front();
            }
            self.history.push_back(text.into())
        }
        self.error = "";
    }
    pub fn lost(&mut self) {
        self.at_scan_event = None;
        self.rx_tail.clear();
        self.online = false;
        self.notify = false;
        self.command = false;
        self.indicate = false;
        self.subscriptions.clear();
        self.receipt = "";
        self.route = 0;
        if self.listener() {
            self.connected_peers.fill(false);
            if self.error == Self::PEER_CLOSED {
                self.error = "";
            }
        }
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
        // A failed-open draft cannot turn a deterministic rejection into
        // a connected device merely by clicking Reconnect.
        if let Some(reason) = self
            .mqtt_tls_failure()
            .or(targets(self.kind)[self.target].failure)
        {
            self.error = reason;
            return;
        }
        if !self.online && !self.disconnect_after_flush {
            self.online = true;
            if self.listener() {
                self.connected_peers.fill(true);
            }
            self.epoch += 1;
            self.reset_screen();
            self.error = "";
            self.recording.resume_same_target()
        }
    }
    pub fn tick(&mut self, time: u64) {
        if self.hardware {
            return;
        }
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
        if self.kind == "mqtt" {
            let topics: Vec<_> = self
                .subscriptions
                .iter()
                .filter_map(|r| {
                    r.granted
                        .map(|_| r.filter.replace('+', "A").replace('#', "temp"))
                })
                .collect();
            for topic in topics {
                let sample = format!("temperature={:.2}", 23.0 + (time % 10000) as f32 / 10000.);
                self.ingest(
                    self.epoch,
                    false,
                    sample.into_bytes(),
                    time,
                    format!("{topic} · 新消息"),
                );
            }
            return;
        }
        if matches!(self.kind, "uart" | "tcp") {
            let sample = format!("TEMP=25.{:02}\n", (time / 750) % 100);
            let (first, last) = sample.as_bytes().split_at(5);
            self.receive_chunk(self.epoch, first, time);
            self.receive_chunk(self.epoch, last, time);
            return;
        }
        let (route, value) = match self.kind {
            "ble" if self.native_ble() => (
                (if self.target == 1 { "FFE1" } else { "FFF1" }).into(),
                format!(
                    "{} {:04}",
                    if self.indicate { "Indicate" } else { "Notify" },
                    self.seq
                ),
            ),
            "ble" => {
                const EVENTS: [&str; 3] =
                    ["+SCAN: Sensor A, -45", "+SCAN: BLE UART, -62", "+SCAN: END"];
                let Some(i) = self.at_scan_event else { return };
                self.at_scan_event = (i + 1 < EVENTS.len()).then_some(i + 1);
                ("EVENT".into(), EVENTS[i].into())
            }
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
        land.show_tls_check = false;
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
        // A completion arriving on the wrong route must not steal the
        // owner's pending draft. Canceled requests can still be reclaimed.
        if self.land.iter().any(|(kind, landing)| {
            kind != k && landing.pending.is_some_and(|(request, _)| request == id)
        }) {
            self.released += 1;
            return;
        }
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
        let Some(s) = self
            .sessions
            .get_mut(&id)
            .filter(|s| s.workspace_kind() == k)
        else {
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
                .filter(|s| s.workspace_kind() == k && !s.hidden_tcp_peer)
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
pub(super) fn should_send(shift: bool, composing: bool) -> bool {
    !composing && !shift
}

impl Landing {
    pub fn filter_targets(&mut self, kind: &str, query: String) {
        self.query = query;
        // Empty ports may still have an offline draft. Filtering must not
        // silently retarget it or change a connection that is in flight.
        if self.empty || self.pending.is_some() {
            return;
        }
        if !matches_query(&targets(kind)[self.selected], &self.query)
            && let Some(i) = targets(kind)
                .iter()
                .position(|t| matches_query(t, &self.query))
        {
            self.selected = i;
            self.message = "";
            self.show_tls_check = false;
        }
    }

    pub fn target_failure(&self, kind: &str) -> bool {
        !self.empty
            && self.pending.is_none()
            && targets(kind).get(self.selected).is_some_and(|target| {
                matches_query(target, &self.query) && target.failure == Some(self.message)
            })
    }
    // Inject a *completed* Mock result, not a filtered list or a paused
    // scan. Invalidate callbacks from earlier scans, including held fixtures.
    pub fn set_ble_empty(&mut self, empty: bool) {
        if self.pending.is_some() {
            return;
        }
        self.scan_gen += 1;
        self.hold_scan = false;
        self.scan = false;
        self.results = if empty { 0 } else { BLE.len() };
        self.empty = empty;
        self.message = "";
        if !empty {
            self.filter_targets("ble", self.query.clone());
        }
    }
    pub fn scan_paused(&self) -> bool {
        !self.empty && self.scan_gen > 0 && !self.scan && self.results < BLE.len()
    }
    pub fn scan_label(&self, en: bool) -> String {
        let state = if self.scan {
            ["扫描中", "Scanning"]
        } else if self.scan_paused() {
            ["已暂停", "Paused"]
        } else {
            ["扫描完成", "Scan complete"]
        }[en as usize];
        if en {
            format!("{state} · {} found", self.results)
        } else {
            format!("{state} · 已发现 {} 项", self.results)
        }
    }
    pub fn toggle_scan(&mut self) {
        let resume = self.scan_paused();
        self.scan_gen += 1;
        self.hold_scan = false;
        self.scan = !self.scan;
        if self.scan {
            if !resume {
                self.results = 0;
            }
            if self.empty {
                self.empty = false;
                self.filter_targets("ble", self.query.clone());
            }
        }
        // Scan progress lives in the list header, not the connection error slot.
        self.message = "";
    }
    pub fn discovered(&mut self, generation: u64) -> bool {
        if self.hold_scan || !self.scan || generation != self.scan_gen || self.results >= BLE.len()
        {
            return false;
        }
        self.results += 1;
        if self.results == BLE.len() {
            self.scan = false;
        }
        true
    }
}

impl Session {
    pub fn select_rx(&mut self, indicate: bool) {
        if self.online && self.native_ble() && !self.notify {
            self.indicate = indicate;
        }
    }
    pub fn toggle_notifications(&mut self) {
        if self.online && self.native_ble() {
            self.notify = !self.notify;
        }
    }
    pub const PEER_CLOSED: &'static str = "对端已关闭 · 监听仍在运行";
    pub fn peer_connected(&self, route: usize) -> bool {
        self.online && self.listener() && matches!(route, 1 | 2) && self.connected_peers[route - 1]
    }
    pub fn peer_count(&self) -> usize {
        (1..=2).filter(|&route| self.peer_connected(route)).count()
    }
    pub fn close_selected_peer(&mut self) {
        if self.peer_connected(self.route) {
            self.connected_peers[self.route - 1] = false;
            self.route = 0;
            self.error = Self::PEER_CLOSED;
        }
    }
    pub fn select_peer(&mut self, route: usize) {
        if self.peer_connected(route) {
            self.route = route;
            self.error = "";
        }
    }
    pub fn select_write(&mut self, route: usize, command: bool) {
        if self.online && self.native_ble() && matches!(route, 1 | 2) {
            self.route = route;
            self.command = command;
        }
    }
    pub fn mtu(&self) -> usize {
        if self.target == 1 { 247 } else { 185 }
    }
    pub fn request_filter(
        &mut self,
        filter: &str,
        edit: Option<usize>,
    ) -> Result<usize, &'static str> {
        if !self.online || self.kind != "mqtt" {
            return Err("请先连接代理");
        }
        if filter.is_empty() || filter.contains('\0') || filter.len() > 128 {
            return Err("过滤器长度应为 1–128 字节");
        }
        let mut levels = filter.split('/').peekable();
        while let Some(level) = levels.next() {
            if (level.contains('#') && (level != "#" || levels.peek().is_some()))
                || (level.contains('+') && level != "+")
            {
                return Err("通配符需独占一层，# 只能在最后一层");
            }
        }
        let duplicate = self.subscriptions.iter().position(|r| r.filter == filter);
        let index = edit.or(duplicate).unwrap_or(self.subscriptions.len());
        if edit.is_some()
            && (index >= self.subscriptions.len() || duplicate.is_some_and(|j| j != index))
        {
            return Err("目标已存在或已移除");
        }
        if index >= 4 {
            return Err("模拟订阅上限 4 条，请先移除一条");
        }
        let item = Subscription {
            filter: filter.into(),
            requested: self.request_qos,
            granted: None,
            pending: true,
        };
        if index == self.subscriptions.len() {
            self.subscriptions.push(item);
        } else {
            self.subscriptions[index] = item;
        }
        self.notify = self.subscriptions.iter().any(|r| r.granted.is_some());
        Ok(index)
    }
    pub fn subscribe_filter(&mut self, filter: &str, time: u64) -> Result<(), &'static str> {
        let i = self.request_filter(filter, None)?;
        self.suback(i, time)
    }
    pub fn suback(&mut self, index: usize, time: u64) -> Result<(), &'static str> {
        let r = self
            .subscriptions
            .get_mut(index)
            .filter(|r| r.pending)
            .ok_or("请求失效")?;
        let filter = r.filter.clone();
        let allowed = !filter.starts_with("test/");
        r.pending = false;
        r.granted = allowed.then_some(r.requested.min(1));
        self.notify = self.subscriptions.iter().any(|r| r.granted.is_some());
        if !allowed {
            return Err("SUBACK 拒绝 · 该连接仍可发布");
        }
        let topic = filter.replace('+', "A").replace('#', "temp");
        self.ingest(
            self.epoch,
            false,
            b"temperature=23.25".to_vec(),
            time,
            format!("{topic} · 保留消息"),
        );
        Ok(())
    }
    pub fn recall(&mut self, older: bool, draft: String) -> Option<String> {
        if self.history.is_empty() {
            return None;
        }
        if older && self.history_idx.is_none() {
            self.saved_draft = draft
        }
        let n = self.history.len();
        let i = if older {
            self.history_idx.unwrap_or(n).saturating_sub(1)
        } else {
            self.history_idx? + 1
        };
        if i >= n {
            self.history_idx = None;
            Some(std::mem::take(&mut self.saved_draft))
        } else {
            self.history_idx = Some(i);
            self.history.get(i).cloned()
        }
    }
}

#[cfg(test)]
mod framing_tests {
    use super::*;
    #[test]
    fn paused_snapshot_shares_rows_while_live_history_rolls() {
        let mut s = Session::new(1, "uart", 0);
        s.max_lines = 2;
        s.max_bytes = 8;
        s.ingest(1, false, b"abc".to_vec(), 1, "rx".into());
        s.ingest(1, true, b"def".to_vec(), 2, "tx".into());
        let row = std::ptr::from_ref(&*s.lines[0].data);
        let route = s.lines[0].route.as_ptr();

        s.pause();
        let paused = s.paused.as_ref().unwrap();
        assert_eq!(std::ptr::from_ref(&*paused[0].data), row);
        assert_eq!(paused[0].route.as_ptr(), route);

        s.ingest(1, false, b"ghij".to_vec(), 3, "rx".into());
        s.ingest(1, false, b"klmn".to_vec(), 4, "rx".into());
        assert_eq!(s.lines.front().unwrap().seq, 3);
        assert_eq!(s.lines.back().unwrap().seq, 4);
        assert_eq!(s.cached_rx(), 8);
        assert_eq!(s.dropped, 2);
        let paused = s.paused.as_ref().unwrap();
        assert_eq!(paused[0].data, b"abc");
        assert_eq!(paused[1].data, b"def");
        assert_eq!(std::ptr::from_ref(&*paused[0].data), row);

        s.pause();
        assert!(s.paused.is_none());
        assert_eq!(s.lines.front().unwrap().seq, 3);
        s.pause();
        s.clear();
        assert!(s.paused.as_ref().unwrap().is_empty());
        assert!(s.lines.is_empty());
        assert_eq!(s.cached_rx(), 0);
    }
    #[test]
    fn rx_cache_survives_pause_but_not_eviction_or_clear() {
        for kind in ["uart", "tcp", "ble", "mqtt"] {
            let mut s = Session::new(1, kind, 0);
            s.max_lines = 2;
            s.ingest(1, false, b"abc".to_vec(), 0, String::new());
            s.pause();
            s.ingest(1, true, b"out".to_vec(), 1, String::new());
            assert_eq!(s.cached_rx(), if kind == "mqtt" { 1 } else { 3 });
            s.ingest(1, false, b"xy".to_vec(), 2, String::new());
            assert_eq!(s.cached_rx(), if kind == "mqtt" { 1 } else { 2 });
            s.clear();
            assert_eq!((s.cached_rx(), s.rx, s.rx_messages, s.tx), (0, 5, 2, 3));
        }
    }
    #[test]
    fn rx_delimiter_is_independent_of_tx_and_recording() {
        for kind in ["uart", "tcp"] {
            let mut s = Session::new(1, kind, 0);
            s.eol = 3;
            s.recording.sinks[0].selected = true;
            s.recording.start(true).unwrap();
            s.receive_chunk(1, b"ab", 0);
            assert!(s.lines.is_empty());
            assert_eq!(s.cached_rx(), 2);
            assert_eq!(s.recording.sinks[0].bytes, 2);
            s.receive_chunk(1, b"c\nd\ne", 1);
            assert_eq!(s.lines.len(), 2);
            assert_eq!(s.lines[0].data, b"abc\n");
            assert_eq!(s.rx, 7);
            assert_eq!(s.cached_rx(), 7);
            let mut p = s.profile.clone();
            p.line_rx = false;
            s.configure(p);
            s.receive_chunk(1, b"z", 2);
            assert_eq!(s.lines.back().unwrap().data, b"z");
            assert_eq!(s.eol, 3);
            assert_eq!(s.recording.sinks[0].bytes, 8);
        }
    }
    #[test]
    fn real_ble_does_not_inherit_simulated_mtu() {
        let mut s = Session::new(1, "ble", 0);
        let text = "a".repeat(183);
        assert!(s.payload(&text).is_err());
        s.hardware = true;
        assert_eq!(s.payload(&text).unwrap(), text.as_bytes());
        s.send_hex = true;
        assert_eq!(s.payload("1").unwrap(), [1]);
    }
    #[test]
    fn incomplete_lines_have_a_bound_and_do_not_survive_disconnect() {
        let mut s = Session::new(1, "uart", 0);
        s.receive_chunk(1, &[0; 4097], 0);
        assert_eq!(s.lines[0].data.len(), 4096);
        s.lost();
        s.reconnect();
        s.receive_chunk(1, b"old", 1);
        s.receive_chunk(2, b"new\n", 1);
        assert_eq!(s.lines.back().unwrap().data, b"new\n");
    }
}

#[test]
fn udp_payload_limit_matches_backend_and_keeps_empty_explicit() {
    let limit = janus_services::MAX_UDP_PAYLOAD;
    let mut udp = Session::new(1, "udp", 0);
    udp.eol = 0;
    assert_eq!(udp.payload(&"a".repeat(limit)).unwrap().len(), limit);
    assert!(udp.payload(&"a".repeat(limit + 1)).is_err());
    assert!(udp.payload("").is_err());
    udp.eol = 1;
    assert!(udp.payload(&"a".repeat(limit)).is_err());
    udp.eol = 0;
    udp.send_hex = true;
    assert_eq!(udp.payload(&"ab ".repeat(limit)).unwrap().len(), limit);
    assert!(udp.payload(&"ab".repeat(limit + 1)).is_err());
    let tcp = Session::new(2, "tcp", 0);
    assert!(tcp.payload(&"a".repeat(4097)).is_err());
}
