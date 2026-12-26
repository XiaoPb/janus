use crate::ui::NeutralOutline as _;
use crate::{JanusApp, Language, ServiceMode, ui::design::space, ui::regular_button};
use gpui_kit::base::Disableable;
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    switch::Switch,
};
use gpui_kit::{ClipboardItem, Context, Div, IntoElement, ParentElement, Styled, div, px};
use hyper::StatusCode;
use janus_services::{
    AppEvent, Control, SendRequest, SerialLineControl, SessionKey, TransportEvent, TransportState,
};
use janus_tools::{
    mcp_client_config::LocalMcpClient,
    mcp_local_auth::{ClientId, Decision, LocalAuth},
    mcp_local_http::{Call, Listener, Reply},
    mcp_local_rpc::LocalRpc,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    num::NonZeroU16,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};

mod automation;
mod connection;
mod mqtt;
mod protocol;
mod store;
mod typed;
#[cfg(test)]
mod typed_fixture;

const PORT: u16 = 37387;
const MAX_BYTES: usize = 2048;
const MAX_REQUESTS: usize = 32;
const MAX_DEVICE_GRANTS_PER_CLIENT: usize = 8;
type Grants = Arc<Mutex<LocalAuth>>;
enum Message {
    Online,
    Failed,
    Trust(ClientId),
    Rpc(
        ClientId,
        u64,
        Call,
        oneshot::Sender<Result<Reply, StatusCode>>,
    ),
}

