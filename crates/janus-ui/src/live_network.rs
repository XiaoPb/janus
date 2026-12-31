//! Real data adapters for the same discovery cards, session tabs and terminal as R6.
//! Only explicit actions initiate I/O. A submitted request is not a wire event.
use crate::ui::NeutralOutline as _;
#[path = "live_ble_terminal.rs"]
mod ble_terminal;
#[path = "network_history.rs"]
mod history;
#[path = "live_mqtt.rs"]
pub(super) mod mqtt;
#[path = "live_rfc2217.rs"]
mod rfc2217;
#[path = "live_rtt.rs"]
pub(super) mod rtt;
#[path = "live_rtt_defmt.rs"]
mod rtt_defmt;
#[path = "live_tcp_server.rs"]
mod tcp_server;
#[path = "live_udp.rs"]
mod udp;
use super::*;
use crate::{Direction, Route};
use gpui_kit::AnyWindowHandle;
use janus_services::{Control, NetworkTarget, ScanDevice, SendRequest, SessionKey, TransportEvent};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
pub(super) use tcp_server::entry_grid as tcp_entry_grid;

const BLE_SCAN_INPUT_WIDTH: f32 = 92.;
// Limit the discovery list to seven standard control heights; the rest scrolls.
const BLE_GATT_DISCOVERY_MAX_HEIGHT: f32 = crate::ui::design::control::FORM * 7.;
const RTT_BRIDGE_PORT: u16 = 19021;

fn rtt_reset_choices(
    en: bool,
    methods: &[janus_services::RttResetMethod],
) -> Vec<(&'static str, Option<janus_services::RttResetMethod>)> {
    use janus_services::RttResetMethod;
    let mut choices = vec![(if en { "Cancel" } else { "取消" }, None)];
    if methods.contains(&RttResetMethod::System) {
        choices.push((
            if en {
                "System reset request"
            } else {
                "系统复位请求"
            },
            Some(RttResetMethod::System),
        ));
    }
    if methods.contains(&RttResetMethod::HardwarePin) {
        choices.push((
            if en {
                "Probe hardware reset request"
            } else {
                "探针硬件复位请求"
            },
            Some(RttResetMethod::HardwarePin),
        ));
    }
    choices
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn rtt_reset_prompt_choices_are_exact_and_cancel_by_default() {
    use janus_services::RttResetMethod::{HardwarePin, System};
    for en in [true, false] {
        assert_eq!(
            rtt_reset_choices(en, &[])
                .iter()
                .map(|x| x.1)
                .collect::<Vec<_>>(),
            vec![None]
        );
        assert_eq!(
            rtt_reset_choices(en, &[System])
                .iter()
                .map(|x| x.1)
                .collect::<Vec<_>>(),
            vec![None, Some(System)]
        );
        assert_eq!(
            rtt_reset_choices(en, &[HardwarePin])
                .iter()
                .map(|x| x.1)
                .collect::<Vec<_>>(),
            vec![None, Some(HardwarePin)]
        );
        assert_eq!(
            rtt_reset_choices(en, &[HardwarePin, System, HardwarePin])
                .iter()
                .map(|x| x.1)
                .collect::<Vec<_>>(),
            vec![None, Some(System), Some(HardwarePin)]
        );
    }
}

const RTT_RECONNECT_DELAY_PRESETS: [u32; 6] = [500, 1000, 1500, 2000, 3000, 5000];

fn parse_rtt_reconnect_delay(value: &str) -> Option<u32> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse::<u32>().ok().filter(|value| *value <= 60000)
}

type RttResetDecision = (janus_services::RttResetMethod, u32);

fn rtt_reset_dialog(
    w: &mut Window,
    cx: &mut Cx<'_>,
    en: bool,
    detail: String,
    methods: &[janus_services::RttResetMethod],
    initial_delay_ms: u32,
    tokens: Tokens,
) -> (
    futures_channel::oneshot::Receiver<RttResetDecision>,
    Entity<InputState>,
) {
    use gpui_kit::{
        Anchor,
        component::{
            WindowExt as _,
            menu::{DropdownMenu, PopupMenuItem},
        },
    };
    use std::{cell::RefCell, rc::Rc};
    let field = cx.new(|cx| InputState::new(w, cx).default_value(initial_delay_ms.to_string()));
    let dialog_field = field.clone();
    let origin = w.window_handle();
    let choices = rtt_reset_choices(en, methods);
    let (sender, receiver) = futures_channel::oneshot::channel();
    let decision = Rc::new(RefCell::new(Some(sender)));
    w.open_dialog(cx, move |dialog, window, _| {
        let cancel = decision.clone();
        let content_field = dialog_field.clone();
        let content_detail = detail.clone();
        let buttons = choices
            .iter()
            .map(|(label, method)| {
                let method = *method;
                let completion = decision.clone();
                let field = dialog_field.clone();
                let id = match method {
                    None => "rtt-reset-cancel",
                    Some(janus_services::RttResetMethod::System) => "rtt-reset-system",
                    Some(janus_services::RttResetMethod::HardwarePin) => "rtt-reset-hardware",
                };
                let button = crate::ui::regular_button(Button::new(id)).label(*label);
                let button = if method.is_some() {
                    button.danger()
                } else {
                    button.neutral_outline()
                };
                button.on_click(move |_, w, cx| {
                    if w.window_handle() != origin || !w.is_window_active() {
                        return;
                    }
                    if let Some(method) = method {
                        let Some(delay_ms) = parse_rtt_reconnect_delay(&field.read(cx).value())
                        else {
                            crate::operation_notice::show(
                                crate::operation_notice::Notice::new(
                                    crate::operation_notice::NoticeKind::Error,
                                    if en {
                                        "Invalid reconnect delay"
                                    } else {
                                        "重连间隔无效"
                                    },
                                    if en {
                                        "Enter a whole number between 0 and 60000 ms."
                                    } else {
                                        "请输入 0 到 60000 ms 之间的整数。"
                                    },
                                )
                                .language(en),
                                tokens,
                                w,
                                cx,
                            );
                            return;
                        };
                        if let Some(sender) = completion.borrow_mut().take() {
                            let _ = sender.send((method, delay_ms));
                        }
                    } else {
                        completion.borrow_mut().take();
                    }
                    w.close_dialog(cx);
                })
            })
            .collect::<Vec<_>>();
        dialog
            .title(if en {
                "Reset and reconnect?"
            } else {
                "复位并重连？"
            })
            .width(px(620.).min(window.viewport_size().width - px(space::PAGE)))
            .overlay_closable(false)
            .close_button(false)
            .on_cancel(move |_, w, _| {
                if w.window_handle() == origin {
                    cancel.borrow_mut().take();
                }
                true
            })
            .content(move |root, _, _| {
                let delay = content_field.clone();
                let menu_input = delay.clone();
                let label = if en {
                    "Reconnect delay (ms)"
                } else {
                    "重连间隔 (ms)"
                };
                let preset = Button::new("rtt-reset-delay-presets")
                    .ghost()
                    .xsmall()
                    .accessibility_label(label)
                    .child(Icon::new(IconId::Expand).size(px(12.)))
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, cx| {
                        let current = parse_rtt_reconnect_delay(&menu_input.read(cx).value());
                        for value in RTT_RECONNECT_DELAY_PRESETS {
                            let input = menu_input.clone();
                            menu = menu.item(
                                PopupMenuItem::new(value.to_string())
                                    .checked(current == Some(value))
                                    .on_click(move |_, w, cx| {
                                        input.update(cx, |input, cx| {
                                            input.set_value(value.to_string(), w, cx)
                                        });
                                    }),
                            );
                        }
                        menu
                    });
                let field = crate::ui::regular_input(&delay)
                    .aria_label(label)
                    .suffix(preset);
                let content = div()
                    .flex()
                    .flex_col()
                    .gap(px(space::SM))
                    .child(text(content_detail.clone(), tokens.ink))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(space::SM))
                            .child(text(label, tokens.ink_muted))
                            .child(div().w(px(150.)).child(field)),
                    )
                    .child(text(
                        if en {
                            "0–60000 ms. Wait starts after the old probe connection is released."
                        } else {
                            "0–60000 ms。旧探针连接释放后开始等待。"
                        },
                        tokens.ink_muted,
                    ));
                root.child(content)
            })
            .footer(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(space::SM))
                    .children(buttons),
            )
    });
    (receiver, field)
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn rtt_reconnect_delay_input_accepts_only_bounded_ms() {
    for (text, expected) in [
        ("0", Some(0)),
        (" 1500 ", Some(1500)),
        ("60000", Some(60000)),
        ("60001", None),
        ("", None),
        ("-1", None),
        ("1.5", None),
        ("1e3", None),
        ("1000ms", None),
        ("42949672960", None),
    ] {
        assert_eq!(parse_rtt_reconnect_delay(text), expected, "{text}");
    }
}

#[cfg(all(test, feature = "fixture-driver"))]
#[gpui_kit::test]
fn rtt_reset_delay_dialog_requires_valid_actual_kit_confirmation(
    cx: &mut gpui_kit::TestAppContext,
) {
    use gpui_kit::{Render, base::Root, test::TestWindowExt as _};
    use janus_services::{AppService, RttResetMethod, ServiceMode};
    struct Probe;
    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }
    cx.update(|cx| gpui_kit::init(cx));
    let mut app_handle = None;
    let window = cx.open_window(
        gpui_kit::size(px(1000.), px(700.)),
        |w, cx: &mut Context<Root>| {
            let app = cx.new(|cx| {
                JanusApp::new(
                    w,
                    cx,
                    AppService::with_mode(ServiceMode::Mock),
                    crate::pages::settings::Preferences::fixture(),
                )
            });
            app_handle = Some(app);
            let probe = cx.new(|_| Probe);
            Root::new(probe, w, cx)
        },
    );
    let app = app_handle.unwrap();
    cx.update_window(window.into(), |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    let open = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window.into(), |_, w, cx| {
            app.update(cx, |app, cx| {
                rtt_reset_dialog(
                    w,
                    cx,
                    true,
                    "Software-only dialog fixture".into(),
                    &[RttResetMethod::System, RttResetMethod::HardwarePin],
                    1500,
                    app.ui_tokens(),
                )
            })
        })
        .unwrap()
    };
    let (mut decision, field) = open(cx);
    cx.run_until_parked();
    cx.update_window(window.into(), |_, w, cx| {
        assert_eq!(field.read(cx).value().as_str(), "1500");
        field.update(cx, |input, cx| input.set_value("60001", w, cx));
        w.render_frame(cx);
        assert!(w.find("rtt-reset-system").visible());
        assert!(w.find("rtt-reset-hardware").visible());
        w.click("rtt-reset-system", cx);
        assert_eq!(
            decision.try_recv().unwrap(),
            None,
            "invalid delay must not resolve confirmation"
        );
        field.update(cx, |input, cx| input.set_value("2345", w, cx));
        w.render_frame(cx);
        w.click("rtt-reset-hardware", cx);
    })
    .unwrap();
    assert_eq!(
        decision.try_recv().unwrap(),
        Some((RttResetMethod::HardwarePin, 2345))
    );
    cx.run_until_parked();
    let (mut cancelled, _) = open(cx);
    cx.run_until_parked();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.click("rtt-reset-cancel", cx);
    })
    .unwrap();
    assert!(
        cancelled.try_recv().is_err(),
        "cancel does not produce a reset decision"
    );
}

fn rtt_reset_outcome_copy(
    en: bool,
    reconnected: bool,
) -> (
    crate::operation_notice::NoticeKind,
    &'static str,
    &'static str,
) {
    use crate::operation_notice::NoticeKind;
    match (en, reconnected) {
        (true, true) => (
            NoticeKind::Success,
            "RTT reconnected",
            "Reset request acknowledged; RTT reconnected. Firmware restart is not verified.",
        ),
        (false, true) => (
            NoticeKind::Success,
            "RTT 已重连",
            "复位请求已完成，RTT 已重连；未自动验证固件重新启动。",
        ),
        (true, false) => (
            NoticeKind::Warn,
            "RTT reconnection canceled",
            "Reconnection canceled; reset may have been issued. No retry.",
        ),
        (false, false) => (
            NoticeKind::Warn,
            "RTT 重连已取消",
            "重连已取消；复位可能已执行，不会重试。",
        ),
    }
}

fn rtt_reset_outcome_notice(
    ticket: u64,
    origin: AnyWindowHandle,
    en: bool,
    reconnected: bool,
) -> crate::operation_notice::Notice {
    use crate::operation_notice::{Notice, NoticeKey, NoticeScope};
    let (kind, caption, detail) = rtt_reset_outcome_copy(en, reconnected);
    Notice::new(kind, caption, detail)
        .language(en)
        .scope(NoticeScope::Window(origin))
        .key(NoticeKey::Unique(format!("rtt-reset-outcome-{ticket}")))
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn rtt_reset_outcome_notice_never_claims_firmware_boot_or_retry() {
    use crate::operation_notice::NoticeKind;
    for en in [true, false] {
        let (kind, caption, detail) = rtt_reset_outcome_copy(en, true);
        assert_eq!(kind, NoticeKind::Success);
        assert!(caption.contains("RTT") && detail.contains("RTT"));
        assert!(if en {
            detail.contains("request acknowledged") && detail.contains("not verified")
        } else {
            detail.contains("复位请求已完成") && detail.contains("未自动验证")
        });
        let (kind, caption, detail) = rtt_reset_outcome_copy(en, false);
        assert_eq!(kind, NoticeKind::Warn);
        assert!(caption.contains("RTT"));
        assert!(if en {
            detail.contains("may have been issued") && detail.contains("No retry")
        } else {
            detail.contains("可能已执行") && detail.contains("不会重试")
        });
    }
}

fn rtt_bridge_endpoint(port: &str) -> Result<std::net::SocketAddr, UiNotice> {
    let port = port
        .trim()
        .parse::<std::num::NonZeroU16>()
        .map_err(|_| UiNotice::PortRange)?;
    Ok((std::net::Ipv4Addr::LOCALHOST, port.get()).into())
}
// Store the reason, never a label formatted in the locale of the triggering event.
#[derive(Debug, Clone)]
enum UiNotice {
    PortRange,
    HostRequired,
    CaRequired,
    MqttIdentityRequired,
    ClientIdInUse,
    DeviceConnected,
    InvalidConnection,
    RttUsbInvalid,
    RttDefmtElf,
    CloseProfileTab,
    ProfileNameRequired,
    ProfileSaveFailed,
    ProfileSaved,
    RttDriverFailure(String, janus_core::diagnostic::DriverDiagnostic),
    Raw(String),
}
impl UiNotice {
    // Non-UI clients keep the diagnostic contract instead of inheriting the UI locale.
    fn diagnostic(&self) -> &str {
        match self {
            Self::HostRequired => "请输入主机名或 IP 地址 / Enter a host name or IP address",
            Self::CaRequired => "TLS: 请选择 CA 证书 / Select a CA certificate",
            _ => self.localized(true),
        }
    }

    fn localized(&self, en: bool) -> &str {
        let (zh, english) = match self {
            Self::PortRange => ("端口：1–65535", "Port: 1–65535"),
            Self::HostRequired => ("请输入主机名或 IP 地址", "Enter a host name or IP address"),
            Self::CaRequired => ("TLS：请选择 CA 证书", "TLS: Select a CA certificate"),
            Self::MqttIdentityRequired => (
                "MQTT：主机和客户端 ID（1–65535 个 UTF-8 字节）",
                "MQTT: host and Client ID (1–65535 UTF-8 bytes)",
            ),
            Self::ClientIdInUse => ("客户端 ID 已使用", "Client ID already in use"),
            Self::DeviceConnected => ("设备已连接", "Device already connected"),
            Self::RttDefmtElf => (
                "defmt 需选择 Up 通道及匹配的 ELF",
                "defmt requires an Up channel and a matching ELF",
            ),
            Self::RttUsbInvalid => (
                "检查芯片、核、调试速率、控制块和通道",
                "Check chip, core, debug speed, control block and channels",
            ),
            Self::InvalidConnection => ("连接参数无效", "Invalid connection parameters"),
            Self::CloseProfileTab => (
                "请先关闭对应会话标签",
                "Close this profile’s session tab first",
            ),
            Self::ProfileNameRequired => ("请输入连接名称", "Enter a connection name"),
            Self::ProfileSaveFailed => (
                "保存失败，原配置未更改。请检查输入或目录。",
                "Save failed; check values and directory.",
            ),
            Self::ProfileSaved => ("已保存到本机", "Saved locally"),
            Self::Raw(value) | Self::RttDriverFailure(value, _) => return value,
        };
        if en { english } else { zh }
    }
}

impl From<UiNotice> for String {
    fn from(notice: UiNotice) -> Self {
        notice.diagnostic().to_owned()
    }
}

pub(super) fn mqtt_empty_send_confirmation(message: &str) -> bool {
    matches!(
        message,
        mqtt::SESSION_CONFIRM_RETAIN | mqtt::SESSION_CONFIRM_EMPTY
    )
}

fn scan_failure(message: String) -> String {
    use janus_core::diagnostic::{Domain, Incident, Operation, Reason, Severity, report};
    let id = report(Incident::new(
        Domain::Ble,
        Operation::Scan,
        Reason::Failed,
        Severity::Error,
    ));
    format!("{message} [{id}]")
}

fn rtt_driver_hint(status: janus_core::diagnostic::DriverStatus, en: bool) -> Option<&'static str> {
    use janus_core::diagnostic::DriverStatus::*;
    let labels = match status {
        Missing => (
            "所选 J-Link USB 接口缺少驱动。USB 直连请按指南配置 WinUSB；使用 SEGGER 官方驱动则可通过 J-Link Bridge。",
            "No driver is installed for the selected J-Link USB interface. Follow the guide to configure WinUSB for USB Direct, or use the official SEGGER driver with J-Link Bridge.",
        ),
        Incompatible => (
            "所选 J-Link USB 接口不是 WinUSB。连接可尝试兼容的本机 SEGGER 软件；更换驱动可能影响官方工具，不会自动更换驱动。读取通道请直接连接或用 J-Link Bridge。",
            "The selected J-Link USB interface is not using WinUSB. Connect may use compatible installed SEGGER software. Changing drivers may affect SEGGER tools; Janus does not change drivers. Connect or use J-Link Bridge to read channels.",
        ),
        Compatible => (
            "已识别 WinUSB 驱动，但 USB 打开失败。请检查其他调试工具占用、连接或权限。",
            "WinUSB was detected, but USB open failed. Check competing debug tools, connection, or permissions.",
        ),
        Busy => (
            "所选探针已被占用。请确认其他调试会话已结束，或使用 J-Link Bridge。",
            "The selected probe is busy. End the competing debug session or use J-Link Bridge.",
        ),
        Unknown => (
            "无法确认所选 J-Link USB 接口的驱动。请检查设备管理器，或使用 J-Link Bridge。",
            "The selected J-Link USB interface driver could not be identified. Check Device Manager or use J-Link Bridge.",
        ),
        NotApplicable => return None,
    };
    Some(if en { labels.1 } else { labels.0 })
}

static BLE_SCAN_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn scan_rows(devices: &[ScanDevice]) -> Vec<(String, String, String)> {
    devices
        .iter()
        .map(|d| {
            (
                d.name.clone().unwrap_or_default(),
                d.mac.clone().unwrap_or_default(),
                d.rssi.map(|v| format!("{v} dBm")).unwrap_or_default(),
            )
        })
        .collect()
}

use janus_services::mqtt::{Mqtt311Options, MqttVersion};

struct MqttConnect {
    options: Mqtt311Options,
    clean: bool,
    recovery: bool,
    keep_alive: u16,
    mqtt5_session_expiry: u32,
    version: MqttVersion,
    websocket_path: Option<String>,
}
impl MqttConnect {
    fn target(self, base: NetworkTarget) -> Result<NetworkTarget, UiNotice> {
        let options = self.options;
        if let Some(path) = self.websocket_path {
            let (host, port, ca) = match base {
                NetworkTarget::MqttTcp { host, port, .. } => (host, port, None),
                NetworkTarget::MqttTls { host, port, ca, .. } => (host, port, Some(ca)),
                _ => return Err(UiNotice::Raw("unexpected MQTT connection target".into())),
            };
            if !janus_services::MqttProfile::valid_websocket_endpoint(
                &host,
                port,
                &path,
                ca.is_some(),
            ) {
                return Err(UiNotice::InvalidConnection);
            }
            return Ok(NetworkTarget::MqttWebSocketConfigured {
                host,
                port,
                path,
                ca,
                options,
                version: self.version,
            });
        }
        Ok(match (self.version, base) {
            (MqttVersion::V311, NetworkTarget::MqttTcp { host, port, .. }) => {
                NetworkTarget::MqttTcpConfigured {
                    host,
                    port,
                    options,
                }
            }
            (MqttVersion::V311, NetworkTarget::MqttTls { host, port, ca, .. }) => {
                NetworkTarget::MqttTlsConfigured {
                    host,
                    port,
                    ca,
                    options,
                }
            }
            (MqttVersion::V5, NetworkTarget::MqttTcp { host, port, .. }) => {
                NetworkTarget::Mqtt5TcpConfigured {
                    host,
                    port,
                    options,
                }
            }
            (MqttVersion::V5, NetworkTarget::MqttTls { host, port, ca, .. }) => {
                NetworkTarget::Mqtt5TlsConfigured {
                    host,
                    port,
                    ca,
                    options,
                }
            }
            _ => return Err(UiNotice::Raw("unexpected MQTT connection target".into())),
        })
    }
}

