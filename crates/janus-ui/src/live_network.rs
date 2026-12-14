//! Explicit native scan and network actions. No I/O takes place while rendering.
use super::*;
use gpui_kit::component::{
    button::{Button, ButtonVariant, ButtonVariants},
    input::Input,
};
use janus_services::{Control, NetworkTarget, ScanDevice, SendRequest, SessionKey, TransportEvent};
use std::collections::{HashMap, VecDeque};
use ui::{BadgeTone, Tokens, badge, card};

struct Link {
    address: Entity<InputState>,
    payload: Entity<InputState>,
    endpoint: String,
    key: Option<SessionKey>,
    busy: bool,
    error: Option<String>,
    log: VecDeque<String>,
    rx: u64,
    tx: u64,
}

impl Link {
    fn log(&mut self, text: String) {
        if self.log.len() == 200 {
            self.log.pop_back();
        }
        self.log.push_front(text.chars().take(2048).collect());
    }
    fn event(&mut self, event: TransportEvent) {
        match event {
            TransportEvent::Data { packet, .. } => {
                let dir = if packet.direction == Direction::Rx {
                    self.rx += packet.payload.len() as u64;
                    "RX"
                } else {
                    self.tx += packet.payload.len() as u64;
                    "TX"
                };
                let topic = match packet.route {
                    janus_services::Route::Topic(topic) => {
                        if packet.retain {
                            format!(" [{topic} • retained]")
                        } else {
                            format!(" [{topic}]")
                        }
                    }
                    _ => String::new(),
                };
                let bytes = &packet.payload;
                let preview = &bytes[..bytes.len().min(2048)];
                let value = std::str::from_utf8(preview)
                    .map(str::to_string)
                    .unwrap_or_else(|_| format!("{preview:02X?}"));
                self.log(format!("{dir}  {} B{topic}   {value}", bytes.len()));
            }
            TransportEvent::CommandCompleted { request_id, result } => match result {
                Ok(()) => self.log(format!("SUBACK  #{request_id}  QoS 0")),
                Err(e) => self.error = Some(e.to_string()),
            },
            TransportEvent::SendFailed { error, .. } | TransportEvent::Error(error) => {
                self.error = Some(error.to_string())
            }
            TransportEvent::Closed { reason } => {
                self.key = None;
                self.busy = false;
                self.log(format!("CLOSED   {reason}"));
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct Scan {
    busy: bool,
    result: Option<Result<Vec<ScanDevice>, String>>,
}

pub(super) struct Network {
    links: HashMap<Route, Link>,
    scan: Scan,
    ca: Entity<InputState>,
    topic: Entity<InputState>,
    client: String,
}

impl Network {
    pub(super) fn new(window: &mut Window, cx: &mut Context<JanusApp>) -> Self {
        let mut input =
            |value: String| cx.new(|cx| InputState::new(window, cx).default_value(value));
        let client = format!(
            "j{:016x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64
        );
        let mut links = HashMap::new();
        for (route, address) in [
            (Route::Tcp, "127.0.0.1:9000"),
            (Route::Mqtt, "broker.emqx.io:8883"),
        ] {
            links.insert(
                route,
                Link {
                    address: input(address.into()),
                    payload: input(String::new()),
                    endpoint: String::new(),
                    key: None,
                    busy: false,
                    error: None,
                    log: VecDeque::new(),
                    rx: 0,
                    tx: 0,
                },
            );
        }
        let ca = std::env::var("JANUS_EMQX_CA")
            .unwrap_or_else(|_| r"F:\Downloads\broker.emqx.io-ca.crt".into());
        Self {
            links,
            scan: Scan::default(),
            ca: input(ca),
            topic: input(format!("janus/{client}/data")),
            client,
        }
    }

    pub(super) fn observe(&mut self, key: SessionKey, event: TransportEvent) -> bool {
        let Some(link) = self.links.values_mut().find(|l| l.key == Some(key)) else {
            return false;
        };
        link.event(event);
        true
    }

    pub(super) fn status(&self, route: Route) -> String {
        if let Some(link) = self.links.get(&route) {
            return format!(
                "{}    RX {} B    TX {} B",
                route.key().to_uppercase(),
                link.rx,
                link.tx
            );
        }
        "BLE".into()
    }
}

fn column() -> Div {
    div().flex().flex_col().gap_3()
}
fn row() -> Div {
    div().flex().items_center().gap_2()
}
fn field(label: &'static str, input: &Entity<InputState>, t: &Tokens) -> Div {
    row()
        .child(
            div()
                .w(px(98.))
                .text_sm()
                .text_color(rgb(t.ink_muted))
                .child(label),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(Input::new(input).aria_label(label)),
        )
}

impl JanusApp {
    fn start_scan(&mut self, cx: &mut Context<Self>) {
        if self.is_mock() || self.network.scan.busy {
            return;
        }
        let scan = janus_services::scan_ble(Duration::from_secs(10));
        self.network.scan = Scan {
            busy: true,
            result: None,
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = match scan {
                Ok(rx) => rx.recv_async().await.unwrap_or_else(|e| Err(e.to_string())),
                Err(e) => Err(e),
            };
            let _ = this.update(cx, |app, cx| {
                app.network.scan = Scan {
                    busy: false,
                    result: Some(result),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn connect_network(&mut self, route: Route, echo: bool, cx: &mut Context<Self>) {
        if self.is_mock() {
            return;
        }
        let link = self.network.links.get_mut(&route).unwrap();
        if link.busy {
            return;
        }
        link.error = None;
        if let Some(key) = link.key {
            match self.service.request_disconnect(key) {
                Ok(()) => link.busy = true,
                Err(e) => link.error = Some(e.to_string()),
            }
            cx.notify();
            return;
        }
        let address = link.address.read(cx).value().to_string();
        let address = address.trim();
        let target = if route == Route::Mqtt {
            let Some((host, port)) = address
                .rsplit_once(':')
                .and_then(|(host, p)| Some((host, p.parse::<u16>().ok()?)))
            else {
                link.error = Some("Expected host:port".into());
                cx.notify();
                return;
            };
            NetworkTarget::MqttTls {
                host: host.into(),
                port,
                client_id: self.network.client.clone(),
                ca: self.network.ca.read(cx).value().trim().into(),
            }
        } else if echo {
            NetworkTarget::LocalEcho
        } else {
            let Ok(addr) = address.parse() else {
                link.error = Some("Expected 127.0.0.1:port".into());
                cx.notify();
                return;
            };
            NetworkTarget::Tcp(addr)
        };
        link.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ready = cx
                .background_executor()
                .spawn(async move { target.open() })
                .await;
            let _ = this.update(cx, |app, cx| {
                let link = app.network.links.get_mut(&route).unwrap();
                link.busy = false;
                match ready.map_err(|e| e.to_string()).and_then(|prepared| {
                    link.endpoint = prepared.endpoint.clone();
                    app.service
                        .attach_network(prepared)
                        .map_err(|e| e.to_string())
                }) {
                    Ok(key) => {
                        link.key = Some(key);
                        link.rx = 0;
                        link.tx = 0;
                        link.log.clear();
                        link.log(format!("OPEN   {}", link.endpoint));
                    }
                    Err(e) => link.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn network_send(&mut self, route: Route, subscribe: bool, cx: &mut Context<Self>) {
        let link = self.network.links.get_mut(&route).unwrap();
        let Some(key) = link.key else { return };
        if link.busy {
            return;
        }
        let topic = self.network.topic.read(cx).value().to_string();
        let result = if subscribe {
            self.service.execute(key, Control::Subscribe(topic.clone()))
        } else {
            let bytes = link.payload.read(cx).value().as_bytes().to_vec();
            if bytes.is_empty() && route == Route::Tcp {
                return;
            }
            let request = if route == Route::Mqtt {
                SendRequest::topic(topic.clone(), bytes)
            } else {
                SendRequest::bytes(bytes)
            };
            self.service.send_request(key, request)
        };
        link.error = None;
        match result {
            Err(e) => link.error = Some(e.to_string()),
            Ok(id) if subscribe => link.log(format!("SUBSCRIBE  #{id}   {topic}")),
            Ok(_) => {}
        }
        cx.notify();
    }

    /// Hidden hardware smoke exercises the same send and RX handlers as the buttons.
    pub(super) fn check_echo(
        &mut self,
        sent: &mut bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let link = &self.network.links[&Route::Tcp];
        assert!(link.error.is_none(), "{:?}", link.error);
        if link.key.is_none() {
            return false;
        }
        const PROBE: &str = "janus-loopback";
        if !*sent {
            link.payload
                .update(cx, |input, cx| input.set_value(PROBE, window, cx));
            self.network_send(Route::Tcp, false, cx);
            *sent = true;
            return false;
        }
        if link.rx == 0 {
            return false;
        }
        assert_eq!((link.rx, link.tx), (PROBE.len() as u64, PROBE.len() as u64));
        assert!(
            link.log
                .iter()
                .any(|line| line.starts_with("RX") && line.ends_with(PROBE))
        );
        self.connect_network(Route::Tcp, false, cx);
        true
    }

    pub(super) fn render_network(&self, cx: &mut Context<Self>) -> AnyElement {
        let en = self.language == Language::English;
        let w = |zh: &'static str, en_text: &'static str| if en { en_text } else { zh };
        let route = self.route;
        let t = self.ui_tokens();
        let header = row()
            .child(div().text_lg().child(route.title(self.language)))
            .child(div().flex_1());
        if route == Route::Ble {
            let scan = &self.network.scan;
            let header = header.child(
                Button::new("ble-scan")
                    .with_variant(ButtonVariant::Primary)
                    .label(if scan.busy {
                        w("扫描中…", "Scanning…")
                    } else {
                        w("扫描 10 秒", "Scan for 10 s")
                    })
                    .on_click(cx.listener(|app, _, _, cx| app.start_scan(cx))),
            );
            let mut results = column();
            match &scan.result {
                None => {
                    results = results.child(if scan.busy {
                        w(
                            "正在接收附近的 BLE 广播…",
                            "Listening for BLE advertisements…",
                        )
                    } else {
                        w(
                            "点击扫描查看附近设备。扫描不会建立连接。",
                            "Scan for nearby devices without connecting.",
                        )
                    })
                }
                Some(Err(e)) => {
                    results = results.child(div().text_color(rgb(t.danger)).child(e.clone()))
                }
                Some(Ok(devices)) => {
                    results = results.child(format!(
                        "{}  ·  {}",
                        w("发现设备", "Devices found"),
                        devices.len()
                    ));
                    if devices.is_empty() {
                        results = results.child(w(
                            "未收到广播，请检查蓝牙和设备广播状态。",
                            "No advertisements. Check Bluetooth and advertising mode.",
                        ));
                    }
                    for d in devices {
                        results = results.child(
                            row()
                                .border_t_1()
                                .border_color(rgb(t.line))
                                .pt_2()
                                .child(
                                    column()
                                        .flex_1()
                                        .child(d.name.clone().unwrap_or_else(|| {
                                            w("未命名设备", "Unnamed device").into()
                                        }))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(t.ink_muted))
                                                .child(d.id.clone()),
                                        ),
                                )
                                .child(badge(
                                    &t,
                                    BadgeTone::Neutral,
                                    d.rssi.map_or_else(|| "—".into(), |v| format!("{v} dBm")),
                                )),
                        );
                    }
                }
            }
            return column()
                .child(header)
                .child(card(&t, None, results.into_any_element()))
                .into_any_element();
        }
        let mqtt = route == Route::Mqtt;
        let link = &self.network.links[&route];
        let online = link.key.is_some();
        let header = header.child(badge(
            &t,
            if online {
                BadgeTone::Ok
            } else {
                BadgeTone::Neutral
            },
            if link.busy {
                w("处理中", "Working")
            } else if online {
                w("已连接", "Connected")
            } else {
                w("未连接", "Disconnected")
            },
        ));
        let mut form = column();
        if online || link.busy {
            form = form.child(if online {
                link.endpoint.clone()
            } else {
                w("正在连接…", "Connecting…").to_owned()
            });
        } else {
            form = form.child(field(
                if mqtt {
                    "Broker · TLS"
                } else {
                    w("本机地址", "Loopback")
                },
                &link.address,
                &t,
            ));
            if mqtt {
                form = form.child(field(w("CA 证书", "CA file"), &self.network.ca, &t));
            }
        }
        let mut actions = row();
        if !link.busy {
            actions = actions.child(
                Button::new("network-connect")
                    .with_variant(ButtonVariant::Primary)
                    .label(if online {
                        w("断开", "Disconnect")
                    } else {
                        w("连接", "Connect")
                    })
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.connect_network(route, false, cx)),
                    ),
            );
            if !mqtt && !online {
                actions = actions.child(
                    Button::new("network-echo")
                        .label(w("本机回显测试", "Local echo test"))
                        .on_click(
                            cx.listener(move |app, _, _, cx| app.connect_network(route, true, cx)),
                        ),
                );
            }
        }
        form = form.child(actions);
        if mqtt {
            form = form.child(div().text_xs().text_color(rgb(t.ink_muted)).child(w(
                "MQTT 3.1.1 · QoS 0 · 公共服务器请勿发送敏感数据。",
                "MQTT 3.1.1 · QoS 0 · Keep sensitive data off public brokers.",
            )));
        }
        if online && !link.busy {
            if mqtt {
                form = form.child(
                    row()
                        .child(field("Topic", &self.network.topic, &t).flex_1())
                        .child(
                            Button::new("network-subscribe")
                                .label(w("订阅", "Subscribe"))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.network_send(route, true, cx)
                                })),
                        ),
                );
            }
            form =
                form.child(
                    row()
                        .child(field(w("文本", "Text"), &link.payload, &t).flex_1())
                        .child(
                            Button::new("network-send")
                                .with_variant(ButtonVariant::Primary)
                                .label(if mqtt {
                                    w("发布", "Publish")
                                } else {
                                    w("发送", "Send")
                                })
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.network_send(route, false, cx)
                                })),
                        ),
                );
        }
        if let Some(error) = &link.error {
            form = form.child(div().text_color(rgb(t.danger)).child(error.clone()));
        }
        let mut log = column().text_sm();
        for line in &link.log {
            log = log.child(div().child(line.clone()));
        }
        if link.log.is_empty() {
            log = log.child(
                div()
                    .text_color(rgb(t.ink_muted))
                    .child(w("暂无收发记录", "No traffic yet")),
            );
        }
        column()
            .child(header)
            .child(card(&t, None, form.into_any_element()))
            .child(card(
                &t,
                Some(format!("RX {} B     TX {} B", link.rx, link.tx).into()),
                log.into_any_element(),
            ))
            .into_any_element()
    }
}