struct Pending {
    client: ClientId,
    id: u64,
    until: Instant,
    state: &'static str,
    lines: Option<janus_services::SerialLineStatus>,
    udp_payload: Option<Vec<u8>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Uart,
    Tcp,
    Udp {
        local: std::net::SocketAddr,
        peer: Option<std::net::SocketAddr>,
    },
    Modbus {
        mode: janus_services::ModbusMode,
        writable: bool,
    },
    Rtt {
        writable: bool,
    },
    Ble {
        rx: janus_services::ble::Path,
        tx: janus_services::ble::Path,
        mode: janus_services::ble::WriteMode,
    },
    Mqtt {
        rx: String,
        tx: String,
    },
}
impl Scope {
    fn domain(&self) -> &'static str {
        match self {
            Self::Uart => "uart",
            Self::Tcp => "tcp",
            Self::Udp { .. } => "udp",
            Self::Modbus { .. } => "modbus",
            Self::Rtt { .. } => "rtt",
            Self::Ble { .. } => "ble",
            Self::Mqtt { .. } => "mqtt",
        }
    }

    /// A local session/binding that happens to share a device ID is not an
    /// authorization to a different transport family (especially UDP).
    fn accepts_boundary(&self, boundary: janus_services::Boundary) -> bool {
        use janus_services::Boundary;
        match self {
            Self::Uart | Self::Tcp | Self::Rtt { .. } | Self::Modbus { .. } => {
                boundary == Boundary::Stream
            }
            Self::Udp { .. } => boundary == Boundary::Datagram,
            Self::Ble { .. } => boundary == Boundary::Notification,
            Self::Mqtt { .. } => boundary == Boundary::Message,
        }
    }

    fn special(&self) -> bool {
        matches!(self, Self::Udp { .. } | Self::Modbus { .. })
    }

    fn receive(&self, packet: &janus_services::Packet) -> bool {
        use janus_services::{Boundary, Route};
        match self {
            Self::Modbus { .. } => false,
            Self::Udp { peer, .. } => {
                packet.boundary == Boundary::Datagram
                    && matches!(packet.route, Route::UdpPeer(source) if peer.map_or(source.ip().is_loopback(), |expected| expected == source))
            }
            Self::Uart | Self::Tcp | Self::Rtt { .. } => {
                packet.route == Route::Default && packet.boundary == Boundary::Stream
            }
            Self::Ble { rx, .. } => {
                packet.route == Route::from(*rx) && packet.boundary == Boundary::Notification
            }
            Self::Mqtt { rx, .. } => {
                matches!(&packet.route, Route::Topic(topic) if topic == rx)
                    && packet.boundary == Boundary::Message
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Capability {
    Receive,
    Send,
    SerialLines,
    Connections,
    Udp,
    ModbusRead,
    ModbusWrite,
    ModbusSimulator,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Permissions {
    receive: bool,
    send: bool,
    serial_lines: bool,
    connections: bool,
    #[serde(default)]
    udp: bool,
    #[serde(default)]
    modbus_read: bool,
    #[serde(default)]
    modbus_write: bool,
    #[serde(default)]
    modbus_simulator: bool,
}
impl Permissions {
    fn allows(self, tool: &str) -> bool {
        match tool {
            "devices_list" => self.receive || self.send || self.serial_lines || self.connections,
            "connection_profiles" | "connection_open" | "connection_poll" | "connection_close" => {
                self.connections
            }
            "uart_status" | "uart_read" | "tcp_status" | "tcp_read" | "ble_status" | "ble_read"
            | "mqtt_status" | "mqtt_read" | "rtt_status" | "rtt_read" => self.receive,
            "uart_send" | "tcp_send" | "tcp_poll" | "ble_send" | "ble_poll" | "mqtt_send"
            | "mqtt_poll" | "rtt_send" | "rtt_poll" => self.send,
            "uart_get_lines" | "uart_set_line" => self.serial_lines,
            "uart_poll" => self.send || self.serial_lines,
            "udp_status" | "udp_read" => self.connections && self.udp && self.receive,
            "udp_send" | "udp_poll" => self.connections && self.udp && self.send,
            "modbus_read" | "modbus_status" => {
                self.connections && self.modbus_read && self.receive && self.send
            }
            "modbus_prepare_write" | "modbus_write_status" | "modbus_cancel_write" => {
                self.connections && self.modbus_write && self.receive && self.send
            }
            "modbus_simulator_start"
            | "modbus_simulator_status"
            | "modbus_simulator_page"
            | "modbus_simulator_set_local"
            | "modbus_simulator_stop" => self.connections && self.modbus_simulator,
            _ => false,
        }
    }
    fn get(self, capability: Capability) -> bool {
        match capability {
            Capability::Receive => self.receive,
            Capability::Send => self.send,
            Capability::SerialLines => self.serial_lines,
            Capability::Connections => self.connections,
            Capability::Udp => self.udp,
            Capability::ModbusRead => self.modbus_read,
            Capability::ModbusWrite => self.modbus_write,
            Capability::ModbusSimulator => self.modbus_simulator,
        }
    }
    fn set(&mut self, capability: Capability, enabled: bool) {
        match capability {
            Capability::Receive => self.receive = enabled,
            Capability::Send => self.send = enabled,
            Capability::SerialLines => self.serial_lines = enabled,
            Capability::Connections => self.connections = enabled,
            Capability::Udp => self.udp = enabled,
            Capability::ModbusRead => self.modbus_read = enabled,
            Capability::ModbusWrite => self.modbus_write = enabled,
            Capability::ModbusSimulator => self.modbus_simulator = enabled,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    TrustedOnly,
    ReadOnly,
    Debugging,
    Advanced,
}
impl Level {
    const ALL: [Self; 4] = [
        Self::TrustedOnly,
        Self::ReadOnly,
        Self::Debugging,
        Self::Advanced,
    ];

    fn permissions(self) -> Permissions {
        Permissions {
            receive: !matches!(self, Self::TrustedOnly),
            send: matches!(self, Self::Debugging | Self::Advanced),
            connections: matches!(self, Self::Debugging | Self::Advanced),
            serial_lines: self == Self::Advanced,
            udp: false,
            modbus_read: false,
            modbus_write: false,
            modbus_simulator: false,
        }
    }

    fn label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::TrustedOnly, false) => "仅信任",
            (Self::TrustedOnly, true) => "Trusted only",
            (Self::ReadOnly, false) => "只读",
            (Self::ReadOnly, true) => "Read only",
            (Self::Debugging, false) => "联调",
            (Self::Debugging, true) => "Device debugging",
            (Self::Advanced, false) => "高级",
            (Self::Advanced, true) => "Advanced",
        }
    }
}

#[derive(Default)]
struct RouteState {
    permissions: Permissions,
    binding: Option<SessionKey>,
    scope: Scope,
    bound_at: Option<Instant>,
    owned: bool,
    recent: VecDeque<u8>,
    udp: typed::Datagrams,
    protocol: Option<protocol::Access>,
    mqtt_protocol: Option<protocol::MqttDecoder>,
    mqtt_generation: u64,
    mqtt_receive: Option<mqtt::Receive>,
    run: Option<automation::Run>,
    protocol_seed: Option<janus_services::StreamBinding>,
    requests: Vec<Pending>,
}

struct DeviceGrant {
    id: u32,
    label: String,
    route: RouteState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direct {
    SerialDiscovery,
    Uart,
    BleDiscovery,
    Ble,
    Tcp,
    Mqtt,
    Public,
    Receive,
    Send,
    Lines,
    Protocol,
    ProtocolQuery,
    Automation,
    Rtt,
    Udp,
    ModbusRead,
    ModbusWrite,
    ModbusSimulator,
}

impl Direct {
    const ALL: [Self; 18] = [
        Self::SerialDiscovery,
        Self::Uart,
        Self::BleDiscovery,
        Self::Ble,
        Self::Tcp,
        Self::Mqtt,
        Self::Public,
        Self::Receive,
        Self::Send,
        Self::Lines,
        Self::Protocol,
        Self::ProtocolQuery,
        Self::Automation,
        Self::Rtt,
        Self::Udp,
        Self::ModbusRead,
        Self::ModbusWrite,
        Self::ModbusSimulator,
    ];

    const fn bit(self) -> u32 {
        1 << self as u8
    }

    fn label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::SerialDiscovery, false) => "发现串口",
            (Self::SerialDiscovery, true) => "Discover serial ports",
            (Self::Uart, false) => "打开串口",
            (Self::Uart, true) => "Open serial ports",
            (Self::BleDiscovery, false) => "扫描 BLE",
            (Self::BleDiscovery, true) => "Scan BLE",
            (Self::Ble, false) => "连接 BLE",
            (Self::Ble, true) => "Connect BLE",
            (Self::Tcp, false) => "连接 TCP",
            (Self::Tcp, true) => "Connect TCP",
            (Self::Mqtt, false) => "连接 MQTT",
            (Self::Mqtt, true) => "Connect MQTT",
            (Self::Public, false) => "连接公网",
            (Self::Public, true) => "Connect to public networks",
            (Self::Receive, false) => "读取主动连接",
            (Self::Receive, true) => "Read direct connections",
            (Self::Send, false) => "向主动连接发送",
            (Self::Send, true) => "Send on direct connections",
            (Self::Lines, false) => "控制主动连接的串口线路",
            (Self::Lines, true) => "Control direct serial lines",
            (Self::Protocol, false) => "绑定与读取协议",
            (Self::Protocol, true) => "Bind and read protocols",
            (Self::ProtocolQuery, false) => "发送只读协议查询",
            (Self::ProtocolQuery, true) => "Send read-only protocol queries",
            (Self::Automation, false) => "运行设备自动化",
            (Self::Automation, true) => "Run device automation",
            (Self::Rtt, false) => "访问已连接的 RTT",
            (Self::Rtt, true) => "Access connected RTT sessions",
            (Self::Udp, false) => "UDP 数据报",
            (Self::Udp, true) => "UDP datagrams",
            (Self::ModbusRead, false) => "Modbus 只读查询",
            (Self::ModbusRead, true) => "Modbus read-only requests",
            (Self::ModbusWrite, false) => "Modbus 写入（逐次确认）",
            (Self::ModbusWrite, true) => "Modbus writes (confirm each)",
            (Self::ModbusSimulator, false) => "Modbus 本地模拟器",
            (Self::ModbusSimulator, true) => "Modbus local simulator",
        }
    }

    fn route_permissions(mask: u32, mut global: Permissions) -> Permissions {
        global.receive &= mask & Self::Receive.bit() != 0;
        global.send &= mask & Self::Send.bit() != 0;
        global.serial_lines &= mask & Self::Lines.bit() != 0;
        global.udp &= mask & Self::Udp.bit() != 0;
        global.modbus_read &= mask & Self::ModbusRead.bit() != 0;
        global.modbus_write &= mask & Self::ModbusWrite.bit() != 0;
        global.modbus_simulator &= mask & Self::ModbusSimulator.bit() != 0;
        global
    }

    fn tool(name: &str) -> Option<Self> {
        Some(match name {
            "uart_discover" => Self::SerialDiscovery,
            "uart_open" => Self::Uart,
            "ble_scan" | "ble_scan_results" => Self::BleDiscovery,
            "ble_open" | "ble_characteristics" | "ble_inspect" | "ble_inspect_result" => Self::Ble,
            "tcp_open" | "rfc2217_open" => Self::Tcp,
            "mqtt_open" => Self::Mqtt,
            "rtt_discover" | "rtt_attach" => Self::Rtt,
            "udp_open" => Self::Udp,
            "modbus_rtu_open" | "modbus_tcp_open" => Self::ModbusRead,
            "modbus_rtu_write_open" | "modbus_tcp_write_open" => Self::ModbusWrite,
            _ => return None,
        })
    }
}

struct DirectScan {
    id: u32,
    pending: Option<std::sync::mpsc::Receiver<Option<Vec<janus_services::ScanDevice>>>>,
    cancel: Option<janus_services::BleScanCancel>,
    rows: Vec<janus_services::ScanDevice>,
    failed: bool,
    deadline: Instant,
}

struct DirectInspect {
    id: u32,
    result: std::sync::mpsc::Receiver<Option<Vec<janus_services::ble::Channel>>>,
    deadline: Instant,
}

struct LocalMqttLogin {
    profile: janus_services::MqttProfile,
    username: String,
    password: Option<String>,
}

struct TrustedClient {
    id: ClientId,
    number: usize,
    devices: Vec<DeviceGrant>,
    profiles: Vec<connection::Profile>,
    direct: u32,
    scan: Option<DirectScan>,
    inspect: Option<DirectInspect>,
    mqtt_login: Option<Arc<LocalMqttLogin>>,
    simulator: Option<typed::SimulatorLease>,
    simulator_generation: u64,
}

impl TrustedClient {
    fn invalidate_protocol(&mut self, data: bool) {
        for d in &mut self.devices {
            if let Some(protocol) = d.route.protocol.as_mut() {
                protocol.invalidate(data);
            }
            if data {
                d.route.mqtt_protocol = None;
            }
        }
    }

    fn retire_direct_subscriptions(&mut self) {
        let mut retired = Vec::new();
        self.profiles.retain(|p| {
            let stop = p.direct == Some(Direct::Mqtt) && p.target.has_mqtt_subscription();
            if stop && let Some((id, _)) = p.job.as_ref().and_then(|j| j.handle) {
                retired.push(id);
            }
            !stop
        });
        self.devices.retain(|d| !retired.contains(&d.id));
    }

    fn retire_special_on_permission_loss(&mut self, before: Permissions, after: Permissions) {
        if !after.connections || !after.modbus_simulator {
            self.simulator = None;
        }
        let mut retired = Vec::new();
        self.profiles.retain(|profile| {
            let stop = match &profile.target {
                connection::Target::Udp(config, _) => {
                    !after.connections
                        || !after.udp
                        || (before.receive && !after.receive)
                        || (config.peer.is_some() && before.send && !after.send)
                }
                connection::Target::ModbusUart(_, writable)
                | connection::Target::ModbusTcp(_, _, _, writable) => {
                    !after.connections
                        || (if *writable {
                            !after.modbus_write
                        } else {
                            !after.modbus_read
                        })
                        || !after.receive
                        || !after.send
                }
                _ => false,
            };
            if stop && let Some((id, _)) = profile.job.as_ref().and_then(|j| j.handle) {
                retired.push(id);
            }
            !stop
        });
        self.devices.retain(|d| !retired.contains(&d.id));
    }

    fn reset_routes(&mut self, global: Permissions) {
        for device in &mut self.devices {
            let direct = matches!(device.route.scope, Scope::Rtt { .. })
                || self.profiles.iter().any(|p| {
                    p.direct.is_some()
                        && p.job
                            .as_ref()
                            .and_then(|job| job.handle)
                            .is_some_and(|(id, _)| id == device.id)
                });
            let mut effective = if direct {
                Direct::route_permissions(self.direct, global)
            } else {
                global
            };
            if let Scope::Rtt { writable } = device.route.scope {
                effective.send &= writable;
                effective.serial_lines = false;
            }
            device.route.reset_buffers(effective);
        }
    }
}

#[derive(Default)]
pub(crate) struct Resident {
    permissions: Permissions,
    grants: Option<Grants>,
    shutdown: Option<oneshot::Sender<()>>,
    rpc: LocalRpc,
    enabled: bool,
    failed: bool,
    clients: Vec<TrustedClient>,
    editing: Option<ClientId>,
    next_device: u32,
    next_profile: u32,
    next_scan: u32,
    next_ble_radio_use: Option<Instant>,
    next_client: usize,
    binding_cycle: Arc<AtomicU64>,
    trust_in_progress: bool,
    store: Option<store::Store>,
    storage_failed: bool,
}
impl Resident {
    pub(crate) fn has_rtt_grant(&self, key: janus_services::SessionKey) -> bool {
        self.clients.iter().any(|client| {
            client.devices.iter().any(|device| {
                device.route.binding == Some(key) && matches!(device.route.scope, Scope::Rtt { .. })
            })
        })
    }

    #[cfg(windows)]
    pub(crate) fn busy_for_restart(&self) -> bool {
        self.enabled || self.shutdown.is_some() || self.trust_in_progress
    }
    #[cfg(windows)]
    pub(crate) fn running(&self) -> bool {
        self.enabled && self.grants.is_some()
    }

    #[cfg(windows)]
    pub(crate) fn waiting_for_trust(&self) -> bool {
        self.trust_in_progress
    }

    pub(crate) fn stop(&mut self) {
        if let Some(stop) = self.shutdown.take() {
            let _ = stop.send(());
        }
        *self = Self::default();
    }

    fn snapshot(&self, auth: &LocalAuth) -> store::Snapshot {
        store::Snapshot {
            schema_version: store::SCHEMA_VERSION,
            enabled: true,
            permissions: self.permissions,
            clients: auth
                .records()
                .map(|record| store::Client {
                    direct: self
                        .clients
                        .iter()
                        .find(|c| c.id == record.id())
                        .map_or(0, |c| c.direct),
                    record: record.clone(),
                })
                .collect(),
        }
    }

    fn save_snapshot(&mut self, snapshot: &store::Snapshot) -> bool {
        let saved = self
            .store
            .as_ref()
            .is_some_and(|store| store.write(snapshot).is_ok());
        self.storage_failed = !saved;
        saved
    }

    fn persist_edit(&mut self, edit: impl FnOnce(&mut store::Snapshot)) -> bool {
        let Some(grants) = self.grants.clone() else {
            return false;
        };
        let Ok(auth) = grants.lock() else {
            return false;
        };
        let mut snapshot = self.snapshot(&auth);
        edit(&mut snapshot);
        self.save_snapshot(&snapshot)
    }

    fn suspend_client(&mut self, id: ClientId) {
        self.rpc.revoke_client(id);
        if let Some(client) = self.clients.iter_mut().find(|c| c.id == id) {
            client.profiles.clear();
            client.devices.clear();
            client.scan = None;
            client.inspect = None;
            client.mqtt_login = None;
            client.simulator = None;
        }
        self.binding_cycle.fetch_add(1, Ordering::AcqRel);
    }

    fn set_capability(&mut self, capability: Capability, enabled: bool) {
        let mut permissions = self.permissions;
        permissions.set(capability, enabled);
        self.set_permissions(permissions);
    }

    fn set_permissions(&mut self, permissions: Permissions) {
        if self.permissions == permissions {
            return;
        }
        let drop_owned = self.permissions.connections && !permissions.connections;
        let drop_subscriptions = self.permissions.receive && !permissions.receive;
        let drop_query = self.permissions.send && !permissions.send;
        let previous = self.permissions;
        self.permissions = permissions;
        for client in &mut self.clients {
            client.retire_special_on_permission_loss(
                Direct::route_permissions(client.direct, previous),
                Direct::route_permissions(client.direct, permissions),
            );
        }
        if drop_owned {
            for client in &mut self.clients {
                client.profiles.clear();
                client.scan = None;
                client.inspect = None;
                client.devices.retain(|device| !device.route.owned);
            }
        }
        for client in &mut self.clients {
            if drop_subscriptions {
                client.retire_direct_subscriptions();
            }
            if drop_subscriptions || drop_query {
                client.invalidate_protocol(drop_subscriptions);
            }
            client.reset_routes(permissions);
        }
        self.binding_cycle.fetch_add(1, Ordering::AcqRel);
    }

    fn admit_client(&mut self, id: ClientId) {
        if self.clients.iter().any(|c| c.id == id) {
            return;
        }
        self.next_client += 1;
        self.clients.push(TrustedClient {
            id,
            number: self.next_client,
            devices: Vec::new(),
            profiles: Vec::new(),
            direct: 0,
            scan: None,
            inspect: None,
            mqtt_login: None,
            simulator: None,
            simulator_generation: 0,
        });
        if self.editing.is_none() {
            self.editing = Some(id);
        }
    }

    fn toggle_direct(&mut self, owner: ClientId, direct: Direct) {
        if self.editing != Some(owner) || !self.permissions.connections {
            return;
        }
        let Some(client) = self.clients.iter_mut().find(|c| c.id == owner) else {
            return;
        };
        let bit = direct.bit();
        let was_on = client.direct & bit != 0;
        let previous = Direct::route_permissions(client.direct, self.permissions);
        client.direct ^= bit;
        client.retire_special_on_permission_loss(
            previous,
            Direct::route_permissions(client.direct, self.permissions),
        );
        if was_on {
            if matches!(direct, Direct::BleDiscovery | Direct::Ble) {
                // The scan sender is bounded. A cancelled result cannot be reused.
                client.scan = None;
                client.inspect = None;
            }
            if direct == Direct::Mqtt {
                client.mqtt_login = None;
            }
            let mut retired = Vec::new();
            client.profiles.retain(|p| {
                let drop = p.direct == Some(direct)
                    || (direct == Direct::Public && p.direct.is_some() && p.target.needs_public());
                if drop && let Some((id, _)) = p.job.as_ref().and_then(|j| j.handle) {
                    retired.push(id);
                }
                !drop
            });
            client.devices.retain(|d| {
                !retired.contains(&d.id)
                    && !(direct == Direct::Rtt && matches!(d.route.scope, Scope::Rtt { .. }))
            });
        }
        if was_on && direct == Direct::Receive {
            client.retire_direct_subscriptions();
        }
        if was_on && direct == Direct::Automation {
            for device in &mut client.devices {
                device.route.run = None;
            }
        }
        if matches!(direct, Direct::Receive | Direct::Send | Direct::Lines) {
            client.reset_routes(self.permissions);
        }
        if was_on
            && matches!(
                direct,
                Direct::Protocol | Direct::ProtocolQuery | Direct::Receive | Direct::Send
            )
        {
            client.invalidate_protocol(matches!(direct, Direct::Protocol | Direct::Receive));
        }
        self.binding_cycle.fetch_add(1, Ordering::AcqRel);
    }

    fn set_mqtt_login(&mut self, owner: ClientId, login: Option<LocalMqttLogin>) {
        if self.editing != Some(owner) || !self.permissions.connections {
            return;
        }
        let Some(client) = self
            .clients
            .iter_mut()
            .find(|c| c.id == owner && c.direct & Direct::Mqtt.bit() != 0)
        else {
            return;
        };
        client.mqtt_login = login.map(Arc::new);
        let mut retired = Vec::new();
        client.profiles.retain(|p| {
            if p.direct == Some(Direct::Mqtt) && p.target.has_mqtt_login() {
                if let Some((id, _)) = p.job.as_ref().and_then(|j| j.handle) {
                    retired.push(id);
                }
                false
            } else {
                true
            }
        });
        client.devices.retain(|d| !retired.contains(&d.id));
        self.binding_cycle.fetch_add(1, Ordering::AcqRel);
    }

    #[cfg(test)]
    fn toggle_device(&mut self, owner: ClientId, key: SessionKey, label: String, scope: Scope) {
        if self.editing != Some(owner) {
            return;
        }
        let Some(client) = self.clients.iter_mut().find(|c| c.id == owner) else {
            return;
        };
        if let Some(i) = client
            .devices
            .iter()
            .position(|d| d.route.binding == Some(key) && d.route.scope == scope)
        {
            client.devices.remove(i);
        } else {
            if client.devices.len() >= MAX_DEVICE_GRANTS_PER_CLIENT {
                return;
            }
            let Some(id) = self.next_device.checked_add(1) else {
                return;
            };
            self.next_device = id;
            client.devices.push(DeviceGrant {
                id,
                label,
                route: RouteState::new(key, scope, self.permissions),
            });
        }
        self.binding_cycle.fetch_add(1, Ordering::AcqRel);
    }

    #[cfg(test)]
    fn toggle_profile(&mut self, owner: ClientId, target: connection::Target) {
        if self.editing != Some(owner) || !self.permissions.connections || !target.valid() {
            return;
        }
        let Some(client) = self.clients.iter_mut().find(|c| c.id == owner) else {
            return;
        };
        if let Some(i) = client.profiles.iter().position(|p| p.target == target) {
            if let Some((id, _)) = client.profiles.remove(i).job.and_then(|job| job.handle) {
                client.devices.retain(|device| device.id != id);
            }
        } else {
            if client.profiles.len() >= MAX_DEVICE_GRANTS_PER_CLIENT {
                return;
            }
            let Some(id) = self.next_profile.checked_add(1) else {
                return;
            };
            self.next_profile = id;
            client.profiles.push(connection::Profile {
                id,
                target,
                job: None,
                direct: None,
            });
        }
        self.binding_cycle.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn expire_pending_connections(&mut self) {
        self.expire_pending_connections_at(janus_core::time::try_unix_now_ms());
    }
    fn expire_pending_connections_at(&mut self, wall_ms: Option<u64>) {
        // This runs from the app's background entity tick and before each
        // timer/automation scheduler tick, independent of window rendering.
        // A silent client must stop submitting new operations at expiry too.
        // Dropping its route/run lease cancels future writes; transport writes
        // already admitted can still settle. Do not revoke other owners.
        if let Some(grants) = self.grants.clone() {
            let expired = {
                let auth = grants.lock().ok();
                self.clients
                    .iter()
                    .filter(|client| {
                        let active = !client.profiles.is_empty()
                            || !client.devices.is_empty()
                            || client.scan.is_some()
                            || client.inspect.is_some()
                            || client.mqtt_login.is_some()
                            || client.simulator.is_some()
                            || self.rpc.has_client_sessions(client.id);
                        active
                            && !auth
                                .as_ref()
                                .is_some_and(|auth| auth.is_trusted_at(client.id, wall_ms))
                    })
                    .map(|client| client.id)
                    .collect::<Vec<_>>()
            };
            // Never hold the auth mutex while retiring owned devices.
            for owner in expired {
                self.suspend_client(owner);
            }
        }
        for p in self.clients.iter_mut().flat_map(|c| &mut c.profiles) {
            if p.job.as_ref().is_some_and(connection::Job::expired) {
                p.job = None;
            }
        }
        for client in &mut self.clients {
            client
                .profiles
                .retain(|p| p.direct.is_none() || p.job.is_some());
        }
    }

    pub(crate) fn observe(&mut self, event: &AppEvent) {
        let AppEvent::Transport {
            session,
            event: detail,
            ..
        } = event
        else {
            return;
        };
        if matches!(
            detail,
            TransportEvent::Closing | TransportEvent::Closed { .. }
        ) {
            let mut removed = false;
            for client in &mut self.clients {
                let before = client.devices.len();
                client.devices.retain(|d| d.route.binding != Some(*session));
                removed |= client.devices.len() != before;
                for profile in &mut client.profiles {
                    if profile
                        .job
                        .as_ref()
                        .and_then(|job| job.handle)
                        .is_some_and(|(_, key)| key == *session)
                    {
                        profile.job = None;
                    }
                }
            }
            if removed {
                self.binding_cycle.fetch_add(1, Ordering::AcqRel);
            }
            return;
        }
        for device in self.clients.iter_mut().flat_map(|c| &mut c.devices) {
            device.route.observe(event);
        }
    }
}
impl RouteState {
    fn new(key: SessionKey, scope: Scope, permissions: Permissions) -> Self {
        Self {
            binding: Some(key),
            scope,
            bound_at: Some(Instant::now()),
            permissions,
            ..Self::default()
        }
    }

    fn reset_buffers(&mut self, permissions: Permissions) {
        self.run = None;
        self.permissions = permissions;
        self.recent.clear();
        self.udp = typed::Datagrams::default();
        self.requests.clear();
        self.bound_at = self.binding.map(|_| Instant::now());
    }

    fn mqtt_rx_active(&self) -> bool {
        self.mqtt_receive
            .as_ref()
            .is_none_or(mqtt::Receive::allows_ingress)
    }

    pub(crate) fn observe(&mut self, event: &AppEvent) {
        if let AppEvent::Transport { session, event, .. } = event
            && self.binding == Some(*session)
        {
            if let Some(rx) = &mut self.mqtt_receive {
                rx.observe(event);
            }
            match event {
                TransportEvent::Data { packet, .. }
                    if self.permissions.receive
                        && packet.direction == janus_core::Direction::Rx
                        && self.scope.receive(packet)
                        && self.mqtt_rx_active()
                        && self.bound_at.is_some_and(|at| packet.timestamp >= at) =>
                {
                    if matches!(self.scope, Scope::Udp { .. }) {
                        self.udp.push(packet);
                        return;
                    }
                    if let Some(decoder) = &mut self.mqtt_protocol {
                        decoder.observe(packet);
                    }
                    let packet_scope = matches!(self.scope, Scope::Ble { .. } | Scope::Mqtt { .. });
                    if packet_scope {
                        self.recent.clear();
                        // A characteristic notification or MQTT message is never spliced or silently truncated.
                        if packet.payload.len() > MAX_BYTES {
                            return;
                        }
                    }
                    let data = &packet.payload[packet.payload.len().saturating_sub(MAX_BYTES)..];
                    let excess = (self.recent.len() + data.len()).saturating_sub(MAX_BYTES);
                    self.recent.drain(..excess);
                    self.recent.extend(data);
                }
                TransportEvent::Closing | TransportEvent::Closed { .. } => {
                    self.binding = None;
                    self.bound_at = None;
                    self.mqtt_protocol = None;
                    self.mqtt_receive = None;
                    self.run = None;
                    self.recent.clear();
                    self.udp = typed::Datagrams::default();
                    self.requests.clear();
                }
                TransportEvent::Data {
                    packet,
                    request_id: Some(id),
                } if packet.direction == janus_core::Direction::Tx => {
                    if let Some(p) = self.requests.iter_mut().find(|p| p.id == *id) {
                        if let Scope::Udp { peer, .. } = self.scope {
                            if p.state != "pending"
                                || packet.boundary != janus_services::Boundary::Datagram
                                || !matches!((peer, &packet.route), (Some(expected), janus_services::Route::UdpPeer(actual)) if expected == *actual)
                                || p.udp_payload.as_deref() != Some(packet.payload.as_ref())
                            {
                                return;
                            }
                        }
                        p.state = "completed";
                    }
                }
                TransportEvent::SendFailed { request_id, .. } => {
                    if let Some(p) = self.requests.iter_mut().find(|p| p.id == *request_id) {
                        if !matches!(self.scope, Scope::Udp { .. }) || p.state == "pending" {
                            p.state = "failed";
                        }
                    }
                }
                TransportEvent::SerialLinesRead { request_id, status } => {
                    if let Some(p) = self.requests.iter_mut().find(|p| p.id == *request_id) {
                        p.lines = Some(*status);
                    }
                }
                TransportEvent::CommandCompleted { request_id, result }
                    if !matches!(self.scope, Scope::Udp { .. }) =>
                {
                    if let Some(p) = self.requests.iter_mut().find(|p| p.id == *request_id) {
                        p.state = if result.is_ok() {
                            "completed"
                        } else {
                            "failed"
                        };
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
fn tools(permissions: Permissions) -> Value {
    tools_for(permissions, 0)
}

fn tools_for(permissions: Permissions, direct: u32) -> Value {
    let object = || json!({"type":"object","additionalProperties":false});
    let mut definitions = json!([
        {"name":"uart_status","description":"Read counters for the locally selected live UART session.", "inputSchema":object()},
        {"name":"uart_read","description":"Read up to 2048 bytes received after local UART selection, as hex.", "inputSchema":object()},
        {"name":"uart_send","description":"Submit hex bytes to the locally selected live UART session. A request ID is not a device acknowledgment.",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["hex"],"properties":{"hex":{"type":"string","minLength":2,"maxLength":4096}}}},
        {"name":"tcp_status","description":"Read counters for the locally selected TCP stream.", "inputSchema":object()},
        {"name":"tcp_read","description":"Read up to 2048 bytes received after local TCP stream selection, as hex.", "inputSchema":object()},
        {"name":"tcp_send","description":"Submit hex bytes to the locally selected TCP stream.",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["hex"],"properties":{"hex":{"type":"string","minLength":2,"maxLength":4096}}}},
        {"name":"tcp_poll","description":"Read completion of the caller's queued TCP operation.", "inputSchema":{
            "type":"object","additionalProperties":false,"required":["id"],"properties":{"id":{"type":"integer","minimum":0}}}},
        {"name":"uart_get_lines","description":"Queue a modem input line read; poll the returned request ID.", "inputSchema":object()},
        {"name":"uart_poll","description":"Read completion for your own queued request.", "inputSchema":{
            "type":"object","additionalProperties":false,"required":["id"],"properties":{"id":{"type":"integer","minimum":0}}}},
        {"name":"uart_set_line","description":"Submit an explicit DTR or RTS change to the locally selected live UART session.",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["line","level"],"properties":{"line":{"enum":["dtr","rts"]},"level":{"type":"boolean"}}}}
    ]).as_array().cloned().expect("array");
    if permissions.connections && direct & Direct::Rtt.bit() != 0 {
        definitions.extend([
            json!({"name":"rtt_status","description":"Read counters for an authorized RTT session.","inputSchema":object()}),
            json!({"name":"rtt_read","description":"Read buffered bytes from the primary Up channel.","inputSchema":object()}),
            json!({"name":"rtt_send","description":"Send hex bytes to the authorized Down channel.","inputSchema":{"type":"object","additionalProperties":false,"required":["hex"],"properties":{"hex":{"type":"string","minLength":2,"maxLength":4096}}}}),
            json!({"name":"rtt_poll","description":"Read completion for the caller's RTT send.","inputSchema":{"type":"object","additionalProperties":false,"required":["id"],"properties":{"id":{"type":"integer","minimum":1}}}}),
        ]);
    }
    for (prefix, name) in [("ble", "BLE"), ("mqtt", "MQTT")] {
        definitions.extend([
            json!({"name":format!("{prefix}_status"),"description":format!("Read the authorized {name} route's cached byte count."),"inputSchema":object()}),
            json!({"name":format!("{prefix}_read"),"description":format!("Read the last complete, locally authorized {name} packet as hex."),"inputSchema":object()}),
            json!({"name":format!("{prefix}_send"),"description":format!("Queue HEX bytes on the already authorized {name} TX route."),
                "inputSchema":{"type":"object","additionalProperties":false,"required":["hex"],"properties":{"hex":{"type":"string","minLength":2,"maxLength":4096}}}}),
            json!({"name":format!("{prefix}_poll"),"description":"Read completion of the caller's queued operation.",
                "inputSchema":{"type":"object","additionalProperties":false,"required":["id"],"properties":{"id":{"type":"integer","minimum":0}}}}),
        ]);
    }
    if let Some(tool) = definitions.iter_mut().find(|t| t["name"] == "mqtt_send") {
        tool["description"] = json!(
            "Queue HEX bytes on the authorized MQTT TX topic. Optional QoS and retain require a client-owned connection."
        );
        tool["inputSchema"]["properties"]["qos"] =
            json!({"type":"integer","minimum":0,"maximum":2});
        tool["inputSchema"]["properties"]["retain"] = json!({"type":"boolean","default":false});
    }
    // Existing single-device clients may omit the handle only when unambiguous.
    for tool in &mut definitions {
        tool["inputSchema"]["properties"]["device"] = json!({"type":"integer","minimum":1,"description":"Granted device handle from devices_list."});
    }
    definitions.push(json!({"name":"devices_list","description":"List this client's authorized live device routes and their handles.","inputSchema":object()}));
    definitions.push(json!({"name":"connection_profiles","description":"List the connection profiles locally approved for this client, even while disconnected.","inputSchema":object()}));
    for (name, description) in [
        (
            "connection_open",
            "Start connecting using one previously approved profile.",
        ),
        (
            "connection_poll",
            "Poll the approved profile. On success returns the new device handle.",
        ),
        (
            "connection_close",
            "Cancel a pending open or close only the connection created by this client.",
        ),
    ] {
        definitions.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"required":["profile"],"properties":{"profile":{"type":"integer","minimum":1}}}}));
    }
    definitions.retain(|tool| {
        tool["name"]
            .as_str()
            .is_some_and(|name| permissions.allows(name))
    });
    if permissions.connections {
        definitions.extend(direct_tools(direct));
        definitions.extend(protocol::tools(permissions, direct));
        definitions.extend(automation::tools(permissions, direct));
        definitions.extend(mqtt::tools(permissions, direct));
        definitions.extend(typed::tools(permissions, direct));
    }
    Value::Array(definitions)
}
fn direct_tools(mask: u32) -> Vec<Value> {
    let string = || json!({"type":"string"});
    let number = |min: u64, max: u64| json!({"type":"integer","minimum":min,"maximum":max});
    let tool = |name: &str, description: &str, required: &[&str], properties: Value| {
        json!({"name":name,"description":description,"inputSchema":{
            "type":"object","additionalProperties":false,"required":required,"properties":properties
        }})
    };
    [
        tool("uart_discover", "Enumerate serial ports on this computer.", &[], json!({})),
        tool("rtt_discover", "Find RTT sessions already opened by the local Janus operator; does not scan probes.", &[], json!({})),
        tool("rtt_attach", "Authorize this client to use an existing RTT session from rtt_discover. The operator retains ownership.", &["session"], json!({
            "session":number(1,9_007_199_254_740_991)
        })),
        tool("uart_open", "Open one enumerated serial port using the supplied settings.", &["port"], json!({
            "port":string(),"baud_rate":number(1,u32::MAX.into()),"data_bits":number(5,8),
            "parity":{"enum":["none","even","odd"]},"stop_bits":number(1,2),"flow_control":{"enum":["none","xon_xoff","rts_cts"]}
        })),
        tool("ble_scan", "Start a bounded local BLE scan.", &[], json!({"seconds":number(1,20)})),
        tool("ble_scan_results", "Check a scan from this client. Use the scan and result IDs to connect.", &["scan"], json!({"scan":number(1,u32::MAX.into())})),
        tool("ble_inspect", "Discover GATT characteristics of a scanned peer without subscribing or writing.", &["scan","peer"], json!({
            "scan":number(1,u32::MAX.into()),"peer":number(1,64)
        })),
        tool("ble_inspect_result", "Get the result of this client's GATT discovery.", &["inspection"], json!({"inspection":number(1,u32::MAX.into())})),
        tool("ble_open", "Connect to a result of your BLE scan. Blank UUIDs require an unambiguous RX and TX.", &["scan","peer"], json!({
            "scan":number(1,u32::MAX.into()),"peer":number(1,64),"rx_uuid":string(),"tx_uuid":string()
        })),
        tool("ble_characteristics", "List characteristic UUIDs and properties on your own connected BLE session.", &["device"], json!({"device":number(1,u32::MAX.into())})),
        tool("tcp_open", "Connect to one TCP endpoint by host or IP address.", &["host","port"], json!({
            "host":string(),"port":number(1,65_535)
        })),
        tool("rfc2217_open", "Open an RFC 2217 client data stream at an IP address or localhost.", &["host","port"], json!({
            "host":string(),"port":number(1,65_535),"baud_rate":number(1,u32::MAX.into()),
            "data_bits":number(5,8),"parity":{"enum":["none","even","odd"]},"stop_bits":number(1,2),"flow_control":{"enum":["none","xon_xoff","rts_cts"]}
        })),
        tool("mqtt_open", "Connect to one MQTT broker. Configure the exact topics used by this connection; TLS/WSS use a local saved profile.", &[], json!({
            "host":string(),"port":number(1,65_535),"profile_name":string(),
            "version":{"enum":["3.1.1","5"]},"ws_path":string(),"rx_topic":string(),"tx_topic":string(),"authenticated":{"type":"boolean"},"subscription":mqtt::subscription_schema()
        })),
    ].into_iter().filter(|t| {
        t["name"].as_str().and_then(Direct::tool).is_some_and(|group| mask & group.bit() != 0)
    }).collect()
}

fn direct_number<T>(
    args: &serde_json::Map<String, Value>,
    key: &str,
    default: Option<T>,
) -> Option<T>
where
    T: TryFrom<u64>,
{
    match args.get(key) {
        None => default,
        Some(value) => T::try_from(value.as_u64()?).ok(),
    }
}

fn direct_string<'a>(
    args: &'a serde_json::Map<String, Value>,
    key: &str,
    default: Option<&'a str>,
    max: usize,
) -> Option<&'a str> {
    let value = match args.get(key) {
        Some(v) => v.as_str()?,
        None => default?,
    };
    (value.len() <= max && !value.chars().any(char::is_control)).then_some(value)
}