impl DeviceWorkspace {
    /// Open Lua-owned MQTT sessions with a distinct, non-resuming client ID.
    pub(crate) fn lua_mqtt_target(
        profile: &janus_services::MqttProfile,
    ) -> Result<NetworkTarget, String> {
        Self::mcp_mqtt_target(profile, None)
    }

    pub(crate) fn mcp_mqtt_target(
        profile: &janus_services::MqttProfile,
        login: Option<(&str, Option<&str>)>,
    ) -> Result<NetworkTarget, String> {
        use std::sync::atomic::AtomicU32;
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u32;
        let id = format!(
            "JL{:04x}{:08x}{:08x}",
            std::process::id() as u16,
            now,
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let mut profile_editor = Profile::sample("mqtt", 0);
        profile_editor.host = profile.host.clone();
        profile_editor.port = profile.port.to_string();
        profile_editor.client = id.clone();
        profile_editor.tls = !profile.plain_tcp;
        let base = target("mqtt", &profile_editor, &profile.ca_path, false)?;
        let mut opts = Mqtt311Options::new(id)
            .and_then(|opts| {
                opts.with_clean_session(true)
                    .with_keep_alive(std::time::Duration::from_secs(u64::from(
                        profile.keep_alive,
                    )))
            })
            .map_err(|_| "invalid MQTT profile")?;
        if let Some((username, password)) = login {
            if profile.plain_tcp {
                return Err("MQTT credentials require TLS".into());
            }
            opts = opts
                .with_credentials(
                    username.to_owned(),
                    password.map(str::to_owned),
                    janus_services::mqtt::CleartextCredentials::Reject,
                )
                .map_err(|_| "Invalid MQTT credentials")?;
        }
        MqttConnect {
            options: opts,
            clean: true,
            recovery: false,
            keep_alive: profile.keep_alive,
            mqtt5_session_expiry: 0,
            version: profile.protocol,
            websocket_path: profile.websocket_path.clone(),
        }
        .target(base)
        .map_err(Into::into)
    }
}

const BLE_RESULT_HEIGHT: f32 = 52.;
#[derive(Debug)]
pub(crate) struct Link {
    key: SessionKey,
    pub(super) rfc2217: bool,
    pub(super) udp: Option<udp::Applied>,
    pub(super) rtt_bridge: bool,
    pub(super) rtt_reset_capable: bool,
    pub(super) rtt_reset_ticket: Option<u64>,
    pub(crate) rtt_read_only: bool,
    pub(super) rtt_channels: Option<janus_services::rtt::Catalog>,
    rtt_selection: Option<rtt::ChannelSelection>,
    pub(super) rtt_defmt: Option<rtt_defmt::Log>,
    pub(super) show_rtt_defmt: bool,
    pub(super) inline_selection: Option<(u64, u64)>,
    pub(super) tcp_tab_endpoint: Option<std::net::SocketAddr>,
    mqtt_clean_session: bool,
    mqtt_version: MqttVersion,
    mqtt_websocket_path: Option<String>,
    mqtt_recovery_enabled: bool,
    mqtt_recovering: bool,
    pub(crate) label: String,
    // Only the original advertised name or explicit user alias. Never the display fallback.
    recording_alias: Option<String>,
    error: Option<String>,
    pending: BTreeMap<u64, String>,
    view: mqtt::View,
    profile_id: Option<String>,
    close_tab: bool,
    ble_peer: Option<ScanDevice>,
    pub(super) gatt: Option<GattDraft>,
    pub(crate) ble_route: Option<String>,
    pub(crate) ble_read_only: bool,
    gatt_session: Option<ble_terminal::GattSession>,
    gh: Option<janus_services::GhStats>,
}

use crate::ui::list_style::Row;
use gpui_kit::component::{
    IndexPath,
    list::{List, ListDelegate, ListEvent, ListState},
};
struct Nearby(Vec<(String, String, String)>);
impl ListDelegate for Nearby {
    type Item = Row;
    fn items_count(&self, _: usize, _: &gpui_kit::App) -> usize {
        self.0.len()
    }

    fn item_accessibility_label(
        &self,
        ix: IndexPath,
        _: &gpui_kit::App,
    ) -> Option<gpui_kit::SharedString> {
        let (name, mac, rssi) = self.0.get(ix.row)?;
        Some(format!("{name} {mac} {rssi}").into())
    }
    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }
    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<Row> {
        let (name, mac, rssi) = self.0.get(ix.row)?;
        Some(
            Row::new(ix.row).h(px(BLE_RESULT_HEIGHT)).child(
                col()
                    .min_w_0()
                    .gap_0()
                    .child(div().text_sm().truncate().child(name.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(space::MD))
                            .text_xs()
                            .child(mac.clone())
                            .child(rssi.clone()),
                    ),
            ),
        )
    }
}
#[cfg(all(test, feature = "fixture-driver"))]
#[gpui_kit::test]
fn nearby_row_feedback_tracks_kit_selection(cx: &mut gpui_kit::TestAppContext) {
    use crate::ui::{design::list, list_style};
    use gpui_kit::{AppContext as _, Focusable as _, Render, test::TestWindowExt as _};
    struct Host(Entity<ListState<Nearby>>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(List::new(&self.0).size_full())
        }
    }
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (host, cx) = cx.add_window_view(|w, cx| {
        let rows = (0..8)
            .map(|i| {
                (
                    format!("Sensor {i}"),
                    format!("0A:01:02:03:04:{i:02X}"),
                    "-54 dBm".to_owned(),
                )
            })
            .collect();
        Host(cx.new(|cx| {
            ListState::new(Nearby(rows), w, cx)
                .searchable(false)
                .selectable(true)
        }))
    });
    for t in [Tokens::LIGHT, Tokens::DARK] {
        for index in 0..crate::theme::material::PICKER.len() {
            let (first, second) = cx.update(|w, cx| {
                list_style::install(cx, t, list_style::Profile::new(index, false, true));
                let state = host.read(cx).0.clone();
                state.update(cx, |list, cx| {
                    list.set_selected_index(None, w, cx);
                    cx.notify();
                });
                state.read(cx).focus_handle(cx).focus(w, cx);
                w.render_frame(cx);
                let a = w.find(0usize).bounds();
                let b = w.find(1usize).bounds();
                assert_eq!(a.size.height, px(BLE_RESULT_HEIGHT));
                (a.center(), b.center())
            });
            cx.simulate_mouse_move(first, None, Default::default());
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert_eq!(host.read(cx).0.read(cx).selected_index(), None);
                assert!(
                    w.painted_quads().iter().any(|q| {
                        q.bounds.size.height.0 == BLE_RESULT_HEIGHT * w.scale_factor()
                            && q.bounds.center().y.0 == f32::from(first.y) * w.scale_factor()
                            && q.corner_radii.top_left.0 > 0.
                    }),
                    "rounded hover is missing for material {index}"
                );
            });
            cx.simulate_click(first, Default::default());
            cx.simulate_mouse_move(second, None, Default::default());
            let verify = |expected: usize, w: &mut Window, cx: &mut gpui_kit::App| {
                w.render_frame(cx);
                assert_eq!(
                    host.read(cx).0.read(cx).selected_index().unwrap().row,
                    expected
                );
                let mark: gpui_kit::Background = rgb(t.accent).into();
                let mut markers = w
                    .painted_quads()
                    .into_iter()
                    .filter(|q| {
                        q.background == mark
                            && q.bounds.size.width.0 == list::MARK_WIDTH * w.scale_factor()
                    })
                    .collect::<Vec<_>>();
                // GPUI can split one rounded quad into masked strips with the same bounds.
                markers.sort_by_key(|q| q.bounds.top().0.to_bits());
                markers.dedup_by_key(|q| q.bounds);
                assert_eq!(markers.len(), 1);
                assert_eq!(
                    markers[0].bounds.center().y.0,
                    f32::from(w.find(expected).bounds().center().y) * w.scale_factor()
                );
            };
            cx.update(|w, cx| verify(0, w, cx));
            cx.simulate_keystrokes("down");
            cx.update(|w, cx| verify(1, w, cx));
        }
    }
}

#[derive(Default)]
struct Scan {
    id: u64,
    seconds: u16,
    cancel: Option<janus_services::BleScanCancel>,
    list: Option<Entity<ListState<Nearby>>>,
    en: bool,
    busy: bool,
    result: Option<Result<Vec<ScanDevice>, String>>,
    selected: Option<usize>,
}
#[derive(Debug, Clone)]
pub(super) struct GattDraft {
    notify: Entity<InputState>,
    write: Entity<InputState>,
    standard: bool,
    monitor: Vec<janus_services::ble::MonitorChannel>,
    monitor_discovered: bool,
    monitor_notify: Vec<janus_services::ble::Path>,
    monitor_read: Vec<janus_services::ble::Path>,
}
impl GattDraft {
    fn new(w: &mut Window, cx: &mut Cx<'_>) -> Self {
        let mut field = || cx.new(|cx| InputState::new(w, cx));
        Self {
            notify: field(),
            write: field(),
            standard: false,
            monitor: Vec::new(),
            monitor_discovered: false,
            monitor_notify: Vec::new(),
            monitor_read: Vec::new(),
        }
    }
    fn monitor_ready(&self) -> bool {
        self.monitor_discovered
            && (!self.monitor_notify.is_empty() || !self.monitor_read.is_empty())
    }
    fn monitor_controls(
        &self,
        peer: &ScanDevice,
        en: bool,
        busy: bool,
        t: &Tokens,
        cx: &mut Cx<'_>,
    ) -> Div {
        use gpui_kit::component::checkbox::Checkbox;
        let label = |cn: &'static str, eng: &'static str| if en { eng } else { cn };
        let peer_mode = peer.clone();
        let mut out = col().gap(px(space::SM)).w_full().min_w_0().child(
            crate::pages::choice::select_at_height(
                control::FORM,
                "ble-connect-mode",
                label("连接模式", "Connection mode"),
                label("连接模式", "Connection mode"),
                Some(self.standard),
                vec![
                    (
                        false,
                        label("原始 Notify / Write", "Raw Notify / Write").to_owned(),
                    ),
                    (
                        true,
                        label("标准 GATT（只读）", "Standard GATT (read-only)").to_owned(),
                    ),
                ],
                move |app, standard, _, cx| {
                    if let Some(net) = app
                        .devices_ui
                        .network
                        .as_mut()
                        .filter(|net| !net.scan.busy && !net.busy.contains(&Route::Ble))
                        && let Some(draft) = net.draft_mut(&peer_mode)
                    {
                        draft.standard = standard;
                        cx.notify();
                    }
                },
                cx,
            )
            .w_full(),
        );
        if !self.standard {
            return out;
        }
        let peer_discover = peer.clone();
        out = out.child(
            crate::ui::regular_button(Button::new("ble-gatt-discover"))
                .label(label(
                    "发现标准 GATT 通道",
                    "Discover standard GATT channels",
                ))
                .disabled(busy)
                .on_click(crate::JanusApp::window_listener(
                    cx,
                    move |app, _, _, cx| app.discover_ble_standard(peer_discover.clone(), cx),
                )),
        );
        if !self.monitor_discovered {
            return out;
        }
        if self.monitor.is_empty() {
            return out.child(text(
                label(
                    "未发现支持的标准特征",
                    "No supported standard characteristics discovered",
                ),
                t.ink_muted,
            ));
        }
        let mut rows = col().gap(px(space::SM)).min_w_0();
        for (i, c) in self.monitor.iter().enumerate() {
            let Some(info) = janus_services::ble_gatt::characteristic_info(
                c.path.service,
                c.path.characteristic,
            ) else {
                continue;
            };
            let description = format!(
                "{} / {} · {:032x} / {:032x}",
                info.service_name, info.characteristic_name, c.path.service, c.path.characteristic
            );
            let mut row = col()
                .id(("ble-gatt-path", i))
                .aria_label(description.clone())
                .tooltip(move |w, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(description.clone()).build(w, cx)
                })
                .gap(px(space::XS))
                .min_w_0()
                .child(
                    text(
                        format!("{} · {}", info.service_name, info.characteristic_name),
                        t.ink,
                    )
                    .truncate(),
                )
                .child(
                    text(
                        format!("{:04X} / {:04X}", info.service, info.characteristic),
                        t.ink_muted,
                    )
                    .truncate(),
                );
            let mut flags = line().flex_wrap();
            for (supported, notify, checked, name) in [
                (
                    c.notify,
                    true,
                    self.monitor_notify.contains(&c.path),
                    label("通知/指示", "Notify/Indicate"),
                ),
                (
                    c.read,
                    false,
                    self.monitor_read.contains(&c.path),
                    label("读取", "Read"),
                ),
            ] {
                if !supported {
                    continue;
                }
                let peer = peer.clone();
                let path = c.path;
                flags = flags.child(
                    Checkbox::new(format!("ble-gatt-choice-{i}-{notify}"))
                        .label(name)
                        .checked(checked)
                        .disabled(busy)
                        .on_change(crate::JanusApp::window_listener(
                            cx,
                            move |app, _, _, cx| {
                                if let Some(net) =
                                    app.devices_ui.network.as_mut().filter(|net| {
                                        !net.scan.busy && !net.busy.contains(&Route::Ble)
                                    })
                                    && let Some(draft) = net.draft_mut(&peer)
                                    && draft.standard
                                    && draft.monitor.iter().any(|c| {
                                        c.path == path && if notify { c.notify } else { c.read }
                                    })
                                {
                                    let paths = if notify {
                                        &mut draft.monitor_notify
                                    } else {
                                        &mut draft.monitor_read
                                    };
                                    if paths.contains(&path) {
                                        paths.retain(|p| *p != path);
                                    } else {
                                        paths.push(path);
                                    }
                                    cx.notify();
                                }
                            },
                        )),
                );
            }
            row = row.child(flags);
            rows = rows.child(row);
        }
        out.child(
            div()
                .id("ble-gatt-discovered")
                .max_h(px(BLE_GATT_DISCOVERY_MAX_HEIGHT))
                .overflow_y_scroll()
                .child(rows),
        )
    }
    pub(super) fn fields(&self, en: bool, busy: bool, t: &Tokens, compact: bool) -> Div {
        let mut fields = if compact {
            div().flex().gap(px(space::MD))
        } else {
            col().gap(px(space::SM))
        };
        for (label, field) in [
            (
                if en {
                    "Notify UUID · RX"
                } else {
                    "接收 UUID · Notify"
                },
                &self.notify,
            ),
            (
                if en {
                    "Write UUID · TX"
                } else {
                    "发送 UUID · Write"
                },
                &self.write,
            ),
        ] {
            let mut item = col().min_w_0().gap(px(space::XS));
            if compact {
                item = item.flex_1();
            }
            fields = fields.child(
                item.child(text(label, t.ink_muted)).child(
                    profile_form::parameter_input(field)
                        .aria_label(label)
                        .disabled(busy),
                ),
            );
        }
        fields.w_full()
    }
}
#[derive(Default)]
pub(super) struct Network {
    // Scope drafts by native peer, not mutable scan index or advertised name.
    gatt_drafts: Vec<(ScanDevice, GattDraft)>,
    lua_ble_reservations: Vec<(ScanDevice, std::sync::Weak<()>)>,
    busy: HashSet<Route>,
    errors: HashMap<Route, UiNotice>,
    pending_errors: std::collections::VecDeque<UiNotice>,
    grouped_errors: usize,
    book: Option<mqtt::Book>,
    ca_pick: Option<String>,
    scan: Scan,
    scan_seconds: Option<u16>,
    default_scan_seconds: u16,
    history: Option<history::History>,
    history_error: bool,
    history_error_reported: bool,
    history_writer: Option<history::Writer>,
    tcp_server: tcp_server::ServerUi,
    rtt_port: Option<Entity<InputState>>,
    pub(super) rtt_usb: Option<rtt::Draft>,
    rfc_client: Option<rfc2217::Draft>,
    udp: Option<udp::Draft>,
    rfc_server: rfc2217::ServerUi,
}
impl Network {
    fn record_error(&mut self, route: Route, notice: UiNotice) {
        self.errors.insert(route, notice.clone());
        if self.pending_errors.len() < 32 {
            self.pending_errors.push_back(notice);
        } else {
            self.grouped_errors = self.grouped_errors.saturating_add(1);
        }
    }
    #[cfg(windows)]
    pub(super) fn busy_for_restart(&self) -> bool {
        self.scan.busy
            || !self.busy.is_empty()
            || self.ca_pick.is_some()
            || self
                .lua_ble_reservations
                .iter()
                .any(|(_, lease)| lease.strong_count() != 0)
    }
}
#[path = "tcp_address.rs"]
mod tcp_address;

