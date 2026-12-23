//! Only committed settings of the open session are eligible for display.
use super::Session;

pub(super) fn rx_summary(s: &Session, total: u64, en: bool) -> String {
    if s.kind == "udp" {
        return format!(
            "RX {} {} / {total} B",
            s.rx_messages,
            if en { "packets" } else { "\u{5305}" }
        );
    }
    if s.kind == "mqtt" {
        return message_summary(s.cached_rx(), s.rx_messages, en);
    }
    let cached = s.cached_rx();
    if en {
        format!("RX cached {cached} B · Total {total} B")
    } else {
        format!("RX 缓存 {cached} B · 累计 {total} B")
    }
}

pub(super) fn message_summary(cached: usize, total: u64, en: bool) -> String {
    if en {
        format!("RX cached {cached} · Total {total} messages")
    } else {
        format!("RX 缓存 {cached} 条 · 累计 {total} 条")
    }
}

fn endpoint(host: &str, port: &str) -> String {
    // Even if validation changes, never echo URLs, credentials or query strings.
    let Ok(port) = port.parse::<u16>() else {
        return "—".into();
    };
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        return format!("[{ip}]:{port}");
    }
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
    {
        return format!("…:{port}");
    }
    format!("{host}:{port}")
}

pub(super) fn summary(s: &Session, en: bool) -> String {
    if !s.online {
        return String::new();
    }
    let p = &s.profile;
    let body = match s.kind {
        "ble" if s.hardware => s.route_label(),
        "ble" if s.native_ble() => {
            let write = match s.route {
                1 | 2 if s.command => "Command",
                1 | 2 => "Request",
                3 => {
                    if en {
                        "Read only"
                    } else {
                        "只读"
                    }
                }
                _ => {
                    if en {
                        "Awaiting GATT"
                    } else {
                        "等待 GATT"
                    }
                }
            };
            let rx = if !s.notify {
                if en { "Not subscribed" } else { "未订阅" }
            } else if s.indicate {
                "Indicate"
            } else {
                "Notify"
            };
            format!("MTU {} · {write} · {rx} · {} s", s.mtu(), p.seconds)
        }
        "uart" | "ble" => {
            let flow = match p.flow {
                1 => "RTS/CTS",
                2 => "XON/XOFF",
                _ if en => "No flow control",
                _ => "无流控",
            };
            format!("{} · {} · {flow}", p.baud, p.frame_shorthand())
        }
        "udp" => s
            .network
            .as_ref()
            .and_then(|l| l.udp)
            .map_or_else(String::new, |u| {
                format!(
                    "{} {}{}",
                    if en {
                        "Bound"
                    } else {
                        "\u{5df2}\u{7ed1}\u{5b9a}"
                    },
                    u.bind,
                    u.peer.map(|p| format!(" → {p}")).unwrap_or_default()
                )
            }),
        "tcp" => {
            let role = match (s.listener(), en) {
                (true, true) => "Server",
                (true, false) => "服务端",
                (false, true) => "Client",
                (false, false) => "客户端",
            };
            let rx = if p.line_rx {
                "LF"
            } else if en {
                "Raw"
            } else {
                "原始块"
            };
            format!(
                "{role} {} · {rx} · {} s",
                endpoint(&p.host, &p.port),
                p.seconds
            )
        }
        "mqtt" => {
            let tls = if p.tls {
                "TLS"
            } else if en {
                "No TLS"
            } else {
                "无 TLS"
            };
            let publish = if en { "Pub" } else { "发布" };
            format!(
                "{tls} · {publish} QoS {} · {}",
                s.publish_qos,
                endpoint(&p.host, &p.port)
            )
        }
        _ => return String::new(),
    };
    format!(" · {body}")
}

#[cfg(test)]
mod tests {
    use super::super::DeviceWorkspace;
    use super::*;
    use janus_services::Language;
    #[test]
    fn only_applied_active_online_parameters_are_disclosed() {
        let mut ui = DeviceWorkspace::default();
        let mut a = Session::new(1, "uart", 0);
        a.staged.baud = "4800".into();
        ui.mock.sessions.insert(1, a);
        ui.mock.sessions.insert(2, Session::new(2, "uart", 1));
        ui.select_tab("uart", Some(1));
        let status = |ui: &DeviceWorkspace| ui.status("uart", Language::English);
        assert!(status(&ui).contains("115200 · 8N1"));
        assert!(!status(&ui).contains("4800"));
        ui.select_tab("uart", Some(2));
        assert!(status(&ui).contains("57600 · 8E1"));
        ui.select_tab("uart", Some(1));
        let a = ui.mock.sessions.get_mut(&1).unwrap();
        a.configure(a.staged.clone());
        assert!(status(&ui).contains("4800"));
        ui.mock.sessions.get_mut(&1).unwrap().disconnect();
        assert!(!status(&ui).contains("4800"));
        ui.mock.sessions.get_mut(&1).unwrap().reconnect();
        assert!(status(&ui).contains("4800"));
    }
    #[test]
    fn status_is_transport_specific_and_omits_credentials() {
        let mut m = Session::new(1, "mqtt", 0);
        m.profile.client = "private-client".into();
        m.profile.host = "user:secret@broker.example".into();
        m.applied = "private/topic".into();
        m.publish_qos = 2;
        assert_eq!(summary(&m, true), " · TLS · Pub QoS 2 · …:8883");
        assert_eq!(endpoint("::1", "9000"), "[::1]:9000");
        assert!(summary(&Session::new(2, "tcp", 1), true).contains("Server 127.0.0.1:9000"));
        assert!(summary(&Session::new(3, "ble", 0), true).contains("MTU 185"));
        assert!(summary(&Session::new(4, "ble", 3), false).contains("115200 · 8N1"));
    }
}