fn direct_serial(
    args: &serde_json::Map<String, Value>,
    port: &str,
) -> Option<janus_services::ConnectParams> {
    let baud_rate = direct_number(args, "baud_rate", Some(115200_u32)).filter(|n| *n != 0)?;
    let data_bits = direct_number(args, "data_bits", Some(8_u8)).filter(|n| (5..=8).contains(n))?;
    let stop_bits = direct_number(args, "stop_bits", Some(1_u8)).filter(|n| (1..=2).contains(n))?;
    let parity = match direct_string(args, "parity", Some("none"), 4)? {
        "none" => janus_services::Parity::None,
        "even" => janus_services::Parity::Even,
        "odd" => janus_services::Parity::Odd,
        _ => return None,
    };
    let flow_control = janus_services::SerialFlowControl::from_wire_name(direct_string(
        args,
        "flow_control",
        Some("none"),
        8,
    )?)?;
    Some(janus_services::ConnectParams {
        port_name: port.to_owned(),
        baud_rate,
        data_bits,
        parity,
        stop_bits,
        flow_control,
    })
}

fn direct_topic(topic: &str) -> bool {
    !topic.contains(['+', '#']) && !topic.starts_with('$')
}

fn direct_channels(channels: Vec<janus_services::ble::Channel>) -> Vec<Value> {
    channels
        .into_iter()
        .take(128)
        .map(|c| {
            json!({
                "service_uuid":format!("{:032x}",c.path.service),
                "characteristic_uuid":format!("{:032x}",c.path.characteristic),
                "notify":c.notify,"write":c.write,"write_without_response":c.write_without_response
            })
        })
        .collect()
}

fn execute_direct(
    app: &mut JanusApp,
    client: ClientId,
    group: Direct,
    method: &str,
    args: Value,
) -> Value {
    let resident = &mut app.preferences.mcp_resident;
    if app.service.mode() != ServiceMode::Hardware || !resident.permissions.connections {
        return failure("Direct connection tools are disabled");
    }
    let Some(owner) = resident
        .clients
        .iter_mut()
        .find(|c| c.id == client && c.direct & group.bit() != 0)
    else {
        return failure("Capability not enabled for this client");
    };
    let Some(args) = args.as_object() else {
        return failure("Invalid arguments");
    };
    let only = |keys: &[&str]| args.keys().all(|key| keys.contains(&key.as_str()));
    let integer = |key| direct_number::<u32>(args, key, None).filter(|&n| n > 0);
    let optional = |key, max| direct_string(args, key, Some(""), max);
    let allow_public = owner.direct & Direct::Public.bit() != 0;
    let target = match method {
        "udp_open"
        | "modbus_rtu_open"
        | "modbus_tcp_open"
        | "modbus_rtu_write_open"
        | "modbus_tcp_write_open" => {
            if !typed::allowed(resident.permissions, owner.direct, method) {
                return failure("Typed connection capability disabled");
            }
            let target = match typed::target(method, args, allow_public) {
                Ok(target) => target,
                Err(error) => return failure(error),
            };
            if matches!(&target,connection::Target::Udp(config,_) if config.peer.is_none())
                && !Direct::route_permissions(owner.direct, resident.permissions).receive
            {
                return failure("UDP receive capability disabled");
            }
            if let connection::Target::ModbusUart(params, _) = &target {
                if !app
                    .service
                    .scan_serial_checked()
                    .is_ok_and(|ports| ports.iter().any(|p| p.port_name == params.port_name))
                {
                    return failure("Serial port not present in the local inventory");
                }
            }
            target
        }
        "rtt_discover" if args.is_empty() => {
            return output(
                json!({"sessions": app.devices_ui.mcp_rtt_sessions(&app.service).into_iter().map(|(key, name, writable)| {
                json!({"session": key.session_id, "name":name, "writable":writable})
            }).collect::<Vec<_>>()}),
            );
        }
        "rtt_attach" if args.len() == 1 => {
            let Some(session) = args.get("session").and_then(Value::as_u64) else {
                return failure("Choose an RTT session from rtt_discover");
            };
            let Some((key, label, writable)) = app
                .devices_ui
                .mcp_rtt_sessions(&app.service)
                .into_iter()
                .find(|(key, _, _)| key.session_id == session)
            else {
                return failure("RTT session unavailable");
            };
            if let Some(existing) = owner.devices.iter().find(|d| {
                d.route.binding == Some(key) && matches!(d.route.scope, Scope::Rtt { .. })
            }) {
                return output(json!({"device":existing.id}));
            }
            if owner.devices.len() >= MAX_DEVICE_GRANTS_PER_CLIENT {
                return failure("Device limit reached");
            }
            let Some(id) = resident.next_device.checked_add(1) else {
                return failure("Device ID exhausted");
            };
            resident.next_device = id;
            let mut effective = Direct::route_permissions(owner.direct, resident.permissions);
            effective.send &= writable;
            effective.serial_lines = false;
            owner.devices.push(DeviceGrant {
                id,
                label,
                route: RouteState::new(key, Scope::Rtt { writable }, effective),
            });
            return output(json!({"device":id}));
        }
        "uart_discover" if args.is_empty() => {
            let Ok(ports) = app.service.scan_serial_checked() else {
                return failure("Cannot enumerate serial ports");
            };
            return output(json!({"ports":ports.into_iter().take(128).map(|port| {
                json!({"port":port.port_name,"manufacturer":port.manufacturer,"product":port.product})
            }).collect::<Vec<_>>() }));
        }
        "uart_open"
            if only(&[
                "port",
                "baud_rate",
                "data_bits",
                "parity",
                "stop_bits",
                "flow_control",
            ]) =>
        {
            let Some(port) = direct_string(args, "port", None, 256) else {
                return failure("Invalid serial port");
            };
            let Some(serial) = direct_serial(args, port) else {
                return failure("Invalid serial parameters");
            };
            if !app
                .service
                .scan_serial_checked()
                .is_ok_and(|ports| ports.iter().any(|p| p.port_name == port))
            {
                return failure("Serial port not present in the local inventory");
            }
            connection::Target::Uart(serial)
        }
        "ble_scan" if only(&["seconds"]) => {
            if owner
                .scan
                .as_ref()
                .is_some_and(|scan| scan.pending.is_some() && Instant::now() < scan.deadline)
            {
                return failure("A scan is already running for this client");
            }
            let Some(seconds) =
                direct_number(args, "seconds", Some(10_u64)).filter(|s| (1..=20).contains(s))
            else {
                return failure("Invalid scan duration");
            };
            let Some(id) = resident.next_scan.checked_add(1) else {
                return failure("Scan ID exhausted");
            };
            if resident
                .next_ble_radio_use
                .is_some_and(|until| Instant::now() < until)
            {
                return failure("The MCP BLE scanner is busy");
            }
            let Ok((rx, cancel)) = janus_services::scan_ble_stream(Duration::from_secs(seconds))
            else {
                return failure("Cannot start local BLE scan");
            };
            let (tx, ready) = std::sync::mpsc::sync_channel(1);
            if std::thread::Builder::new()
                .name("janus-mcp-ble-scan".into())
                .spawn(move || {
                    let limit = Instant::now() + Duration::from_secs(seconds + 3);
                    while let Ok(event) =
                        rx.recv_timeout(limit.saturating_duration_since(Instant::now()))
                    {
                        if let janus_services::BleScanUpdate::Finished(result) = event {
                            let _ = tx.try_send(result.ok());
                            return;
                        }
                    }
                })
                .is_err()
            {
                return failure("Cannot start scan receiver");
            }
            resident.next_ble_radio_use = Some(Instant::now() + Duration::from_secs(seconds));
            resident.next_scan = id;
            owner.scan = Some(DirectScan {
                id,
                pending: Some(ready),
                cancel: Some(cancel),
                rows: Vec::new(),
                failed: false,
                deadline: Instant::now() + Duration::from_secs(seconds + 3),
            });
            return output(json!({"scan":id,"status":"scanning"}));
        }
        "ble_scan_results" if only(&["scan"]) => {
            let Some(scan) = owner
                .scan
                .as_mut()
                .filter(|s| Some(s.id) == integer("scan"))
            else {
                return failure("Unknown BLE scan");
            };
            if let Some(pending) = &scan.pending {
                match pending.try_recv() {
                    Ok(Some(rows)) => {
                        scan.rows = rows.into_iter().take(64).collect();
                        scan.pending = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) if Instant::now() < scan.deadline => {
                        return output(json!({"scan":scan.id,"status":"scanning"}));
                    }
                    _ => {
                        scan.failed = true;
                        scan.pending = None;
                    }
                }
                scan.cancel = None;
                scan.deadline = Instant::now() + Duration::from_secs(60);
            }
            if scan.failed || Instant::now() >= scan.deadline {
                return failure("BLE scan failed or expired");
            }
            let peers: Vec<_> = scan
                .rows
                .iter()
                .enumerate()
                .map(|(i, p)| json!({"peer":i+1,"name":p.name,"mac":p.mac,"rssi":p.rssi}))
                .collect();
            return output(json!({"scan":scan.id,"status":"complete","peers":peers}));
        }
        "ble_inspect" if only(&["scan", "peer"]) => {
            let Some(scan) = owner.scan.as_ref().filter(|s| {
                Some(s.id) == integer("scan")
                    && s.pending.is_none()
                    && !s.failed
                    && Instant::now() < s.deadline
            }) else {
                return failure("Poll the current BLE scan first");
            };
            let Some(peer) = integer("peer").and_then(|i| scan.rows.get(i as usize - 1)) else {
                return failure("Unknown BLE peer");
            };
            if owner
                .inspect
                .as_ref()
                .is_some_and(|i| Instant::now() < i.deadline)
                || resident
                    .next_ble_radio_use
                    .is_some_and(|until| Instant::now() < until)
            {
                return failure("The MCP BLE discovery worker is busy");
            }
            let Some(id) = resident.next_scan.checked_add(1) else {
                return failure("Inspection ID exhausted");
            };
            let Ok(reservation) = app.devices_ui.reserve_mcp_ble(peer) else {
                return failure("BLE peripheral unavailable or busy");
            };
            let peer = peer.clone();
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            if std::thread::Builder::new()
                .name("janus-mcp-gatt-inspect".into())
                .spawn(move || {
                    let result = peer.inspect_mcp_channels();
                    drop(reservation);
                    let _ = tx.try_send(result.ok());
                })
                .is_err()
            {
                return failure("Cannot start GATT discovery");
            }
            resident.next_scan = id;
            resident.next_ble_radio_use = Some(Instant::now() + Duration::from_secs(2));
            owner.inspect = Some(DirectInspect {
                id,
                result: rx,
                deadline: Instant::now() + Duration::from_secs(15),
            });
            return output(json!({"inspection":id,"status":"discovering"}));
        }
        "ble_inspect_result" if only(&["inspection"]) => {
            let Some(job) = owner
                .inspect
                .as_ref()
                .filter(|i| Some(i.id) == integer("inspection"))
            else {
                return failure("Unknown GATT inspection");
            };
            let result = job.result.try_recv();
            if matches!(result, Err(std::sync::mpsc::TryRecvError::Empty))
                && Instant::now() < job.deadline
            {
                return output(json!({"status":"discovering"}));
            }
            let expired = Instant::now() >= job.deadline;
            owner.inspect = None;
            if !expired && let Ok(Some(channels)) = result {
                return output(
                    json!({"status":"complete","characteristics":direct_channels(channels)}),
                );
            }
            return failure("GATT discovery failed or expired");
        }
        "ble_open" if only(&["scan", "peer", "rx_uuid", "tx_uuid"]) => {
            let Some(scan) = owner.scan.as_ref().filter(|s| {
                Some(s.id) == integer("scan")
                    && s.pending.is_none()
                    && !s.failed
                    && Instant::now() < s.deadline
            }) else {
                return failure("Poll the current BLE scan first");
            };
            let Some(peer) = integer("peer").and_then(|n| scan.rows.get(n as usize - 1)) else {
                return failure("Unknown BLE peer");
            };
            let (Some(rx), Some(tx)) = (optional("rx_uuid", 36), optional("tx_uuid", 36)) else {
                return failure("Invalid BLE characteristic UUID");
            };
            connection::Target::Ble(peer.clone(), rx.to_owned(), tx.to_owned())
        }
        "ble_characteristics" if only(&["device"]) => {
            let Some(device) = owner.devices.iter().find(|d| {
                Some(d.id) == integer("device")
                    && d.route.owned
                    && matches!(d.route.scope, Scope::Ble { .. })
            }) else {
                return failure("Unknown owned BLE device");
            };
            let Some(key) = device.route.binding.filter(|key| {
                resident_lease_is_live(&owner.profiles, *key)
                    && app
                        .service
                        .live_session(*key)
                        .is_some_and(|v| v.state == TransportState::Open)
            }) else {
                return failure("BLE device is closed");
            };
            return output(
                json!({"characteristics":direct_channels(app.service.ble_channels(key))}),
            );
        }
        "tcp_open" if only(&["host", "port"]) => {
            let Some((host, scope)) = direct_string(args, "host", None, 253)
                .and_then(|h| connection::direct_host(h, allow_public))
            else {
                return failure("Use a permitted TCP host or address");
            };
            let Some(port) = direct_number::<u16>(args, "port", None).filter(|p| *p != 0) else {
                return failure("Invalid TCP port");
            };
            connection::Target::DirectTcp(host, port, scope)
        }
        "rfc2217_open"
            if only(&[
                "host",
                "port",
                "baud_rate",
                "data_bits",
                "parity",
                "stop_bits",
                "flow_control",
            ]) =>
        {
            let Some((host, _)) = direct_string(args, "host", None, 64)
                .and_then(|h| connection::direct_host(h, allow_public))
                .filter(|(h, _)| h.parse::<std::net::IpAddr>().is_ok())
            else {
                return failure("Use a permitted RFC 2217 IP address or localhost");
            };
            let Some(port) = direct_number::<u16>(args, "port", None).filter(|p| *p != 0) else {
                return failure("Invalid RFC 2217 port");
            };
            let Some(serial) = direct_serial(args, "RFC2217") else {
                return failure("Invalid serial parameters");
            };
            connection::Target::Rfc2217(host, port, serial)
        }
        "mqtt_open"
            if only(&[
                "host",
                "port",
                "profile_name",
                "version",
                "ws_path",
                "rx_topic",
                "tx_topic",
                "authenticated",
                "subscription",
            ]) =>
        {
            let (Some(rx), Some(tx)) = (optional("rx_topic", 256), optional("tx_topic", 256))
            else {
                return failure("Invalid MQTT topics");
            };
            if (rx.is_empty() && tx.is_empty()) || !direct_topic(rx) || !direct_topic(tx) {
                return failure("Use a nonempty exact publish or subscribe topic");
            }
            let effective = Direct::route_permissions(owner.direct, resident.permissions);
            if (!rx.is_empty() && !effective.receive) || (!tx.is_empty() && !effective.send) {
                return failure("Enable the corresponding MQTT receive or send permission");
            }
            let Some(name) = optional("profile_name", 128) else {
                return failure("Invalid profile name");
            };
            let mut profile = if !name.is_empty() {
                if args
                    .keys()
                    .any(|k| matches!(k.as_str(), "host" | "port" | "version" | "ws_path"))
                {
                    return failure("Do not override fields of a saved MQTT profile");
                }
                let mut matches = app
                    .devices_ui
                    .lua_mqtt_profiles()
                    .iter()
                    .filter(|p| p.name == name);
                let Some(profile) = matches.next() else {
                    return failure("Saved MQTT profile not found");
                };
                if matches.next().is_some() {
                    return failure("Ambiguous saved MQTT profile");
                }
                profile.clone()
            } else {
                let Some(host) = direct_string(args, "host", None, 253) else {
                    return failure("Specify an MQTT broker");
                };
                let Some(port) = direct_number::<u16>(args, "port", None).filter(|p| *p != 0)
                else {
                    return failure("Invalid MQTT port");
                };
                let version = match direct_string(args, "version", Some("3.1.1"), 5) {
                    Some("3.1.1") => janus_services::mqtt::MqttVersion::V311,
                    Some("5") => janus_services::mqtt::MqttVersion::V5,
                    _ => return failure("Invalid MQTT protocol version"),
                };
                let Some(path) = optional("ws_path", 768) else {
                    return failure("Invalid MQTT WebSocket path");
                };
                janus_services::MqttProfile {
                    host: host.to_owned(),
                    port,
                    plain_tcp: true,
                    protocol: version,
                    keep_alive: 30,
                    websocket_path: (!path.is_empty()).then(|| path.to_owned()),
                    ..Default::default()
                }
            };
            let Some((host, scope)) =
                connection::direct_host(&profile.host, allow_public && !profile.plain_tcp)
            else {
                return failure("Invalid broker host or public MQTT without TLS");
            };
            // DNS names remain intact for SNI and WebSocket authority. The
            // transport uses only resolved addresses permitted by the scope.
            if profile.plain_tcp {
                profile.host = host;
            }
            let login = match args.get("authenticated") {
                None | Some(Value::Bool(false)) => None,
                Some(Value::Bool(true)) if !name.is_empty() && !profile.plain_tcp => {
                    let Some(login) = owner
                        .mqtt_login
                        .as_ref()
                        .filter(|login| login.profile == profile)
                    else {
                        return failure("No local MQTT credentials granted for this TLS profile");
                    };
                    Some(login.clone())
                }
                _ => return failure("Authenticated MQTT requires the granted TLS profile"),
            };
            let subscription =
                match mqtt::Subscription::parse(rx, args.get("subscription"), profile.protocol) {
                    Ok(value) => value,
                    Err(message) => return failure(message),
                };
            connection::Target::Mqtt(Box::new(profile), subscription, tx.to_owned(), scope, login)
        }
        _ => return failure("Invalid direct connection arguments"),
    };
    register_direct(resident, &app.service, client, group, target, |target| {
        target.reserve_direct(&mut app.devices_ui)
    })
}

