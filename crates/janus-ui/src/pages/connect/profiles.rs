//! Local-only preflight. A profile is captured once, never read from global
//! preferences after opening. Credentials are references, never input secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Profile {
    pub host: String,
    pub port: String,
    pub client: String,
    pub seconds: String,
    pub baud: String,
    pub bits: u8,
    pub parity: usize,
    pub stop: usize,
    pub flow: usize,
    pub line_rx: bool,
    pub dtr: bool,
    pub rts: bool,
    pub keepalive: bool,
    pub retry: bool,
    pub tls: bool,
    pub auth: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OptionKey {
    Bits,
    Parity,
    Stop,
    Flow,
    RxFraming,
    Dtr,
    Rts,
    Keepalive,
    Retry,
    Tls,
    Auth,
}
impl Profile {
    /// Historical saved indices: 0=no flow, 1=hardware, 2=software.
    pub fn flow_control(&self) -> Option<janus_core::SerialFlowControl> {
        use janus_core::SerialFlowControl::*;
        match self.flow {
            0 => Some(None),
            1 => Some(RtsCts),
            2 => Some(XonXoff),
            _ => Option::None,
        }
    }
    pub fn flow_index(flow: janus_core::SerialFlowControl) -> usize {
        use janus_core::SerialFlowControl::*;
        match flow {
            None => 0,
            RtsCts => 1,
            XonXoff => 2,
        }
    }
    pub fn flow_label(flow: janus_core::SerialFlowControl, en: bool) -> &'static str {
        use janus_core::SerialFlowControl::*;
        match flow {
            None if en => "None",
            None => "无",
            RtsCts => "RTS/CTS",
            XonXoff => "XON/XOFF",
        }
    }

    pub fn frame_shorthand(&self) -> String {
        format!(
            "{}{}{}",
            self.bits,
            ["N", "E", "O"][self.parity],
            ["1", "2", "1.5"][self.stop]
        )
    }
    pub fn sample(k: &str, i: usize) -> Self {
        let host = match (k, i) {
            ("tcp", 1 | 2) => "127.0.0.1",
            ("tcp", 3) => "192.0.2.10",
            ("tcp", _) => "192.0.2.24",
            ("mqtt", 1) => "qa.example.org",
            ("mqtt", 2) => "legacy.example.org",
            ("mqtt", _) => "broker.example.org",
            _ => "",
        };
        Self {
            host: host.into(),
            port: match (k, i) {
                ("mqtt", _) => "8883",
                ("tcp", 2) => "9001",
                _ => "9000",
            }
            .into(),
            client: if i == 1 {
                "janus-qa-02"
            } else {
                "janus-desk-01"
            }
            .into(),
            seconds: match k {
                "tcp" => "5",
                "mqtt" => "60",
                _ => "10",
            }
            .into(),
            baud: if k == "uart" && i == 1 {
                "57600"
            } else {
                "115200"
            }
            .into(),
            bits: 8,
            parity: usize::from(k == "uart" && i == 1),
            stop: 0,
            flow: 0,
            line_rx: true,
            dtr: false,
            rts: false,
            keepalive: false,
            retry: false,
            tls: true,
            auth: true,
        }
    }
    pub fn select(&mut self, opt: OptionKey, index: usize) {
        use OptionKey::*;
        if index
            >= match opt {
                Bits => 4,
                Parity | Flow => 3,
                Stop if self.bits == 5 => 3,
                _ => 2,
            }
        {
            return;
        }
        let on = index != 0;
        match opt {
            Bits => {
                self.bits = 5 + index as u8;
                if self.stop == 2 && self.bits != 5 {
                    self.stop = 0;
                }
            }
            Parity => self.parity = index,
            Stop => self.stop = index,
            Flow => {
                self.flow = index;
                if self.flow == 1 {
                    self.rts = false;
                }
            }
            RxFraming => self.line_rx = on,
            Dtr => self.dtr = on,
            Rts if self.flow != 1 => self.rts = on,
            Rts => {}
            Keepalive => self.keepalive = on,
            Retry => self.retry = on,
            Tls => self.tls = on,
            Auth => self.auth = on,
        }
    }
    pub fn caption(&self, opt: OptionKey) -> String {
        use OptionKey::*;
        let yn = |on| if on { "开" } else { "关" };
        match opt {
            Bits => format!("{} 位", self.bits),
            Parity => ["无校验", "偶校验", "奇校验"][self.parity].into(),
            Stop => format!("停止位 {}", ["1", "2", "1.5"][self.stop]),
            Flow => ["无流控", "RTS/CTS", "XON/XOFF"][self.flow].into(),
            RxFraming => if self.line_rx {
                "接收分帧：按行 · LF"
            } else {
                "接收分帧：原始块"
            }
            .into(),
            Dtr => format!("DTR {}", yn(self.dtr)),
            Rts => format!("RTS {}", yn(self.rts)),
            Keepalive => format!("保活 {}", yn(self.keepalive)),
            Retry => if self.retry {
                "重连需确认"
            } else {
                "手动重连"
            }
            .into(),
            Tls => format!("TLS {}", yn(self.tls)),
            Auth => if self.auth {
                "凭据 ••••"
            } else {
                "匿名"
            }
            .into(),
        }
    }
    pub fn options(&self, k: &str, i: usize) -> &'static [OptionKey] {
        use OptionKey::*;
        match (k, i) {
            ("uart", _) => &[Bits, Parity, Stop, Flow, RxFraming, Dtr, Rts],
            ("ble", 3) => &[Bits, Parity, Stop, Flow, Dtr, Rts],
            ("tcp", 1) => &[Keepalive, RxFraming],
            ("tcp", _) => &[Keepalive, Retry, RxFraming],
            ("mqtt", _) => &[Tls, Auth],
            _ => &[],
        }
    }
    pub fn verify(&self, k: &str, i: usize) -> Result<(), &'static str> {
        if k == "uart" || (k == "ble" && i == 3) {
            if !matches!(self.baud.parse::<u32>(), Ok(1..=4_000_000)) {
                return Err("波特率必须为 1–4000000 的整数");
            }
            if !(5..=8).contains(&self.bits) || (self.stop == 2 && self.bits != 5) {
                return Err("1.5 停止位仅支持 5 数据位");
            }
            return Ok(());
        }
        if matches!(k, "tcp" | "mqtt") {
            if self.host.trim().is_empty()
                || self.host.contains(['@', '/', '\\', '?', '#'])
                || self.host.chars().any(char::is_whitespace)
            {
                return Err("请填写主机名或地址，不含路径或凭据");
            }
            if !matches!(self.port.parse::<u16>(), Ok(1..)) {
                return Err("端口范围为 1–65535");
            }
        }
        if k == "mqtt" {
            if self.client.trim().is_empty() || self.client.contains(['\0', '\r', '\n']) {
                return Err("请填写客户端标识");
            }
            if self.auth && !self.tls {
                return Err("凭据模式要求 TLS；请启用证书校验");
            }
        }
        let max = if k == "mqtt" { 65535 } else { 120 };
        if !matches!(self.seconds.parse::<u16>(),Ok(n) if n>0&&n<=max) {
            return Err(if k == "mqtt" {
                "心跳范围 1–65535 秒"
            } else {
                "超时范围 1–120 秒"
            });
        }
        Ok(())
    }
    pub fn same_endpoint(&self, other: &Self, k: &str, i: usize, j: usize) -> bool {
        match k {
            "mqtt" | "tcp" => {
                self.host.eq_ignore_ascii_case(&other.host)
                    && self.port.parse::<u16>() == other.port.parse::<u16>()
                    && if k == "mqtt" {
                        self.client == other.client
                    } else {
                        (i == 1) == (j == 1)
                    }
            }
            _ => i == j,
        }
    }
}

#[cfg(test)]
mod flow_tests {
    use super::*;
    use janus_core::SerialFlowControl;

    #[test]
    fn historical_flow_indices_are_not_enum_discriminants() {
        for (index, value) in [
            (0, SerialFlowControl::None),
            (1, SerialFlowControl::RtsCts),
            (2, SerialFlowControl::XonXoff),
        ] {
            let mut p = Profile::sample("uart", 0);
            p.rts = true;
            p.select(OptionKey::Flow, index);
            assert_eq!(p.flow_control(), Some(value));
            assert_eq!(Profile::flow_index(value), index);
            assert_eq!(p.rts, value != SerialFlowControl::RtsCts);
        }
        let mut p = Profile::sample("uart", 0);
        p.flow = 3;
        assert_eq!(p.flow_control(), None);
    }
}