fn remember_history(net: &mut Network, record: history::Completed, cx: &mut Cx<'_>) {
    if net.history_writer.is_none() {
        let Some(root) = crate::platform_paths::config_dir() else {
            net.history_error = true;
            return;
        };
        let Ok((writer, mut results)) = history::Writer::new(root) else {
            net.history_error = true;
            return;
        };
        net.history_writer = Some(writer);
        cx.spawn(async move |this, cx| {
            while let Some(result) = results.recv().await {
                if this
                    .update(cx, |app, cx| {
                        let Some(net) = &mut app.devices_ui.network else {
                            return;
                        };
                        net.history_error = result.is_err();
                        if let Ok(history) = result {
                            net.history = Some(history);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
    if !net
        .history_writer
        .as_ref()
        .is_some_and(|writer| writer.submit(record))
    {
        net.history_error = true;
    }
}

fn set_tcp_history(e: &Editor, from: &history::Client, w: &mut Window, cx: &mut Cx<'_>) {
    for (index, value) in [(0, from.host.clone()), (1, from.port.to_string())] {
        e.values[index]
            .1
            .update(cx, |input, cx| input.set_value(value, w, cx));
    }
}

fn pick_tcp_history(app: &mut JanusApp, record: history::Client, w: &mut Window, cx: &mut Cx<'_>) {
    let ui = &mut app.devices_ui;
    if app.route == Route::Tcp
        && ui.active_tab("tcp").is_none()
        && ui.network.as_ref().is_some_and(|net| {
            !net.busy.contains(&Route::Tcp)
                && net
                    .history
                    .as_ref()
                    .is_some_and(|h| h.clients.contains(&record))
        })
        && let Some(editor) = ui.editors.get(&("tcp", 0))
    {
        set_tcp_history(editor, &record, w, cx);
        cx.notify();
    }
}

fn defaults(k: &str) -> Profile {
    defaults_with_route(k, tcp_address::local_host)
}

fn defaults_with_route(k: &str, route: impl FnOnce() -> Option<std::net::IpAddr>) -> Profile {
    let mut p = Profile::sample(k, 0);
    p.line_rx = false;
    p.auth = false;
    p.tls = k == "mqtt";
    p.host = match k {
        "mqtt" => "broker.emqx.io".into(),
        "tcp" => route().map(|ip| ip.to_string()).unwrap_or_default(),
        _ => String::new(),
    };
    p.client = format!(
        "j{:016x}",
        janus_core::time::wall_now().as_nanosecond().max(0) as u64
    );
    p.seconds = if k == "mqtt" { "10" } else { "2" }.into();
    p
}
fn editor(k: &'static str, w: &mut Window, cx: &mut Cx<'_>) -> Editor {
    // Constructed once per landing draft, or on explicit reset; never on tab changes.
    let mut e = Editor::new(k, 0, defaults(k), w, cx);
    e.values.pop(); // Hardware timeouts are fixed by the service.
    if k == "mqtt" {
        let path = String::new();
        e.values.push((
            "CA",
            cx.new(|cx| InputState::new(w, cx).default_value(path)),
        ));
    }
    e
}
fn target(k: &str, p: &Profile, ca: &str, echo: bool) -> Result<NetworkTarget, UiNotice> {
    if echo && k == "tcp" {
        return Ok(NetworkTarget::LocalEcho);
    }
    let port = p
        .port
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
        .ok_or(UiNotice::PortRange)?;
    let host = p.host.trim();
    match k {
        "tcp" => {
            if host.is_empty() {
                return Err(UiNotice::HostRequired);
            }
            Ok(NetworkTarget::TcpHost {
                host: host.into(),
                port,
            })
        }
        "mqtt"
            if !host.is_empty()
                && !host.contains(['@', '/', '?', '#'])
                && !p.client.trim().is_empty()
                && p.client.len() <= u16::MAX as usize
                && !p.client.chars().any(char::is_control) =>
        {
            if !p.tls {
                return Ok(NetworkTarget::MqttTcp {
                    host: host.into(),
                    port,
                    client_id: p.client.clone(),
                });
            }
            if ca.trim().is_empty() {
                return Err(UiNotice::CaRequired);
            }
            Ok(NetworkTarget::MqttTls {
                host: host.into(),
                port,
                client_id: p.client.clone(),
                ca: ca.trim().into(),
            })
        }
        _ => Err(UiNotice::MqttIdentityRequired),
    }
}
fn same_mqtt_identity(a: &Profile, b: &Profile) -> bool {
    fn host_key(host: &str) -> String {
        let host = host.trim();
        let bare = host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host);
        bare.parse::<std::net::IpAddr>().map_or_else(
            |_| host.trim_end_matches('.').to_ascii_lowercase(),
            |ip| ip.to_string(),
        )
    }
    a.tls == b.tls
        && a.client == b.client
        && host_key(&a.host) == host_key(&b.host)
        && matches!((a.port.trim().parse::<u16>(),b.port.trim().parse::<u16>()),(Ok(x),Ok(y)) if x==y)
}
fn exact(topic: &str) -> bool {
    !topic.is_empty() && topic.len() <= u16::MAX as usize && !topic.contains(['+', '#', '\0'])
}

fn gatt_label(id: u128) -> String {
    if id & ((1_u128 << 96) - 1) == 0x1000_8000_0080_5f9b_34fb {
        let assigned = id >> 96;
        if assigned <= u128::from(u16::MAX) {
            format!("{assigned:04X}")
        } else {
            format!("{assigned:08X}")
        }
    } else {
        format!("{id:032X}")
    }
}

fn ble_footer(s: &Session, en: bool) -> String {
    let Some(link) = s.network.as_ref().filter(|l| {
        s.kind == "ble" && s.online && l.key.session_id == s.id && l.key.epoch == s.epoch
    }) else {
        return String::new();
    };
    let mut out = String::new();
    if let Some(gatt) = &link.gatt_session
        && gatt.unavailable > 0
    {
        out.push_str(&if en {
            format!(" · Failed subscriptions: {}", gatt.unavailable)
        } else {
            format!(" · 订阅失败 {}", gatt.unavailable)
        });
    }
    if let Some(gh) = &link.gh {
        if gh.crc != 0 {
            out.push_str(&if en {
                format!(" · CRC errors {}", gh.crc)
            } else {
                format!(" · CRC 错误 {}", gh.crc)
            });
        }
        out.push_str(&if en {
            format!(
                " · Notifications {} · Frames {}",
                gh.notifications, gh.frames
            )
        } else {
            format!(" · 通知 {} · 帧 {}", gh.notifications, gh.frames)
        });
    }
    out
}

impl Link {
    pub(crate) fn udp_peer(&self) -> Option<std::net::SocketAddr> {
        self.udp.and_then(|applied| applied.peer)
    }

    pub(super) fn session_key(&self) -> SessionKey {
        self.key
    }

    pub(crate) fn advertised_ble_identity(&self) -> (Option<&str>, Option<&str>) {
        self.ble_peer
            .as_ref()
            .map_or((None, None), |p| (p.name.as_deref(), p.mac.as_deref()))
    }

    pub(super) fn new(key: SessionKey, label: String) -> Self {
        Self {
            key,
            rfc2217: false,
            udp: None,
            rtt_bridge: false,
            rtt_reset_capable: false,
            rtt_reset_ticket: None,
            rtt_read_only: false,
            rtt_channels: None,
            rtt_selection: None,
            rtt_defmt: None,
            show_rtt_defmt: false,
            inline_selection: None,
            tcp_tab_endpoint: None,
            mqtt_clean_session: true,
            mqtt_version: MqttVersion::V311,
            mqtt_websocket_path: None,
            mqtt_recovery_enabled: false,
            mqtt_recovering: false,
            label,
            recording_alias: None,
            error: None,
            pending: Default::default(),
            view: Default::default(),
            profile_id: None,
            close_tab: false,
            ble_peer: None,
            gatt: None,
            ble_route: None,
            ble_read_only: false,
            gatt_session: None,
            gh: None,
        }
    }
    fn mqtt_high_qos(&self) -> bool {
        self.mqtt_version == MqttVersion::V5
            || self.mqtt_clean_session
            || self.mqtt_recovery_enabled
    }

    fn mqtt_actions_allowed(&self, ready: bool) -> bool {
        !self.mqtt_recovering && (!self.mqtt_recovery_enabled || ready)
    }

    fn update_mqtt_recovery(&mut self, live: bool, ready: bool) -> bool {
        let next = self.mqtt_recovery_enabled && live && !ready;
        std::mem::replace(&mut self.mqtt_recovering, next) != next
    }

    pub(super) fn repeat_destination(
        &self,
        kind: &str,
        topic: &str,
    ) -> Option<(SessionKey, janus_services::Route, bool, bool)> {
        let route = match kind {
            "ble" => {
                if self.ble_read_only {
                    return None;
                }
                let gatt = self.gatt_session.as_ref()?;
                gatt.tx.filter(|p| gatt.writable(*p))?.into()
            }
            "tcp" | "rtt" => janus_services::Route::Default,
            "mqtt" if !self.mqtt_recovering && exact(topic) && !topic.trim().is_empty() => {
                janus_services::Route::Topic(topic.to_owned())
            }
            _ => return None,
        };
        Some((
            self.key,
            route,
            kind == "mqtt" && self.view.retain,
            kind == "mqtt" && self.view.json,
        ))
    }
    pub(super) fn sidebar_address(&self) -> Option<&str> {
        self.ble_peer.as_ref()?.mac.as_deref()
    }
    pub(crate) fn json_payload(&self) -> bool {
        self.view.json
    }
    /// Empty/all or multiple RX filters cannot define an exact MCP scope.
    pub(super) fn mcp_ble_selected_paths(
        &self,
    ) -> Option<(janus_services::ble::Path, janus_services::ble::Path)> {
        let gatt = self.gatt_session.as_ref()?;
        let [rx] = gatt.filter.as_slice() else {
            return None;
        };
        Some((*rx, gatt.tx?))
    }
    pub(super) fn gatt_filter(&self) -> &[janus_services::ble::Path] {
        self.gatt_session
            .as_ref()
            .map_or(&[], |gatt| gatt.filter.as_slice())
    }
    pub(super) fn rx_control(&self, en: bool, t: &Tokens, cx: &mut Cx<'_>) -> Option<Div> {
        self.gatt_session
            .as_ref()
            .map(|g| g.rx_control(self.key, en, t, cx))
    }
    pub(super) fn tx_control(
        &self,
        online: bool,
        height: f32,
        en: bool,
        cx: &mut Cx<'_>,
    ) -> Option<AnyElement> {
        self.gatt_session
            .as_ref()
            .filter(|_| online)
            .and_then(|g| g.tx_control(self.key, height, en, cx))
    }
    pub(super) fn controls(&self, page: Div, _t: &Tokens) -> Div {
        page
    }
}

fn ble_has_discovery_proof(ui_scan_contains_peer: bool, mcp_scan_validated: bool) -> bool {
    ui_scan_contains_peer || mcp_scan_validated
}

#[test]
fn active_mcp_ble_scan_does_not_require_the_ble_page_scan_cache() {
    assert!(ble_has_discovery_proof(false, true));
    assert!(ble_has_discovery_proof(true, false));
    assert!(!ble_has_discovery_proof(false, false));
}

impl DeviceWorkspace {
    /// Cached history only: rendering a Lua grant never reads disk or dials a host.
    pub(crate) fn lua_tcp_profiles(&self) -> impl Iterator<Item = (&str, u16)> {
        self.network
            .as_ref()
            .and_then(|net| net.history.as_ref())
            .into_iter()
            .flat_map(|history| history.clients.iter())
            .map(|client| (client.host.as_str(), client.port))
    }

    pub(crate) fn lua_tcp_listeners(&self) -> impl Iterator<Item = std::net::SocketAddr> + '_ {
        self.network
            .as_ref()
            .and_then(|net| net.history.as_ref())
            .into_iter()
            .flat_map(|history| history.listeners.iter().copied())
    }

    pub(crate) fn mcp_tls_login(
        &self,
        cx: &Cx<'_>,
    ) -> Option<(janus_services::MqttProfile, String, Option<String>)> {
        let network = self.network.as_ref()?;
        network
            .book
            .as_ref()?
            .mcp_tls_login(self.editors.get(&("mqtt", 0))?, cx)
    }

    pub(crate) fn lua_mqtt_profiles(&self) -> &[janus_services::MqttProfile] {
        self.network
            .as_ref()
            .and_then(|net| net.book.as_ref())
            .map(mqtt::Book::lua_profiles)
            .unwrap_or_default()
    }

    /// Use only the user's current discovery cache and current GATT choices.
    pub(crate) fn lua_ble_profiles(&self, cx: &gpui_kit::App) -> Vec<(ScanDevice, String, String)> {
        if !cfg!(windows) {
            return vec![];
        }
        let Some(net) = self.network.as_ref() else {
            return vec![];
        };
        let Some(Ok(devices)) = net.scan.result.as_ref() else {
            return vec![];
        };
        devices
            .iter()
            .filter(|dev| {
                !net.draft(dev).is_some_and(|draft| draft.standard)
                    && !self.mock.sessions.values().any(|s| {
                        s.online
                            && s.network
                                .as_ref()
                                .and_then(|link| link.ble_peer.as_ref())
                                .is_some_and(|peer| peer.same_device(dev))
                    })
            })
            .map(|dev| {
                let (rx, tx) = net
                    .draft(dev)
                    .map(|d| {
                        (
                            d.notify.read(cx).value().to_string(),
                            d.write.read(cx).value().to_string(),
                        )
                    })
                    .unwrap_or_default();
                (dev.clone(), rx, tx)
            })
            .collect()
    }

    pub(crate) fn reserve_lua_ble(&mut self, peer: &ScanDevice) -> Result<Arc<()>, &'static str> {
        self.reserve_ble(peer, false)
    }

    /// Only for peers checked against a current, caller-owned MCP scan.
    /// A validated discovery source does not waive local or native occupancy.
    pub(crate) fn reserve_mcp_ble(&mut self, peer: &ScanDevice) -> Result<Arc<()>, &'static str> {
        self.reserve_ble(peer, true)
    }

    fn reserve_ble(
        &mut self,
        peer: &ScanDevice,
        mcp_scan_validated: bool,
    ) -> Result<Arc<()>, &'static str> {
        let Some(net) = self.network.as_mut() else {
            return Err("not_found");
        };
        if net.scan.busy
            || net.busy.contains(&Route::Ble)
            || !ble_has_discovery_proof(
                net.scan
                    .result
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .is_some_and(|devices| devices.iter().any(|d| d.same_device(peer))),
                mcp_scan_validated,
            )
            || self.mock.sessions.values().any(|s| {
                s.online
                    && s.network
                        .as_ref()
                        .and_then(|link| link.ble_peer.as_ref())
                        .is_some_and(|p| p.same_device(peer))
            })
        {
            return Err("busy");
        }
        net.lua_ble_reservations
            .retain(|(_, hold)| hold.strong_count() != 0);
        if net
            .lua_ble_reservations
            .iter()
            .any(|(dev, _)| dev.same_device(peer))
        {
            return Err("busy");
        }
        let hold = Arc::new(());
        net.lua_ble_reservations
            .push((peer.clone(), Arc::downgrade(&hold)));
        Ok(hold)
    }

    pub(crate) fn rtt_automation_write_allowed(&self, key: SessionKey) -> bool {
        self.mock.sessions.get(&key.session_id).is_some_and(|s| {
            s.kind == "rtt"
                && s.hardware
                && s.online
                && s.epoch == key.epoch
                && s.network
                    .as_ref()
                    .is_some_and(|link| link.key == key && !link.rtt_read_only)
        })
    }

    pub(crate) fn automation_routes(
        &self,
        key: SessionKey,
        cx: &gpui_kit::App,
    ) -> Option<(SendRequest, Vec<janus_services::Route>)> {
        use janus_services::Route as R;
        let s = self
            .mock
            .sessions
            .get(&key.session_id)
            .filter(|s| s.hardware && s.online && s.epoch == key.epoch)?;
        let mut req = SendRequest::bytes(Vec::new());
        if s.kind == "uart" {
            return Some((req, vec![R::Default]));
        }
        let link = s.network.as_ref().filter(|l| l.key == key)?;
        let topic = self.fields.get(&s.id)?.config.read(cx).value();
        let (_, route, _, _) = link.repeat_destination(s.kind, &topic)?;
        req.route = route;
        let rx = match s.kind {
            "mqtt" => link
                .view
                .snapshot
                .subscriptions
                .iter()
                .cloned()
                .map(R::Topic)
                .collect(),
            "ble" => link.gatt_session.as_ref()?.automation_sources(),
            _ => vec![R::Default],
        };
        Some((req, rx))
    }
    /// Empty asks L2 to generate DeviceNN. Use the exact session, never tab captions.
    pub(crate) fn recording_name(&self, key: SessionKey) -> &str {
        self.mock
            .sessions
            .get(&key.session_id)
            .filter(|s| s.hardware && s.online && matches!(s.kind, "ble" | "mqtt"))
            .and_then(|s| s.network.as_ref())
            .filter(|l| l.key == key)
            .and_then(|l| l.recording_alias.as_deref())
            .and_then(recording_name)
            .unwrap_or_default()
    }
    pub(crate) fn transport_failure_notice(
        &self,
        key: SessionKey,
        event: &TransportEvent,
    ) -> Option<(crate::operation_notice::NoticeScope, String)> {
        let session = self.mock.sessions.get(&key.session_id)?;
        let link = session
            .network
            .as_ref()
            .filter(|l| session.online && l.key == key)?;
        let route = Route::ALL
            .into_iter()
            .find(|route| route.key() == session.workspace_kind())?;
        let detail = match event {
            TransportEvent::CommandCompleted {
                request_id,
                result: Err(error),
            } if link.pending.contains_key(request_id) => error.display_with_diagnostic(),
            TransportEvent::Error(error) | TransportEvent::SendFailed { error, .. } => {
                error.display_with_diagnostic()
            }
            TransportEvent::Closed { reason }
                if reason != "closed"
                    && link.error.as_deref() != Some(reason.as_str())
                    && !link.close_tab =>
            {
                reason.clone()
            }
            _ => return None,
        };
        Some((
            crate::operation_notice::NoticeScope::Tab(route, key.session_id),
            detail,
        ))
    }

    pub(crate) fn observe_network(&mut self, key: SessionKey, event: TransportEvent) -> bool {
        let Some(s) = self
            .mock
            .sessions
            .get_mut(&key.session_id)
            .filter(|s| s.online && s.network.as_ref().is_some_and(|l| l.key == key))
        else {
            return false;
        };
        let link = s.network.as_mut().unwrap();
        match event {
            TransportEvent::Data { packet, .. } => {
                if let janus_services::Route::RttUp(n) = packet.route {
                    let time = crate::pages::connect::wire_time(packet.timestamp);
                    s.ingest_rtt_monitor(packet.payload.to_vec(), time, format!("Up {n}"));
                    return true;
                }
                if packet.direction == Direction::Rx
                    && let Some(log) = &mut link.rtt_defmt
                {
                    log.feed(&packet.payload);
                }
                let path = janus_services::ble::Path::from_route(&packet.route);
                if packet.direction == Direction::Rx
                    && link
                        .gatt_session
                        .as_ref()
                        .is_none_or(|gatt| gatt.rx == path)
                    && let Some(stats) = &mut link.gh
                {
                    stats.observe(&packet.payload);
                }
                let ms = crate::pages::connect::wire_time(packet.timestamp);
                let route = match packet.route {
                    janus_services::Route::Topic(v) => format!(
                        "{v}{}{}",
                        packet
                            .mqtt_qos
                            .map(|q| format!(" · QoS {}", mqtt::qos_number(q)))
                            .unwrap_or_default(),
                        if packet.retain { " · retain" } else { "" }
                    ),
                    janus_services::Route::Gatt {
                        service,
                        characteristic,
                    } => {
                        let label = link.gatt_session.as_ref().map_or_else(
                            || gatt_label(characteristic),
                            |gatt| {
                                gatt.label(janus_services::ble::Path {
                                    service,
                                    characteristic,
                                })
                            },
                        );
                        if packet.direction == Direction::Rx {
                            format!("Notify {label}")
                        } else {
                            format!("Write {label}")
                        }
                    }
                    janus_services::Route::UdpPeer(addr) => addr.to_string(),
                    _ => "stream".into(),
                };
                s.ingest_routed(
                    s.epoch,
                    packet.direction == Direction::Tx,
                    packet.payload.to_vec(),
                    ms,
                    (route, path),
                );
            }
            TransportEvent::CommandCompleted { request_id, result } => {
                let Some(_name) = link.pending.remove(&request_id) else {
                    return false;
                };
                if let Err(e) = result {
                    link.error = Some(e.display_with_diagnostic())
                }
            }
            TransportEvent::Error(e) | TransportEvent::SendFailed { error: e, .. } => {
                link.error = Some(e.display_with_diagnostic())
            }
            TransportEvent::Closing => s.disconnect_after_flush = true,
            TransportEvent::Closed { reason } => {
                if link.close_tab {
                    let k = s.workspace_kind();
                    self.close_tab(k, key.session_id);
                } else {
                    link.pending.clear();
                    link.view.snapshot.subscriptions.clear();
                    link.view.snapshot.pending.clear();
                    // L0 emits this exact sentinel on clean shutdown. The footer
                    // reports disconnection; keep any prior actionable error.
                    if reason != "closed" {
                        link.error.get_or_insert(reason);
                    }
                    s.lost();
                    s.disconnect_after_flush = false;
                }
            }
            _ => {}
        }
        true
    }
}

fn mqtt_footer(s: &Session, en: bool) -> String {
    let Some(link) = s.network.as_ref().filter(|l| {
        s.kind == "mqtt" && s.hardware && l.key.session_id == s.id && l.key.epoch == s.epoch
    }) else {
        return String::new();
    };
    let snapshot = &link.view.snapshot;
    status_config::message_summary(snapshot.cached_rx, snapshot.total_rx, en)
}

fn network_status_label(session: &Session) -> &str {
    match (session.kind, session.online) {
        (_, false) | ("ble", _) => session.name(),
        ("mqtt", _) => &session.profile.client,
        ("rtt", _) => "RTT",
        ("udp", _) => "UDP",
        _ => "TCP",
    }
}

#[test]
fn rtt_footer_uses_rtt_instead_of_the_underlying_tcp_socket() {
    let mut rtt = Session::new(1, "rtt", 0);
    rtt.online = true;
    assert_eq!(network_status_label(&rtt), "RTT");
    let mut tcp = Session::new(2, "tcp", 0);
    tcp.online = true;
    assert_eq!(network_status_label(&tcp), "TCP");
}

impl JanusApp {
    pub(crate) fn network_route(&self) -> bool {
        matches!(
            self.route,
            Route::Ble | Route::Tcp | Route::Rtt | Route::Mqtt
        )
    }
    pub(crate) fn network_status(&self) -> String {
        let k = self.route.key();
        let en = self.language == Language::English;
        if k == "tcp"
            && let Some(status) = self.tcp_listener_footer(en)
        {
            if let Some(peer) = self
                .devices_ui
                .active_terminal_id("tcp")
                .and_then(|id| self.devices_ui.mock.sessions.get(&id))
                .filter(|peer| peer.hidden_tcp_peer)
            {
                return format!(
                    "{status} · {}    {}    TX {} B",
                    peer.name(),
                    status_config::rx_summary(peer, peer.rx, en),
                    peer.tx,
                );
            }
            return status;
        }
        let Some(s) = self
            .devices_ui
            .active_tab(k)
            .and_then(|id| self.devices_ui.mock.sessions.get(&id))
            .filter(|s| s.workspace_kind() == k)
        else {
            let label = self.route.pinned(self.language);
            let n = self.devices_ui.online_count(k);
            let mut summary = if en {
                format!("{label} · {n} connected")
            } else {
                format!("{label} · 已连接 {n}")
            };
            if let Some(net) = &self.devices_ui.network {
                if net.busy.contains(&self.route) {
                    summary.push_str(if en { " · Busy" } else { " · 处理中" });
                } else if k == "ble" {
                    match &net.scan.result {
                        _ if net.scan.busy => {
                            summary.push_str(if en { " · Scanning" } else { " · 扫描中" });
                            if let Some(Ok(rows)) = &net.scan.result {
                                summary.push_str(&if en {
                                    format!(" · {} found", rows.len())
                                } else {
                                    format!(" · 发现 {}", rows.len())
                                });
                            }
                        }
                        Some(Ok(rows)) => summary.push_str(&if en {
                            format!(" · {} found", rows.len())
                        } else {
                            format!(" · 发现 {}", rows.len())
                        }),
                        Some(Err(_)) => summary.push_str(if en {
                            " · Scan failed"
                        } else {
                            " · 扫描失败"
                        }),
                        None => {}
                    }
                }
            }
            return summary;
        };
        if s.kind == "udp" {
            return format!(
                "{} · {}    {}    TX {} {} / {} B",
                s.name(),
                if s.online {
                    if en {
                        "Bound"
                    } else {
                        "\u{5df2}\u{7ed1}\u{5b9a}"
                    }
                } else {
                    if en {
                        "Closed"
                    } else {
                        "\u{5df2}\u{5173}\u{95ed}"
                    }
                },
                status_config::rx_summary(s, s.rx, en),
                s.tx_packets,
                if en { "packets" } else { "\u{5305}" },
                s.tx
            );
        }
        let rfc = s.network.as_ref().is_some_and(|l| l.rfc2217);
        let mqtt_present = if k == "mqtt" {
            s.network
                .as_ref()
                .filter(|link| !link.mqtt_recovering)
                .and_then(|link| self.service.mqtt_connack(link.key))
                .map(|ack| match (ack.session_present, en) {
                    (true, true) => " · Session present",
                    (true, false) => " · 已恢复会话",
                    (false, true) => " · New session",
                    (false, false) => " · 新会话",
                })
                .unwrap_or_default()
        } else {
            ""
        };
        let mqtt_expiry = s
            .network
            .as_ref()
            .filter(|link| k == "mqtt" && !link.mqtt_recovering)
            .and_then(|link| self.service.mqtt5_session_expiry(link.key))
            .map(|seconds| {
                let label = if en {
                    "Expiry"
                } else {
                    "\u{4f1a}\u{8bdd}\u{8fc7}\u{671f}"
                };
                format!(" \u{00b7} {label} {seconds}s")
            })
            .unwrap_or_default();
        let recovering = k == "mqtt" && s.network.as_ref().is_some_and(|link| link.mqtt_recovering);
        let state = match (s.online, s.disconnect_after_flush, recovering, en) {
            (false, _, _, true) => "Disconnected",
            (false, _, _, false) => "已断开",
            (_, true, _, true) => "Closing",
            (_, true, _, false) => "断开中",
            (_, _, true, true) => "Recovering",
            (_, _, true, false) => "恢复中",
            (_, _, _, true) => "Connected",
            _ => "已连接",
        };
        format!(
            "{} · {state}{mqtt_present}{mqtt_expiry}{}{}{}    {}    TX {} B",
            network_status_label(s),
            if rfc {
                format!(
                    " · RFC 2217 · {} · {}",
                    s.profile.baud,
                    s.profile.frame_shorthand()
                )
            } else {
                String::new()
            },
            ble_footer(s, en),
            s.network
                .as_ref()
                .and_then(|link| link.mqtt_websocket_path.as_ref())
                .map_or_else(
                    || status_config::summary(s, en),
                    |path| {
                        let host = s.profile.host.trim_matches(['[', ']']);
                        let host = if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
                            format!("[{ip}]")
                        } else {
                            host.to_owned()
                        };
                        let scheme = if s.profile.tls { "wss" } else { "ws" };
                        let publish = if en { "Pub" } else { "发布" };
                        format!(
                            " · {publish} QoS {} · {scheme}://{host}:{}{path}",
                            s.publish_qos, s.profile.port
                        )
                    }
                ),
            if k == "mqtt" {
                mqtt_footer(s, en)
            } else {
                status_config::rx_summary(s, s.rx, en)
            },
            s.tx
        )
    }
    pub(crate) fn poll_mqtt_recovery(&mut self) -> bool {
        let mut changed = false;
        for s in self
            .devices_ui
            .mock
            .sessions
            .values_mut()
            .filter(|s| s.kind == "mqtt")
        {
            let Some(link) = s.network.as_mut().filter(|link| {
                link.mqtt_recovery_enabled
                    && link.key.session_id == s.id
                    && link.key.epoch == s.epoch
            }) else {
                continue;
            };
            let live = s.online
                && !s.disconnect_after_flush
                && self
                    .service
                    .live_session(link.key)
                    .is_some_and(|session| session.state == janus_services::TransportState::Open);
            let updated =
                link.update_mqtt_recovery(live, self.service.mqtt_connack(link.key).is_some());
            changed |= updated;
            if updated
                && link.mqtt_recovering
                && let Some(fields) = self.devices_ui.fields.get_mut(&s.id)
            {
                repeat::stop_for_mqtt_recovery(
                    &mut fields.repeat,
                    link.key,
                    &mut self.service,
                    std::time::Instant::now(),
                );
                fields.repeat_open = false;
            }
        }
        changed
    }

    pub(crate) fn ensure_lua_connection_catalog(&mut self, w: &mut Window, cx: &mut Cx<'_>) {
        if self.is_mock() {
            return;
        }
        let net = self.devices_ui.network.get_or_insert_with(Default::default);
        if net.history.is_none() {
            let cache = history::History::local();
            net.history_error = cache.is_err();
            net.history = Some(cache.unwrap_or_default());
        }
        if net.book.is_none() {
            net.book = Some(mqtt::Book::new(w, cx));
        }
    }

    pub(crate) fn sync_network(&mut self, w: &mut Window, cx: &mut Cx<'_>) {
        if !self.network_route() || self.is_mock() {
            return;
        }
        let k = self.route.key();
        let detached = self.in_session_window();
        let ui = &mut self.devices_ui;
        let net = ui.network.get_or_insert_with(Default::default);
        if matches!(k, "tcp" | "mqtt") && !detached && net.history.is_none() {
            let result = history::History::local();
            net.history_error = result.is_err();
            net.history = Some(result.unwrap_or_default());
        }
        if k == "rtt" && !detached {
            net.rtt_usb.get_or_insert_with(|| rtt::Draft::new(w, cx));
            net.rtt_port.get_or_insert_with(|| {
                cx.new(|cx| InputState::new(w, cx).default_value(RTT_BRIDGE_PORT.to_string()))
            });
        }
        if k == "tcp" && !detached {
            net.tcp_server.ensure(
                net.history
                    .as_ref()
                    .and_then(|h| h.listeners.first().copied()),
                w,
                cx,
            );
            net.rfc_client
                .get_or_insert_with(|| rfc2217::Draft::new(w, cx));
            net.rfc_server.ensure(w, cx);
            net.udp.get_or_insert_with(|| udp::Draft::new(w, cx));
        }
        if k == "ble" && !detached {
            let default = self.preferences.applied().ble.clamp(1, 60);
            if net.default_scan_seconds != 0 && net.default_scan_seconds != default {
                net.scan_seconds = None;
            }
            net.default_scan_seconds = default;
            let en = self.language == Language::English;
            if let Some(peer) = net.selected_ble()
                && net.draft(&peer).is_none()
            {
                if net.gatt_drafts.len() >= 64 {
                    net.gatt_drafts.remove(0);
                }
                let draft = ui
                    .mock
                    .sessions
                    .values()
                    .filter_map(|s| s.network.as_ref())
                    .find(|l| l.ble_peer.as_ref().is_some_and(|p| p.same_device(&peer)))
                    .and_then(|l| l.gatt.clone())
                    .unwrap_or_else(|| GattDraft::new(w, cx));
                net.gatt_drafts.push((peer, draft));
            }
            let scan = &mut net.scan;
            let fixture =
                cfg!(debug_assertions) && std::env::args().any(|s| s == "--ble-list-demo");
            if (scan.list.is_none() || scan.en != en)
                && (fixture || matches!(&scan.result,Some(Ok(d)) if !d.is_empty()))
            {
                let rows = if fixture {
                    (0..90)
                        .map(|i| {
                            (
                                format!("Demo Peripheral {i:02}"),
                                format!("02:00:00:00:00:{i:02X}"),
                                "-58 dBm".into(),
                            )
                        })
                        .collect()
                } else {
                    scan_rows(scan.result.as_ref().unwrap().as_ref().unwrap())
                };
                let state = cx.new(|cx| {
                    ListState::new(Nearby(rows), w, cx)
                        .searchable(false)
                        .selectable(true)
                });
                cx.subscribe(&state, |app, entity, event: &ListEvent, cx| {
                    if let Some(net) = &mut app.devices_ui.network
                        && net.scan.list.as_ref() == Some(&entity)
                    {
                        net.scan.selected = match event {
                            ListEvent::Select(ix) | ListEvent::Confirm(ix) => Some(ix.row),
                            _ => None,
                        };
                        cx.notify();
                    }
                })
                .detach();
                scan.list = Some(state);
                scan.en = en;
            }
        }
        ui.search_language = Some(self.language);
        if matches!(k, "tcp" | "mqtt") && !detached {
            ui.editors.entry((k, 0)).or_insert_with(|| {
                let editor = editor(k, w, cx);
                if k == "tcp"
                    && let Some(record) = net.history.as_ref().and_then(|h| h.clients.first())
                {
                    set_tcp_history(&editor, record, w, cx);
                    if history::startup_probe() {
                        let restored = editor.snapshot(cx);
                        assert_eq!(
                            (restored.host, restored.port),
                            (record.host.clone(), record.port.to_string())
                        );
                        assert!(net.history.as_ref().unwrap().clients.len() >= 2);
                        eprintln!("JANUS_TCP_HISTORY_UI_OK");
                    }
                }
                editor
            });
        }
        if k == "mqtt" {
            let net = ui.network.as_mut().unwrap();
            if !detached {
                if net.book.is_none() {
                    let mut book = mqtt::Book::new(w, cx);
                    if let Some(record) = net.history.as_ref().and_then(|h| h.brokers.first()) {
                        book.prefill_history(
                            ui.editors.get_mut(&(k, 0)).expect("MQTT draft"),
                            record,
                            w,
                            cx,
                        );
                    }
                    if history::startup_probe() {
                        let records = &net.history.as_ref().unwrap().brokers;
                        let initial = records.first().expect("fixture broker");
                        assert!(records.len() >= 2);
                        assert!(!ui.mock.sessions.values().any(|s| s.kind == "mqtt"));
                        book.verify_history_draft(&ui.editors[&(k, 0)], initial, cx);
                        eprintln!("JANUS_MQTT_HISTORY_UI_OK");
                    }
                    net.book = Some(book);
                }
                if let Some(v) = net.ca_pick.take() {
                    ui.editors[&(k, 0)].values[3]
                        .1
                        .update(cx, |s, cx| s.set_value(v, w, cx));
                }
                if let Some(book) = &mut net.book {
                    book.clear_stale_recovery(&ui.editors[&(k, 0)], cx);
                }
            }
            if let Some(id) = ui.active_tab(k)
                && let Some(link) = ui
                    .mock
                    .sessions
                    .get_mut(&id)
                    .and_then(|s| s.network.as_mut())
                && let Some(snapshot) = self.service.mqtt_snapshot(link.key)
            {
                link.view.snapshot = snapshot;
            }
        }
        if let Some(id) = ui.active_terminal_id(k) {
            if !ui.fields.contains_key(&id)
                && let Some(s) = ui.mock.sessions.remove(&id)
            {
                ui.create_fields(&s, w, cx);
                if s.network.as_ref().is_some_and(|l| l.rfc2217)
                    && let Some(f) = ui.fields.get_mut(&id)
                {
                    f.tcp_next = None;
                }
                let prefs = self.preferences.applied();
                if let Some(fields) = ui.fields.get_mut(&id) {
                    fields.capture = Some(capture::Capture::new(
                        s.kind,
                        s.name(),
                        &prefs.path,
                        prefs.raw,
                        prefs.text,
                    ));
                }
                ui.mock.sessions.insert(id, s);
            }
            if k == "ble"
                && let Some(link) = ui
                    .mock
                    .sessions
                    .get_mut(&id)
                    .filter(|s| s.online)
                    .and_then(|s| s.network.as_mut())
                && let Some(gatt) = &mut link.gatt_session
            {
                gatt.unavailable = self.service.ble_unavailable_notifications(link.key).len();
            }
            if k != "mqtt" {
                ui.sync_log(k, &self.preferences, w, cx);
            }
        }
        if k == "rtt" && !detached {
            self.schedule_initial_rtt_scan(cx);
        }
    }
    // The reset entry point is intentionally UI-only, not a generic terminal action.
    // Every continuation checks the old session key, ticket and originating window.
    pub(crate) fn request_rtt_reset(
        &mut self,
        id: u64,
        epoch: u64,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        use crate::operation_notice::NoticeScope;
        let origin = w.window_handle();
        let en = self.language == Language::English;
        let Some(key) = self
            .devices_ui
            .mock
            .sessions
            .get(&id)
            .filter(|s| {
                s.kind == "rtt"
                    && s.hardware
                    && s.online
                    && s.epoch == epoch
                    && !s.disconnect_after_flush
            })
            .and_then(|s| s.network.as_ref())
            .filter(|l| l.rtt_reset_capable && l.rtt_reset_ticket.is_none())
            .map(|l| l.key)
        else {
            return;
        };
        if self.is_mock() || !self.owns_rtt_reset_origin(id, origin, true) {
            return;
        }
        if self.preferences.mcp_resident.has_rtt_grant(key) {
            self.report_operation_error(
                NoticeScope::Window(origin),
                if en {
                    "Release the MCP RTT grant before resetting."
                } else {
                    "请先释放 MCP RTT 授权。"
                },
            );
            return;
        }
        let initial_delay_ms = self.preferences.applied().rtt_reconnect_delay_ms;
        let preview = match self.service.rtt_prepare_reset_with_delay(
            key,
            std::time::Duration::from_millis(u64::from(initial_delay_ms)),
        ) {
            Ok(v) => v,
            Err(e) => {
                self.report_operation_error(NoticeScope::Window(origin), e.to_string());
                return;
            }
        };
        let ticket = preview.id;
        if let Some(link) = self
            .devices_ui
            .mock
            .sessions
            .get_mut(&id)
            .and_then(|s| s.network.as_mut())
        {
            link.rtt_reset_ticket = Some(ticket);
        }
        let mut detail = if en {
            format!(
                "Probe: {}\nChip: {}   Core: {}   RTT: 0x{:08X}\nBackend: probe-rs\nReset interrupts firmware and may affect RAM, other cores and peripherals. No flashing or automatic retry. A new connection tab will be created.",
                preview.probe_label, preview.chip, preview.core, preview.address
            )
        } else {
            format!(
                "探针：{}\n芯片：{}   核心：{}   RTT: 0x{:08X}\n后端：probe-rs\n复位将中断固件运行，可能影响内存、其他核心及外设。不烧录、不自动重试，重连后创建新标签页。",
                preview.probe_label, preview.chip, preview.core, preview.address
            )
        };
        if preview
            .methods
            .contains(&janus_services::RttResetMethod::HardwarePin)
        {
            detail.push_str(if en {
                "\nHardware reset requires the probe nRESET line to be physically connected, and may affect every device sharing that line. No automatic fallback."
            } else {
                "\n硬件复位需要探针 nRESET 信号线实际连接，可能影响共用该信号线的所有设备。不会自动切换复位方式。"
            });
        }
        let (prompt, _field) = rtt_reset_dialog(
            w,
            cx,
            en,
            detail,
            &preview.methods,
            initial_delay_ms,
            self.ui_tokens(),
        );
        cx.notify();
        cx.spawn(async move |this, cx| {
            let choice = prompt.await.ok();
            let confirmed = this
                .update(cx, |app, cx| {
                    let Some((method, delay_ms)) =
                        choice.filter(|_| app.rtt_reset_ui_current(key, ticket, origin, true))
                    else {
                        app.clear_rtt_reset_ui(key, ticket, true);
                        cx.notify();
                        return false;
                    };
                    if app.preferences.mcp_resident.has_rtt_grant(key) {
                        app.report_operation_error(
                            NoticeScope::Window(origin),
                            if en {
                                "Release the MCP RTT grant before resetting."
                            } else {
                                "请先释放 MCP RTT 授权。"
                            },
                        );
                        app.clear_rtt_reset_ui(key, ticket, true);
                        cx.notify();
                        return false;
                    }
                    if let Err(e) = app.service.rtt_confirm_reset_for_with_delay(key, ticket, method, std::time::Duration::from_millis(u64::from(delay_ms))) {
                        app.report_operation_error(NoticeScope::Window(origin), e.to_string());
                        app.clear_rtt_reset_ui(key, ticket, true);
                        cx.notify();
                        return false;
                    }
                    if app.preferences.remember_rtt_reconnect_delay(delay_ms).is_err() {
                        use crate::operation_notice::{Notice, NoticeKind};
                        app.enqueue_notice(Notice::new(NoticeKind::Warn,
                            if en { "Reconnect delay not saved" } else { "重连间隔未保存" },
                            if en { "This reset still uses the selected delay; the saved preference was not changed." } else { "本次复位仍使用已选间隔，已保存配置保持不变。" })
                            .scope(NoticeScope::Window(origin)).language(en));
                    }
                    if let Some(s) = app
                        .devices_ui
                        .mock
                        .sessions
                        .get_mut(&id)
                        .filter(|s| s.epoch == key.epoch)
                    {
                        s.disconnect_after_flush = true;
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !confirmed {
                return;
            }
            use janus_services::RttResetStatus as Status;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(50))
                    .await;
                let next = this.update(cx, |app, cx| {
                    if !app.rtt_reset_ui_current(key, ticket, origin, false)
                        || app.preferences.mcp_resident.has_rtt_grant(key)
                    {
                        app.rtt_reset_outcome_notice(ticket, origin, en, false);
                        app.clear_rtt_reset_ui(key, ticket, true);
                        cx.notify();
                        return (true, None);
                    }
                    match app.service.rtt_reset_status(ticket) {
                        Some(Status::ReadyToReconnect) => {
                            (false, app.service.rtt_take_reconnect(ticket))
                        }
                        Some(Status::Pending | Status::Closing | Status::Reconnecting) => {
                            (false, None)
                        }
                        terminal => {
                            if terminal == Some(Status::Cancelled) {
                                app.rtt_reset_outcome_notice(ticket, origin, en, false);
                            }
                            if let Some(message) = match terminal {
                                Some(Status::FailedNotIssued) => Some(if en {
                                    "Reset was not issued."
                                } else {
                                    "未执行复位。"
                                }),
                                Some(Status::FailedUnknown) | None => Some(if en {
                                    "Reset outcome unknown. No automatic reconnect or retry."
                                } else {
                                    "复位结果未知。不会自动重连或重试。"
                                }),
                                _ => None,
                            } {
                                let detail = app.service.rtt_reset_failure_id(ticket).map_or_else(
                                    || message.to_owned(),
                                    |incident| format!("{message} [{incident}]"),
                                );
                                app.report_operation_error(
                                    NoticeScope::Tab(Route::Rtt, id),
                                    detail,
                                );
                            }
                            app.clear_rtt_reset_ui(key, ticket, false);
                            cx.notify();
                            (true, None)
                        }
                    }
                });
                let Ok((done, next)) = next else {
                    return;
                };
                if done {
                    return;
                }
                if let Some(pinned) = next {
                    let ready = cx
                        .background_executor()
                        .spawn(async move { pinned.open() })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if !app.rtt_reset_ui_current(key, ticket, origin, false)
                            || app.service.rtt_reset_status(ticket) != Some(Status::Reconnecting)
                        {
                            app.rtt_reset_outcome_notice(ticket, origin, en, false);
                            app.clear_rtt_reset_ui(key, ticket, true);
                            cx.notify();
                            return;
                        }
                        let result = match ready {
                            Ok(ready) => app.finish_rtt_reconnect(key, ticket, origin, ready),
                            Err(e) => {
                                app.service.rtt_fail_reconnect(ticket);
                                Err(e.to_string())
                            }
                        };
                        match result {
                            Ok(()) => app.rtt_reset_outcome_notice(ticket, origin, en, true),
                            Err(message) => app
                                .report_operation_error(NoticeScope::Tab(Route::Rtt, id), message),
                        }
                        app.clear_rtt_reset_ui(key, ticket, false);
                        cx.notify();
                    });
                    return;
                }
            }
        })
        .detach();
    }

    fn rtt_reset_outcome_notice(
        &mut self,
        ticket: u64,
        origin: AnyWindowHandle,
        en: bool,
        reconnected: bool,
    ) {
        self.enqueue_notice(rtt_reset_outcome_notice(ticket, origin, en, reconnected));
    }

    fn rtt_reset_ui_current(
        &self,
        key: SessionKey,
        ticket: u64,
        origin: AnyWindowHandle,
        require_active: bool,
    ) -> bool {
        self.owns_rtt_reset_origin(key.session_id, origin, require_active)
            && self
                .devices_ui
                .mock
                .sessions
                .get(&key.session_id)
                .is_some_and(|s| {
                    s.kind == "rtt"
                        && s.epoch == key.epoch
                        && (!require_active || s.online)
                        && s.network.as_ref().is_some_and(|link| {
                            link.key == key && link.rtt_reset_ticket == Some(ticket)
                        })
                })
    }

    #[cfg(all(test, feature = "fixture-driver"))]
    pub(crate) fn fixture_bind_rtt_wait(
        &mut self,
        id: u64,
    ) -> (u64, Arc<std::sync::atomic::AtomicBool>) {
        assert!(self.is_mock());
        let key = SessionKey {
            session_id: id,
            epoch: 1,
        };
        let (ticket, cancelled) = self.service.fixture_rtt_reconnect_wait(key);
        let mut session = Session::new(id, "rtt", 0);
        session.hardware = true;
        session.epoch = key.epoch;
        session.online = false;
        let mut link = Link::new(key, "RTT reconnect wait fixture".into());
        link.rtt_reset_ticket = Some(ticket);
        session.network = Some(link);
        self.devices_ui.mock.sessions.insert(id, session);
        (ticket, cancelled)
    }

    pub(crate) fn cancel_all_rtt_tab_resets(&mut self) {
        let tickets: Vec<_> = self
            .devices_ui
            .mock
            .sessions
            .values()
            .filter(|s| s.kind == "rtt")
            .filter_map(|s| s.network.as_ref().and_then(|link| link.rtt_reset_ticket))
            .collect();
        for ticket in tickets {
            self.service.rtt_cancel_reset(ticket);
        }
    }

    pub(crate) fn cancel_rtt_tab_reset(&mut self, id: u64) {
        if let Some(ticket) = self
            .devices_ui
            .mock
            .sessions
            .get(&id)
            .and_then(|s| s.network.as_ref())
            .and_then(|link| link.rtt_reset_ticket)
        {
            self.service.rtt_cancel_reset(ticket);
        }
    }

    fn clear_rtt_reset_ui(&mut self, key: SessionKey, ticket: u64, cancel: bool) {
        if cancel {
            self.service.rtt_cancel_reset(ticket);
        }
        self.service.rtt_forget_reset(ticket);
        if let Some(link) = self
            .devices_ui
            .mock
            .sessions
            .get_mut(&key.session_id)
            .and_then(|s| s.network.as_mut())
            .filter(|l| l.key == key && l.rtt_reset_ticket == Some(ticket))
        {
            link.rtt_reset_ticket = None;
        }
    }

    fn finish_rtt_reconnect(
        &mut self,
        old_key: SessionKey,
        ticket: u64,
        origin: AnyWindowHandle,
        ready: janus_services::PreparedRttReconnect,
    ) -> Result<(), String> {
        let old = self
            .devices_ui
            .mock
            .sessions
            .get(&old_key.session_id)
            .filter(|s| s.epoch == old_key.epoch)
            .ok_or("Previous RTT session no longer exists")?;
        let old_link = old
            .network
            .as_ref()
            .filter(|l| l.key == old_key)
            .ok_or("Previous RTT session no longer exists")?;
        let profile = old.profile.clone();
        let read_only = old_link.rtt_read_only;
        let selection = old_link.rtt_selection.clone();
        let decoder = old_link.rtt_defmt.as_ref().map(rtt_defmt::Log::fresh);
        let show_defmt = old_link.show_rtt_defmt;
        let endpoint = ready.network().endpoint.clone();
        let channels = ready.network().rtt_channels.clone();
        let label = channels.as_ref().map_or_else(
            || format!("RTT {endpoint}"),
            |catalog| {
                format!(
                    "RTT {endpoint} · {}",
                    rtt::short_rate_summary(&catalog.rate)
                )
            },
        );
        let key = self
            .service
            .rtt_attach_reconnect(ticket, ready)
            .map_err(|e| e.to_string())?;
        let mut s = Session::new(key.session_id, "rtt", 0);
        s.hardware = true;
        s.epoch = key.epoch;
        let mut link = Link::new(key, label);
        link.rtt_bridge = true;
        link.rtt_reset_capable = self.service.rtt_reset_available(key);
        link.rtt_channels = channels;
        link.rtt_selection = selection;
        link.rtt_read_only = read_only;
        link.show_rtt_defmt = show_defmt;
        link.rtt_defmt = decoder;
        s.network = Some(link);
        s.configure(profile);
        s.eol = 0;
        TerminalStartup::from(self.preferences.applied()).apply(&mut s);
        self.devices_ui.mock.sessions.insert(key.session_id, s);
        if origin == self.primary_notice_window()
            && self.owns_rtt_reset_origin(old_key.session_id, origin, true)
        {
            self.devices_ui.select_tab("rtt", Some(key.session_id));
        }
        Ok(())
    }

    pub(crate) fn close_network(&mut self, id: u64, close_tab: bool) {
        if self.close_tcp_listener_tab(id, close_tab) {
            return;
        }
        let k = self.route.key();
        let Some(s) = self
            .devices_ui
            .mock
            .sessions
            .get_mut(&id)
            .filter(|s| s.workspace_kind() == k)
        else {
            return;
        };
        let Some(link) = &mut s.network else { return };
        if let Some(ticket) = link.rtt_reset_ticket {
            self.service.rtt_cancel_reset(ticket);
        }
        if !s.online {
            if close_tab {
                self.devices_ui.close_tab(k, id);
            }
            return;
        }
        if !s.disconnect_after_flush {
            if let Err(e) = self.service.request_disconnect(link.key) {
                let detail = e.to_string();
                link.error = Some(detail.clone());
                let route = self.route;
                self.report_operation_error(
                    crate::operation_notice::NoticeScope::Tab(route, id),
                    detail,
                );
                return;
            }
            s.disconnect_after_flush = true;
        }
        link.close_tab |= close_tab;
    }
    fn discover_ble_standard(&mut self, peer: ScanDevice, cx: &mut Cx<'_>) {
        let ui = &mut self.devices_ui;
        let Some(net) = &mut ui.network else {
            return;
        };
        if net.scan.busy
            || net.busy.contains(&Route::Ble)
            || !net
                .selected_ble()
                .is_some_and(|selected| selected.same_device(&peer))
            || !net.draft(&peer).is_some_and(|draft| draft.standard)
        {
            return;
        }
        if net
            .lua_ble_reservations
            .iter()
            .any(|(p, hold)| p.same_device(&peer) && hold.strong_count() != 0)
            || ui.mock.sessions.values().any(|s| {
                s.online
                    && s.network
                        .as_ref()
                        .and_then(|l| l.ble_peer.as_ref())
                        .is_some_and(|p| p.same_device(&peer))
            })
        {
            net.record_error(Route::Ble, UiNotice::DeviceConnected);
            cx.notify();
            return;
        }
        net.busy.insert(Route::Ble);
        if let Some(draft) = net.draft_mut(&peer) {
            draft.monitor_discovered = false;
            draft.monitor.clear();
            draft.monitor_notify.clear();
            draft.monitor_read.clear();
        }
        let device = peer.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { device.discover_standard_gatt() })
                .await;
            let _ = this.update(cx, |app, cx| {
                let Some(net) = app.devices_ui.network.as_mut() else {
                    return;
                };
                net.busy.remove(&Route::Ble);
                match result {
                    Ok(channels) => {
                        if let Some(draft) = net.draft_mut(&peer) {
                            draft.monitor = channels
                                .into_iter()
                                .filter(|c| {
                                    (c.notify || c.read)
                                        && janus_services::ble_gatt::characteristic_info(
                                            c.path.service,
                                            c.path.characteristic,
                                        )
                                        .is_some()
                                })
                                .collect();
                            draft.monitor_discovered = true;
                        }
                    }
                    Err(e) => net.record_error(Route::Ble, UiNotice::Raw(e)),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn start_scan(&mut self, cx: &mut Cx<'_>) {
        if self.is_mock() || self.route != Route::Ble {
            return;
        }
        let Some(net) = &mut self.devices_ui.network else {
            return;
        };
        if net.scan.busy {
            if let Some(cancel) = net.scan.cancel.take() {
                cancel.cancel();
                cx.notify();
            }
            // Wait for the native watcher to release before starting another
            // scan or allowing the user to connect.
            return;
        }
        if net.busy.contains(&Route::Ble) {
            return;
        }
        let id = BLE_SCAN_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let seconds = net
            .scan_seconds
            .unwrap_or(self.preferences.applied().ble)
            .clamp(1, 60);
        net.scan = Scan {
            id,
            seconds,
            ..Default::default()
        };
        let rx = match janus_services::scan_ble_stream(Duration::from_secs(u64::from(seconds))) {
            Ok((rx, cancel)) => {
                net.scan.busy = true;
                net.scan.cancel = Some(cancel);
                crate::runtime_log::emit(crate::runtime_log::Event::BleScanStarted);
                rx
            }
            Err(e) => {
                let detail = scan_failure(e);
                net.scan.result = Some(Err(detail.clone()));
                net.record_error(Route::Ble, UiNotice::Raw(detail));
                cx.notify();
                return;
            }
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                use janus_services::BleScanUpdate;
                let (result, done) = match rx.recv_async().await {
                    Ok(BleScanUpdate::Devices(devices)) => (Ok(devices), false),
                    Ok(BleScanUpdate::Finished(result)) => (result, true),
                    Err(e) => (Err(e.to_string()), true),
                };
                let keep = this
                    .update(cx, |app, cx| {
                        let Some(scan) = app
                            .devices_ui
                            .network
                            .as_mut()
                            .map(|net| &mut net.scan)
                            .filter(|scan| scan.busy && scan.id == id)
                        else {
                            return false;
                        };
                        if !done && scan.cancel.is_none() {
                            return true;
                        }
                        let mut failure = None;
                        match result {
                            Ok(devices) => {
                                let mut current =
                                    scan.result.take().and_then(Result::ok).unwrap_or_default();
                                for device in devices {
                                    if let Some(old) =
                                        current.iter_mut().find(|old| old.same_device(&device))
                                    {
                                        *old = device;
                                    } else {
                                        current.push(device);
                                    }
                                }
                                if let Some(list) = &scan.list {
                                    let rows = scan_rows(&current);
                                    list.update(cx, |state, cx| {
                                        state.delegate_mut().0 = rows;
                                        cx.notify();
                                    });
                                }
                                scan.result = Some(Ok(current));
                            }
                            Err(e) => {
                                scan.list = None;
                                scan.selected = None;
                                let detail = scan_failure(e);
                                scan.result = Some(Err(detail.clone()));
                                failure = Some(detail);
                            }
                        }
                        if done {
                            scan.busy = false;
                            scan.cancel.take();
                        }
                        if let Some(detail) = failure {
                            app.report_operation_error(
                                crate::operation_notice::NoticeScope::Primary,
                                detail,
                            );
                        }
                        cx.notify();
                        !done
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }
    /// Opt-in hidden Windows smoke path; does not connect to discovered devices.
    pub(crate) fn smoke_start_ble_scan(&mut self, cx: &mut Cx<'_>) {
        if let Some(net) = &mut self.devices_ui.network {
            net.scan_seconds = Some(10);
        }
        self.start_scan(cx);
    }

    pub(crate) fn smoke_ble_scan_state(&self, cx: &gpui_kit::App) -> Result<(bool, usize), String> {
        let scan = &self
            .devices_ui
            .network
            .as_ref()
            .ok_or("missing BLE scan state")?
            .scan;
        let visible = scan
            .list
            .as_ref()
            .map_or(0, |list| list.read(cx).delegate().0.len());
        if let Some(Err(error)) = &scan.result {
            return Err(error.clone());
        }
        Ok((scan.busy, visible))
    }

    #[cfg(debug_assertions)]
    pub(crate) fn is_workspace_fixture(&self, id: u64) -> bool {
        self.devices_ui
            .mock
            .sessions
            .get(&id)
            .and_then(|session| session.network.as_ref())
            .is_some_and(|link| link.label == "Local fixture")
    }

    pub(crate) fn collect_network_notices(&mut self) {
        let en = self.language == Language::English;
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        let notices = std::mem::take(&mut net.pending_errors);
        let grouped = std::mem::take(&mut net.grouped_errors);
        let new_history_error = net.history_error && !net.history_error_reported;
        net.history_error_reported = net.history_error;
        if new_history_error {
            self.report_operation_error(
                crate::operation_notice::NoticeScope::Primary,
                history::unavailable(en),
            );
        }
        for notice in notices {
            let mut detail = notice.localized(en).to_owned();
            if let UiNotice::RttDriverFailure(_, driver) = &notice
                && let Some(hint) = rtt_driver_hint(driver.status, en)
            {
                detail.push_str("\n");
                detail.push_str(hint);
            }
            self.report_operation_error(crate::operation_notice::NoticeScope::Primary, detail);
        }
        if grouped != 0 {
            let detail = if en {
                format!("{grouped} further network errors; see application logs")
            } else {
                format!("另有 {grouped} 条网络错误，请查看应用日志")
            };
            self.enqueue_notice(crate::operation_notice::Notice::new(
                crate::operation_notice::NoticeKind::Warn,
                if en { "Network errors" } else { "网络错误" },
                detail,
            ));
        }
    }

    pub(crate) fn connect_network(&mut self, route: Route, echo: bool, cx: &mut Cx<'_>) {
        if route == Route::Tcp
            && !echo
            && self
                .devices_ui
                .network
                .as_ref()
                .is_some_and(|net| net.tcp_server.udp_selected())
        {
            self.connect_udp(cx);
        } else {
            self.connect_network_source(route, echo, None, None, cx);
        }
    }
    fn connect_udp(&mut self, cx: &mut Cx<'_>) {
        if self.is_mock()
            || self.route != Route::Tcp
            || self.searching
            || self.devices_ui.active_tab("tcp").is_some()
        {
            return;
        }
        let Some(net) = self
            .devices_ui
            .network
            .as_mut()
            .filter(|n| n.tcp_server.udp_selected() && !n.busy.contains(&Route::Tcp))
        else {
            return;
        };
        let Some(config) = net.udp.as_ref().and_then(|d| d.config(cx)) else {
            net.record_error(
                Route::Tcp,
                UiNotice::Raw(if self.language == Language::English {
                    "Invalid UDP endpoints".into()
                } else {
                    "\u{65e0}\u{6548} UDP \u{5730}\u{5740}".into()
                }),
            );
            cx.notify();
            return;
        };
        let history_entry = history::Udp {
            bind: config.bind,
            peer: config.peer,
            fixed: config.receive_from_peer_only,
        };
        net.errors.remove(&Route::Tcp);
        net.busy.insert(Route::Tcp);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ready = cx
                .background_executor()
                .spawn(async move { NetworkTarget::Udp(config).open() })
                .await;
            let _ = this.update(cx, |app, cx| {
                let ui = &mut app.devices_ui;
                let Some(net) = &mut ui.network else {
                    return;
                };
                net.busy.remove(&Route::Tcp);
                match ready.map_err(|e| e.to_string()).and_then(|prepared| {
                    let bind: std::net::SocketAddr = prepared
                        .endpoint
                        .parse()
                        .map_err(|_| "Invalid bound UDP endpoint".to_owned())?;
                    let key = app
                        .service
                        .attach_network(prepared)
                        .map_err(|e| e.to_string())?;
                    Ok((key, bind))
                }) {
                    Ok((key, bind)) => {
                        let id = key.session_id;
                        let mut s = Session::new(id, "udp", 0);
                        s.hardware = true;
                        s.epoch = key.epoch;
                        let mut link = Link::new(key, format!("UDP {bind}"));
                        link.udp = Some(udp::Applied {
                            bind,
                            peer: history_entry.peer,
                            fixed: history_entry.fixed,
                        });
                        s.network = Some(link);
                        s.eol = 0;
                        TerminalStartup::from(app.preferences.applied()).apply(&mut s);
                        remember_history(net, history::Completed::Udp(history_entry), cx);
                        ui.mock.sessions.insert(id, s);
                        if ui.active_tab("tcp").is_none() {
                            ui.select_tab("tcp", Some(id));
                        }
                    }
                    Err(e) => {
                        net.record_error(Route::Tcp, UiNotice::Raw(e));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn connect_tcp_sidebar(&mut self, id: u64, epoch: u64, cx: &mut Cx<'_>) {
        self.connect_network_source(Route::Tcp, false, Some((id, epoch)), None, cx);
    }
    fn connect_network_source(
        &mut self,
        route: Route,
        echo: bool,
        source: Option<(u64, u64)>,
        mqtt_options: Option<MqttConnect>,
        cx: &mut Cx<'_>,
    ) {
        let k = route.key();
        let rtt_bridge = route == Route::Rtt;
        if self.is_mock()
            || self.route != route
            || self.searching
            || match source {
                None => self.devices_ui.active_tab(k).is_some(),
                Some((id, epoch)) => {
                    route != Route::Tcp
                        || self.devices_ui.active_tab(k) != Some(id)
                        || !self.devices_ui.mock.sessions.get(&id).is_some_and(|s| {
                            s.hardware
                                && s.kind == "tcp"
                                && s.epoch == epoch
                                && s.panel.is_none()
                                && s.network
                                    .as_ref()
                                    .is_some_and(|link| !link.rfc2217 && !link.rtt_bridge)
                        })
                        || !self.devices_ui.fields.get(&id).is_some_and(|f| {
                            f.sidebar
                                .visible_width(self.devices_ui.workspace_width)
                                .is_some()
                        })
                }
            }
        {
            return;
        }
        let ui = &mut self.devices_ui;
        if k == "ble" {
            let Some(net) = &mut ui.network else { return };
            let Some(device) = net.selected_ble() else {
                return;
            };
            if net.scan.busy || !net.busy.insert(route) {
                return;
            }
            if net
                .lua_ble_reservations
                .iter()
                .any(|(peer, hold)| peer.same_device(&device) && hold.strong_count() != 0)
            {
                net.busy.remove(&route);
                net.record_error(route, UiNotice::DeviceConnected);
                cx.notify();
                return;
            }
            net.errors.remove(&route);
            if ui.mock.sessions.values().any(|s| {
                s.online
                    && s.kind == "ble"
                    && s.network
                        .as_ref()
                        .and_then(|l| l.ble_peer.as_ref())
                        .is_some_and(|p| p.same_device(&device))
            }) {
                net.record_error(route, UiNotice::DeviceConnected);
                net.busy.remove(&route);
                cx.notify();
                return;
            }
            let gatt = net.draft(&device).cloned();
            let requested = gatt
                .as_ref()
                .map(|draft| {
                    (
                        draft.notify.read(cx).value().to_string(),
                        draft.write.read(cx).value().to_string(),
                    )
                })
                .unwrap_or_default();
            let standard = gatt.as_ref().is_some_and(|d| d.standard);
            if standard && !gatt.as_ref().is_some_and(|d| d.monitor_ready()) {
                net.busy.remove(&route);
                cx.notify();
                return;
            }
            let monitor_notify = gatt
                .as_ref()
                .map(|d| d.monitor_notify.clone())
                .unwrap_or_default();
            let monitor_read = gatt
                .as_ref()
                .map(|d| d.monitor_read.clone())
                .unwrap_or_default();
            let device_name = device.name.clone();
            let peer = device.clone();
            cx.notify();
            cx.spawn(async move |this, cx| {
                let ready = cx
                    .background_executor()
                    .spawn(async move {
                        if standard {
                            device
                                .open_standard_gatt(monitor_notify, monitor_read)
                                .map(|p| (p, 0, 0, false))
                        } else if crate::real_gh_plot() || crate::real_gh_smoke() {
                            device.open_selected_for_smoke()
                        } else {
                            device.open_with_characteristics(&requested.0, &requested.1)
                        }
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    let ui = &mut app.devices_ui;
                    let Some(net) = &mut ui.network else { return };
                    net.busy.remove(&route);
                    match ready.and_then(|(r, rx, tx, gh)| {
                        app.service
                            .attach_ble(r)
                            .map(|id| (id, rx, tx, gh))
                            .map_err(|e| e.to_string())
                    }) {
                        Ok((id, rx, tx, gh)) => {
                            let key = app.service.session_key(id).expect("attached BLE");
                            let mut s = Session::new(id, "ble", 0);
                            s.hardware = true;
                            s.epoch = key.epoch;
                            let mut link =
                                Link::new(key, device_name.clone().unwrap_or_else(|| "BLE".into()));
                            link.recording_alias = device_name;
                            link.ble_peer = Some(peer);
                            link.gatt = gatt;
                            link.ble_read_only = app.service.is_ble_monitor(key);
                            link.gatt_session = app.service.live_session(key).map(|session| {
                                ble_terminal::GattSession::new(
                                    app.service.ble_channels(key),
                                    janus_services::ble::Path::from_route(&session.capabilities.rx),
                                    janus_services::ble::Path::from_route(&session.capabilities.tx),
                                    app.service.ble_unavailable_notifications(key).len(),
                                )
                            });
                            if link.ble_read_only
                                && let Some(session) = link.gatt_session.as_mut()
                            {
                                session.set_monitor(app.service.ble_monitor_readable_paths(key));
                            }
                            link.ble_route = if link.ble_read_only {
                                Some("Standard GATT · RX".into())
                            } else {
                                Some(format!(
                                    "Notify {} · Write {}",
                                    gatt_label(rx),
                                    gatt_label(tx)
                                ))
                            };
                            link.gh = gh.then(Default::default);
                            s.network = Some(link);
                            s.route = 1;
                            s.notify = true;
                            s.eol = 0;
                            TerminalStartup::from(app.preferences.applied()).apply(&mut s);
                            ui.mock.sessions.insert(id, s);
                            ui.select_tab("ble", Some(id));
                        }
                        Err(e) => {
                            net.record_error(route, UiNotice::Raw(e));
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        if let Some((id, _)) = source
            && let Some(s) = ui.mock.sessions.get_mut(&id)
        {
            s.config_error = "";
        }
        let editor = match source {
            Some((id, _)) => ui.fields.get(&id).and_then(|f| f.tcp_next.as_ref()),
            None => ui.editors.get(&(k, 0)),
        };
        let Some(net) = &mut ui.network else {
            return;
        };
        if net.busy.contains(&route) {
            return;
        }
        let rfc = k == "tcp"
            && source.is_none()
            && !echo
            && !rtt_bridge
            && net.tcp_server.rfc_client_selected();
        let rtt_usb = if rtt_bridge && net.rtt_usb.as_ref().is_some_and(|d| d.mode.is_usb()) {
            let Some(config) = net.rtt_usb.as_ref().and_then(|d| d.config(cx)) else {
                net.record_error(route, UiNotice::RttUsbInvalid);
                cx.notify();
                return;
            };
            Some(config)
        } else {
            None
        };
        let rtt_is_usb = rtt_usb.is_some();
        let rtt_read_only = rtt_usb.as_ref().is_some_and(|config| config.down.is_none());
        let rtt_selection = rtt_usb.as_ref().map(rtt::ChannelSelection::from_config);
        let rtt_defmt = if let Some(config) = &rtt_usb
            && net.rtt_usb.as_ref().is_some_and(|draft| draft.defmt)
        {
            match net
                .rtt_usb
                .as_ref()
                .and_then(|draft| draft.resolved_elf(cx))
            {
                Some(path) if config.up.is_some() => Some(path.to_path_buf()),
                _ => {
                    net.record_error(route, UiNotice::RttDefmtElf);
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let rtt_endpoint = if rtt_bridge && rtt_usb.is_none() {
            let Some(port) = &net.rtt_port else { return };
            match rtt_bridge_endpoint(&port.read(cx).value()) {
                Ok(endpoint) => Some(endpoint),
                Err(error) => {
                    net.record_error(route, error);
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let mut p = if rfc {
            let Some(d) = &net.rfc_client else { return };
            d.profile(cx)
        } else if rtt_bridge {
            let mut profile = Profile::sample("rtt", 0);
            if let Some(endpoint) = rtt_endpoint {
                profile.host = endpoint.ip().to_string();
                profile.port = endpoint.port().to_string();
            } else {
                profile.host.clear();
                profile.port.clear();
            }
            profile.client.clear();
            profile.auth = false;
            profile.tls = false;
            profile
        } else {
            let Some(editor) = editor else { return };
            editor.snapshot(cx)
        };
        if rtt_endpoint.is_some()
            && ui.mock.sessions.values().any(|session| {
                session.online
                    && session.network.as_ref().is_some_and(|link| link.rtt_bridge)
                    && session.profile.port == p.port
            })
        {
            net.record_error(route, UiNotice::DeviceConnected);
            cx.notify();
            return;
        }
        p.host = p.host.trim().to_owned();
        p.port = p.port.trim().to_owned();
        let ca = editor
            .and_then(|e| e.values.last())
            .map_or_else(String::new, |(_, state)| state.read(cx).value().to_string());
        net.errors.remove(&route);
        let mqtt_websocket_path = mqtt_options.as_ref().and_then(|c| c.websocket_path.clone());
        if k == "mqtt"
            && ui.mock.sessions.values().any(|s| {
                s.kind == k
                    && s.online
                    && same_mqtt_identity(&s.profile, &p)
                    && s.network
                        .as_ref()
                        .and_then(|l| l.mqtt_websocket_path.as_ref())
                        == mqtt_websocket_path.as_ref()
            })
        {
            net.record_error(route, UiNotice::ClientIdInUse);
            cx.notify();
            return;
        }
        let chosen = if let Some(config) = rtt_usb {
            Ok(NetworkTarget::RttUsb(config))
        } else if let Some(endpoint) = rtt_endpoint {
            Ok(NetworkTarget::RttBridge(endpoint))
        } else if rfc {
            rfc2217::target(&p).map_err(UiNotice::Raw)
        } else {
            target(k, &p, &ca, echo)
        };
        let mqtt_version = mqtt_options.as_ref().map(|connect| connect.version);
        let mqtt_clean_session = mqtt_options.as_ref().is_none_or(|connect| connect.clean);
        let mqtt_recovery_enabled = mqtt_options
            .as_ref()
            .is_some_and(|connect| connect.recovery);
        let history_entry = if echo || rfc || rtt_bridge {
            None
        } else if let Ok(port) = p.port.parse() {
            let address = history::Client {
                host: p.host.clone(),
                port,
            };
            if let Some(connect) = &mqtt_options {
                Some(history::Completed::Broker(history::Broker {
                    address,
                    client_id: p.client.trim().to_owned(),
                    tls: p.tls,
                    ca_path: if p.tls {
                        ca.trim().to_owned()
                    } else {
                        String::new()
                    },
                    clean: connect.clean,
                    protocol: connect.version,
                    websocket_path: connect.websocket_path.clone(),
                    keep_alive: connect.keep_alive,
                    mqtt5_session_expiry: connect.mqtt5_session_expiry,
                }))
            } else if k == "mqtt" {
                Some(history::Completed::Broker(history::Broker {
                    address,
                    client_id: p.client.trim().to_owned(),
                    tls: p.tls,
                    ca_path: if p.tls {
                        ca.trim().to_owned()
                    } else {
                        String::new()
                    },
                    clean: true,
                    protocol: MqttVersion::V311,
                    websocket_path: None,
                    keep_alive: 0,
                    mqtt5_session_expiry: 0,
                }))
            } else if k == "tcp" {
                Some(history::Completed::Client(address))
            } else {
                None
            }
        } else {
            None
        };
        let chosen = match mqtt_options {
            Some(connect) => chosen.and_then(|base| connect.target(base)),
            None => chosen,
        };
        let target = match chosen {
            Ok(v) => v,
            Err(e) => {
                if rfc {
                    net.tcp_server.rfc_failure = Some(true);
                    net.record_error(route, e);
                } else if let Some((id, epoch)) = source {
                    if let Some(s) = ui.mock.sessions.get_mut(&id).filter(|s| s.epoch == epoch) {
                        s.config_error = if self.language == Language::English {
                            "Invalid connection parameters"
                        } else {
                            "连接参数无效"
                        };
                    }
                } else {
                    net.record_error(route, e);
                }
                if !rfc && let Some((id, _)) = source {
                    self.report_operation_error(
                        crate::operation_notice::NoticeScope::Tab(route, id),
                        if self.language == Language::English {
                            "Invalid connection parameters"
                        } else {
                            "连接参数无效"
                        },
                    );
                }
                cx.notify();
                return;
            }
        };
        let profile_id = net
            .book
            .as_ref()
            .filter(|_| k == "mqtt")
            .and_then(|b| b.selected.clone());
        let profile_name = net
            .book
            .as_ref()
            .filter(|_| k == "mqtt")
            .map(|b| b.name(cx))
            .filter(|s| !s.is_empty());
        if rfc {
            net.tcp_server.rfc_failure = None;
        }
        net.busy.insert(route);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (ready, failed_defmt) = cx
                .background_executor()
                .spawn(async move {
                    let decoder = rtt_defmt
                        .as_deref()
                        .map(rtt_defmt::Log::open)
                        .transpose()
                        .map_err(|error| {
                            use janus_core::diagnostic::{
                                self as d, Domain, Incident, Operation, Severity,
                            };
                            let incident = Incident::new(
                                Domain::Rtt,
                                Operation::Decode,
                                d::reason_from_io(error.kind()),
                                Severity::Error,
                            )
                            .with_io(error.kind(), error.raw_os_error());
                            d::reported_io(incident, error)
                        });
                    let failed_defmt = decoder.is_err();
                    let ready = decoder
                        .and_then(|decoder| target.open().map(|prepared| (prepared, decoder)));
                    (ready, failed_defmt)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let ui = &mut app.devices_ui;
                let Some(net) = &mut ui.network else { return };
                net.busy.remove(&route);
                let rtt_driver = if rtt_is_usb {
                    ready
                        .as_ref()
                        .err()
                        .and_then(janus_core::diagnostic::incident_from_io)
                        .and_then(|incident| incident.driver)
                } else {
                    None
                };
                match ready
                    .map_err(|e| e.to_string())
                    .and_then(|(prepared, decoder)| {
                        let endpoint = prepared.endpoint.clone();
                        let peer_endpoint = prepared.peer_endpoint;
                        let rtt_channels = prepared.rtt_channels.clone();
                        app.service
                            .attach_network(prepared)
                            .map(|key| (key, endpoint, peer_endpoint, rtt_channels, decoder))
                            .map_err(|e| e.to_string())
                    }) {
                    Ok((key, endpoint, peer_endpoint, rtt_channels, decoder)) => {
                        // The background open waited for Opened (after validated
                        // MQTT CONNACK). A subsequent remote close or reconnect
                        // can clear current readiness but cannot undo that success.
                        if let Some(record) = history_entry {
                            remember_history(net, record, cx);
                        }
                        if echo && let Ok(addr) = endpoint.parse::<std::net::SocketAddr>() {
                            p.host = addr.ip().to_string();
                            p.port = addr.port().to_string();
                        }
                        let id = key.session_id;
                        let mut s = Session::new(id, k, 0);
                        s.epoch = key.epoch;
                        s.hardware = true;
                        s.publish_qos = 0;
                        s.request_qos = 0;
                        s.applied = if k == "mqtt" {
                            format!("janus/{}/data", p.client)
                        } else {
                            String::new()
                        };
                        let label = if echo && crate::workspace_probe_enabled() {
                            "Local fixture".to_owned()
                        } else if k == "mqtt" {
                            profile_name
                                .clone()
                                .unwrap_or_else(|| format!("{} · {}", p.client, endpoint))
                        } else if let Some(catalog) = rtt_channels.as_ref() {
                            format!(
                                "RTT {endpoint} · {}",
                                rtt::short_rate_summary(&catalog.rate)
                            )
                        } else if rtt_bridge {
                            format!("RTT {endpoint}")
                        } else {
                            endpoint
                        };
                        let mut link = Link::new(key, label);
                        link.recording_alias = profile_name;
                        link.profile_id = profile_id;
                        link.rfc2217 = rfc;
                        link.rtt_bridge = rtt_bridge;
                        link.rtt_reset_capable = rtt_bridge && app.service.rtt_reset_available(key);
                        link.rtt_channels = rtt_channels;
                        link.rtt_selection = rtt_selection;
                        link.rtt_read_only = rtt_read_only;
                        link.show_rtt_defmt = decoder.is_some();
                        link.rtt_defmt = decoder;
                        link.mqtt_clean_session = mqtt_clean_session;
                        if let Some(version) = mqtt_version {
                            // Captured before dialing; successful Opened is exact to this protocol.
                            link.mqtt_version = version;
                        }
                        link.mqtt_recovery_enabled = mqtt_recovery_enabled;
                        link.mqtt_websocket_path = mqtt_websocket_path;
                        if !echo || !crate::workspace_probe_enabled() {
                            link.tcp_tab_endpoint = peer_endpoint;
                        }
                        s.network = Some(link);
                        s.configure(p);
                        s.eol = 0;
                        TerminalStartup::from(app.preferences.applied()).apply(&mut s);
                        ui.mock.sessions.insert(id, s);
                        if ui.active_tab(k).is_none()
                            || (rtt_bridge && app.route == Route::Rtt)
                            || (app.route == route
                                && source.is_some_and(|(source_id, _)| {
                                    ui.active_tab(k) == Some(source_id)
                                }))
                        {
                            ui.select_tab(k, Some(id));
                        }
                    }
                    Err(e) => {
                        if rfc {
                            net.tcp_server.rfc_failure = Some(false);
                            net.record_error(route, UiNotice::Raw(e));
                        } else if rtt_bridge {
                            net.record_error(
                                route,
                                if failed_defmt {
                                    UiNotice::Raw(e)
                                } else if rtt_is_usb {
                                    match rtt_driver {
                                        Some(driver) => UiNotice::RttDriverFailure(e, driver),
                                        None => UiNotice::Raw(e),
                                    }
                                } else {
                                    UiNotice::Raw(e)
                                },
                            );
                        } else if let Some((id, epoch)) = source {
                            if let Some(s) =
                                ui.mock.sessions.get_mut(&id).filter(|s| s.epoch == epoch)
                            {
                                s.config_error = if app.language == Language::English {
                                    "Connection failed"
                                } else {
                                    "连接失败"
                                };
                                if let Some(link) = s.network.as_mut() {
                                    link.error = Some(e.clone());
                                }
                                app.report_operation_error(
                                    crate::operation_notice::NoticeScope::Tab(route, id),
                                    e,
                                );
                            }
                        } else {
                            net.record_error(route, UiNotice::Raw(e));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn send_empty_udp(&mut self, id: u64, epoch: u64, w: &Window) {
        if self.searching
            || self.route != Route::Tcp
            || self.devices_ui.active_terminal_id("tcp") != Some(id)
            || self.session_action_window(Route::Tcp, id) != w.window_handle()
        {
            return;
        }
        let Some(s) = self
            .devices_ui
            .mock
            .sessions
            .get_mut(&id)
            .filter(|s| s.kind == "udp" && s.hardware && s.epoch == epoch && s.can_send())
        else {
            return;
        };
        let Some(link) = s.network.as_mut() else {
            return;
        };
        let Some(peer) = link.udp.and_then(|u| u.peer) else {
            return;
        };
        let key = link.key;
        if !self.service.live_session(key).is_some_and(|l| {
            l.state == janus_services::TransportState::Open
                && l.capabilities.boundary == janus_services::Boundary::Datagram
        }) {
            return;
        }
        let mut req = SendRequest::bytes(Vec::new());
        req.route = janus_services::Route::UdpPeer(peer);
        match self.service.send_request(key, req) {
            Ok(_) => link.error = None,
            Err(e) => {
                let detail = e.to_string();
                link.error = Some(detail.clone());
                self.report_operation_error(
                    crate::operation_notice::NoticeScope::Window(w.window_handle()),
                    detail,
                );
            }
        }
    }
    pub(super) fn network_action(
        &mut self,
        id: u64,
        epoch: u64,
        a: Action,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let k = self.route.key();
        let ui = &mut self.devices_ui;
        if self.searching || ui.active_terminal_id(k) != Some(id) {
            return;
        }
        let (Some(s), Some(f)) = (ui.mock.sessions.get_mut(&id), ui.fields.get_mut(&id)) else {
            return;
        };
        if s.workspace_kind() != k || s.epoch != epoch || !s.hardware || s.network.is_none() {
            return;
        }
        let key = s.network.as_ref().unwrap().key;
        match a {
            Action::Recorder if f.capture.is_some() && s.panel.is_none() => {
                ui.action(id, epoch, a, w, cx)
            }
            Action::Dismiss if s.panel == Some(Panel::Recorder) => ui.action(id, epoch, a, w, cx),
            Action::Choose(_) | Action::Record => {
                if let Some(rec) = &mut f.capture {
                    rec.dispatch(s, a, &mut self.service);
                }
            }
            _ if s.panel == Some(Panel::Recorder) => {}
            Action::Config | Action::Dismiss
                if s.kind == "tcp"
                    || (k == "ble" && s.network.as_ref().is_some_and(|l| l.gatt.is_some())) =>
            {
                ui.action(id, epoch, a, w, cx)
            }
            Action::Connection => self.close_network(id, false),
            Action::Send | Action::Subscribe
                if s.can_send()
                    && (k != "mqtt"
                        || s.network
                            .as_ref()
                            .unwrap()
                            .mqtt_actions_allowed(self.service.mqtt_connack(key).is_some()))
                    && self
                        .service
                        .live_session(key)
                        .is_some_and(|l| l.state == janus_services::TransportState::Open) =>
            {
                s.error = "";
                let topic = if matches!(a, Action::Subscribe) {
                    &f.filter
                } else {
                    &f.config
                }
                .read(cx)
                .value()
                .to_string();
                if k == "mqtt" && !exact(&topic) {
                    s.error = mqtt::SESSION_EXACT_TOPIC;
                    let detail = mqtt::session_error(
                        mqtt::SESSION_EXACT_TOPIC,
                        self.language == Language::English,
                    )
                    .to_owned();
                    self.report_operation_error(
                        crate::operation_notice::NoticeScope::Window(w.window_handle()),
                        detail,
                    );
                    return;
                }
                if matches!(a, Action::Subscribe) {
                    if k != "mqtt" {
                        return;
                    }
                    let link = s.network.as_mut().unwrap();
                    if link.view.snapshot.subscriptions.contains(&topic)
                        || link.pending.values().any(|v| v == &topic)
                    {
                        s.error = mqtt::SESSION_DUPLICATE_SUB;
                        let detail = mqtt::session_error(
                            mqtt::SESSION_DUPLICATE_SUB,
                            self.language == Language::English,
                        )
                        .to_owned();
                        self.report_operation_error(
                            crate::operation_notice::NoticeScope::Window(w.window_handle()),
                            detail,
                        );
                        return;
                    }
                    match self.service.execute(key, Control::Subscribe(topic.clone())) {
                        Ok(id) => {
                            let alias = f.folder.read(cx).value().trim().to_owned();
                            if !alias.is_empty() {
                                link.view.aliases.insert(topic.clone(), alias);
                            }
                            link.pending.insert(id, topic);
                            link.error = None;
                        }
                        Err(e) => {
                            let detail = e.to_string();
                            link.error = Some(detail.clone());
                            self.report_operation_error(
                                crate::operation_notice::NoticeScope::Window(w.window_handle()),
                                detail,
                            );
                        }
                    }
                    return;
                }
                if k == "mqtt" {
                    s.applied = topic.clone();
                }
                let value = f.draft.read(cx).value().to_string();
                let view = &mut s.network.as_mut().unwrap().view;
                if k == "mqtt"
                    && view.json
                    && serde_json::from_str::<serde_json::Value>(&value).is_err()
                {
                    s.error = mqtt::SESSION_INVALID_JSON;
                    let detail = mqtt::session_error(
                        mqtt::SESSION_INVALID_JSON,
                        self.language == Language::English,
                    )
                    .to_owned();
                    self.report_operation_error(
                        crate::operation_notice::NoticeScope::Window(w.window_handle()),
                        detail,
                    );
                    return;
                }
                let empty = k == "mqtt" && value.is_empty();
                if empty && view.confirm_empty.as_deref() != Some(&topic) {
                    view.confirm_empty = Some(topic.clone());
                    s.error = if view.retain {
                        mqtt::SESSION_CONFIRM_RETAIN
                    } else {
                        mqtt::SESSION_CONFIRM_EMPTY
                    };
                    return;
                }
                view.confirm_empty = None;
                let retain = view.retain;
                let bytes = match if empty {
                    Ok(Vec::new())
                } else {
                    s.validated_payload(epoch, &value)
                } {
                    Ok(v) => v,
                    Err(e) => {
                        s.error = e;
                        let detail = tr(self.language == Language::English, e).to_owned();
                        self.report_operation_error(
                            crate::operation_notice::NoticeScope::Window(w.window_handle()),
                            detail,
                        );
                        return;
                    }
                };
                let mut req = if k == "mqtt" {
                    let mut req = SendRequest::topic(topic, bytes);
                    req.retain = retain;
                    req
                } else if let Some(udp) = s.network.as_ref().and_then(|link| link.udp) {
                    let Some(peer) = udp.peer else {
                        return;
                    };
                    let mut req = SendRequest::bytes(bytes);
                    req.route = janus_services::Route::UdpPeer(peer);
                    req
                } else {
                    SendRequest::bytes(bytes)
                };
                if let Some(path) = s
                    .network
                    .as_ref()
                    .and_then(|link| link.gatt_session.as_ref())
                    .and_then(|gatt| gatt.tx)
                {
                    req.route = path.into();
                }
                let high_qos = k == "mqtt" && s.publish_qos > 0;
                let publication = high_qos.then(|| req.route.clone());
                let send = if high_qos {
                    self.service.execute(
                        key,
                        Control::MqttPublish(req, mqtt::qos_level(s.publish_qos)),
                    )
                } else {
                    self.service.send_request(key, req)
                };
                match send {
                    Ok(request_id) => {
                        let link = s.network.as_mut().unwrap();
                        link.error = None;
                        if let Some(janus_services::Route::Topic(topic)) = publication {
                            link.pending.insert(request_id, topic);
                        }
                        s.remember_sent(&value);
                        f.draft
                            .update(cx, |input, cx| input.set_value(String::new(), w, cx));
                    }
                    Err(e) => {
                        let detail = e.to_string();
                        s.network.as_mut().unwrap().error = Some(detail.clone());
                        self.report_operation_error(
                            crate::operation_notice::NoticeScope::Window(w.window_handle()),
                            detail,
                        );
                    }
                }
            }
            Action::Pause
            | Action::Clear
            | Action::Display(_)
            | Action::Stamp
            | Action::Ansi
            | Action::Scope
            | Action::Wrap
            | Action::Follow
            | Action::TerminalScreen
            | Action::Latest
            | Action::Find
            | Action::Format(_)
            | Action::Eol(_)
            | Action::History
            | Action::HistoryList
            | Action::Recall(_)
            | Action::Forward => ui.action(id, epoch, a, w, cx),
            _ => {}
        }
    }
    pub(crate) fn check_gh(
        &mut self,
        sent: &mut Option<Instant>,
        _w: &mut Window,
        cx: &mut Cx<'_>,
    ) -> bool {
        let ui = &mut self.devices_ui;
        let current = ui.active_tab("ble");
        let net = ui.network.as_mut().unwrap();
        if let Some(e) = net.errors.get(&Route::Ble) {
            let reason = match e.localized(true) {
                "target busy" => "busy",
                "occupancy unavailable" => "unverified",
                _ => "failed",
            };
            eprintln!("GH3220 open {reason}");
            return true;
        }
        let Some(id) = current else {
            if net.scan.busy || net.busy.contains(&Route::Ble) {
                return false;
            }
            let Some(Ok(results)) = &net.scan.result else {
                eprintln!("GH3220 scan error");
                return true;
            };
            let Some(d) = janus_services::gh3220_target(results) else {
                eprintln!(
                    "GH3220 exact hits={}",
                    results
                        .iter()
                        .filter(|d| d.name.as_deref() == Some("GH3220_Nordic"))
                        .count()
                );
                return true;
            };
            net.scan.selected = results.iter().position(|x| x == &d);
            eprintln!("GH3220 unique target");
            self.connect_network(Route::Ble, false, cx);
            return false;
        };
        let s = &ui.mock.sessions[&id];
        let gh = s.network.as_ref().unwrap().gh.as_ref().unwrap();
        #[cfg(debug_assertions)]
        if crate::real_gh_plot() {
            let (online, closing, limited) = (
                s.online,
                s.disconnect_after_flush,
                gh.notifications >= 1024 || s.rx >= 262144,
            );
            if !online {
                eprintln!("JANUS_GH_PLOT disconnected=true");
                return true;
            }
            if closing {
                return false;
            }
            if let Some(start) = sent {
                let finished = limited || start.elapsed() >= Duration::from_secs(8);
                self.check_function_plot(id, finished, cx);
                if finished {
                    self.goto(Route::Ble);
                    self.close_network(id, false);
                }
            } else {
                *sent = Some(Instant::now());
                if self
                    .service
                    .stream_binding(id)
                    .and_then(|b| self.service.bind_protocol(b, "gh-uprotocol", 1, None))
                    .is_err()
                {
                    eprintln!("JANUS_GH_PLOT binding=false");
                    self.close_network(id, false);
                }
            }
            return false;
        }
        if !s.online {
            eprintln!("GH3220 closed rx={} tx={} {gh:?}", s.rx, s.tx);
            return true;
        }
        if let Some(t) = sent {
            if !s.disconnect_after_flush
                && (t.elapsed() >= Duration::from_secs(5)
                    || gh.notifications >= 512
                    || s.rx >= 131072)
            {
                // A retired stream is no longer queryable after disconnect.
                match self
                    .service
                    .stream_binding(id)
                    .and_then(|binding| self.service.protocol_summary(binding))
                {
                    Ok(summary) => eprintln!("GH3220 L2 {summary:?}"),
                    Err(_) => eprintln!("GH3220 L2 unavailable"),
                }
                eprintln!("GH3220 disconnect requested rx={} tx={} {gh:?}", s.rx, s.tx);
                self.close_network(id, false);
            }
        } else {
            // Bind before the single allowed read. Do not reuse terminal drafts,
            // EOL preferences, or retry on errors.
            *sent = Some(Instant::now());
            let preview = self
                .service
                .stream_binding(id)
                .and_then(|binding| self.service.bind_protocol(binding, "gh-uprotocol", 1, None))
                .and_then(|binding| {
                    self.service
                        .preview_command(binding, janus_services::ProtocolCommand::Version)
                });
            let accepted = match preview {
                Ok(ticket) if ticket.bytes() == janus_services::gh3220_version_query() => {
                    self.service.send_command(ticket).is_ok()
                }
                _ => false,
            };
            if !accepted {
                eprintln!("GH3220 L2 binding or submission failed");
                self.close_network(id, false);
            }
        }
        false
    }
    pub(crate) fn check_echo(&mut self, sent: &mut bool, w: &mut Window, cx: &mut Cx<'_>) -> bool {
        let ui = &self.devices_ui;
        assert!(
            !ui.network
                .as_ref()
                .unwrap()
                .errors
                .contains_key(&Route::Tcp)
        );
        let Some(id) = ui.active_tab("tcp") else {
            return false;
        };
        let s = &ui.mock.sessions[&id];
        const PROBE: &str = "janus-loopback";
        assert!(s.online && s.error.is_empty() && s.network.as_ref().unwrap().error.is_none());
        if !*sent {
            let epoch = s.epoch;
            if s.panel.is_none() {
                self.console_action(id, epoch, Action::Config, w, cx);
                assert!(self.devices_ui.is_modal("tcp"));
                return false;
            }
            assert!(s.panel == Some(Panel::Config) && s.rx == 0 && s.tx == 0);
            self.console_action(id, epoch, Action::Dismiss, w, cx);
            assert!(!self.devices_ui.is_modal("tcp"));
            assert_eq!(self.devices_ui.active_tab("tcp"), Some(id));
            eprintln!("JANUS_TCP_PARAMS_OK");
            self.devices_ui.fields[&id]
                .draft
                .update(cx, |input, cx| input.set_value(PROBE, w, cx));
            self.console_action(id, epoch, Action::Send, w, cx);
            *sent = true;
            return false;
        }
        if s.rx < PROBE.len() as u64 || s.tx == 0 {
            return false;
        }
        assert_eq!((s.rx, s.tx), (PROBE.len() as u64, PROBE.len() as u64));
        assert_eq!(
            s.lines
                .iter()
                .filter(|v| !v.tx)
                .flat_map(|v| v.data.iter().copied())
                .collect::<Vec<_>>(),
            PROBE.as_bytes()
        );
        self.close_network(id, true);
        true
    }
}

fn ble_hint(selected: bool, can_connect: bool, en: bool) -> Option<&'static str> {
    match (selected, can_connect, en) {
        (false, _, _) => None,
        (true, false, true) => Some("Connection unavailable for this device"),
        (true, false, false) => Some("此设备暂不可连接"),
        (true, true, _) => None,
    }
}

impl Network {
    fn draft(&self, peer: &ScanDevice) -> Option<&GattDraft> {
        self.gatt_drafts
            .iter()
            .find(|(p, _)| p.same_device(peer))
            .map(|(_, draft)| draft)
    }
    fn draft_mut(&mut self, peer: &ScanDevice) -> Option<&mut GattDraft> {
        self.gatt_drafts
            .iter_mut()
            .find(|(p, _)| p.same_device(peer))
            .map(|(_, d)| d)
    }
    fn selected_ble(&self) -> Option<ScanDevice> {
        let devices = self.scan.result.as_ref()?.as_ref().ok()?;
        devices.get(self.scan.selected?).cloned()
    }

    pub(super) fn rtt_entry(
        &self,
        en: bool,
    ) -> (Option<&Entity<InputState>>, bool, Option<String>) {
        (
            self.rtt_port.as_ref(),
            self.busy.contains(&Route::Rtt),
            self.errors
                .get(&Route::Rtt)
                .map(|error| error.localized(en).to_owned()),
        )
    }

    pub(super) fn rtt_driver_hint(&self, en: bool) -> Option<&'static str> {
        let UiNotice::RttDriverFailure(_, driver) = self.errors.get(&Route::Rtt)? else {
            return None;
        };
        rtt_driver_hint(driver.status, en)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn landing(
        &self,
        ui: &DeviceWorkspace,
        k: &'static str,
        mut page: Div,
        mut details: Div,
        t: &Tokens,
        en: bool,
        tcp_entry_grid: Option<Grid>,
        cx: &mut Cx<'_>,
    ) -> (Div, Div, Div, Div, Button, Button, Option<Div>) {
        let w = |cn: &'static str, eng: &'static str| if en { eng } else { cn };
        let route = match k {
            "ble" => Route::Ble,
            "mqtt" => Route::Mqtt,
            _ => Route::Tcp,
        };
        let busy = self.busy.contains(&route) || k == "ble" && self.scan.busy;
        let mut rows = col().gap(px(space::SM));
        let mut footer = line()
            .flex_shrink_0()
            .pt(px(space::SM))
            .border_t_1()
            .border_color(rgb(t.line));
        let notice = None;
        let count;
        if k == "ble" {
            count = self
                .scan
                .list
                .as_ref()
                .map(|l| l.read(cx).delegate().0.len())
                .unwrap_or(0);
            let default_seconds = if self.default_scan_seconds == 0 {
                10
            } else {
                self.default_scan_seconds
            };
            let seconds = if self.scan.busy {
                self.scan.seconds
            } else {
                self.scan_seconds.unwrap_or(default_seconds).clamp(1, 60)
            };
            let unit = if en { "s" } else { "秒" };
            let duration = crate::pages::choice::select_at_height(
                control::FORM,
                "ble-scan-seconds",
                w("扫描时长", "Scan duration"),
                w("扫描时长", "Scan duration"),
                Some(seconds),
                (1u16..=60).map(|n| (n, format!("{n} {unit}"))).collect(),
                |app, n, _, cx| {
                    if let Some(net) = app.devices_ui.network.as_mut().filter(|net| !net.scan.busy)
                    {
                        net.scan_seconds = Some(n);
                        cx.notify();
                    }
                },
                cx,
            )
            .w(px(BLE_SCAN_INPUT_WIDTH));
            page = page.child(
                line()
                    .flex_shrink_0()
                    .w_full()
                    .justify_end()
                    .child(if self.scan.busy {
                        div()
                            .w(px(BLE_SCAN_INPUT_WIDTH))
                            .h(px(control::FORM))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(t.ink_muted))
                            .child(format!("{seconds} {unit}"))
                            .into_any_element()
                    } else {
                        duration.into_any_element()
                    })
                    .child(
                        crate::ui::regular_button(Button::new("ble-scan"))
                            .label(if self.scan.busy {
                                w("停止扫描", "Stop scan")
                            } else {
                                w("扫描设备", "Scan devices")
                            })
                            .disabled(
                                self.busy.contains(&route)
                                    || (self.scan.busy && self.scan.cancel.is_none())
                                    || (cfg!(debug_assertions)
                                        && std::env::args().any(|s| s == "--ble-list-demo")),
                            )
                            .on_click(crate::JanusApp::window_listener(cx, |app, _, _, cx| {
                                app.start_scan(cx)
                            })),
                    ),
            );
            if let Some(list) = &self.scan.list {
                rows = rows.child(List::new(list).size_full());
                if let Some((name, mac, _)) = self
                    .scan
                    .selected
                    .and_then(|i| list.read(cx).delegate().0.get(i))
                {
                    details = details.child(
                        div()
                            .flex()
                            .gap(px(space::MD))
                            .min_w_0()
                            .child(text(name.clone(), t.ink).truncate())
                            .child(text(mac.clone(), t.ink_muted).flex_shrink_0()),
                    );
                }
            }
            if let Some(peer) = self.selected_ble()
                && let Some(draft) = self.draft(&peer)
            {
                details = details.child(draft.monitor_controls(&peer, en, busy, t, cx));
                if !draft.standard {
                    details = details.child(draft.fields(
                        en,
                        busy,
                        t,
                        details_width(panel_grid(ui.workspace_width, k), k).is_none(),
                    ));
                }
            }
            if let Some(hint) = ble_hint(
                self.scan.selected.is_some(),
                self.selected_ble().is_some(),
                en,
            ) {
                details = details.child(text(hint, t.ink_muted));
            }
        } else {
            let profiles =
                ui.mock.sessions.values().filter(|s| {
                    s.workspace_kind() == k && s.network.is_some() && !s.hidden_tcp_peer
                });
            count = profiles.clone().count();
            for s in profiles {
                let id = s.id;
                rows = rows.child(
                    crate::ui::regular_button(Button::new(format!("session-{id}")))
                        .ghost()
                        .label(s.name().to_owned())
                        .on_click(crate::JanusApp::window_listener(
                            cx,
                            move |app, _, _, cx| {
                                app.devices_ui.select_tab(k, Some(id));
                                cx.notify();
                            },
                        )),
                );
            }
            if let Some(e) = ui.editors.get(&(k, 0)) {
                let rows: &[usize] = if k == "mqtt" { &[2, 1, 1] } else { &[2] };
                details = e.parameter_rows(
                    details,
                    tcp_entry_grid
                        .unwrap_or_else(|| form_grid(panel_grid(ui.workspace_width, k).width())),
                    rows,
                    busy,
                    en,
                    t,
                );
            }
            if k == "tcp" {
                footer = footer.child(
                    crate::ui::regular_button(Button::new("network-echo"))
                        .label(w("本机回显测试", "Local echo test"))
                        .disabled(busy)
                        .on_click(crate::JanusApp::window_listener(
                            cx,
                            move |app, _, _, cx| app.connect_network(route, true, cx),
                        )),
                );
            }
        }
        footer = footer.child(div().flex_1()).child(text(
            if en {
                result_count(count)
            } else {
                format!("{count} 项")
            },
            t.ink_muted,
        ));
        let reset = crate::ui::regular_button(Button::new("network-reset"))
            .label(if k == "ble" {
                w("清空结果", "Clear results")
            } else {
                w("恢复默认", "Reset defaults")
            })
            .disabled(busy)
            .on_click(crate::JanusApp::window_listener(
                cx,
                move |app, _, window, cx| {
                    if let Some(net) = &mut app.devices_ui.network {
                        if k == "ble" && !net.scan.busy {
                            net.scan = Scan::default();
                        } else if k != "ble" && !net.busy.contains(&route) {
                            net.errors.remove(&route);
                            app.devices_ui.editors.insert((k, 0), editor(k, window, cx));
                        }
                        cx.notify();
                    }
                },
            ));
        let action = crate::ui::regular_button(Button::new("network-connect"))
            .label(if self.busy.contains(&route) {
                w("连接中…", "Connecting…")
            } else {
                w("连接", "Connect")
            })
            .with_variant(ButtonVariant::Primary)
            .disabled(
                busy || k == "ble"
                    && (self.selected_ble().is_none()
                        || self
                            .selected_ble()
                            .and_then(|p| self.draft(&p))
                            .is_some_and(|d| d.standard && !d.monitor_ready())),
            )
            .on_click(crate::JanusApp::window_listener(
                cx,
                move |app, _, _, cx| app.connect_network(route, false, cx),
            ));
        (page, details, rows, footer, reset, action, notice)
    }
}

// Reject address-shaped names even when supplied by an advertising device.
fn recording_name(raw: &str) -> Option<&str> {
    let name = raw.trim();
    if name.is_empty()
        || name.len() > 512
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
    {
        return None;
    }
    let mut hex = 0;
    for word in name.split([' ', '_', '-']) {
        let token = word.to_ascii_lowercase();
        if ["uid", "uuid", "bluetoothle"]
            .iter()
            .any(|p| token.starts_with(p))
            || ["mac", "id", "serial"]
                .iter()
                .any(|&k| word.eq_ignore_ascii_case(k))
        {
            return None;
        }
        if word.bytes().all(|c| c.is_ascii_hexdigit()) {
            hex += word.len();
            if hex >= 12 {
                return None;
            }
        } else {
            hex = 0;
        }
    }
    Some(name)
}
#[cfg(test)]
mod tests {
    use super::*;
    use janus_services::{Boundary, Packet};

    #[test]
    fn gatt_label_uses_the_actual_characteristic() {
        assert_eq!(gatt_label(0x0000ffe1_0000_1000_8000_00805f9b34fb), "FFE1");
        assert_eq!(gatt_label(0x00000004_0000_1000_8000_00805f9b34fb), "0004");
        assert_eq!(
            gatt_label(0x00012345_0000_1000_8000_00805f9b34fb),
            "00012345"
        );
        assert_eq!(
            gatt_label(0x12340000_0000_1111_2222_333344445555),
            "12340000000011112222333344445555"
        );
    }
    #[test]
    fn ble_details_only_report_unavailable_selection() {
        assert_eq!(ble_hint(false, false, false), None);
        assert_eq!(ble_hint(false, false, true), None);
        for en in [false, true] {
            assert_eq!(ble_hint(true, true, en), None);
            assert!(ble_hint(true, false, en).is_some());
        }
    }

    fn fixture(ui: &mut DeviceWorkspace, id: u64, k: &'static str) -> SessionKey {
        let key = SessionKey {
            session_id: id,
            epoch: 7,
        };
        let mut s = Session::new(id, k, 0);
        s.hardware = true;
        s.epoch = key.epoch;
        s.network = Some(Link::new(key, format!("live-{id}")));
        ui.mock.sessions.insert(id, s);
        key
    }
    #[test]
    fn ble_footer_only_reports_the_current_session_and_nonzero_errors() {
        let mut ui = DeviceWorkspace::default();
        fixture(&mut ui, 7, "ble");
        fixture(&mut ui, 8, "ble");
        let s = ui.mock.sessions.get_mut(&7).unwrap();
        s.online = true;
        let link = s.network.as_mut().unwrap();
        link.gatt_session = Some(ble_terminal::GattSession::new(vec![], None, None, 1));
        let gh = link.gh.get_or_insert_default();
        gh.notifications = 5;
        gh.frames = 3;
        assert_eq!(ble_footer(s, false), " · 订阅失败 1 · 通知 5 · 帧 3");
        s.network.as_mut().unwrap().gh.as_mut().unwrap().crc = 2;
        assert!(ble_footer(s, true).contains("CRC errors 2"));
        s.online = false;
        assert!(ble_footer(s, false).is_empty());
        s.online = true;
        s.epoch += 1;
        assert!(ble_footer(s, true).is_empty());
        assert!(ble_footer(&ui.mock.sessions[&8], true).is_empty());
    }
    #[test]
    fn mqtt_footer_reports_history_without_zero_or_other_session_counters() {
        let mut ui = DeviceWorkspace::default();
        fixture(&mut ui, 1, "mqtt");
        let s = ui.mock.sessions.get_mut(&1).unwrap();
        assert_eq!(mqtt_footer(s, false), "RX 缓存 0 条 · 累计 0 条");
        let snap = &mut s.network.as_mut().unwrap().view.snapshot;
        snap.cached_rx = 3;
        snap.total_rx = 6;
        s.network.as_mut().unwrap().view.snapshot.evicted = 4;
        assert_eq!(mqtt_footer(s, false), "RX 缓存 3 条 · 累计 6 条");
        s.epoch += 1;
        assert!(mqtt_footer(s, true).is_empty());
    }
    #[test]
    fn udp_observe_keeps_sources_empty_packets_and_exact_session() {
        let mut ui = DeviceWorkspace::default();
        let key = fixture(&mut ui, 17, "udp");
        let packet = |direction, source: &str, bytes: Vec<u8>| TransportEvent::Data {
            packet: Packet {
                timestamp: Instant::now(),
                direction,
                route: janus_services::Route::UdpPeer(source.parse().unwrap()),
                boundary: Boundary::Datagram,
                payload: bytes.into(),
                mqtt_qos: None,
                retain: false,
            },
            request_id: None,
        };
        assert!(ui.observe_network(key, packet(Direction::Rx, "127.0.0.1:11", vec![])));
        assert!(ui.observe_network(key, packet(Direction::Rx, "127.0.0.1:12", vec![0, 255])));
        assert!(ui.observe_network(key, packet(Direction::Tx, "127.0.0.1:13", vec![])));
        assert!(!ui.observe_network(
            SessionKey {
                epoch: key.epoch + 1,
                ..key
            },
            packet(Direction::Rx, "127.0.0.1:14", vec![1])
        ));
        let s = &ui.mock.sessions[&17];
        assert_eq!((s.rx_messages, s.rx, s.tx_packets, s.tx), (2, 2, 1, 0));
        assert_eq!(s.lines.len(), 3);
        assert_eq!(s.lines[0].route, "127.0.0.1:11");
        assert_eq!(s.lines[1].data, vec![0, 255]);
        assert_eq!(s.lines[2].route, "127.0.0.1:13");
        assert!(s.lines[2].data.is_empty());
        assert!(!s.can_send());
        assert!(ui.mcp_tcp_sessions().is_empty());
        ui.select_tab("tcp", Some(17));
        assert_eq!(ui.active_terminal_id("tcp"), Some(17));
        assert_eq!(ui.tabs("tcp", Language::English).len(), 1);
        ui.close_tab("tcp", 17);
        assert!(!ui.mock.sessions.contains_key(&17));
    }

    fn packet(dir: Direction) -> TransportEvent {
        TransportEvent::Data {
            packet: Packet {
                timestamp: Instant::now(),
                direction: dir,
                route: janus_services::Route::Topic("dev/42".into()),
                boundary: Boundary::Message,
                payload: vec![0, 0xff, 42].into(),
                mqtt_qos: None,
                retain: true,
            },
            request_id: None,
        }
    }
    #[test]
    fn clean_close_is_not_an_error_or_a_filter_on_received_payloads() {
        let mut ui = DeviceWorkspace::default();
        for (id, reason, previous, expected) in [
            (1, "closed", None, None),
            (2, "closed", Some("send failed"), Some("send failed")),
            (3, "link lost", None, Some("link lost")),
        ] {
            let key = fixture(&mut ui, id, "ble");
            let mut data = packet(Direction::Rx);
            if let TransportEvent::Data { packet, .. } = &mut data {
                packet.payload = b"closed".to_vec().into();
                packet.route = janus_services::Route::Gatt {
                    service: 1,
                    characteristic: 2,
                };
            }
            assert!(ui.observe_network(key, data));
            ui.mock
                .sessions
                .get_mut(&id)
                .unwrap()
                .network
                .as_mut()
                .unwrap()
                .error = previous.map(str::to_owned);
            assert!(ui.observe_network(
                key,
                TransportEvent::Closed {
                    reason: reason.into()
                }
            ));
            let session = &ui.mock.sessions[&id];
            assert!(!session.online);
            assert_eq!(session.network.as_ref().unwrap().error.as_deref(), expected);
            assert_eq!(session.lines[0].data, b"closed");
        }
    }

    #[test]
    fn selected_mqtt_version_preserves_tcp_and_tls_without_downgrading() {
        let build = |version| MqttConnect {
            keep_alive: 0,
            mqtt5_session_expiry: 0,
            options: Mqtt311Options::new("fixture").unwrap(),
            clean: true,
            recovery: false,
            version,
            websocket_path: None,
        };
        let tcp = || NetworkTarget::MqttTcp {
            host: "localhost".into(),
            port: 1883,
            client_id: "fixture".into(),
        };
        let tls = || NetworkTarget::MqttTls {
            host: "localhost".into(),
            port: 8883,
            client_id: "fixture".into(),
            ca: "ca.pem".into(),
        };
        assert!(matches!(
            build(MqttVersion::V311).target(tcp()),
            Ok(NetworkTarget::MqttTcpConfigured { port: 1883, .. })
        ));
        assert!(matches!(
            build(MqttVersion::V311).target(tls()),
            Ok(NetworkTarget::MqttTlsConfigured { port: 8883, .. })
        ));
        assert!(matches!(
            build(MqttVersion::V5).target(tcp()),
            Ok(NetworkTarget::Mqtt5TcpConfigured { port: 1883, .. })
        ));
        assert!(
            matches!(build(MqttVersion::V5).target(tls()), Ok(NetworkTarget::Mqtt5TlsConfigured { port: 8883, ca, .. }) if ca == std::path::Path::new("ca.pem"))
        );
        assert!(
            build(MqttVersion::V5)
                .target(NetworkTarget::LocalEcho)
                .is_err()
        );
    }

    #[test]
    fn mqtt_websocket_path_and_tls_are_explicit_without_raw_fallback() {
        let config = |path: &str| MqttConnect {
            keep_alive: 0,
            mqtt5_session_expiry: 0,
            options: Mqtt311Options::new("fixture").unwrap(),
            clean: true,
            recovery: false,
            version: MqttVersion::V5,
            websocket_path: Some(path.into()),
        };
        let raw = || NetworkTarget::MqttTcp {
            host: "[::1]".into(),
            port: 9001,
            client_id: "fixture".into(),
        };
        assert!(matches!(
            config("/mqtt").target(raw()),
            Ok(NetworkTarget::MqttWebSocketConfigured { port:9001, path, ca:None, version:MqttVersion::V5, .. })
            if path=="/mqtt"
        ));
        assert!(config("").target(raw()).is_err());
        assert!(config("/mqtt?token=secret").target(raw()).is_err());
        let ca = std::path::PathBuf::from("fixture.pem");
        let tls = NetworkTarget::MqttTls {
            host: "[::1]".into(),
            port: 9002,
            client_id: "fixture".into(),
            ca: ca.clone(),
        };
        assert!(matches!(config("/edge").target(tls),
            Ok(NetworkTarget::MqttWebSocketConfigured { port:9002, path, ca:Some(saved), .. })
            if path=="/edge" && saved==ca));
        let mut a = defaults("mqtt");
        let mut b = a.clone();
        a.host = "[::1]".into();
        b.host = "0:0:0:0:0:0:0:1".into();
        assert!(same_mqtt_identity(&a, &b));
    }

    #[test]
    fn mqtt_recovery_changes_only_on_transitions_and_blocks_new_actions() {
        let key = SessionKey {
            session_id: 1,
            epoch: 7,
        };
        let mut link = Link::new(key, "fixture".into());
        link.mqtt_clean_session = false;
        assert!(!link.mqtt_high_qos());
        assert!(!link.update_mqtt_recovery(true, false));
        assert!(link.mqtt_actions_allowed(false));
        link.mqtt_recovery_enabled = true;
        assert!(link.mqtt_high_qos());
        assert!(!link.mqtt_actions_allowed(false));
        assert!(link.update_mqtt_recovery(true, false));
        assert!(!link.update_mqtt_recovery(true, false));
        assert!(!link.mqtt_actions_allowed(true));
        assert!(link.repeat_destination("mqtt", "fixture/topic").is_none());
        assert!(link.update_mqtt_recovery(true, true));
        assert!(link.mqtt_actions_allowed(true));
        assert!(link.repeat_destination("mqtt", "fixture/topic").is_some());
        assert!(link.update_mqtt_recovery(true, false));
        assert!(link.update_mqtt_recovery(false, false));
        assert!(!link.mqtt_recovering);
    }

    #[test]
    fn repeat_mqtt_requires_exact_topic_and_preserves_explicit_retain_and_json() {
        let mut ui = DeviceWorkspace::default();
        fixture(&mut ui, 1, "mqtt");
        let link = ui
            .mock
            .sessions
            .get_mut(&1)
            .unwrap()
            .network
            .as_mut()
            .unwrap();
        for invalid in ["", "  ", "+", "a/#", "a\0b"] {
            assert!(link.repeat_destination("mqtt", invalid).is_none());
        }
        link.view.retain = true;
        link.view.json = true;
        let (_, route, retain, json) = link.repeat_destination("mqtt", "a/b").unwrap();
        assert_eq!(route, janus_services::Route::Topic("a/b".into()));
        assert!(retain && json);
        assert!(link.repeat_destination("ble", "a/b").is_none());
        assert!(link.repeat_destination("unknown", "a/b").is_none());
        let s = ui.mock.sessions.get_mut(&1).unwrap();
        s.applied = "old/+/topic".into();
        s.eol = 0;
        assert_eq!(
            s.validated_payload_for_topic(s.epoch, "{}", "new/topic")
                .unwrap(),
            b"{}"
        );
        for (text, topic) in [("", "new/topic"), ("{}", "#"), ("{}", "")] {
            assert!(s.validated_payload_for_topic(s.epoch, text, topic).is_err());
        }
        assert_eq!(s.applied, "old/+/topic");
        s.online = false;
        assert!(
            s.validated_payload_for_topic(s.epoch, "{}", "new/topic")
                .is_err()
        );
    }

    #[test]
    fn ble_log_defaults_to_all_and_filters_by_service_and_characteristic() {
        use janus_services::ble::{Channel, Path};
        let mut ui = DeviceWorkspace::default();
        let key = fixture(&mut ui, 2, "ble");
        let a = Path {
            service: 100,
            characteristic: 3,
        };
        let b = Path {
            service: 200,
            characteristic: 3,
        };
        let s = ui.mock.sessions.get_mut(&2).unwrap();
        s.online = true;
        s.stamp = false;
        s.network.as_mut().unwrap().gatt_session = Some(ble_terminal::GattSession::new(
            [a, b]
                .map(|path| Channel {
                    path,
                    notify: true,
                    write: true,
                    write_without_response: false,
                })
                .into(),
            Some(a),
            Some(a),
            0,
        ));
        let link = s.network.as_mut().unwrap();
        assert_eq!(link.repeat_destination("ble", "").unwrap().1, a.into());
        link.gatt_session.as_mut().unwrap().tx = Some(b);
        assert_eq!(link.repeat_destination("ble", "").unwrap().1, b.into());
        for (path, direction, payload) in [
            (a, Direction::Rx, b"alpha".to_vec()),
            (b, Direction::Rx, b"beta".to_vec()),
            (b, Direction::Tx, b"write".to_vec()),
        ] {
            assert!(ui.observe_network(
                key,
                TransportEvent::Data {
                    packet: Packet {
                        route: path.into(),
                        direction,
                        timestamp: Instant::now(),
                        boundary: Boundary::Message,
                        payload: payload.into(),
                        mqtt_qos: None,
                        retain: false,
                    },
                    request_id: None,
                }
            ));
        }
        let s = ui.mock.sessions.get_mut(&2).unwrap();
        assert_eq!(log_filter(s, ""), None);
        assert_ne!(s.lines[0].route, s.lines[1].route);
        s.pause();
        s.network
            .as_mut()
            .unwrap()
            .gatt_session
            .as_mut()
            .unwrap()
            .filter = vec![b];
        assert_eq!(log_filter(s, ""), Some(vec![1, 2]));
        assert_eq!(log_filter(s, "tx"), Some(vec![2]));
        assert_eq!(log_filter(s, "alpha"), Some(vec![]));
        let set_rx = |s: &mut Session, paths| {
            let link = s.network.as_mut().unwrap();
            link.gatt_session.as_mut().unwrap().filter = paths;
        };
        set_rx(s, vec![a]);
        assert_eq!(log_filter(s, ""), Some(vec![0, 2]));
        set_rx(s, vec![a, b]);
        assert_eq!(log_filter(s, ""), Some(vec![0, 1, 2]));
        assert_eq!(log_filter(s, "beta"), Some(vec![1]));
        s.rx_only = true;
        assert_eq!(log_filter(s, ""), Some(vec![0, 1]));
        set_rx(s, vec![b]);
        assert_eq!(log_filter(s, ""), Some(vec![1]));
        set_rx(s, vec![]);
        s.rx_only = false;
        assert_eq!(log_filter(s, ""), None);
        assert_eq!(s.lines.len(), 3);
    }
    #[test]
    fn recording_uses_original_device_name_not_caption_endpoint_or_identifier() {
        let mut ui = DeviceWorkspace::default();
        for (id, kind, name, expected) in [
            (1, "ble", "GH3220_Nordic", "GH3220_Nordic"),
            (2, "mqtt", "采集站 A", "采集站 A"),
            (3, "tcp", "Local fixture", ""),
        ] {
            let key = fixture(&mut ui, id, kind);
            assert_eq!(ui.recording_name(key), "");
            let s = ui.mock.sessions.get_mut(&id).unwrap();
            s.online = true;
            s.network.as_mut().unwrap().recording_alias = Some(name.into());
            assert_eq!(ui.recording_name(key), expected);
            assert_eq!(
                ui.recording_name(SessionKey {
                    epoch: key.epoch + 1,
                    ..key
                }),
                ""
            );
        }
        for v in [
            "BLE · GH3220_Nordic #1",
            "00:11:22:33:44:55",
            "AA-BB-CC-DD-EE-FF",
            "Sensor_001122334455",
            "UID_1234",
            "UID12345",
            "BLE-uuid12345",
            "00112233-4455-6677-8899-AABBCCDDEEFF",
            "127.0.0.1:9000",
            "host.local",
            "",
        ] {
            assert_eq!(recording_name(v), None, "{v}");
        }
    }
    #[test]
    fn mqtt_identity_normalizes_dns_and_numeric_ports_not_client_case() {
        let a = defaults("mqtt");
        let mut b = a.clone();
        b.host = " BROKER.EMQX.IO. ".into();
        b.port = "08883".into();
        assert!(same_mqtt_identity(&a, &b));
        b.port = "1883".into();
        assert!(!same_mqtt_identity(&a, &b));
        b.port = a.port.clone();
        b.client = a.client.to_ascii_uppercase();
        assert!(!same_mqtt_identity(&a, &b));
    }
    #[test]
    fn hardware_tabs_isolate_epochs_keep_binary_and_never_invent_receipts() {
        let mut ui = DeviceWorkspace::default();
        let a = fixture(&mut ui, 2, "mqtt");
        let b = fixture(&mut ui, 3, "mqtt");
        fixture(&mut ui, 4, "tcp");
        ui.select_tab("mqtt", Some(3));
        assert_eq!(
            ui.tabs("mqtt", Language::English),
            vec![(2, "live-2".into()), (3, "live-3".into())]
        );
        assert!(!ui.observe_network(SessionKey { epoch: 6, ..a }, packet(Direction::Rx)));
        assert!(ui.observe_network(a, packet(Direction::Rx)));
        assert!(ui.observe_network(b, packet(Direction::Tx)));
        let s = &ui.mock.sessions[&2];
        assert_eq!((s.rx, s.tx), (3, 0));
        assert_eq!(s.lines[0].data, [0, 255, 42]);
        assert!(s.lines[0].route.contains("dev/42") && s.lines[0].route.contains("retain"));
        let s = &ui.mock.sessions[&3];
        assert_eq!((s.rx, s.tx), (0, 3));
        assert!(s.receipt.is_empty());
        assert_eq!(ui.active_tab("mqtt"), Some(3));
        assert!(ui.mock.sessions[&4].lines.is_empty());
    }
    #[test]
    fn operation_notice_observes_exact_pending_command_once_and_preserves_route() {
        use crate::operation_notice::NoticeScope;
        let mut ui = DeviceWorkspace::default();
        let key = fixture(&mut ui, 1, "mqtt");
        let other = fixture(&mut ui, 2, "mqtt");
        ui.mock
            .sessions
            .get_mut(&1)
            .unwrap()
            .network
            .as_mut()
            .unwrap()
            .pending
            .insert(8, "sensor/1".into());
        let error = janus_transports::TransportError::Operation("fixture failed".into());
        let ack = TransportEvent::CommandCompleted {
            request_id: 8,
            result: Err(error),
        };
        assert!(ui.transport_failure_notice(other, &ack).is_none());
        assert!(
            ui.transport_failure_notice(
                SessionKey {
                    epoch: key.epoch + 1,
                    ..key
                },
                &ack
            )
            .is_none()
        );
        let (scope, detail) = ui.transport_failure_notice(key, &ack).unwrap();
        assert_eq!(scope, NoticeScope::Tab(Route::Mqtt, key.session_id));
        assert!(detail.contains("fixture failed"));
        assert!(ui.observe_network(key, ack.clone()));
        assert!(ui.transport_failure_notice(key, &ack).is_none());
        assert_eq!(
            ui.mock.sessions[&1]
                .network
                .as_ref()
                .unwrap()
                .error
                .as_deref(),
            Some(detail.as_str())
        );
        assert!(
            ui.mock.sessions[&2]
                .network
                .as_ref()
                .unwrap()
                .error
                .is_none()
        );
        assert!(
            ui.transport_failure_notice(
                key,
                &TransportEvent::Closed {
                    reason: "closed".into()
                }
            )
            .is_none()
        );
    }

    #[test]
    fn network_attempts_are_queued_even_with_same_error_and_bounded() {
        let mut net = Network::default();
        net.record_error(Route::Tcp, UiNotice::InvalidConnection);
        net.record_error(Route::Tcp, UiNotice::InvalidConnection);
        assert_eq!(net.pending_errors.len(), 2);
        for _ in 0..100 {
            net.record_error(Route::Rtt, UiNotice::RttUsbInvalid);
        }
        assert_eq!(net.pending_errors.len(), 32);
        assert_eq!(net.grouped_errors, 70);
        assert!(matches!(
            net.errors.get(&Route::Rtt),
            Some(UiNotice::RttUsbInvalid)
        ));
    }

    #[test]
    fn suback_and_close_are_correlated_without_cross_session_fallback() {
        let mut ui = DeviceWorkspace::default();
        let key = fixture(&mut ui, 1, "mqtt");
        let other = fixture(&mut ui, 2, "mqtt");
        ui.mock
            .sessions
            .get_mut(&1)
            .unwrap()
            .network
            .as_mut()
            .unwrap()
            .pending
            .insert(8, "sensor/1".into());
        let ack = TransportEvent::CommandCompleted {
            request_id: 8,
            result: Ok(()),
        };
        assert!(!ui.observe_network(other, ack.clone()));
        assert!(ui.observe_network(key, ack.clone()));
        assert!(!ui.observe_network(key, ack));
        // L2 alone owns the confirmed list. Command completion clears the local request, never invents a subscription.
        assert!(
            ui.mock.sessions[&1]
                .network
                .as_ref()
                .unwrap()
                .pending
                .is_empty()
        );
        assert!(ui.observe_network(
            key,
            TransportEvent::Closed {
                reason: "eof".into()
            }
        ));
        assert!(!ui.observe_network(key, packet(Direction::Rx)));
        let s = &ui.mock.sessions[&1];
        assert!(
            !s.online
                && !s.can_send()
                && s.network
                    .as_ref()
                    .unwrap()
                    .view
                    .snapshot
                    .subscriptions
                    .is_empty()
        );
        ui.mock
            .sessions
            .get_mut(&2)
            .unwrap()
            .network
            .as_mut()
            .unwrap()
            .close_tab = true;
        assert!(ui.observe_network(
            other,
            TransportEvent::Closed {
                reason: "closed".into()
            }
        ));
        assert!(!ui.mock.sessions.contains_key(&2));
    }
    #[test]
    fn connection_notice_follows_the_display_language_without_changing_target() {
        let mut draft = defaults_with_route("tcp", || None);
        draft.port = "0".into();
        let notice = target("tcp", &draft, "", false)
            .err()
            .expect("invalid connection target");
        assert_eq!(notice.localized(false), "端口：1–65535");
        assert_eq!(notice.localized(true), "Port: 1–65535");
        assert_eq!(notice.localized(false), "端口：1–65535");
        draft.port = "9000".into();
        draft.host.clear();
        let notice = target("tcp", &draft, "", false)
            .err()
            .expect("invalid connection target");
        assert_eq!(notice.localized(false), "请输入主机名或 IP 地址");
        assert_eq!(notice.localized(true), "Enter a host name or IP address");
        let mut draft = defaults("mqtt");
        draft.tls = true;
        let notice = target("mqtt", &draft, "", false)
            .err()
            .expect("invalid connection target");
        assert_eq!(notice.localized(false), "TLS：请选择 CA 证书");
        assert_eq!(notice.localized(true), "TLS: Select a CA certificate");
        let retained = UiNotice::DeviceConnected;
        assert_eq!(retained.localized(false), "设备已连接");
        assert_eq!(retained.localized(true), "Device already connected");
        let diagnostic = UiNotice::Raw("adapter / 原始 COM6".into());
        assert_eq!(diagnostic.localized(false), diagnostic.localized(true));
    }
    #[test]
    fn tcp_initial_and_reset_target_is_editable_route_address() {
        let mut draft = defaults_with_route("tcp", || Some([192, 168, 10, 33].into()));
        assert!(matches!(
            target("tcp", &draft, "", false),
            Ok(NetworkTarget::TcpHost { host, port: 9000 }) if host == "192.168.10.33"
        ));
        draft.host = "example.invalid".into();
        draft.port = "9033".into();
        assert!(matches!(
            target("tcp", &draft, "", false),
            Ok(NetworkTarget::TcpHost { host, port: 9033 }) if host == "example.invalid"
        ));
        draft.port = "0".into();
        assert!(target("tcp", &draft, "", false).is_err());
        assert_eq!(
            defaults_with_route("tcp", || Some([10, 0, 0, 7].into())).host,
            "10.0.0.7"
        );
        let empty = defaults_with_route("tcp", || None);
        assert!(empty.host.is_empty());
        assert!(target("tcp", &empty, "", false).is_err());
        assert_eq!(
            defaults_with_route("mqtt", || panic!("unexpected route lookup")).host,
            "broker.emqx.io"
        );
    }
    #[test]
    fn rtt_bridge_accepts_custom_port_but_not_host_or_invalid_port() {
        assert_eq!(
            rtt_bridge_endpoint(" 29800 ").unwrap().to_string(),
            "127.0.0.1:29800"
        );
        assert_eq!(
            rtt_bridge_endpoint(&RTT_BRIDGE_PORT.to_string())
                .unwrap()
                .port(),
            19021
        );
        for input in [
            "",
            "0",
            "65536",
            "-1",
            "127.0.0.1:19021",
            "example.com:1234",
        ] {
            assert!(
                matches!(rtt_bridge_endpoint(input), Err(UiNotice::PortRange)),
                "{input}"
            );
        }
    }

    #[test]
    fn configuration_is_inert_and_accepts_tcp_hostnames_and_remote_addresses() {
        let mut p = defaults("tcp");
        for host in ["127.0.0.1", "192.0.2.1", "office.example.invalid", "[::1]"] {
            p.host = host.into();
            assert!(matches!(
                target("tcp", &p, "", false),
                Ok(NetworkTarget::TcpHost { host: actual, .. }) if actual == host
            ));
        }
        assert!(matches!(
            target("tcp", &p, "", true),
            Ok(NetworkTarget::LocalEcho)
        ));
        let mut p = defaults("mqtt");
        p.client = "设备-A_12345678901234567890123".into();
        assert!(target("mqtt", &p, "", false).is_err());
        assert!(matches!(
            target("mqtt", &p, "example.crt", false),
            Ok(NetworkTarget::MqttTls { .. })
        ));
        p.tls = false;
        assert!(matches!(
            target("mqtt", &p, "", false),
            Ok(NetworkTarget::MqttTcp { .. })
        ));
        assert!(exact("设备/数据"));
        for value in ["", "a/+", "#", "a\0b"] {
            assert!(!exact(value));
        }
    }
}

#[cfg(test)]
mod driver_diagnostic_ui_tests {
    use super::*;
    use janus_core::diagnostic::DriverStatus::*;
    #[test]
    fn driver_hints_are_exact_and_bilingual() {
        for status in [Missing, Incompatible, Compatible, Busy, Unknown] {
            let en = rtt_driver_hint(status, true).unwrap();
            let zh = rtt_driver_hint(status, false).unwrap();
            assert_ne!(en, zh);
            assert!(!en.contains("install automatically"));
        }
        assert!(rtt_driver_hint(NotApplicable, true).is_none());
        assert!(
            rtt_driver_hint(Missing, true)
                .unwrap()
                .contains("No driver is installed")
        );
        assert!(
            rtt_driver_hint(Incompatible, true)
                .unwrap()
                .contains("may affect SEGGER tools")
        );
        assert!(
            rtt_driver_hint(Incompatible, true)
                .unwrap()
                .contains("compatible installed SEGGER software")
        );
        assert!(
            rtt_driver_hint(Incompatible, true)
                .unwrap()
                .contains("does not change drivers")
        );
        assert!(
            rtt_driver_hint(Unknown, true)
                .unwrap()
                .contains("could not be identified")
        );
    }
}