fn register_direct(
    resident: &mut Resident,
    service: &janus_services::AppService,
    client: ClientId,
    group: Direct,
    target: connection::Target,
    reserve: impl FnOnce(&connection::Target) -> Result<Option<Arc<()>>, &'static str>,
) -> Value {
    if !target.valid() {
        return failure("Invalid connection settings");
    }
    let Some(owner) = resident.clients.iter().find(|c| c.id == client) else {
        return failure("Client has no local grants");
    };
    if let Some(existing) = owner
        .profiles
        .iter()
        .find(|p| p.direct == Some(group) && p.target == target && p.job.is_some())
    {
        return output(
            json!({"profile":existing.id,"status":if existing.job.as_ref().is_some_and(|job| job.handle.is_some()) { "connected" } else { "connecting" }}),
        );
    }
    if owner.profiles.len() >= MAX_DEVICE_GRANTS_PER_CLIENT
        || owner.devices.len() >= MAX_DEVICE_GRANTS_PER_CLIENT
    {
        return failure("Connection limit reached");
    }
    if resident
        .clients
        .iter()
        .flat_map(|c| &c.profiles)
        .filter(|p| p.job.is_some())
        .count()
        >= connection::MAX_OPEN
    {
        return failure("Connection limit reached");
    }
    let Some(id) = resident.next_profile.checked_add(1) else {
        return failure("Connection ID exhausted");
    };
    let Ok(guard) = reserve(&target) else {
        return failure("Device unavailable or busy");
    };
    let Ok(job) = connection::Job::start_guarded(service, &target, guard) else {
        return failure("Unable to open connection");
    };
    resident.next_profile = id;
    if let Some(owner) = resident.clients.iter_mut().find(|c| c.id == client) {
        owner.profiles.push(connection::Profile {
            id,
            target,
            job: Some(job),
            direct: Some(group),
        });
    }
    output(json!({"profile":id,"status":"connecting"}))
}

fn failure_reason(message: &'static str) -> janus_core::diagnostic::Reason {
    use janus_core::diagnostic::Reason;
    // Existing failure strings are all static, but only a finite semantic
    // category reaches the diagnostic sink. Never pass the text itself.
    if message.starts_with("Invalid") {
        Reason::Invalid
    } else if matches!(
        message,
        "Tool not enabled in Janus" | "Capability not enabled for this client"
    ) || message.contains("not authorized")
        || message.contains("not enabled")
        || message.contains("disabled")
    {
        Reason::Denied
    } else if message.contains("timed out") || message.contains("expired") {
        Reason::Timeout
    } else if message.contains("limit") || message.contains("exhausted") {
        Reason::ResourceLimit
    } else if message.contains("busy") {
        Reason::Busy
    } else if message.contains("unavailable") || message.contains("closed") {
        Reason::Unavailable
    } else {
        Reason::Failed
    }
}

#[derive(Default)]
struct McpFailureLimiter {
    recent: VecDeque<(
        janus_core::diagnostic::Reason,
        Instant,
        janus_core::diagnostic::DiagnosticId,
    )>,
}

impl McpFailureLimiter {
    fn receipt(
        &mut self,
        reason: janus_core::diagnostic::Reason,
        now: Instant,
        emit: impl FnOnce() -> janus_core::diagnostic::DiagnosticId,
    ) -> janus_core::diagnostic::DiagnosticId {
        const WINDOW: Duration = Duration::from_secs(5);
        self.recent
            .retain(|(_, at, _)| now.saturating_duration_since(*at) < WINDOW);
        if let Some((_, _, id)) = self.recent.iter().find(|(kind, _, _)| *kind == reason) {
            return *id;
        }
        let id = emit();
        if self.recent.len() == 16 {
            self.recent.pop_front();
        }
        self.recent.push_back((reason, now, id));
        id
    }
}

fn failure(message: &'static str) -> Value {
    use janus_core::diagnostic::{Domain, Incident, Operation, Severity, report};
    static LIMITER: std::sync::OnceLock<Mutex<McpFailureLimiter>> = std::sync::OnceLock::new();
    let reason = failure_reason(message);
    let emit = || {
        report(Incident::new(
            Domain::Mcp,
            Operation::Request,
            reason,
            Severity::Warn,
        ))
    };
    // Repeated failures of the same finite class return the same receipt, not
    // an unlogged unique number. No client ID or caller data in limiter keys.
    let id = if let Ok(mut guard) = LIMITER.get_or_init(Default::default).lock() {
        guard.receipt(reason, Instant::now(), emit)
    } else {
        emit()
    };
    json!({"isError":true,"content":[{"type":"text","text":message}],"diagnostic_id":id.to_string()})
}
fn output(value: Value) -> Value {
    json!({"content":[{"type":"text","text":value.to_string()}]})
}
fn parse_hex(s: &str) -> Option<Vec<u8>> {
    if s.is_empty()
        || s.len() > MAX_BYTES * 2
        || !s.len().is_multiple_of(2)
        || !s.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}
fn track(
    state: &mut RouteState,
    client: ClientId,
    result: Result<u64, janus_services::Error>,
    now: Instant,
) -> Value {
    match result {
        Ok(id) => {
            state.requests.push(Pending {
                client,
                id,
                until: now + Duration::from_secs(30),
                state: "pending",
                lines: None,
                udp_payload: None,
            });
            output(json!({"queued":id}))
        }
        Err(_) => failure("Transport request rejected"),
    }
}
fn select_device(devices: &mut [DeviceGrant], requested: Option<u32>) -> Option<&mut DeviceGrant> {
    match requested {
        Some(id) => devices.iter_mut().find(|d| d.id == id),
        None => match devices {
            [only] => Some(only),
            _ => None,
        },
    }
}

/// Synchronous operations preserve the resident's existing global dispatch
/// generation. A write preview lives beyond its call, and must not inherit a
/// global generation invalidated by unrelated owners. Its additional exact
/// authority is the private TypedPermit: capability loss, close, renewal,
/// expiry and listener shutdown drop/retire that owner's profile/job before
/// final L0 admission. Trust is rechecked here at actual admission as well.
fn typed_active_guard(
    grants: Option<Grants>,
    cycle: Arc<AtomicU64>,
    client: ClientId,
    write_preview: bool,
) -> impl Fn() -> bool + Send + Sync + 'static {
    let expected = cycle.load(Ordering::Acquire);
    move || {
        (write_preview || cycle.load(Ordering::Acquire) == expected)
            && grants
                .as_ref()
                .is_some_and(|g| g.lock().is_ok_and(|auth| auth.is_trusted(client)))
    }
}

fn execute(app: &mut JanusApp, client: ClientId, method: &str, mut args: Value) -> Value {
    if let Some(group) = Direct::tool(method) {
        return execute_direct(app, client, group, method, args);
    }
    let resident = &mut app.preferences.mcp_resident;
    if typed::simulator_handles(method) {
        let Some(remaining) = resident
            .grants
            .as_ref()
            .and_then(|g| g.lock().ok()?.trusted_remaining(client))
        else {
            return failure("Client trust expired");
        };
        let Some(owner) = resident.clients.iter_mut().find(|c| c.id == client) else {
            return failure("Client has no local grants");
        };
        if !typed::allowed(resident.permissions, owner.direct, method) {
            return failure("Simulator capability disabled");
        }
        let Some(args) = args.as_object() else {
            return failure("Invalid arguments");
        };
        return typed::simulator_execute(
            &mut owner.simulator,
            &mut owner.simulator_generation,
            &mut app.service,
            method,
            args,
            Instant::now() + remaining,
        );
    }
    if matches!(method, "rtt_status" | "rtt_read" | "rtt_send" | "rtt_poll")
        && !resident.permissions.connections
    {
        return failure("RTT capability disabled");
    }
    let is_typed = typed::handles(method);
    let is_protocol = protocol::handles(method);
    let is_automation = automation::handles(method);
    let is_mqtt_subscription = mqtt::handles(method);
    if is_typed {
        let direct = resident
            .clients
            .iter()
            .find(|entry| entry.id == client)
            .map_or(0, |entry| entry.direct);
        if !typed::allowed(resident.permissions, direct, method) || args.get("device").is_none() {
            return failure(
                "Typed capability not enabled for this client or explicit device not supplied",
            );
        }
    } else if is_protocol {
        let direct = resident
            .clients
            .iter()
            .find(|entry| entry.id == client)
            .map_or(0, |entry| entry.direct);
        if !protocol::allows(resident.permissions, direct, method) {
            return failure("Protocol capability not enabled for this client");
        }
        if method == "protocol_catalog" {
            return if args.as_object().is_some_and(|obj| obj.is_empty()) {
                protocol::catalog(&app.service)
            } else {
                failure("Invalid protocol arguments")
            };
        }
    } else if is_automation {
        let direct = resident
            .clients
            .iter()
            .find(|entry| entry.id == client)
            .map_or(0, |entry| entry.direct);
        if !automation::allows(resident.permissions, direct, method) || args.get("device").is_none()
        {
            return failure("Automation capability or explicit device not supplied");
        }
    } else if is_mqtt_subscription {
        let direct = resident
            .clients
            .iter()
            .find(|entry| entry.id == client)
            .map_or(0, |entry| entry.direct);
        if !mqtt::allows(resident.permissions, direct) || args.get("device").is_none() {
            return failure("MQTT subscription capability or explicit device not supplied");
        }
    } else if !resident.permissions.allows(method) {
        return failure("Tool not enabled in Janus");
    }
    let Some(args_object) = args.as_object_mut() else {
        return failure("Invalid arguments");
    };
    if matches!(
        method,
        "connection_profiles" | "connection_open" | "connection_poll" | "connection_close"
    ) {
        return connection_call(
            resident,
            &mut app.service,
            client,
            method,
            args_object,
            |target| target.reserve(&mut app.devices_ui),
        );
    }
    let active = typed_active_guard(
        resident.grants.clone(),
        resident.binding_cycle.clone(),
        client,
        method == "modbus_prepare_write",
    );
    let Some(client_state) = resident.clients.iter_mut().find(|c| c.id == client) else {
        return failure("Client has no local grants");
    };
    let may_query = protocol::allows(resident.permissions, client_state.direct, "protocol_query");
    let rtt_grants_enabled = resident.permissions.connections;
    let usable = |state: &RouteState| {
        let Some(key) = state.binding else {
            return false;
        };
        if !app.service.live_session(key).is_some_and(|v| {
            v.state == TransportState::Open && state.scope.accepts_boundary(v.capabilities.boundary)
        }) {
            return false;
        }
        if app.service.is_typed_lua_session(key) != state.scope.special() {
            return false;
        }
        if state.owned {
            if state.scope.special() {
                let p = Direct::route_permissions(client_state.direct, resident.permissions);
                if !p.connections
                    || match state.scope {
                        Scope::Udp { .. } => !p.udp || !(p.receive || p.send),
                        Scope::Modbus { writable, .. } => {
                            (if writable {
                                !p.modbus_write
                            } else {
                                !p.modbus_read
                            }) || !p.receive
                                || !p.send
                        }
                        _ => false,
                    }
                {
                    return false;
                }
            }
            if !resident_lease_is_live(&client_state.profiles, key) {
                return false;
            }
            if let Scope::Ble { rx, tx, mode } = &state.scope {
                let channels = app.service.ble_channels(key);
                return channels.iter().any(|c| c.path == *rx && c.notify)
                    && channels.iter().any(|c| {
                        c.path == *tx
                            && match mode {
                                janus_services::ble::WriteMode::WithResponse => c.write,
                                janus_services::ble::WriteMode::WithoutResponse => {
                                    c.write_without_response
                                }
                            }
                    })
                    && !app.service.ble_unavailable_notifications(key).contains(rx);
            }
            return true;
        }
        match &state.scope {
            Scope::Udp { .. } | Scope::Modbus { .. } => false,
            Scope::Uart => app.live_configs.contains_key(&key.session_id),
            Scope::Rtt { writable } => {
                rtt_grants_enabled
                    && client_state.direct & Direct::Rtt.bit() != 0
                    && app
                        .devices_ui
                        .mcp_rtt_sessions(&app.service)
                        .iter()
                        .any(|(candidate, _, available)| *candidate == key && available == writable)
            }
            Scope::Tcp => app
                .devices_ui
                .mcp_tcp_sessions()
                .iter()
                .any(|(candidate, _)| *candidate == key),
            Scope::Ble { rx, tx, mode } => app
                .devices_ui
                .mcp_ble_candidates(&app.service)
                .iter()
                .any(|c| c.key == key && c.rx == *rx && c.tx == *tx && c.mode == *mode),
            Scope::Mqtt { rx, tx } => app.devices_ui.mcp_mqtt_candidates(&app.service).iter().any(
                |(candidate, _, subscriptions, topic)| {
                    *candidate == key && subscriptions.contains(rx) && topic == tx
                },
            ),
        }
    };
    if method == "devices_list" {
        if !args_object.is_empty() {
            return failure("Invalid arguments");
        }
        let devices: Vec<_> = client_state
            .devices
            .iter()
            .filter(|d| usable(&d.route))
            .map(|d| json!({"device":d.id,"name":d.label,"transport":d.route.scope.domain(),"status":"connected","owned":d.route.owned}))
            .collect();
        return output(json!({"devices":devices}));
    }
    let requested = match args_object.remove("device") {
        Some(v) => match v
            .as_u64()
            .and_then(|id| u32::try_from(id).ok())
            .filter(|id| *id > 0)
        {
            Some(id) => Some(id),
            None => return failure("Invalid device handle"),
        },
        None => None,
    };
    let Some(device) = select_device(&mut client_state.devices, requested) else {
        return failure("Specify an authorized device from devices_list");
    };
    let state = &mut device.route;
    if !usable(state) {
        return failure("Select a live session in Janus");
    }
    if is_typed {
        return typed_for_device(
            &client_state.profiles,
            device.id,
            state,
            &mut app.service,
            client,
            method,
            args_object,
            active,
        );
    }
    if state.scope.special() {
        return failure("Not authorized for the selected typed device");
    }
    if is_mqtt_subscription {
        return mqtt::change_subscription(state, &mut app.service, method, args_object);
    }
    if is_protocol {
        if !state.mqtt_rx_active() {
            return failure("MQTT receive subscription is not active");
        }
        return protocol::execute(state, &mut app.service, method, args_object, may_query);
    }
    if is_automation {
        return automation::execute(state, &mut app.service, method, args_object);
    }
    execute_bound(state, &mut app.service, client, method, args)
}
fn typed_for_device(
    profiles: &[connection::Profile],
    device_id: u32,
    state: &mut RouteState,
    service: &mut janus_services::AppService,
    client: ClientId,
    method: &str,
    args: &serde_json::Map<String, Value>,
    active: impl Fn() -> bool + Send + Sync + 'static,
) -> Value {
    let Some(job) = profiles.iter().filter_map(|p| p.job.as_ref()).find(|job| {
        job.handle
            .is_some_and(|(id, key)| id == device_id && Some(key) == state.binding)
    }) else {
        return failure("Typed connection lease unavailable");
    };
    typed::execute(state, job, service, client, method, args, active)
}

fn resident_lease_is_live(profiles: &[connection::Profile], key: SessionKey) -> bool {
    profiles.iter().any(|profile| {
        profile
            .job
            .as_ref()
            .and_then(|job| job.handle)
            .is_some_and(|(_, candidate)| candidate == key)
    })
}

fn connection_call(
    resident: &mut Resident,
    service: &mut janus_services::AppService,
    client: ClientId,
    method: &str,
    args: &serde_json::Map<String, Value>,
    reserve: impl FnOnce(&connection::Target) -> Result<Option<Arc<()>>, &'static str>,
) -> Value {
    if !resident.permissions.connections || service.mode() != ServiceMode::Hardware {
        return failure("Connection management is disabled");
    }
    let open = resident
        .clients
        .iter()
        .flat_map(|c| &c.profiles)
        .filter(|p| p.job.is_some())
        .count();
    let Some(owner) = resident.clients.iter_mut().find(|c| c.id == client) else {
        return failure("Client has no local grants");
    };
    if method == "connection_profiles" && args.is_empty() {
        let profiles: Vec<_> = owner.profiles.iter().map(|p| {
            let (status, device) = match p.job.as_ref() {
                Some(job) => match job.handle {
                    Some((id, _)) => ("connected", Some(id)),
                    None => ("connecting", None),
                },
                None => ("available", None),
            };
            json!({"profile":p.id,"name":p.target.label(),"transport":p.target.domain(),"status":status,"device":device})
        }).collect();
        return output(json!({"profiles":profiles}));
    }
    let requested = args
        .get("profile")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let Some(p) = owner
        .profiles
        .iter_mut()
        .find(|p| Some(p.id) == requested && args.len() == 1)
    else {
        return failure("Specify an authorized profile from connection_profiles");
    };
    match method {
        "connection_open" => {
            if let Some(job) = &p.job {
                return match job.handle {
                    Some((id, _)) => job.connected_output(service, id),
                    None => output(json!({"status":"connecting"})),
                };
            }
            if p.direct.is_some() {
                return failure("Start a new direct connection");
            }
            if open >= connection::MAX_OPEN || owner.devices.len() >= MAX_DEVICE_GRANTS_PER_CLIENT {
                return failure("Connection limit reached");
            }
            let Ok(guard) = reserve(&p.target) else {
                return failure("Approved device is unavailable or busy");
            };
            match connection::Job::start_guarded(service, &p.target, guard) {
                Ok(job) => {
                    p.job = Some(job);
                    output(json!({"status":"connecting"}))
                }
                Err(_) => failure("Unable to open approved connection"),
            }
        }
        "connection_poll" => {
            let Some(job) = &mut p.job else {
                return failure("Connection not pending");
            };
            match job.poll(service) {
                Ok(Some(key)) => {
                    if let Some((id, _)) = job.handle {
                        return job.connected_output(service, id);
                    }
                    let Some(id) = resident
                        .next_device
                        .checked_add(1)
                        .filter(|_| owner.devices.len() < MAX_DEVICE_GRANTS_PER_CLIENT)
                    else {
                        p.job = None;
                        return failure("Device limit reached");
                    };
                    let Ok(scope) = job.scope(service, &p.target, key) else {
                        p.job = None;
                        return failure("Unable to resolve approved connection routes");
                    };
                    resident.next_device = id;
                    let effective = if p.direct.is_some() {
                        Direct::route_permissions(owner.direct, resident.permissions)
                    } else {
                        resident.permissions
                    };
                    let mut route = RouteState::new(key, scope, effective);
                    route.owned = true;
                    route.mqtt_receive = job.mqtt_receive(service, key);
                    if !route.scope.special() {
                        route.protocol_seed = service.stream_binding(key.session_id).ok();
                    }
                    owner.devices.push(DeviceGrant {
                        id,
                        label: p.target.label(),
                        route,
                    });
                    job.handle = Some((id, key));
                    job.connected_output(service, id)
                }
                Ok(None) => output(json!({"status":"connecting"})),
                Err(_) => {
                    if let Some((id, _)) = p.job.take().and_then(|job| job.handle) {
                        owner.devices.retain(|d| d.id != id);
                    }
                    failure("Unable to open or maintain approved connection")
                }
            }
        }
        "connection_close" => {
            if let Some(job) = &mut p.job
                && job.close(service).is_err()
            {
                return failure("Connection close failed");
            }
            if let Some((id, _)) = p.job.take().and_then(|j| j.handle) {
                owner.devices.retain(|device| device.id != id);
            }
            if p.direct.is_some() {
                owner
                    .profiles
                    .retain(|profile| Some(profile.id) != requested);
            }
            output(json!({"status":"disconnected"}))
        }
        _ => failure("Invalid arguments"),
    }
}

fn execute_bound(
    state: &mut RouteState,
    service: &mut janus_services::AppService,
    client: ClientId,
    method: &str,
    args: Value,
) -> Value {
    if state.scope.special() || !state.permissions.allows(method) {
        return failure("Tool not enabled in Janus");
    }
    let Some(args) = args.as_object() else {
        return failure("Invalid arguments");
    };
    let Some(key) = state.binding else {
        return failure("Select a session in Janus");
    };
    if service.mode() != ServiceMode::Hardware {
        return failure("Select a live session in Janus");
    }
    let Some(view) = service
        .live_session(key)
        .filter(|s| s.state == TransportState::Open)
    else {
        return failure("Device session closed");
    };
    if service.is_typed_lua_session(key)
        || !state.scope.accepts_boundary(view.capabilities.boundary)
    {
        return failure("Device transport is not authorized by this grant");
    }
    let domain = state.scope.domain();
    let Some((prefix, method)) = method.split_once('_') else {
        return failure("Unknown tool");
    };
    if prefix != domain {
        return failure("Not authorized for the selected device");
    }
    let now = Instant::now();
    state.requests.retain(|p| now < p.until);
    if matches!(method, "send" | "set_line" | "get_lines") && state.requests.len() >= MAX_REQUESTS {
        return failure("Request limit reached");
    }
    match method {
        "get_lines" if domain == "uart" && args.is_empty() => track(
            state,
            client,
            service.execute(key, Control::ReadSerialLines),
            now,
        ),
        "poll" if args.len() == 1 => {
            let Some(id) = args.get("id").and_then(Value::as_u64) else {
                return failure("Invalid request ID");
            };
            let Some(p) = state
                .requests
                .iter()
                .find(|p| p.id == id && p.client == client)
            else {
                return failure("Request not found");
            };
            let data = p
                .lines
                .map(|s| json!({"cts":s.cts,"dsr":s.dsr,"dcd":s.dcd,"ri":s.ri}));
            output(json!({"status":p.state,"lines":data}))
        }
        "status" if args.is_empty() => {
            if matches!(state.scope, Scope::Ble { .. } | Scope::Mqtt { .. }) {
                output(json!({"cached_bytes":state.recent.len()}))
            } else {
                output(json!({"rx_bytes":view.rx_bytes,"tx_bytes":view.tx_bytes}))
            }
        }
        "read" if args.is_empty() => {
            if !state.mqtt_rx_active() {
                return failure("MQTT receive subscription is not active");
            }
            let hex: String = state.recent.iter().map(|b| format!("{b:02x}")).collect();
            output(json!({"hex":hex}))
        }
        "send"
            if args.len() == 1
                || (domain == "mqtt"
                    && args
                        .keys()
                        .all(|k| matches!(k.as_str(), "hex" | "qos" | "retain"))) =>
        {
            let Some(bytes) = args.get("hex").and_then(Value::as_str).and_then(parse_hex) else {
                return failure("Invalid hex bytes");
            };
            let result = match &state.scope {
                Scope::Uart | Scope::Tcp | Scope::Rtt { writable: true } => {
                    service.send_request(key, SendRequest::bytes(bytes))
                }
                Scope::Rtt { writable: false } => return failure("No RTT Down channel is enabled"),
                Scope::Udp { .. } | Scope::Modbus { .. } => {
                    return failure("Not authorized for the selected typed device");
                }
                Scope::Ble { tx, mode, .. } => service.execute_manual(
                    key,
                    Control::GattWrite(
                        SendRequest {
                            route: (*tx).into(),
                            ..SendRequest::bytes(bytes)
                        },
                        *mode,
                    ),
                ),
                Scope::Mqtt { tx, .. } => {
                    return match mqtt::publish(state, service, key, tx, bytes, args) {
                        Ok(id) => track(state, client, Ok(id), now),
                        Err(message) => failure(message),
                    };
                }
            };
            track(state, client, result, now)
        }
        "set_line" if domain == "uart" && args.len() == 2 => {
            let control = match (
                args.get("line").and_then(Value::as_str),
                args.get("level").and_then(Value::as_bool),
            ) {
                (Some("dtr"), Some(level)) => SerialLineControl::Dtr(level),
                (Some("rts"), Some(level)) => SerialLineControl::Rts(level),
                _ => return failure("Invalid UART line"),
            };
            track(
                state,
                client,
                service.execute_manual(key, Control::SetSerialLine(control)),
                now,
            )
        }
        _ => failure("Invalid tool arguments"),
    }
}

fn server(
    tx: mpsc::Sender<Message>,
    grants: Grants,
    cycle: Arc<AtomicU64>,
    cancelled: oneshot::Receiver<()>,
) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        let _ = tx.try_send(Message::Failed);
        return;
    };
    rt.block_on(async move {
        let Ok(listener) = Listener::bind(PORT).await else {
            let _ = tx.try_send(Message::Failed);
            return;
        };
        if tx.send(Message::Online).await.is_err() {
            return;
        }
        let notify = tx.clone();
        let send = tx.clone();
        let result = listener
            .serve(
                move |bearer| {
                    let mut grants = grants.lock().ok()?;
                    match grants.authorize(&format!("Bearer {bearer}"), Instant::now()) {
                        Decision::FirstUse(id) => {
                            if notify.try_send(Message::Trust(id)).is_err()
                                && let Some(ticket) = grants.approval_ticket(id, Instant::now())
                            {
                                grants.cancel_prompt(id, ticket, false);
                            }
                            None
                        }
                        Decision::Trusted(id) => Some(id),
                        _ => None,
                    }
                },
                move |client, call| {
                    let send = send.clone();
                    let expected_cycle = cycle.load(Ordering::Acquire);
                    async move {
                        let (out, response) = oneshot::channel();
                        send.try_send(Message::Rpc(client, expected_cycle, call, out))
                            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                        response
                            .await
                            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                    }
                },
                cancelled,
            )
            .await;
        if result.is_err() {
            let _ = tx.try_send(Message::Failed);
        }
    });
}

fn local_mcp_notice(
    app: &mut JanusApp,
    kind: crate::operation_notice::NoticeKind,
    zh: &'static str,
    en_text: &'static str,
) {
    let en = app.language == Language::English;
    app.enqueue_notice(crate::operation_notice::Notice::new(
        kind,
        "MCP",
        if en { en_text } else { zh },
    ));
}
fn local_mcp_storage_error(app: &mut JanusApp) {
    local_mcp_notice(
        app,
        crate::operation_notice::NoticeKind::Error,
        "无法读取或保存 MCP 授权",
        "Could not read or save MCP authorization",
    );
}
pub(crate) fn restore(
    app: &mut JanusApp,
    window: &mut gpui_kit::Window,
    cx: &mut Context<JanusApp>,
) {
    if app.service.mode() != ServiceMode::Hardware {
        return;
    }
    match crate::platform_paths::config_dir().map(|root| store::Snapshot::read(&root)) {
        Some(Ok(saved)) if saved.enabled => start(app, window, cx, false),
        Some(Err(_)) => {
            app.preferences.mcp_resident.storage_failed = true;
            local_mcp_storage_error(app);
            cx.notify();
        }
        _ => {}
    }
}

fn start(
    app: &mut JanusApp,
    window: &mut gpui_kit::Window,
    cx: &mut Context<JanusApp>,
    manual: bool,
) {
    if app.service.mode() != ServiceMode::Hardware || app.preferences.mcp_resident.grants.is_some()
    {
        return;
    }
    let loaded = crate::platform_paths::config_dir().and_then(|root| store::Store::open(root).ok());
    let state = &mut app.preferences.mcp_resident;
    let Some((store, mut snapshot)) = loaded else {
        state.storage_failed = true;
        local_mcp_storage_error(app);
        cx.notify();
        return;
    };
    if !manual && !snapshot.enabled {
        return;
    }
    let Ok(auth) = snapshot.auth() else {
        state.storage_failed = true;
        local_mcp_storage_error(app);
        cx.notify();
        return;
    };
    if manual && !snapshot.enabled {
        snapshot.enabled = true;
        if store.write(&snapshot).is_err() {
            state.storage_failed = true;
            local_mcp_storage_error(app);
            cx.notify();
            return;
        }
    }
    state.store = Some(store);
    state.storage_failed = false;
    state.permissions = snapshot.permissions;
    for saved in snapshot.clients {
        let id = saved.record.id();
        state.admit_client(id);
        if let Some(client) = state.clients.iter_mut().find(|c| c.id == id) {
            client.direct = saved.direct;
        }
    }
    app.ensure_lua_connection_catalog(window, cx);
    let grants = Arc::new(Mutex::new(auth));
    let (tx, mut rx) = mpsc::channel(16);
    let (shutdown, cancelled) = oneshot::channel();
    let worker = grants.clone();
    let s = &mut app.preferences.mcp_resident;
    s.failed = false;
    s.grants = Some(grants.clone());
    s.shutdown = Some(shutdown);
    let cycle = s.binding_cycle.clone();
    if std::thread::Builder::new()
        .name("janus-mcp-local".into())
        .spawn(move || server(tx, worker, cycle, cancelled))
        .is_err()
    {
        s.stop();
        s.failed = true;
        local_mcp_notice(
            app,
            crate::operation_notice::NoticeKind::Error,
            "无法启动本地 MCP",
            "Could not start local MCP",
        );
        cx.notify();
        return;
    }
    let handle = window.window_handle();
    cx.spawn(async move |this, cx| {
        while let Some(msg) = rx.recv().await {
            let keep = this
                .update(cx, |app, cx| {
                    if !app
                        .preferences
                        .mcp_resident
                        .grants
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &grants))
                    {
                        return false;
                    }
                    match msg {
                        Message::Online => app.preferences.mcp_resident.enabled = true,
                        Message::Failed => {
                            app.preferences.mcp_resident.stop();
                            app.preferences.mcp_resident.failed = true;
                            local_mcp_notice(app,crate::operation_notice::NoticeKind::Error,"本地 MCP 服务启动失败或已停止","Local MCP service failed to start or stopped");
                            cx.notify();
                        }
                        Message::Trust(id) => {
                            let Some((ticket, renewal)) = grants.lock().ok().and_then(|auth| {
                                Some((auth.approval_ticket(id, Instant::now())?, auth.records().any(|record| record.id() == id)))
                            }) else {
                                return true;
                            };
                            let unavailable = app.preferences.mcp_resident.trust_in_progress;
                            #[cfg(windows)]
                            let unavailable = unavailable || app.mcp_window.hidden();
                            if renewal {
                                app.preferences.mcp_resident.suspend_client(id);
                            }
                            if unavailable {
                                if let Ok(mut auth) = grants.lock() {
                                    auth.cancel_prompt(id, ticket, false);
                                }
                                return true;
                            }
                            app.preferences.mcp_resident.trust_in_progress = true;
                            let en = app.language == Language::English;
                            let auth = grants.clone();
                            let prompt = handle
                                .update(cx, |_, window, cx| {
                                    window.prompt(
                                        crate::gpui::PromptLevel::Info,
                                        match (renewal, en) {
                                            (true, true) => "Renew trust for this MCP client?",
                                            (true, false) => "续期此 MCP 客户端的信任？",
                                            (false, true) => "Trust this local MCP client?",
                                            (false, false) => "信任此本机 MCP 客户端？",
                                        },
                                        Some(if en {
                                            "Trust is valid for 15 days. The client can use only the enabled capabilities."
                                        } else {
                                            "信任有效期为 15 天，客户端只能使用已启用的能力。"
                                        }),
                                        &[
                                            if en { "Deny" } else { "拒绝" },
                                            if en { "Trust" } else { "信任" },
                                        ],
                                        cx,
                                    )
                                })
                                .ok();
                            cx.spawn(async move |this, cx| {
                                let approved = if let Some(prompt) = prompt {
                                    prompt.await.ok() == Some(1)
                                } else {
                                    false
                                };
                                 let _ = this.update(cx, |app, cx| {
                                    if app
                                        .preferences
                                        .mcp_resident
                                        .grants
                                        .as_ref()
                                        .is_some_and(|current| Arc::ptr_eq(current, &auth))
                                    {
                                        let resident = &mut app.preferences.mcp_resident;
                                        resident.trust_in_progress = false;
                                        if let Ok(mut auth) = auth.lock() {
                                            if approved {
                                                if let Some(record) = auth.approval_record(id, ticket, Instant::now()) {
                                                    let mut snapshot = resident.snapshot(&auth);
                                                    if let Some(saved) = snapshot.clients.iter_mut().find(|c| c.record.id() == id) {
                                                        saved.record = record.clone();
                                                    } else {
                                                        snapshot.clients.push(store::Client { record: record.clone(), direct: 0 });
                                                    }
                                                    if resident.save_snapshot(&snapshot) {
                                                        resident.admit_client(id);
                                                        auth.commit_approval(record);
                                                    } else {
                                                        auth.cancel_prompt(id, ticket, false);
                                                        local_mcp_storage_error(app);
                                                    }
                                                }
                                            } else {
                                                auth.cancel_prompt(id, ticket, true);
                                            }
                                        }
                                        cx.notify();
                                    }
                                });
                            })
                            .detach();
                        }
                        Message::Rpc(id, expected_cycle, call, response) => {
                            if response.is_closed() {
                                return true;
                            }
                            if app
                                .preferences
                                .mcp_resident
                                .binding_cycle
                                .load(Ordering::Acquire)
                                != expected_cycle
                            {
                                let _ = response.send(Err(StatusCode::CONFLICT));
                                return true;
                            }
                            if !grants.lock().is_ok_and(|auth| auth.is_trusted(id)) {
                                let _ = response.send(Err(StatusCode::UNAUTHORIZED));
                                return true;
                            }
                            if call.delete_session {
                                let status = call.session_id.as_deref().map_or(
                                    StatusCode::BAD_REQUEST.as_u16(),
                                    |session| app.preferences.mcp_resident.rpc.delete(id, session, Instant::now()),
                                );
                                let reply = if status == StatusCode::NO_CONTENT.as_u16() {
                                    Ok(Reply { body: None, session_id: None })
                                } else {
                                    Err(StatusCode::from_u16(status)
                                        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
                                };
                                let _ = response.send(reply);
                                return true;
                            }
                            let mut rpc = std::mem::take(&mut app.preferences.mcp_resident.rpc);
                            let resident = &app.preferences.mcp_resident;
                            let manifest = tools_for(resident.permissions, resident.clients.iter()
                                .find(|client| client.id == id).map_or(0, |client| client.direct));
                            let reply = rpc.handle(
                                id,
                                call.session_id.as_deref(),
                                call.body,
                                Instant::now(),
                                &manifest,
                                |name, args| execute(app, id, name, args),
                            );
                            app.preferences.mcp_resident.rpc = rpc;
                            let status = StatusCode::from_u16(reply.status)
                                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                            let reply = if status.is_success() {
                                Ok(Reply {
                                    body: reply.body,
                                    session_id: reply.session_id,
                                })
                            } else {
                                Err(status)
                            };
                            let _ = response.send(reply);
                            return true;
                        }
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        }
    })
    .detach();
}

pub(crate) fn panel(context: &crate::pages::PageContext<'_>, cx: &mut Context<JanusApp>) -> Div {
    let s = &context.preferences.mcp_resident;
    let en = context.language == Language::English;
    let w = |zh, eng| if en { eng } else { zh };
    let t = &context.tokens;
    let card = |title: Option<&'static str>, body: Div| {
        crate::ui::card(t, title.map(Into::into), body.into_any_element())
    };
    let row = || {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(space::SM))
    };
    let controls = || div().flex().flex_wrap().items_center().gap(px(space::SM));
    // Two fixed alignment rails: growing label column and a non-shrinking
    // control column. Long translations can wrap without shifting the switch.
    let permission_row = |label| {
        div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(space::MD))
            .py(px(space::XS))
            .child(div().flex_1().min_w_0().child(label))
    };
    let access = w("允许 AI 客户端访问", "Allow AI client access");
    let mut root =
        div().flex().flex_col().gap(px(space::SM)).child(card(
            None,
            row().child(access).child(
                controls()
                    .child(
                        regular_button(Button::new("resident-mcp-help").neutral_outline())
                            .label(w("使用说明", "User guide"))
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.open_help("mcp-tools", window, cx)
                            })),
                    )
                    .child(
                        Switch::new("resident-mcp-enable")
                            .checked(s.grants.is_some())
                            .accessibility_label(access)
                            .on_change(cx.listener(|app, enabled: &bool, window, cx| {
                                if *enabled {
                                    start(app, window, cx, true);
                                } else {
                                    let state = &mut app.preferences.mcp_resident;
                                    if state.persist_edit(|s| s.enabled = false) {
                                        state.stop();
                                    } else {
                                        local_mcp_storage_error(app);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            ),
        ));
    if s.enabled || s.grants.is_some() || s.failed {
        let (tone, label) = if s.failed {
            (
                crate::ui::BadgeTone::Danger,
                w("无法启动本机 MCP", "Could not start local MCP"),
            )
        } else if s.enabled {
            (crate::ui::BadgeTone::Ok, w("已开启", "Enabled"))
        } else {
            (crate::ui::BadgeTone::Neutral, w("正在启动", "Starting"))
        };
        let mut status = controls().child(w("访问状态", "Access status"));
        if s.enabled {
            let clients = format!(
                "{}: {}",
                w("已信任客户端", "Trusted clients"),
                s.grants
                    .as_ref()
                    .and_then(|auth| auth.lock().ok())
                    .map_or(0, |auth| {
                        s.clients
                            .iter()
                            .filter(|client| auth.is_trusted(client.id))
                            .count()
                    })
            );
            status = status.child(clients);
        }
        root = root.child(card(
            None,
            row().child(status).child(crate::ui::badge(t, tone, label)),
        ));
    }
    if !s.enabled {
        return root;
    }
    let setup = w("交给 AI 配置", "Configure with AI");
    root = root.child(card(None, row().child(setup).child(
        regular_button(Button::new("resident-mcp-copy-instructions").neutral_outline())
            .label(w("复制指令", "Copy instructions"))
            .on_click(cx.listener(move |_, _, _, cx| {
                let prompt = if en {
                    format!("Add Janus as an MCP server named janus. Use Streamable HTTP at http://127.0.0.1:{PORT}/mcp and read the bearer token from JANUS_MCP_TOKEN or the client's protected secret prompt. Preserve other MCP servers and never write the token into the configuration or print it. Explain how to reload the client. Start Janus and enable MCP locally before connecting.")
                } else {
                    format!("请添加名为 janus 的 MCP 服务器，使用 Streamable HTTP 连接 http://127.0.0.1:{PORT}/mcp。从 JANUS_MCP_TOKEN 环境变量或客户端的密码式输入读取 Bearer 令牌，不要把令牌写入配置或打印。保留其他 MCP 服务器并说明如何重新加载。连接前须先启动 Janus 并在本机启用 MCP。")
                };
                cx.write_to_clipboard(ClipboardItem::new_string(prompt));
            })),
    )));
    let token_button = regular_button(Button::new("resident-mcp-token"))
        .label(w("生成并复制客户端令牌", "Generate and copy client token"))
        .on_click(cx.listener(|app, _, _, cx| {
            let token = app
                .preferences
                .mcp_resident
                .grants
                .as_ref()
                .and_then(|auth| auth.lock().ok()?.issue(Instant::now()).ok())
                .map(|(_, token)| token);
            if let Some(token) = token {
                cx.write_to_clipboard(ClipboardItem::new_string(token.expose().to_owned()));
            } else {
                local_mcp_notice(
                    app,
                    crate::operation_notice::NoticeKind::Error,
                    "无法生成客户端令牌",
                    "Couldn't generate client token",
                );
                cx.notify();
            }
        }));
    let mut templates = controls();
    for (i, label, client) in [
        (0_usize, "Codex", LocalMcpClient::Codex),
        (1, "Claude Code", LocalMcpClient::ClaudeCode),
        (2, "VS Code", LocalMcpClient::VsCode),
    ] {
        templates = templates.child(
            regular_button(Button::new(("resident-mcp-config", i)))
                .label(label)
                .disabled(s.grants.is_none())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let config = app
                        .preferences
                        .mcp_resident
                        .grants
                        .as_ref()
                        .and_then(|auth| {
                            let mut auth = auth.lock().ok()?;
                            client
                                .issue_configuration(
                                    &mut auth,
                                    NonZeroU16::new(PORT).unwrap(),
                                    Instant::now(),
                                )
                                .ok()
                        });
                    if let Some(config) = config {
                        cx.write_to_clipboard(ClipboardItem::new_string(config));
                    } else {
                        local_mcp_notice(
                            app,
                            crate::operation_notice::NoticeKind::Error,
                            "无法生成客户端配置",
                            "Couldn't generate client configuration",
                        );
                        cx.notify();
                    }
                })),
        );
    }
    root = root.child(card(
        Some(w("客户端配置", "Client configuration")),
        controls()
            .child(templates)
            .child(
                regular_button(Button::new("resident-mcp-copy-endpoint").neutral_outline())
                    .label(w("复制地址", "Copy endpoint"))
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(format!(
                            "http://127.0.0.1:{PORT}/mcp"
                        )));
                    })),
            )
            .child(token_button),
    ));
    let revoke = regular_button(Button::new("resident-mcp-revoke"))
        .label(w("撤销所有客户端令牌", "Revoke all client tokens"))
        .on_click(cx.listener(|app, _, _, cx| {
            let state = &mut app.preferences.mcp_resident;
            if let Some(grants) = state.grants.clone()
                && let Ok(mut auth) = grants.lock()
            {
                let mut snapshot = state.snapshot(&auth);
                snapshot.clients.clear();
                if !state.save_snapshot(&snapshot) {
                    local_mcp_storage_error(app);
                    cx.notify();
                    return;
                }
                *auth = LocalAuth::default();
                state.rpc = LocalRpc::default();
                state.clients.clear();
                state.editing = None;
                state.binding_cycle.fetch_add(1, Ordering::AcqRel);
            }
            cx.notify();
        }));
    let level = Level::ALL
        .into_iter()
        .find(|level| level.permissions() == s.permissions);
    let mut presets = controls();
    for (i, preset) in Level::ALL.into_iter().enumerate() {
        let button = Button::new(("resident-mcp-level", i));
        presets = presets.child(
            regular_button(if level == Some(preset) {
                button.primary()
            } else {
                button.neutral_outline()
            })
            .label(preset.label(en))
            .on_click(cx.listener(move |app, _, _, cx| {
                let state = &mut app.preferences.mcp_resident;
                if state.enabled {
                    if state.persist_edit(|s| s.permissions = preset.permissions()) {
                        state.set_permissions(preset.permissions());
                    } else {
                        local_mcp_storage_error(app);
                    }
                    cx.notify();
                }
            })),
        );
    }
    if level.is_none() {
        presets = presets.child(crate::ui::badge(
            t,
            crate::ui::BadgeTone::Neutral,
            w("自定义", "Custom"),
        ));
    }
    let mut capabilities = div().w_full().flex().flex_col();
    for (i, capability, label) in [
        (
            0_usize,
            Capability::Receive,
            w("接收与状态", "Receive and status"),
        ),
        (
            3,
            Capability::Connections,
            w("管理连接", "Manage connections"),
        ),
        (1, Capability::Send, w("发送数据", "Send data")),
        (
            2,
            Capability::SerialLines,
            w("串口线路控制", "Serial line control"),
        ),
        (4, Capability::Udp, w("UDP 数据报", "UDP datagrams")),
        (
            5,
            Capability::ModbusRead,
            w("Modbus 只读查询", "Modbus read-only requests"),
        ),
        (
            6,
            Capability::ModbusWrite,
            w("Modbus 写入（逐次确认）", "Modbus writes (confirm each)"),
        ),
        (
            7,
            Capability::ModbusSimulator,
            w("Modbus 本地模拟器", "Modbus local simulator"),
        ),
    ] {
        capabilities = capabilities.child(
            permission_row(label).child(
                Switch::new(("resident-mcp-capability", i))
                    .accessibility_label(label)
                    .checked(s.permissions.get(capability))
                    .on_change(cx.listener(move |app, enabled: &bool, _, cx| {
                        let state = &mut app.preferences.mcp_resident;
                        if state.enabled {
                            if state.persist_edit(|s| s.permissions.set(capability, *enabled)) {
                                state.set_capability(capability, *enabled);
                            } else {
                                local_mcp_storage_error(app);
                            }
                            cx.notify();
                        }
                    })),
            ),
        );
    }
    root = root.child(card(
        Some(w("访问等级", "Access level")),
        div()
            .flex()
            .flex_col()
            .gap(px(space::SM))
            .child(presets)
            .child(capabilities)
            .child(controls().child(revoke)),
    ));
    let mut clients = div().flex().flex_wrap().gap(px(space::SM));
    for client in &s.clients {
        let id = client.id;
        let tab = Button::new(("resident-mcp-client", client.number));
        clients = clients.child(
            regular_button(if s.editing == Some(id) {
                tab.primary()
            } else {
                tab.neutral_outline()
            })
            .label(format!("{} {}", w("客户端", "Client"), client.number))
            .on_click(cx.listener(move |app, _, _, cx| {
                let resident = &mut app.preferences.mcp_resident;
                if resident.clients.iter().any(|client| client.id == id) {
                    resident.editing = Some(id);
                    cx.notify();
                }
            })),
        );
    }
    root = root.child(clients);
    let Some(owner) = s.editing else {
        return root;
    };
    root = root.child(
        controls().child(
            regular_button(Button::new("resident-mcp-revoke-client").neutral_outline())
                .label(w("撤销此客户端令牌", "Revoke this client token"))
                .on_click(cx.listener(move |app, _, _, cx| {
                    let state = &mut app.preferences.mcp_resident;
                    if state.editing == Some(owner)
                        && let Some(grants) = state.grants.clone()
                        && let Ok(mut auth) = grants.lock()
                    {
                        let mut snapshot = state.snapshot(&auth);
                        snapshot.clients.retain(|c| c.record.id() != owner);
                        if state.save_snapshot(&snapshot) {
                            auth.revoke(owner);
                            state.suspend_client(owner);
                            state.clients.retain(|c| c.id != owner);
                            state.editing = state.clients.first().map(|c| c.id);
                        } else {
                            local_mcp_storage_error(app);
                        }
                    }
                    cx.notify();
                })),
        ),
    );
    if s.permissions.connections {
        let direct = s
            .clients
            .iter()
            .find(|client| client.id == owner)
            .map_or(0, |c| c.direct);
        let mut direct_controls = div().w_full().flex().flex_col();
        for (i, capability) in Direct::ALL.into_iter().enumerate() {
            let label = capability.label(en);
            direct_controls = direct_controls.child(
                permission_row(label).child(
                    Switch::new(("resident-mcp-direct", i))
                        .accessibility_label(label)
                        .checked(direct & capability.bit() != 0)
                        .on_change(cx.listener(move |app, _: &bool, _, cx| {
                            let state = &mut app.preferences.mcp_resident;
                            if state.editing == Some(owner) && state.permissions.connections {
                                if state.persist_edit(|s| {
                                    if let Some(client) =
                                        s.clients.iter_mut().find(|c| c.record.id() == owner)
                                    {
                                        client.direct ^= capability.bit();
                                    }
                                }) {
                                    state.toggle_direct(owner, capability);
                                } else {
                                    local_mcp_storage_error(app);
                                }
                            }
                            cx.notify();
                        })),
                ),
            );
        }
        if direct & Direct::Mqtt.bit() != 0 {
            let granted = s
                .clients
                .iter()
                .find(|c| c.id == owner)
                .is_some_and(|c| c.mqtt_login.is_some());
            direct_controls = direct_controls.child(
                div().w_full().flex().justify_end().py(px(space::XS)).child(
                    regular_button(Button::new("resident-mcp-mqtt-login").neutral_outline())
                        .label(if granted {
                            w("撤销 MQTT 凭据", "Revoke MQTT credentials")
                        } else {
                            w("授权当前 MQTT 凭据", "Grant current MQTT credentials")
                        })
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if granted {
                                app.preferences.mcp_resident.set_mqtt_login(owner, None);
                            } else if let Some((profile, username, password)) =
                                app.devices_ui.mcp_tls_login(cx)
                            {
                                app.preferences.mcp_resident.set_mqtt_login(
                                    owner,
                                    Some(LocalMqttLogin {
                                        profile,
                                        username,
                                        password,
                                    }),
                                );
                            }
                            cx.notify();
                        })),
                ),
            );
        }
        root = root.child(card(
            Some(w("主动发现与连接", "Direct discovery and connections")),
            direct_controls,
        ));
    }
    root
}

#[cfg(all(test, feature = "fixture-driver"))]
mod fifo_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    fn connection_call(
        resident: &mut Resident,
        service: &mut janus_services::AppService,
        client: ClientId,
        method: &str,
        args: &serde_json::Map<String, Value>,
    ) -> Value {
        super::connection_call(resident, service, client, method, args, |_| Ok(None))
    }

    fn permitted() -> Permissions {
        let mut r = Resident::default();
        for c in [
            Capability::Receive,
            Capability::Send,
            Capability::SerialLines,
        ] {
            r.set_capability(c, true);
        }
        r.permissions
    }

    #[test]
    fn connected_rtt_mcp_tools_are_opt_in_and_monitor_bytes_are_excluded() {
        let perms = Level::Advanced.permissions();
        let enabled = tools_for(perms, Direct::Rtt.bit());
        for name in [
            "rtt_discover",
            "rtt_attach",
            "rtt_status",
            "rtt_read",
            "rtt_send",
            "rtt_poll",
        ] {
            assert!(
                enabled
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["name"] == name)
            );
            assert!(
                !tools_for(perms, Direct::Tcp.bit())
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["name"] == name)
            );
        }
        let mut packet = janus_services::Packet {
            timestamp: Instant::now(),
            direction: janus_core::Direction::Rx,
            route: janus_services::Route::RttUp(1),
            boundary: janus_services::Boundary::Stream,
            payload: Arc::from(&b"test"[..]),
            retain: false,
            mqtt_qos: None,
        };
        let scope = Scope::Rtt { writable: false };
        assert_eq!(scope.domain(), "rtt");
        assert!(!scope.receive(&packet));
        packet.route = janus_services::Route::Default;
        assert!(scope.receive(&packet));
    }

    #[test]
    fn legacy_mcp_scopes_reject_udp_datagram_boundary() {
        use janus_services::{Boundary, Route};
        let scopes = [
            Scope::Uart,
            Scope::Tcp,
            Scope::Rtt { writable: true },
            Scope::Mqtt {
                rx: "fixture".to_owned(),
                tx: "fixture".to_owned(),
            },
        ];
        let packet = janus_services::Packet {
            timestamp: Instant::now(),
            direction: janus_core::Direction::Rx,
            route: Route::UdpPeer("127.0.0.1:12345".parse().unwrap()),
            boundary: Boundary::Datagram,
            payload: Arc::from(&b"test"[..]),
            retain: false,
            mqtt_qos: None,
        };
        for scope in scopes {
            assert!(!scope.accepts_boundary(packet.boundary));
            assert!(!scope.receive(&packet));
        }
        assert!(Scope::Tcp.accepts_boundary(Boundary::Stream));
    }

    #[test]
    fn direct_serial_rate_parser_and_four_tool_schemas_share_nonzero_u32() {
        let parse = |value: Value| direct_serial(value.as_object().unwrap(), "fixture");
        for rate in [1, 4_000_001, 12_000_000, u32::MAX] {
            assert_eq!(parse(json!({"baud_rate":rate})).unwrap().baud_rate, rate);
        }
        for value in [
            json!(0),
            json!(4294967296_u64),
            json!(-1),
            json!(1.5),
            json!("12000000"),
            json!(null),
        ] {
            assert!(parse(json!({"baud_rate":value})).is_none());
        }
        let mut perms = permitted();
        perms.modbus_read = true;
        perms.modbus_write = true;
        perms.connections = true;
        perms.receive = true;
        perms.send = true;
        let mut tools = direct_tools(u32::MAX);
        tools.extend(typed::tools(perms, u32::MAX));
        for name in [
            "uart_open",
            "rfc2217_open",
            "modbus_rtu_open",
            "modbus_rtu_write_open",
        ] {
            let schema = tools.iter().find(|tool| tool["name"] == name).unwrap();
            let rate = &schema["inputSchema"]["properties"]["baud_rate"];
            assert_eq!(rate["minimum"], json!(1), "{name}");
            assert_eq!(rate["maximum"], json!(u32::MAX), "{name}");
        }
    }

    #[test]
    fn direct_serial_flow_is_optional_strict_and_bound_to_target() {
        use janus_services::SerialFlowControl;
        let parse = |value: Value| direct_serial(value.as_object().unwrap(), "COM9");
        let old = parse(json!({})).unwrap();
        assert_eq!(old.flow_control, SerialFlowControl::None);
        for flow in [
            SerialFlowControl::None,
            SerialFlowControl::XonXoff,
            SerialFlowControl::RtsCts,
        ] {
            let params = parse(json!({"flow_control":flow.wire_name()})).unwrap();
            assert_eq!(params.flow_control, flow);
            let target = connection::Target::Uart(params.clone());
            assert_eq!(
                target == connection::Target::Uart(old.clone()),
                flow == SerialFlowControl::None
            );
            assert!(target.label().contains(flow.wire_name()));
            let rfc = connection::Target::Rfc2217("localhost".into(), 2217, params);
            assert!(rfc.label().contains(flow.wire_name()));
            assert_eq!(
                rfc == connection::Target::Rfc2217("localhost".into(), 2217, old.clone()),
                flow == SerialFlowControl::None
            );
        }
        for value in [
            json!(null),
            json!("RTS_CTS"),
            json!("hardware"),
            json!(1),
            json!(true),
        ] {
            assert!(parse(json!({"flow_control":value})).is_none());
        }
    }

    #[test]
    fn failure_limiter_reuses_receipt_per_reason_without_unbounded_state() {
        use janus_core::diagnostic::{Domain, Incident, Operation, Reason, Severity};
        let now = Instant::now();
        let mut limiter = McpFailureLimiter::default();
        let make =
            |reason| Incident::new(Domain::Mcp, Operation::Request, reason, Severity::Warn).id;
        let first = limiter.receipt(Reason::Invalid, now, || make(Reason::Invalid));
        for _ in 0..1000 {
            assert_eq!(
                limiter.receipt(Reason::Invalid, now, || panic!("duplicate emission")),
                first
            );
        }
        let denied = limiter.receipt(Reason::Denied, now, || make(Reason::Denied));
        assert_ne!(denied, first);
        assert_eq!(limiter.recent.len(), 2);
        assert_ne!(
            limiter.receipt(Reason::Invalid, now + Duration::from_secs(5), || make(
                Reason::Invalid
            )),
            first
        );
    }

    #[test]
    fn failure_receipt_is_additive_and_preserves_existing_text() {
        use janus_core::diagnostic::Reason;
        assert_eq!(failure_reason("Invalid arguments"), Reason::Invalid);
        assert_eq!(failure_reason("Tool not enabled in Janus"), Reason::Denied);
        assert_eq!(failure_reason("Connection open timed out"), Reason::Timeout);
        let response = failure("Invalid arguments");
        assert_eq!(response["isError"], true);
        assert_eq!(response["content"][0]["text"], "Invalid arguments");
        assert!(
            response["diagnostic_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
        );
    }

    #[test]
    fn direct_permission_catalog_is_client_specific_and_default_closed() {
        let mut resident = Resident::default();
        resident.permissions = Level::Advanced.permissions();
        let a = LocalAuth::default().issue(Instant::now()).unwrap().0;
        let b = LocalAuth::default().issue(Instant::now()).unwrap().0;
        resident.admit_client(a);
        resident.admit_client(b);
        resident.toggle_direct(a, Direct::Uart);
        resident.toggle_direct(a, Direct::Send);
        let has = |p, mask, name| {
            tools_for(p, mask)
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name)
        };
        assert!(has(
            resident.permissions,
            resident.clients[0].direct,
            "uart_open"
        ));
        assert!(!has(
            resident.permissions,
            resident.clients[0].direct,
            "uart_discover"
        ));
        assert!(!has(
            resident.permissions,
            resident.clients[1].direct,
            "uart_open"
        ));
        assert!(!has(
            Level::ReadOnly.permissions(),
            resident.clients[0].direct,
            "uart_open"
        ));
        assert!(
            !Direct::route_permissions(resident.clients[0].direct, resident.permissions).receive
        );
        assert!(Direct::route_permissions(resident.clients[0].direct, resident.permissions).send);
        let mut service = janus_services::AppService::with_mode(ServiceMode::Hardware);
        let legacy = connection::Target::Uart(Default::default());
        resident.toggle_profile(a, legacy);
        assert_eq!(resident.clients[0].profiles.len(), 1);
        resident.toggle_direct(a, Direct::Uart);
        assert!(!has(
            resident.permissions,
            resident.clients[0].direct,
            "uart_open"
        ));
        assert!(
            connection_call(
                &mut resident,
                &mut service,
                a,
                "connection_profiles",
                &Default::default()
            )["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("uart")
        );
    }

    #[test]
    fn new_protocol_tools_require_independent_global_and_owner_opt_ins() {
        let has = |p, mask, name| {
            tools_for(p, mask)
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name)
        };
        assert_eq!(Direct::Udp.bit(), 1 << 14);
        assert_eq!(Direct::ModbusRead.bit(), 1 << 15);
        let all = Level::Advanced.permissions();
        for name in [
            "udp_open",
            "udp_read",
            "udp_send",
            "modbus_rtu_open",
            "modbus_tcp_open",
            "modbus_read",
            "modbus_status",
            "modbus_tcp_write_open",
            "modbus_prepare_write",
            "modbus_simulator_start",
        ] {
            assert!(!has(all, u32::from(u16::MAX), name));
        }
        let custom = Permissions {
            udp: true,
            modbus_read: true,
            ..all
        };
        assert!(!has(custom, 0x3fff, "modbus_read"));
        assert!(!has(custom, 0x3fff, "udp_open"));
        assert!(has(
            custom,
            Direct::Udp.bit() | Direct::Receive.bit(),
            "udp_read"
        ));
        assert!(!has(
            custom,
            Direct::Udp.bit() | Direct::Receive.bit(),
            "udp_send"
        ));
        assert!(has(
            custom,
            Direct::ModbusRead.bit() | Direct::Receive.bit() | Direct::Send.bit(),
            "modbus_read"
        ));
        assert!(!has(
            custom,
            Direct::ModbusRead.bit() | Direct::Receive.bit(),
            "modbus_read"
        ));
        let opted = Permissions {
            modbus_write: true,
            modbus_simulator: true,
            ..all
        };
        assert!(!has(opted, 0xffff, "modbus_prepare_write"));
        assert!(!has(opted, 0xffff, "modbus_simulator_start"));
        assert!(has(
            opted,
            Direct::ModbusWrite.bit() | Direct::Send.bit() | Direct::Receive.bit(),
            "modbus_prepare_write"
        ));
        assert!(!has(
            opted,
            Direct::ModbusWrite.bit() | Direct::Send.bit(),
            "modbus_prepare_write"
        ));
        assert!(has(
            opted,
            Direct::ModbusSimulator.bit(),
            "modbus_simulator_start"
        ));
        assert!(!has(
            opted,
            Direct::ModbusWrite.bit(),
            "modbus_simulator_start"
        ));
    }

    #[test]
    fn bilingual_help_catalog_matches_every_shipped_resident_tool() {
        use std::collections::{BTreeMap, BTreeSet};
        let catalog = tools_for(
            Permissions {
                udp: true,
                modbus_read: true,
                modbus_write: true,
                modbus_simulator: true,
                ..Level::Advanced.permissions()
            },
            Direct::ALL.into_iter().fold(0, |mask, d| mask | d.bit()),
        );
        let expected: BTreeMap<_, _> = catalog
            .as_array()
            .unwrap()
            .iter()
            .map(|definition| {
                let schema = &definition["inputSchema"];
                let required: BTreeSet<_> = schema["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|value| value.as_str().unwrap())
                    .collect();
                let optional: BTreeSet<_> = schema["properties"]
                    .as_object()
                    .into_iter()
                    .flat_map(|properties| properties.keys())
                    .map(String::as_str)
                    .filter(|name| !required.contains(name))
                    .collect();
                (definition["name"].as_str().unwrap(), (required, optional))
            })
            .collect();
        for help in [
            include_str!("../../../docs/help/modules/mcp-tools.md"),
            include_str!("../../../docs/help/modules/mcp-tools.en.md"),
        ] {
            let mut documented = BTreeMap::new();
            for line in help.lines().filter(|line| line.starts_with("| `")) {
                let mut columns = line.strip_prefix("| ").unwrap().split('|');
                // Grouped tools share a row; Chinese/English punctuation differs.
                let names = columns.next().unwrap().split('`').skip(1).step_by(2);
                let arguments = columns
                    .find_map(|cell| cell.trim().strip_prefix("`{")?.strip_suffix("}`"))
                    .expect("tool row must contain its top-level argument list");
                let mut required = BTreeSet::new();
                let mut optional = BTreeSet::new();
                for argument in arguments
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let (destination, name) = if let Some(name) = argument.strip_suffix('?') {
                        (&mut optional, name)
                    } else {
                        (&mut required, argument)
                    };
                    assert!(
                        destination.insert(name),
                        "duplicate documented argument: {name}"
                    );
                }
                for name in names {
                    assert!(
                        documented
                            .insert(name, (required.clone(), optional.clone()))
                            .is_none(),
                        "duplicate documented tool: {name}"
                    );
                }
            }
            assert_eq!(documented, expected);
        }
    }

    #[test]
    fn preset_tiers_are_enforced_by_the_tool_catalog_and_downgrade_revokes_open_profiles() {
        let names = |level: Level| {
            tools(level.permissions())
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let [trusted, read, debug, advanced] = Level::ALL.map(names);
        assert!(trusted.is_empty());
        assert!(read.iter().any(|name| name == "devices_list"));
        assert!(
            !read
                .iter()
                .any(|name| name.ends_with("_send") || name.starts_with("connection_"))
        );
        assert!(read.iter().all(|name| debug.contains(name)));
        assert!(debug.iter().any(|name| name == "connection_open"));
        assert!(debug.iter().any(|name| name == "tcp_send"));
        assert!(!debug.iter().any(|name| name == "uart_set_line"));
        assert!(debug.iter().all(|name| advanced.contains(name)));
        assert!(advanced.iter().any(|name| name == "uart_set_line"));
        let mut r = Resident::default();
        r.set_permissions(Level::Advanced.permissions());
        let owner = LocalAuth::default().issue(Instant::now()).unwrap().0;
        r.admit_client(owner);
        r.toggle_profile(
            owner,
            connection::Target::Tcp("127.0.0.1".to_owned(), 20550),
        );
        assert_eq!(r.clients[0].profiles.len(), 1);
        let before = r.binding_cycle.load(Ordering::Acquire);
        r.set_permissions(Level::ReadOnly.permissions());
        assert_eq!(r.binding_cycle.load(Ordering::Acquire), before + 1);
        assert!(r.clients[0].profiles.is_empty());
        assert!(!r.permissions.allows("uart_set_line"));
    }

    #[test]
    fn resident_catalog_is_closed_until_locally_enabled() {
        assert!(tools(Permissions::default()).as_array().unwrap().is_empty());
        let mut r = Resident::default();
        let epoch = r.binding_cycle.load(Ordering::Acquire);
        r.set_capability(Capability::Receive, true);
        let catalog = tools(r.permissions);
        assert!(
            catalog
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["name"] == "devices_list")
        );
        assert!(
            catalog
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["name"] == "tcp_read")
        );
        assert!(
            !catalog
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["name"] == "tcp_send")
        );
        let client = LocalAuth::default().issue(Instant::now()).unwrap().0;
        r.admit_client(client);
        let key = SessionKey {
            session_id: 1,
            epoch: 1,
        };
        r.toggle_device(client, key, "fixture".into(), Scope::Tcp);
        r.clients[0].devices[0].route.recent.push_back(5);
        r.set_capability(Capability::Receive, false);
        assert!(r.clients[0].devices[0].route.recent.is_empty());
        assert_eq!(epoch + 3, r.binding_cycle.load(Ordering::Acquire));
        r.set_capability(Capability::SerialLines, true);
        assert!(r.permissions.allows("uart_poll"));
        assert!(!r.permissions.allows("tcp_poll"));
        let client = LocalAuth::default().issue(Instant::now()).unwrap().0;
        let mut service = janus_services::AppService::with_mode(ServiceMode::Hardware);
        assert_eq!(
            execute_bound(
                &mut r.clients[0].devices[0].route,
                &mut service,
                client,
                "tcp_send",
                json!({"hex":"01"})
            )["content"][0]["text"],
            "Tool not enabled in Janus"
        );
        r.stop();
        assert!(tools(r.permissions).as_array().unwrap().is_empty());
    }

    #[test]
    fn connection_tools_keep_two_live_profiles_and_reject_another_clients_profile() {
        use std::net::TcpListener;
        let listeners = [(); 2].map(|_| TcpListener::bind("127.0.0.1:0").unwrap());
        let mut auth = LocalAuth::default();
        let a = auth.issue(Instant::now()).unwrap().0;
        let b = auth.issue(Instant::now()).unwrap().0;
        let mut r = Resident::default();
        r.set_capability(Capability::Connections, true);
        r.admit_client(a);
        r.admit_client(b);
        for listener in &listeners {
            r.toggle_profile(
                a,
                connection::Target::Tcp("127.0.0.1".into(), listener.local_addr().unwrap().port()),
            );
        }
        let mut app = janus_services::AppService::with_mode(ServiceMode::Hardware);
        let arg = |profile| json!({"profile":profile}).as_object().unwrap().clone();
        let decode = |response: Value| {
            assert_ne!(response["isError"], true, "{response}");
            serde_json::from_str::<Value>(response["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let ids = [r.clients[0].profiles[0].id, r.clients[0].profiles[1].id];
        assert_eq!(
            connection_call(&mut r, &mut app, b, "connection_open", &arg(ids[0]))["isError"],
            true
        );
        for id in ids {
            assert_eq!(
                decode(connection_call(
                    &mut r,
                    &mut app,
                    a,
                    "connection_open",
                    &arg(id)
                ))["status"],
                "connecting"
            );
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let devices = ids.map(|id| {
            loop {
                let result = decode(connection_call(
                    &mut r,
                    &mut app,
                    a,
                    "connection_poll",
                    &arg(id),
                ));
                if let Some(device) = result["device"].as_u64() {
                    break device;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let _peers = listeners.map(|listener| listener.accept().unwrap().0);
        assert_ne!(devices[0], devices[1]);
        assert_eq!(r.clients[0].devices.len(), 2);
        assert!(r.clients[1].devices.is_empty());
        assert_eq!(
            decode(connection_call(
                &mut r,
                &mut app,
                a,
                "connection_close",
                &arg(ids[0])
            ))["status"],
            "disconnected"
        );
        assert_eq!(r.clients[0].devices.len(), 1);
        assert_eq!(u64::from(r.clients[0].devices[0].id), devices[1]);
        assert_eq!(
            decode(connection_call(
                &mut r,
                &mut app,
                a,
                "connection_poll",
                &arg(ids[1])
            ))["device"],
            devices[1]
        );
        assert_eq!(
            decode(connection_call(
                &mut r,
                &mut app,
                a,
                "connection_close",
                &arg(ids[1])
            ))["status"],
            "disconnected"
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "exclusive virtual JANUS_TEST_PAIR COM9:COM10 required"]
    fn active_serial_profile_connects_and_sends_over_virtual_pair() {
        assert_eq!(
            std::env::var("JANUS_TEST_PAIR").as_deref(),
            Ok("COM9:COM10")
        );
        let mut app = janus_services::AppService::with_mode(ServiceMode::Hardware);
        let events = app.subscribe(janus_services::EventFilter::all());
        let peer = app
            .connect(janus_services::ConnectParams {
                port_name: "COM10".into(),
                ..Default::default()
            })
            .unwrap();
        let owner = LocalAuth::default().issue(Instant::now()).unwrap().0;
        let mut resident = Resident::default();
        for cap in [Capability::Connections, Capability::Send] {
            resident.set_capability(cap, true);
        }
        resident.admit_client(owner);
        resident.toggle_profile(
            owner,
            connection::Target::Uart(janus_services::ConnectParams {
                port_name: "COM9".into(),
                ..Default::default()
            }),
        );
        let args = json!({"profile":resident.clients[0].profiles[0].id})
            .as_object()
            .unwrap()
            .clone();
        let decode = |v: Value| {
            assert_ne!(v["isError"], true, "{v}");
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        assert_eq!(
            decode(connection_call(
                &mut resident,
                &mut app,
                owner,
                "connection_open",
                &args
            ))["status"],
            "connecting"
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let result = decode(connection_call(
                &mut resident,
                &mut app,
                owner,
                "connection_poll",
                &args,
            ));
            if result["status"] == "connected" {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let route = &mut resident.clients[0].devices[0].route;
        assert!(route.owned);
        assert!(
            decode(execute_bound(
                route,
                &mut app,
                owner,
                "uart_send",
                json!({"hex":"4d43500a"})
            ))["queued"]
                .is_u64()
        );
        let mut actual = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while actual.len() < 4 {
            app.pump();
            for event in events.try_iter() {
                if let AppEvent::Transport {
                    session,
                    event: TransportEvent::Data { packet, .. },
                    ..
                } = event
                    && session.session_id == peer
                    && packet.direction == janus_core::Direction::Rx
                {
                    actual.extend_from_slice(&packet.payload);
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(actual, b"MCP\n");
        assert_eq!(
            decode(connection_call(
                &mut resident,
                &mut app,
                owner,
                "connection_close",
                &args
            ))["status"],
            "disconnected"
        );
        assert!(app.is_connected(peer));
        app.disconnect(peer).unwrap();
    }

    #[test]
    fn device_handles_are_client_local_and_regrant_never_revives_a_handle() {
        let mut auth = LocalAuth::default();
        let a = auth.issue(Instant::now()).unwrap().0;
        let b = auth.issue(Instant::now()).unwrap().0;
        let mut resident = Resident {
            permissions: permitted(),
            ..Resident::default()
        };
        resident.admit_client(a);
        resident.admit_client(b);
        let first = SessionKey {
            session_id: 1,
            epoch: 8,
        };
        let second = SessionKey {
            session_id: 2,
            epoch: 4,
        };
        resident.toggle_device(a, first, "TCP A".into(), Scope::Tcp);
        resident.toggle_device(a, second, "TCP B".into(), Scope::Tcp);
        let one = resident.clients[0].devices[0].id;
        let two = resident.clients[0].devices[1].id;
        assert!(select_device(&mut resident.clients[0].devices, None).is_none());
        assert!(select_device(&mut resident.clients[1].devices, Some(one)).is_none());
        resident.editing = Some(b);
        resident.toggle_device(a, second, "outdated UI".into(), Scope::Tcp);
        assert_eq!(resident.clients[0].devices.len(), 2);
        resident.toggle_device(b, second, "own TCP B".into(), Scope::Tcp);
        assert!(select_device(&mut resident.clients[1].devices, Some(two)).is_none());
        let three = select_device(&mut resident.clients[1].devices, None)
            .unwrap()
            .id;
        assert_ne!(two, three);
        let event = AppEvent::Transport {
            session: second,
            sequence: 1,
            event: TransportEvent::Data {
                packet: janus_services::Packet {
                    timestamp: Instant::now(),
                    direction: janus_core::Direction::Rx,
                    route: janus_services::Route::Default,
                    boundary: janus_services::Boundary::Stream,
                    payload: b"safe".to_vec().into(),
                    retain: false,
                    mqtt_qos: None,
                },
                request_id: None,
            },
        };
        resident.observe(&event);
        assert!(resident.clients[0].devices[0].route.recent.is_empty());
        assert_eq!(
            resident.clients[0].devices[1]
                .route
                .recent
                .make_contiguous(),
            b"safe"
        );
        assert_eq!(
            resident.clients[1].devices[0]
                .route
                .recent
                .make_contiguous(),
            b"safe"
        );
        resident.toggle_device(b, second, "own TCP B".into(), Scope::Tcp);
        resident.toggle_device(b, second, "own TCP B".into(), Scope::Tcp);
        assert!(select_device(&mut resident.clients[1].devices, Some(three)).is_none());
        assert!(resident.clients[1].devices[0].route.recent.is_empty());
        resident.observe(&AppEvent::Transport {
            session: second,
            sequence: 2,
            event: TransportEvent::Closing,
        });
        assert_eq!(resident.clients[0].devices.len(), 1);
        assert!(resident.clients[1].devices.is_empty());
        assert_eq!(
            select_device(&mut resident.clients[0].devices, None)
                .unwrap()
                .id,
            one
        );
    }

    #[test]
    fn uart_capture_is_bounded_and_follows_exact_session_epoch() {
        let a = SessionKey {
            session_id: 90,
            epoch: 1,
        };
        let b = SessionKey { epoch: 2, ..a };
        let mut resident = RouteState::new(a, Scope::Uart, permitted());
        let packet = |session, direction, route, data: Vec<u8>| AppEvent::Transport {
            session,
            sequence: 1,
            event: TransportEvent::Data {
                packet: janus_services::Packet {
                    timestamp: Instant::now(),
                    direction,
                    route,
                    boundary: janus_services::Boundary::Stream,
                    payload: data.into(),
                    retain: false,
                    mqtt_qos: None,
                },
                request_id: None,
            },
        };
        use janus_core::Direction::{Rx, Tx};
        use janus_services::Route::{Default, Topic};
        for event in [
            packet(b, Rx, Default, vec![1]),
            packet(a, Tx, Default, vec![2]),
            packet(a, Rx, Topic("x".into()), vec![3]),
        ] {
            resident.observe(&event);
        }
        assert!(resident.recent.is_empty());
        resident.observe(&packet(a, Rx, Default, vec![4; MAX_BYTES]));
        resident.observe(&packet(a, Rx, Default, vec![5]));
        assert_eq!(resident.recent.len(), MAX_BYTES);
        assert_eq!(resident.recent.back(), Some(&5));
        resident.observe(&AppEvent::Transport {
            session: a,
            sequence: 2,
            event: TransportEvent::Closing,
        });
        assert!(resident.binding.is_none() && resident.recent.is_empty());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "exclusive virtual JANUS_TEST_PAIR COM9:COM10 required"]
    fn resident_dispatch_com9_com10() {
        assert_eq!(
            std::env::var("JANUS_TEST_PAIR").as_deref(),
            Ok("COM9:COM10")
        );
        let mut service = janus_services::AppService::with_mode(ServiceMode::Hardware);
        let events = service.subscribe(janus_services::EventFilter::all());
        let [a, b] = ["COM9", "COM10"].map(|port| {
            let id = service
                .connect(janus_services::ConnectParams {
                    port_name: port.into(),
                    ..Default::default()
                })
                .unwrap();
            service.session_key(id).unwrap()
        });
        let mut state = RouteState::new(a, Scope::Uart, permitted());
        let mut grants = LocalAuth::default();
        let (principal, _) = grants.issue(Instant::now()).unwrap();
        let (other, _) = grants.issue(Instant::now()).unwrap();
        let decode = |response: Value| {
            assert_ne!(response["isError"], true, "{response}");
            serde_json::from_str::<Value>(response["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let submitted = decode(execute_bound(
            &mut state,
            &mut service,
            principal,
            "uart_send",
            json!({"hex":"50494e470a"}),
        ));
        let request = submitted["queued"].as_u64().unwrap();
        assert_eq!(
            execute_bound(
                &mut state,
                &mut service,
                other,
                "uart_poll",
                json!({"id":request})
            )["isError"],
            true
        );
        service
            .send_request(b, SendRequest::bytes(b"PONG\n".to_vec()))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut peer_rx = Vec::new();
        loop {
            service.pump();
            for event in events.try_iter() {
                state.observe(&event);
                if let AppEvent::Transport {
                    session,
                    event: TransportEvent::Data { packet, .. },
                    ..
                } = event
                    && session == b
                    && packet.direction == janus_core::Direction::Rx
                {
                    peer_rx.extend_from_slice(&packet.payload);
                }
            }
            let value = decode(execute_bound(
                &mut state,
                &mut service,
                principal,
                "uart_poll",
                json!({"id":request}),
            ));
            if value["status"] == "completed"
                && peer_rx == b"PING\n"
                && state.recent.make_contiguous() == b"PONG\n"
            {
                break;
            }
            assert!(Instant::now() < deadline, "UART response timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            decode(execute_bound(
                &mut state,
                &mut service,
                principal,
                "uart_read",
                json!({})
            ))["hex"],
            "504f4e470a"
        );
        service.disconnect(a.session_id).unwrap();
        service.disconnect(b.session_id).unwrap();
    }

    #[test]
    fn resident_dispatch_tcp_localhost() {
        stream_localhost_roundtrip(false, false);
    }

    #[test]
    fn resident_dispatch_accepted_peer_isolates_other_client() {
        stream_localhost_roundtrip(true, false);
    }

    #[test]
    fn resident_dispatch_rtt_localhost_distinct_from_tcp_scope() {
        stream_localhost_roundtrip(false, true);
    }

    fn stream_localhost_roundtrip(accepted: bool, rtt: bool) {
        use std::io::{Read, Write};
        use std::net::{Ipv4Addr, TcpListener, TcpStream};
        let mut service = janus_services::AppService::with_mode(ServiceMode::Hardware);
        let events = service.subscribe(janus_services::EventFilter::all());
        let (key, mut peer, mut other, listener_id) = if accepted {
            let listener = service
                .start_tcp_listener((Ipv4Addr::LOCALHOST, 0).into())
                .unwrap();
            let peer = TcpStream::connect(listener.endpoint).unwrap();
            let other = TcpStream::connect(listener.endpoint).unwrap();
            let remote = peer.local_addr().unwrap();
            let expected = [remote, other.local_addr().unwrap()];
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut accepted: Vec<janus_services::TcpAcceptedPeer> = Vec::new();
            // A real completed client connect is not a synchronous accept.
            // Preserve the two exact peers; no reconnect or ignored arrivals.
            loop {
                for arrival in service.poll_tcp_listener(listener.id).unwrap() {
                    assert!(
                        expected.contains(&arrival.endpoint),
                        "unexpected MCP fixture peer"
                    );
                    assert!(!accepted.iter().any(|p| p.endpoint == arrival.endpoint || p.session == arrival.session),
                        "duplicate MCP fixture peer");
                    accepted.push(arrival);
                }
                if accepted.len() == expected.len() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "MCP fixture accepted {accepted:?}; expected {expected:?}"
                );
                service.pump();
                std::thread::yield_now();
            }
            let key = accepted
                .iter()
                .find(|p| p.endpoint == remote)
                .unwrap()
                .session;
            assert_eq!(accepted.len(), 2);
            (key, peer, Some(other), Some(listener.id))
        } else {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let address = listener.local_addr().unwrap();
            let key = if rtt {
                service
                    .attach_network(
                        janus_services::NetworkTarget::RttBridge(address)
                            .open()
                            .unwrap(),
                    )
                    .unwrap()
            } else {
                let id = service.connect_tcp(address).unwrap();
                service.session_key(id).unwrap()
            };
            (key, listener.accept().unwrap().0, None, None)
        };
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let scope = if rtt {
            Scope::Rtt { writable: true }
        } else {
            Scope::Tcp
        };
        let prefix = scope.domain();
        let mut state = RouteState::new(key, scope, permitted());
        let mut grants = LocalAuth::default();
        let (principal, _) = grants.issue(Instant::now()).unwrap();
        let decode = |response: Value| {
            assert_ne!(response["isError"], true, "{response}");
            serde_json::from_str::<Value>(response["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        assert_eq!(
            execute_bound(
                &mut state,
                &mut service,
                principal,
                "uart_set_line",
                json!({"line":"dtr","level":true})
            )["isError"],
            true
        );
        if rtt {
            assert_eq!(
                execute_bound(
                    &mut state,
                    &mut service,
                    principal,
                    "tcp_send",
                    json!({"hex":"aabb"})
                )["isError"],
                true
            );
        }
        let request = decode(execute_bound(
            &mut state,
            &mut service,
            principal,
            &format!("{prefix}_send"),
            json!({"hex":"ab01"}),
        ))["queued"]
            .as_u64()
            .unwrap();
        let mut data = [0u8; 2];
        peer.read_exact(&mut data).unwrap();
        assert_eq!(data, [0xab, 1]);
        if let Some(other) = &mut other {
            other
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            assert!(matches!(
                other.read(&mut data).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ));
            other.write_all(b"ungranted").unwrap();
        }
        peer.write_all(&[0xca, 0xfe]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            service.pump();
            for event in events.try_iter() {
                state.observe(&event);
            }
            let status = decode(execute_bound(
                &mut state,
                &mut service,
                principal,
                &format!("{prefix}_poll"),
                json!({"id":request}),
            ))["status"]
                .clone();
            if status == "completed" && state.recent.make_contiguous() == [0xca, 0xfe] {
                break;
            }
            assert!(Instant::now() < deadline, "TCP fixture timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            decode(execute_bound(
                &mut state,
                &mut service,
                principal,
                &format!("{prefix}_read"),
                json!({})
            ))["hex"],
            "cafe"
        );
        if let Some(listener_id) = listener_id {
            service.stop_tcp_listener(listener_id).unwrap();
        } else {
            service.disconnect(key.session_id).unwrap();
        }
        assert_eq!(
            execute_bound(
                &mut state,
                &mut service,
                principal,
                &format!("{prefix}_read"),
                json!({})
            )["isError"],
            true
        );
    }

    #[test]
    fn resident_dispatch_rfc2217_client_echoes_binary_over_loopback() {
        use janus_services::{AppService, ConnectParams, EventFilter};
        use janus_transports::rfc2217::{Command, Rfc2217Server, SerialEndpoint};
        use std::io::{self, Read, Write};
        use std::net::Ipv4Addr;

        #[derive(Default)]
        struct Echo(VecDeque<u8>);
        impl Read for Echo {
            fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
                if self.0.is_empty() {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                self.0.read(output)
            }
        }
        impl Write for Echo {
            fn write(&mut self, input: &[u8]) -> io::Result<usize> {
                self.0.extend(input);
                Ok(input.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl SerialEndpoint for Echo {
            fn command(&mut self, request: Command) -> io::Result<Option<Command>> {
                Ok(Some(request))
            }
        }
        let server = Rfc2217Server::start_with((Ipv4Addr::LOCALHOST, 0).into(), || {
            Ok(Box::new(Echo::default()))
        })
        .unwrap();
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let events = app.subscribe(EventFilter::all());
        let (client, _) = LocalAuth::default().issue(Instant::now()).unwrap();
        let mut resident = Resident::default();
        resident.set_permissions(Level::Advanced.permissions());
        resident.admit_client(client);
        resident.toggle_profile(
            client,
            connection::Target::Rfc2217(
                Ipv4Addr::LOCALHOST.to_string(),
                server.local_addr().port(),
                ConnectParams {
                    port_name: "MCP-RFC-ECHO".to_owned(),
                    ..Default::default()
                },
            ),
        );
        let args = json!({"profile":resident.clients[0].profiles[0].id})
            .as_object()
            .unwrap()
            .clone();
        let decode = |value: Value| {
            assert_ne!(value["isError"], true, "{value}");
            serde_json::from_str::<Value>(value["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        assert_eq!(
            decode(connection_call(
                &mut resident,
                &mut app,
                client,
                "connection_open",
                &args
            ))["status"],
            "connecting"
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let result = decode(connection_call(
                &mut resident,
                &mut app,
                client,
                "connection_poll",
                &args,
            ));
            if result["status"] == "connected" {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let state = &mut resident.clients[0].devices[0].route;
        assert!(state.owned);
        let id = decode(execute_bound(
            state,
            &mut app,
            client,
            "tcp_send",
            json!({"hex":"12ff34"}),
        ))["queued"]
            .as_u64()
            .unwrap();
        assert_eq!(
            execute_bound(
                state,
                &mut app,
                client,
                "uart_set_line",
                json!({"line":"dtr","level":true})
            )["isError"],
            true
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            app.pump();
            for e in events.try_iter() {
                state.observe(&e);
            }
            let done = decode(execute_bound(
                state,
                &mut app,
                client,
                "tcp_poll",
                json!({"id":id}),
            ))["status"]
                == "completed";
            let received = decode(execute_bound(
                state,
                &mut app,
                client,
                "tcp_read",
                json!({}),
            ));
            if done && received["hex"] == "12ff34" {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "RFC 2217 receive timed out: {received}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            decode(connection_call(
                &mut resident,
                &mut app,
                client,
                "connection_close",
                &args
            ))["status"],
            "disconnected"
        );
        assert!(resident.clients[0].devices.is_empty());
    }

    #[test]
    fn addressed_ingress_keeps_exact_route_and_message_boundaries() {
        use janus_core::Direction::Rx;
        use janus_services::{Boundary, Route};
        let key = SessionKey {
            session_id: 1,
            epoch: 1,
        };
        let rx = janus_services::ble::Path {
            service: 1,
            characteristic: 2,
        };
        let tx = janus_services::ble::Path {
            service: 1,
            characteristic: 3,
        };
        let ble = Scope::Ble {
            rx,
            tx,
            mode: janus_services::ble::WriteMode::WithResponse,
        };
        let mqtt = Scope::Mqtt {
            rx: "device/in".into(),
            tx: "device/out".into(),
        };
        for (scope, route, other, boundary) in [
            (ble, rx.into(), tx.into(), Boundary::Notification),
            (
                mqtt,
                Route::Topic("device/in".into()),
                Route::Topic("device/other".into()),
                Boundary::Message,
            ),
        ] {
            let mut resident = RouteState::new(key, scope, permitted());
            let event = |route, boundary, data: Vec<u8>| AppEvent::Transport {
                session: key,
                sequence: 1,
                event: TransportEvent::Data {
                    packet: janus_services::Packet {
                        timestamp: Instant::now(),
                        direction: Rx,
                        route,
                        boundary,
                        payload: data.into(),
                        retain: false,
                        mqtt_qos: None,
                    },
                    request_id: None,
                },
            };
            resident.observe(&event(other, boundary, vec![9]));
            resident.observe(&event(route.clone(), Boundary::Stream, vec![9]));
            assert!(resident.recent.is_empty());
            resident.observe(&event(route.clone(), boundary, vec![1, 2]));
            resident.observe(&event(route.clone(), boundary, vec![3]));
            assert_eq!(resident.recent.make_contiguous(), [3]);
            resident.observe(&event(route, boundary, vec![0; MAX_BYTES + 1]));
            assert!(resident.recent.is_empty());
        }
    }

    #[test]
    fn bounded_hex_is_exact() {
        assert_eq!(parse_hex("0aBC"), Some(vec![0x0a, 0xbc]));
        assert_eq!(parse_hex("abc"), None);
        assert_eq!(parse_hex("你"), None);
        assert_eq!(parse_hex(&"aa".repeat(MAX_BYTES + 1)), None);
    }
}
