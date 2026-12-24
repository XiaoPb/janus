//! Host side of the optional worker. No Lua VM is linked into the desktop application.
//! Each call has a private child and pipes. The host, not the script, chooses the device.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
/// A session explicitly granted by the host for this run, not a durable connection ID.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub read: bool,
    pub write: bool,
}

/// Explicit run-frozen capabilities, independent of ordinary byte-stream grants.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TypedPurpose {
    ModbusTcpRead,
    ModbusRtuRead,
    ModbusTcpWrite,
    ModbusRtuWrite,
    UdpReceiveOnly,
    UdpFixedPeer,
}
impl TypedPurpose {
    pub const fn transport(self) -> &'static str {
        match self {
            Self::ModbusTcpRead => "modbus_tcp",
            Self::ModbusRtuRead => "modbus_rtu",
            Self::ModbusTcpWrite => "modbus_tcp_write",
            Self::ModbusRtuWrite => "modbus_rtu_write",
            Self::UdpReceiveOnly | Self::UdpFixedPeer => "udp",
        }
    }
    fn accepts(self, alias: &str) -> bool {
        alias
            .split_once(':')
            .is_some_and(|(prefix, suffix)| prefix == self.transport() && !suffix.is_empty())
    }
}
fn special_transport(transport: &str) -> bool {
    matches!(
        transport,
        "modbus_tcp"
            | "modbus_rtu"
            | "modbus_tcp_write"
            | "modbus_rtu_write"
            | "modbus_simulator"
            | "udp"
    )
}
fn special_alias(alias: &str) -> bool {
    alias
        .split_once(':')
        .is_some_and(|(prefix, _)| special_transport(prefix))
}
/// A run-owned TCP listener, never a device ID or a caller-supplied endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Listener {
    pub id: String,
    pub local_addr: String,
}
impl Listener {
    fn valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.len() <= 128
            && self
                .local_addr
                .parse::<std::net::SocketAddr>()
                .is_ok_and(|addr| addr.port() != 0)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub read: bool,
    pub write: bool,
    pub timeout_ms: u64,
    pub params: BTreeMap<String, Value>,
    pub check_only: bool,
    pub encoding: String,
    pub transport: String,
    /// The first descriptor identifies the original Host::send/read route.
    /// An empty list uses the legacy single-device grant, including in Preview.
    pub devices: Vec<Device>,
    /// Stable aliases alone authorize an attempt; credentials and addresses stay in the host.
    pub connect_aliases: Vec<String>,
    pub typed_aliases: BTreeMap<String, TypedPurpose>,
    pub modbus_simulator: bool,
    pub listen_aliases: Vec<String>,
    pub commands: BTreeMap<String, Vec<u8>>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            read: false,
            write: false,
            timeout_ms: 60_000,
            params: BTreeMap::new(),
            check_only: false,
            encoding: "UTF-8".into(),
            transport: "preview".into(),
            commands: BTreeMap::new(),
            devices: vec![],
            connect_aliases: vec![],
            typed_aliases: BTreeMap::new(),
            modbus_simulator: false,
            listen_aliases: vec![],
        }
    }
}
const MAX_DEVICES: usize = 8;
const MAX_LISTENERS: usize = 4;
const MAX_PROVISIONED_IDS: usize = 64;
impl Device {
    fn valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.len() <= 128
            && self.name.len() <= 512
            && self.transport.len() <= 32
    }
}
impl Options {
    fn checked_devices(&self) -> Result<Vec<Device>, String> {
        let mut aliases = std::collections::BTreeSet::new();
        if self.connect_aliases.len() > MAX_PROVISIONED_IDS
            || self.connect_aliases.iter().any(|a| {
                a.trim().is_empty()
                    || a == "modbus_simulator"
                    || a.len() > 128
                    || !aliases.insert(a)
            })
        {
            return Err("invalid connection aliases".into());
        }
        if self.typed_aliases.len() > MAX_PROVISIONED_IDS
            || self.typed_aliases.iter().any(|(alias, purpose)| {
                !aliases.contains(alias)
                    || !purpose.accepts(alias)
                    || alias.trim() != alias
                    || alias.chars().any(char::is_control)
            })
            || self
                .connect_aliases
                .iter()
                .any(|alias| special_alias(alias) && !self.typed_aliases.contains_key(alias))
        {
            return Err("invalid typed aliases".into());
        }
        let mut listeners = BTreeSet::new();
        if self.listen_aliases.len() > MAX_PROVISIONED_IDS
            || self.listen_aliases.iter().any(|alias| {
                alias.trim() != alias
                    || alias.len() > 128
                    || alias.chars().any(char::is_control)
                    || !alias.strip_prefix("listen:").is_some_and(|a| !a.is_empty())
                    || aliases.contains(alias)
                    || !listeners.insert(alias)
            })
        {
            return Err("invalid listener aliases".into());
        }
        if special_transport(&self.transport) {
            return Err("invalid borrowed device grant".into());
        }
        if self.devices.is_empty() {
            return Ok(vec![Device {
                id: "current".into(),
                name: "current".into(),
                transport: self.transport.clone(),
                read: self.read,
                write: self.write,
            }]);
        }
        let mut ids = std::collections::BTreeSet::new();
        if self.devices.len() > MAX_DEVICES
            || self
                .devices
                .iter()
                .any(|d| !d.valid() || special_transport(&d.transport) || !ids.insert(&d.id))
        {
            return Err("invalid device grants".into());
        }
        let mut devices = self.devices.clone();
        devices[0].read &= self.read;
        devices[0].write &= self.write;
        Ok(devices)
    }
}
#[derive(Default, Debug, Serialize, Deserialize)]
pub struct Report {
    pub results: BTreeMap<String, Value>,
    pub logs: Vec<String>,
}
/// Implementors bind to one frozen session epoch and must honor cancellation during blocking calls.
pub trait Host {
    /// Blocking host calls must observe this absolute limit, including at final submission.
    fn set_deadline(&mut self, deadline: Instant);
    fn send(&mut self, bytes: &[u8]) -> Result<u64, String>;
    fn read(&mut self, max: usize, timeout_ms: u64) -> Result<Vec<u8>, String>;
    /// Extra handles never implicitly dispatch to the primary session.
    fn send_to(&mut self, _id: &str, _bytes: &[u8]) -> Result<u64, String> {
        Err("permission_denied".into())
    }
    fn read_from(&mut self, _id: &str, _max: usize, _timeout_ms: u64) -> Result<Vec<u8>, String> {
        Err("permission_denied".into())
    }
    /// The grant is attached until the host observes disconnection or cancellation.
    fn device_status(&mut self, _id: &str) -> Result<(), String> {
        Ok(())
    }
    /// Resolve only a pre-authorized alias and allocate a fresh, never-reused ID.
    /// A host must tear down a failed connection attempt before returning an error.
    fn connect(&mut self, _alias: &str, _timeout_ms: u64) -> Result<Device, String> {
        Err("permission_denied".into())
    }
    /// Release script-owned connections, never a borrowed application session.
    fn close_device(&mut self, _id: &str) -> Result<(), String> {
        Err("permission_denied".into())
    }
    /// Bind a previously authorized, exact local profile; never accept an address from the script.
    fn listen(&mut self, _alias: &str, _timeout_ms: u64) -> Result<Listener, String> {
        Err("permission_denied".into())
    }
    /// Accept one peer from this run's listener, and release any rejected handoff.
    fn accept(&mut self, _listener_id: &str, _timeout_ms: u64) -> Result<Device, String> {
        Err("permission_denied".into())
    }
    /// Close this listener and retire only its accepted peers.
    fn close_listener(&mut self, _listener_id: &str) -> Result<(), String> {
        Err("permission_denied".into())
    }
    fn transport(&mut self, _id: &str, _op: &str, _params: Value) -> Result<Value, String> {
        Err("unsupported".into())
    }
    fn protocol(&mut self, _id: &str, _op: &str, _params: Value) -> Result<Value, String> {
        Err("unsupported".into())
    }
}
#[derive(Default)]
pub struct Preview {
    pub rx: VecDeque<u8>,
    pub tx: Vec<Vec<u8>>,
}
impl Host for Preview {
    fn set_deadline(&mut self, _: Instant) {}
    fn send(&mut self, bytes: &[u8]) -> Result<u64, String> {
        if self.tx.iter().map(Vec::len).sum::<usize>() + bytes.len() > 256 * 1024 {
            return Err("preview output limit".into());
        }
        self.tx.push(bytes.to_vec());
        Ok(self.tx.len() as u64)
    }
    fn read(&mut self, max: usize, _: u64) -> Result<Vec<u8>, String> {
        Ok(self.rx.drain(..self.rx.len().min(max)).collect())
    }
}
pub fn worker_path() -> Option<PathBuf> {
    worker_path_for_executable(&std::env::current_exe().ok()?)
}
fn worker_path_for_executable(exe: &Path) -> Option<PathBuf> {
    let p = exe.with_file_name(format!(
        "janus-automation-lua{}",
        std::env::consts::EXE_SUFFIX
    ));
    p.is_file().then_some(p)
}
#[derive(Serialize, Deserialize)]
pub enum Request {
    Send(Vec<u8>),
    Read(usize, u64),
    SendTo(String, Vec<u8>),
    ReadFrom(String, usize, u64),
    Status(String),
    Connect(String, u64),
    CloseDevice(String),
    Listen(String, u64),
    Accept(String, u64),
    CloseListener(String),
    Protocol(String, String, Value),
    Transport(String, String, Value),
    Done(Result<Report, String>),
}
#[derive(Serialize, Deserialize)]
pub enum Response {
    Sent(u64),
    Connected(Device),
    Listening(Listener),
    Data(Vec<u8>),
    Value(Value),
    Error(String),
}
pub const FRAME: usize = 1024 * 1024;
pub fn put(out: &mut impl Write, v: &impl Serialize) -> Result<(), String> {
    let b = serde_json::to_vec(v).map_err(|_| "invalid IPC value")?;
    if b.len() > FRAME {
        return Err("IPC payload limit".into());
    }
    out.write_all(&(b.len() as u32).to_le_bytes())
        .and_then(|_| out.write_all(&b))
        .and_then(|_| out.flush())
        .map_err(|_| "worker disconnected".into())
}
pub fn get<T: serde::de::DeserializeOwned>(input: &mut impl Read) -> Result<T, String> {
    let mut len = [0; 4];
    input
        .read_exact(&mut len)
        .map_err(|_| "worker disconnected")?;
    let n = u32::from_le_bytes(len) as usize;
    if n > FRAME {
        return Err("IPC payload limit".into());
    }
    let mut bytes = vec![0; n];
    input
        .read_exact(&mut bytes)
        .map_err(|_| "incomplete IPC frame")?;
    serde_json::from_slice(&bytes).map_err(|_| "invalid IPC frame".into())
}
// Negotiate before sending source or any device grants. v1.0 expects a tuple
// (script, options) and therefore rejects this structurally different first frame.
pub const WORKER_MISMATCH: &str = "Lua worker API 1.3 handshake failed";
const HELLO: &str = "janus/lua-host/1.3";
const READY: &str = "janus/lua-worker/1.3";
fn negotiate(input: &mut impl Read, output: &mut impl Write) -> Result<(), String> {
    put(output, &HELLO).map_err(|_| WORKER_MISMATCH.to_owned())?;
    if get::<String>(input).is_ok_and(|reply| reply == READY) {
        Ok(())
    } else {
        Err(WORKER_MISMATCH.into())
    }
}
pub fn accept_handshake(input: &mut impl Read, output: &mut impl Write) -> Result<(), String> {
    if get::<String>(input)? != HELLO {
        return Err(WORKER_MISMATCH.into());
    }
    put(output, &READY)
}
struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub fn run(
    worker: &Path,
    script: &str,
    options: &Options,
    cancel: &AtomicBool,
    host: &mut dyn Host,
) -> Result<Report, String> {
    if !worker.is_absolute()
        || script.len() > 256 * 1024
        || !(1..=600000).contains(&options.timeout_ms)
        || cancel.load(Ordering::Acquire)
    {
        return Err("invalid or cancelled request".into());
    }
    // This scope includes worker crashes, cancellation and protocol errors. A released
    // grant is never observable by a subsequent operation on its former local ID.
    let mut owned = Leases::default();
    let result = run_inner(worker, script, options, cancel, host, &mut owned);
    let mut cleanup = Ok(());
    for id in owned.devices.iter().rev() {
        if let Err(e) = host.close_device(id) {
            cleanup = Err(e);
        }
    }
    for id in owned.listeners.keys() {
        if let Err(e) = host.close_listener(id)
            && cleanup.is_ok()
        {
            cleanup = Err(e);
        }
    }
    result.and_then(|r| cleanup.map(|()| r))
}
#[derive(Default)]
struct Leases {
    devices: Vec<String>,
    typed: BTreeMap<String, TypedPurpose>,
    listeners: BTreeMap<String, Vec<String>>,
}
fn register_device(
    devices: &mut Vec<Device>,
    seen: &mut BTreeSet<String>,
    owned: &mut Vec<String>,
    dev: Device,
    tcp_only: bool,
    purpose: Option<TypedPurpose>,
) -> Result<Response, String> {
    if !seen.insert(dev.id.clone()) {
        // Do not close a borrowed or still-owned live ID on a buggy allocation.
        if !devices.iter().any(|d| d.id == dev.id) && !owned.contains(&dev.id) {
            owned.push(dev.id);
        }
        return Err("device_id_collision".into());
    }
    owned.push(dev.id.clone());
    let purpose_valid = match purpose {
        Some(purpose) => dev.transport == purpose.transport() && !dev.read && !dev.write,
        None => !special_transport(&dev.transport),
    };
    if !dev.valid() || tcp_only && dev.transport != "tcp" || !purpose_valid {
        return Err("invalid_device".into());
    }
    devices.push(dev.clone());
    Ok(Response::Connected(dev))
}
fn grant<'a>(devices: &'a [Device], id: &str) -> Result<&'a Device, String> {
    devices
        .iter()
        .find(|d| d.id == id)
        .ok_or_else(|| "unknown device".into())
}
fn valid_serial_config(params: &Value) -> bool {
    let Some(params) = params.as_object().filter(|obj| {
        obj.len() == 4 && !obj.contains_key("flow_control")
            || obj.len() == 5
                && matches!(
                    obj.get("flow_control").and_then(Value::as_str),
                    Some("none" | "xon_xoff" | "rts_cts")
                )
    }) else {
        return false;
    };
    let n = |key| params.get(key).and_then(Value::as_u64);
    n("baud_rate").is_some_and(|v| (1..=u32::MAX as u64).contains(&v))
        && matches!(n("data_bits"), Some(5..=8))
        && matches!(n("stop_bits"), Some(1..=2))
        && matches!(
            params.get("parity").and_then(Value::as_str),
            Some("none" | "odd" | "even")
        )
}
fn ble_read_timeout(params: &Value) -> Result<u64, String> {
    fn full_uuid(value: &Value) -> bool {
        let Some(value) = value.as_str() else {
            return false;
        };
        match value.len() {
            32 => value.bytes().all(|b| b.is_ascii_hexdigit()),
            36 => value.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            }),
            _ => false,
        }
    }

    let invalid = || "invalid_argument".to_owned();
    let params = params
        .as_object()
        .filter(|p| p.len() == 2)
        .ok_or_else(invalid)?;
    let path = params
        .get("path")
        .and_then(Value::as_object)
        .filter(|p| p.len() == 2)
        .ok_or_else(invalid)?;
    if !["service_uuid", "characteristic_uuid"]
        .iter()
        .all(|field| path.get(*field).is_some_and(full_uuid))
    {
        return Err(invalid());
    }
    params
        .get("opts")
        .and_then(Value::as_object)
        .filter(|o| o.len() == 1)
        .and_then(|opts| opts.get("timeout_ms"))
        .and_then(Value::as_u64)
        .filter(|timeout| (1..=600_000).contains(timeout))
        .ok_or_else(invalid)
}

fn read_ble_char(
    host: &mut dyn Host,
    id: &str,
    mut params: Value,
    deadline: Instant,
) -> Result<Response, String> {
    let timeout = ble_read_timeout(&params)?;
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .as_millis() as u64;
    if remaining == 0 {
        return Err("timeout".into());
    }
    params["opts"]["timeout_ms"] = Value::from(timeout.min(remaining));
    let result = host.transport(id, "ble_read", params)?;
    if !result
        .as_object()
        .filter(|v| v.len() == 1)
        .and_then(|v| v.get("value_hex"))
        .and_then(Value::as_str)
        .is_some_and(|hex| {
            hex.len() <= 2 * 65_536
                && hex.len().is_multiple_of(2)
                && hex.bytes().all(|b| b.is_ascii_hexdigit())
        })
    {
        return Err("invalid_response".into());
    }
    Ok(Response::Value(result))
}

fn secondary_notify(
    host: &mut dyn Host,
    id: &str,
    op: &str,
    mut params: Value,
    deadline: Instant,
) -> Result<Response, String> {
    let timeout = ble_read_timeout(&params)?;
    if timeout > 15_000 {
        return Err("invalid_timeout".into());
    }
    let left = deadline
        .saturating_duration_since(Instant::now())
        .as_millis() as u64;
    if left == 0 {
        return Err("timeout".into());
    }
    params["opts"]["timeout_ms"] = Value::from(left.min(timeout));
    let reply = host.transport(id, op, params)?;
    let valid = if op == "ble_notify_next" {
        reply.is_null()
            || reply
                .as_object()
                .filter(|obj| obj.len() == 1)
                .and_then(|obj| obj.get("value_hex"))
                .and_then(Value::as_str)
                .is_some_and(|s| {
                    s.len() <= 1024
                        && s.len().is_multiple_of(2)
                        && s.bytes().all(|b| b.is_ascii_hexdigit())
                })
    } else {
        reply == Value::Bool(true)
    };
    valid
        .then_some(Response::Value(reply))
        .ok_or_else(|| "invalid_response".into())
}

const UDP_MAX: usize = 65_507;
fn valid_hex(v: &Value) -> Option<usize> {
    let s = v.as_str()?;
    (s.len() <= UDP_MAX * 2
        && s.len().is_multiple_of(2)
        && s.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some(s.len() / 2)
}
fn typed_transport(
    host: &mut dyn Host,
    id: &str,
    purpose: TypedPurpose,
    op: &str,
    mut params: Value,
    deadline: Instant,
) -> Result<Response, String> {
    let obj = params.as_object().ok_or("invalid_argument")?;
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .as_millis() as u64;
    if remaining == 0 {
        return Err("timeout".into());
    }
    let uint = |key: &str| {
        obj.get(key)
            .and_then(Value::as_u64)
            .ok_or("invalid_argument")
    };
    let (kind, quantity) = match op {
        "modbus_read"
            if matches!(
                purpose,
                TypedPurpose::ModbusTcpRead
                    | TypedPurpose::ModbusRtuRead
                    | TypedPurpose::ModbusTcpWrite
                    | TypedPurpose::ModbusRtuWrite
            ) =>
        {
            if obj.len() != 5 {
                return Err("invalid_argument".into());
            }
            let unit = uint("unit")?;
            let function = uint("function")?;
            let address = uint("address")?;
            let count = uint("quantity")?;
            let timeout = uint("timeout_ms")?;
            let limit = match function {
                1 | 2 => 2000,
                3 | 4 => 125,
                _ => return Err("invalid_argument".into()),
            };
            if !(1..=247).contains(&unit)
                && !(matches!(
                    purpose,
                    TypedPurpose::ModbusTcpRead | TypedPurpose::ModbusTcpWrite
                ) && unit == 255)
                || address > 65535
                || !(1..=limit).contains(&count)
                || address + count > 65536
                || !(1..=60_000).contains(&timeout)
            {
                return Err("invalid_argument".into());
            }
            params["timeout_ms"] = Value::from(timeout.min(remaining));
            (
                if function <= 2 { "bits" } else { "registers" },
                count as usize,
            )
        }
        "modbus_prepare_write"
            if matches!(
                purpose,
                TypedPurpose::ModbusTcpWrite | TypedPurpose::ModbusRtuWrite
            ) =>
        {
            if obj.len() != 5 {
                return Err("invalid_argument".into());
            }
            let unit = uint("unit")?;
            let function = uint("function")?;
            let address = uint("address")?;
            let timeout = uint("timeout_ms")?;
            let values = obj
                .get("values")
                .and_then(Value::as_array)
                .ok_or("invalid_argument")?;
            let limit = match function {
                5 | 6 => 1,
                15 => 1968,
                16 => 123,
                _ => return Err("invalid_argument".into()),
            };
            if (!(1..=247).contains(&unit)
                && !(unit == 255 && purpose == TypedPurpose::ModbusTcpWrite))
                || address > 65535
                || values.is_empty()
                || values.len() > limit
                || address + values.len() as u64 > 65536
                || !(1..=60_000).contains(&timeout)
                || !values.iter().all(|v| {
                    if matches!(function, 5 | 15) {
                        v.is_boolean()
                    } else {
                        v.as_u64().is_some_and(|x| x <= 65535)
                    }
                })
            {
                return Err("invalid_argument".into());
            }
            params["timeout_ms"] = Value::from(timeout.min(remaining));
            ("ticket", 0)
        }
        "modbus_write_status" | "modbus_cancel_write"
            if matches!(
                purpose,
                TypedPurpose::ModbusTcpWrite | TypedPurpose::ModbusRtuWrite
            ) =>
        {
            if obj.len() != 1 || uint("ticket")? == 0 {
                return Err("invalid_argument".into());
            }
            (
                if op == "modbus_write_status" {
                    "write_status"
                } else {
                    "cancel"
                },
                0,
            )
        }
        "udp_send" if purpose == TypedPurpose::UdpFixedPeer => {
            if obj.len() != 1 {
                return Err("invalid_argument".into());
            }
            (
                "send",
                valid_hex(obj.get("value_hex").ok_or("invalid_argument")?)
                    .ok_or("invalid_argument")?,
            )
        }
        "udp_read"
            if matches!(
                purpose,
                TypedPurpose::UdpReceiveOnly | TypedPurpose::UdpFixedPeer
            ) =>
        {
            if obj.len() != 1 {
                return Err("invalid_argument".into());
            }
            let timeout = uint("timeout_ms")?;
            if timeout > 60_000 {
                return Err("invalid_argument".into());
            }
            params["timeout_ms"] = Value::from(timeout.min(remaining));
            ("datagram", 0)
        }
        _ => return Err("permission_denied".into()),
    };
    let reply = host.transport(id, op, params)?;
    let valid = match kind {
        "ticket" => reply.as_u64().is_some_and(|x| x > 0),
        "cancel" => reply.is_boolean(),
        "write_status" => {
            reply
                .as_object()
                .is_some_and(|r| match r.get("phase").and_then(Value::as_str) {
                    Some(
                        "pending" | "cancelled" | "failed" | "matched" | "exception" | "timed_out"
                        | "submitted" | "outcome_unknown",
                    ) => r.len() == 1,
                    _ => false,
                })
        }
        "send" => reply.as_u64() == Some(quantity as u64),
        "datagram" => {
            reply.is_null()
                || reply.as_object().is_some_and(|r| {
                    r.len() == 2
                        && r.get("source").and_then(Value::as_str).is_some_and(|s| {
                            s.len() <= 128
                                && s.parse::<std::net::SocketAddr>()
                                    .is_ok_and(|addr| addr.port() != 0)
                        })
                        && r.get("value_hex").and_then(valid_hex).is_some()
                })
        }
        "bits" | "registers" => reply.as_object().is_some_and(|r| {
            if r.len() != 2 {
                return false;
            }
            match r.get("kind").and_then(Value::as_str) {
                Some("exception") => r
                    .get("code")
                    .and_then(Value::as_u64)
                    .is_some_and(|v| v <= 255),
                Some(actual) if kind == actual => {
                    r.get("values").and_then(Value::as_array).is_some_and(|v| {
                        v.len() == quantity
                            && v.iter().all(|n| {
                                if kind == "bits" {
                                    n.is_boolean()
                                } else {
                                    n.as_u64().is_some_and(|n| n <= 65535)
                                }
                            })
                    })
                }
                _ => false,
            }
        }),
        _ => false,
    };
    valid
        .then_some(Response::Value(reply))
        .ok_or_else(|| "invalid_response".into())
}
fn simulator_transport(
    host: &mut dyn Host,
    id: &str,
    op: &str,
    params: Value,
) -> Result<Response, String> {
    let o = params.as_object().ok_or("invalid_argument")?;
    let uint = |key: &str, max: u64| {
        o.get(key)
            .and_then(Value::as_u64)
            .filter(|x| *x <= max)
            .ok_or("invalid_argument")
    };
    let table = || match o.get("table").and_then(Value::as_str) {
        Some("coils" | "discrete_inputs") => Ok(true),
        Some("holding_registers" | "input_registers") => Ok(false),
        _ => Err("invalid_argument"),
    };
    let mut page_bits = None;
    let count = match op {
        "simulator_start" if o.len() == 2 => {
            if uint("unit", 247)? == 0 || uint("size", 4096)? == 0 {
                return Err("invalid_argument".into());
            }
            0
        }
        "simulator_status" | "simulator_stop" if o.is_empty() => 0,
        "simulator_page" if o.len() == 3 => {
            page_bits = Some(table()?);
            let address = uint("address", 4095)?;
            let n = uint("count", 256)?;
            if n == 0 || address + n > 4096 {
                return Err("invalid_argument".into());
            }
            n
        }
        "simulator_set_local" if o.len() == 3 => {
            let bit = table()?;
            uint("address", 4095)?;
            let v = o.get("value").ok_or("invalid_argument")?;
            if if bit {
                !v.is_boolean()
            } else {
                !v.as_u64().is_some_and(|x| x <= 65535)
            } {
                return Err("invalid_argument".into());
            }
            0
        }
        _ => return Err("invalid_argument".into()),
    };
    let reply = host.transport(id, op, params)?;
    let valid = match op {
        "simulator_start" | "simulator_status" => reply.as_str().is_some_and(|s| {
            s.parse::<std::net::SocketAddr>()
                .is_ok_and(|a| a.ip().is_loopback() && a.port() != 0)
        }),
        "simulator_page" => reply.as_array().is_some_and(|a| {
            a.len() == count as usize
                && a.iter().all(|v| match page_bits {
                    Some(true) => v.is_boolean(),
                    Some(false) => v.as_u64().is_some_and(|x| x <= 65535),
                    None => false,
                })
        }),
        _ => reply == Value::Bool(true),
    };
    if valid {
        Ok(Response::Value(reply))
    } else {
        Err("invalid_response".into())
    }
}
fn check_deadline_and_stop(deadline: Instant, cancel: &AtomicBool) -> Result<(), String> {
    // A blocking bridge may set the stop flag to wake itself at the deadline.
    // Classify that wake as a timeout, not as an explicit user stop.
    let stopped = cancel.load(Ordering::Acquire);
    if Instant::now() >= deadline {
        Err("timeout".into())
    } else if stopped {
        Err("cancelled".into())
    } else {
        Ok(())
    }
}
fn run_inner(
    worker: &Path,
    script: &str,
    options: &Options,
    cancel: &AtomicBool,
    host: &mut dyn Host,
    owned: &mut Leases,
) -> Result<Report, String> {
    let mut devices = options.checked_devices()?;
    let mut seen: std::collections::BTreeSet<_> = devices.iter().map(|d| d.id.clone()).collect();
    let initial = devices.len();
    let mut seen_listeners = BTreeSet::new();
    let mut active_listeners = BTreeSet::new();
    let deadline = Instant::now() + Duration::from_millis(options.timeout_ms);
    host.set_deadline(deadline);
    let mut cmd = Command::new(worker);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = Guard(
        cmd.env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "worker unavailable")?,
    );
    let mut input = child.0.stdout.take().ok_or("missing worker output")?;
    let mut output = child.0.stdin.take().ok_or("missing worker input")?;
    // The owner must never block on a full pipe. A single pump writes each response
    // and only then reads the next frame. Killing the child releases either OS call.
    let (tx, rx) = mpsc::sync_channel(1);
    let (responses, outgoing) = mpsc::sync_channel::<(u64, Response)>(1);
    let first = (
        script.to_owned(),
        Options {
            devices: devices.clone(),
            ..options.clone()
        },
    );
    std::thread::Builder::new()
        .name("lua-ipc".into())
        .spawn(move || {
            if let Err(e) =
                negotiate(&mut input, &mut output).and_then(|()| put(&mut output, &first))
            {
                let _ = tx.send(Err(e));
                return;
            }
            loop {
                let frame = get::<(u64, Request)>(&mut input);
                let done = frame.is_err() || matches!(frame, Ok((_, Request::Done(_))));
                if tx.send(frame).is_err() || done {
                    break;
                }
                let Ok(reply) = outgoing.recv() else { break };
                if put(&mut output, &reply).is_err() {
                    break;
                }
            }
        })
        .map_err(|_| "worker reader unavailable")?;
    let mut seq = 0;
    loop {
        check_deadline_and_stop(deadline, cancel)?;
        let (id, request) = match rx.recv_timeout(Duration::from_millis(10)) {
            Ok(v) => v?,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => return Err("worker disconnected".into()),
        };
        seq += 1;
        if id != seq || seq > 10001 {
            return Err("invalid worker sequence".into());
        }
        check_deadline_and_stop(deadline, cancel)?;
        let request = match request {
            Request::Send(bytes) => Request::SendTo(devices[0].id.clone(), bytes),
            Request::Read(n, ms) => Request::ReadFrom(devices[0].id.clone(), n, ms),
            other => other,
        };
        let response = match request {
            Request::Done(report) => return report,
            Request::SendTo(id, bytes)
                if !options.check_only
                    && grant(&devices, &id)?.write
                    && !bytes.is_empty()
                    && bytes.len() <= 65536 =>
            {
                if id == devices[0].id {
                    host.send(&bytes)
                } else {
                    host.send_to(&id, &bytes)
                }
                .map(Response::Sent)
            }
            Request::ReadFrom(id, max, ms)
                if !options.check_only
                    && grant(&devices, &id)?.read
                    && (1..=65536).contains(&max)
                    && ms <= 600000 =>
            {
                let budget = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64;
                let timeout = ms.min(budget);
                if id == devices[0].id {
                    host.read(max, timeout)
                } else {
                    host.read_from(&id, max, timeout)
                }
                .and_then(|b| {
                    if b.len() > max {
                        Err("host read overflow".into())
                    } else {
                        Ok(Response::Data(b))
                    }
                })
            }
            Request::Connect(alias, ms) if !options.check_only => {
                let remaining = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64;
                if !options.connect_aliases.contains(&alias) {
                    Err("permission_denied".into())
                } else if !(1..=600000).contains(&ms) {
                    Err("invalid_argument".into())
                } else if remaining == 0 {
                    Err("timeout".into())
                } else if initial + owned.devices.len() >= MAX_DEVICES
                    || seen.len() - initial >= MAX_PROVISIONED_IDS
                {
                    Err("device_limit".into())
                } else {
                    host.connect(&alias, ms.min(remaining)).and_then(|dev| {
                        let purpose = options.typed_aliases.get(&alias).copied();
                        let id = dev.id.clone();
                        let result = register_device(
                            &mut devices,
                            &mut seen,
                            &mut owned.devices,
                            dev,
                            false,
                            purpose,
                        );
                        if result.is_ok()
                            && let Some(purpose) = purpose
                        {
                            owned.typed.insert(id, purpose);
                        }
                        result
                    })
                }
            }
            Request::Listen(alias, ms) if !options.check_only => {
                let remaining = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64;
                if !options.listen_aliases.contains(&alias) {
                    Err("permission_denied".into())
                } else if !(1..=600000).contains(&ms) {
                    Err("invalid_argument".into())
                } else if remaining == 0 {
                    Err("timeout".into())
                } else if owned.listeners.len() >= MAX_LISTENERS
                    || seen_listeners.len() >= MAX_PROVISIONED_IDS
                {
                    Err("listener_limit".into())
                } else {
                    host.listen(&alias, ms.min(remaining)).and_then(|listener| {
                        if !seen_listeners.insert(listener.id.clone()) {
                            owned.listeners.entry(listener.id).or_default();
                            return Err("listener_id_collision".into());
                        }
                        owned.listeners.insert(listener.id.clone(), vec![]);
                        if !listener.valid() {
                            return Err("invalid_listener".into());
                        }
                        active_listeners.insert(listener.id.clone());
                        Ok(Response::Listening(listener))
                    })
                }
            }
            Request::Accept(id, ms) if !options.check_only => {
                let remaining = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64;
                if !active_listeners.contains(&id) {
                    Err("permission_denied".into())
                } else if !(1..=600000).contains(&ms) {
                    Err("invalid_argument".into())
                } else if remaining == 0 {
                    Err("timeout".into())
                } else if initial + owned.devices.len() >= MAX_DEVICES
                    || seen.len() - initial >= MAX_PROVISIONED_IDS
                {
                    Err("device_limit".into())
                } else {
                    host.accept(&id, ms.min(remaining)).and_then(|dev| {
                        let dev_id = dev.id.clone();
                        let fresh = !seen.contains(&dev_id);
                        let response = register_device(
                            &mut devices,
                            &mut seen,
                            &mut owned.devices,
                            dev,
                            true,
                            None,
                        );
                        if fresh {
                            // Even an invalid grant still requires retirement by its owner.
                            owned
                                .listeners
                                .get_mut(&id)
                                .expect("active listener")
                                .push(dev_id);
                        }
                        response
                    })
                }
            }
            Request::CloseListener(id) if !options.check_only => {
                if !active_listeners.contains(&id) {
                    Err("permission_denied".into())
                } else {
                    host.close_listener(&id).map(|()| {
                        let peers = owned.listeners.remove(&id).expect("active listener");
                        active_listeners.remove(&id);
                        owned.devices.retain(|peer| !peers.contains(peer));
                        devices.retain(|d| !peers.contains(&d.id));
                        Response::Value(Value::Bool(true))
                    })
                }
            }
            Request::CloseDevice(id) if !options.check_only => {
                if let Some(i) = owned.devices.iter().position(|active| active == &id) {
                    host.close_device(&id).map(|()| {
                        owned.devices.remove(i);
                        owned.typed.remove(&id);
                        for peers in owned.listeners.values_mut() {
                            peers.retain(|peer| peer != &id);
                        }
                        devices.retain(|d| d.id != id);
                        Response::Value(Value::Bool(true))
                    })
                } else {
                    Err("permission_denied".into())
                }
            }
            Request::Status(id) if !options.check_only => {
                grant(&devices, &id)?;
                host.device_status(&id)
                    .map(|()| Response::Value(Value::Bool(true)))
            }
            Request::Transport(id, op, params) if op.starts_with("simulator_") => {
                if options.check_only || !options.modbus_simulator || id != "modbus_simulator" {
                    Err("permission_denied".into())
                } else {
                    simulator_transport(host, &id, &op, params)
                }
            }
            Request::Transport(id, op, params)
                if !options.check_only
                    && matches!(
                        op.as_str(),
                        "modbus_read"
                            | "modbus_prepare_write"
                            | "modbus_write_status"
                            | "modbus_cancel_write"
                            | "udp_send"
                            | "udp_read"
                    ) =>
            {
                grant(&devices, &id)?;
                match owned.typed.get(&id).copied() {
                    Some(purpose) => typed_transport(host, &id, purpose, &op, params, deadline),
                    None => Err("permission_denied".into()),
                }
            }
            Request::Transport(id, op, params) if !options.check_only && params.is_object() => {
                let d = grant(&devices, &id)?;
                let allowed = match (op.as_str(), d.transport.as_str()) {
                    ("next_notification" | "ble_services", "ble") | ("next_message", "mqtt") => {
                        Some(d.read)
                    }
                    ("ble_write", "ble") => Some(d.write),
                    (
                        "ble_read" | "ble_notify_start" | "ble_notify_next" | "ble_notify_stop",
                        "ble",
                    ) => Some(d.read && owned.devices.contains(&id)),
                    ("mqtt_publish", "mqtt") => Some(d.write),
                    ("mqtt_subscribe" | "mqtt_unsubscribe", "mqtt") => {
                        Some(d.read && owned.devices.contains(&id))
                    }
                    ("serial_configure" | "serial_dtr" | "serial_rts", "uart") => {
                        Some(d.write && owned.devices.contains(&id))
                    }
                    ("serial_line_status", "uart") => {
                        Some(d.read && d.write && owned.devices.contains(&id))
                    }
                    _ => None,
                };
                match allowed {
                    None => Err("unsupported".into()),
                    Some(false) => Err("permission_denied".into()),
                    Some(true) if op == "ble_read" => read_ble_char(host, &id, params, deadline),
                    Some(true)
                        if matches!(
                            op.as_str(),
                            "ble_notify_start" | "ble_notify_stop" | "ble_notify_next"
                        ) =>
                    {
                        secondary_notify(host, &id, &op, params, deadline)
                    }
                    Some(true) if op == "serial_configure" => {
                        if !valid_serial_config(&params) {
                            Err("invalid_argument".into())
                        } else {
                            let requested_flow = params.get("flow_control").cloned();
                            let applied = host.transport(&id, &op, params);
                            applied.and_then(|applied| {
                                if valid_serial_config(&applied)
                                    && applied.get("flow_control") == requested_flow.as_ref()
                                {
                                    Ok(Response::Value(applied))
                                } else {
                                    Err("invalid_response".into())
                                }
                            })
                        }
                    }
                    Some(true)
                        if matches!(
                            op.as_str(),
                            "serial_dtr" | "serial_rts" | "serial_line_status"
                        ) =>
                    {
                        let query = op == "serial_line_status";
                        if !params.as_object().is_some_and(|fields| {
                            fields.len() == 1
                                && fields
                                    .get("level")
                                    .and_then(Value::as_bool)
                                    .is_some_and(|level| !query || !level)
                        }) {
                            Err("invalid_argument".into())
                        } else {
                            host.transport(&id, &op, params).and_then(|applied| {
                                let valid = if query {
                                    applied.as_object().is_some_and(|fields| {
                                        fields.len() == 4
                                            && ["cts", "dsr", "dcd", "ri"].iter().all(|key| {
                                                fields.get(*key).is_some_and(Value::is_boolean)
                                            })
                                    })
                                } else {
                                    applied == Value::Bool(true)
                                };
                                valid
                                    .then_some(Response::Value(applied))
                                    .ok_or_else(|| "invalid_response".into())
                            })
                        }
                    }
                    Some(true) => host.transport(&id, &op, params).map(Response::Value),
                }
            }
            Request::Protocol(id, op, params) if !options.check_only && params.is_object() => {
                let dev = grant(&devices, &id)?;
                let allowed = !special_transport(&dev.transport)
                    && match op.as_str() {
                        "list" | "current" | "schema" | "commands" | "close" => true,
                        "next_frame" | "bind" | "configure" => dev.read,
                        "send" | "send_frame" => dev.write,
                        "request" => dev.read && dev.write,
                        _ => false,
                    };
                if allowed {
                    host.protocol(&id, &op, params).map(Response::Value)
                } else {
                    Err("permission_denied".into())
                }
            }
            _ => return Err("capability or payload denied".into()),
        }
        .unwrap_or_else(Response::Error);
        check_deadline_and_stop(deadline, cancel)?;
        responses
            .try_send((id, response))
            .map_err(|_| "worker disconnected")?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_alias_and_descriptor_cannot_inherit_raw_grants() {
        let mut opts = Options {
            connect_aliases: vec!["udp:fixture".into()],
            ..Options::default()
        };
        assert!(opts.checked_devices().is_err());
        opts.typed_aliases
            .insert("udp:fixture".into(), TypedPurpose::ModbusTcpRead);
        assert!(opts.checked_devices().is_err());
        opts.typed_aliases
            .insert("udp:fixture".into(), TypedPurpose::UdpFixedPeer);
        assert!(opts.checked_devices().is_ok());
        opts.devices = vec![Device {
            id: "borrowed".into(),
            name: "borrowed".into(),
            transport: "udp".into(),
            read: false,
            write: false,
        }];
        assert!(opts.checked_devices().is_err());
        let mut devices = vec![];
        let mut seen = BTreeSet::new();
        let mut owned = vec![];
        let device = |id: &str, transport: &str, read: bool, write: bool| Device {
            id: id.into(),
            name: "fixture".into(),
            transport: transport.into(),
            read,
            write,
        };
        for (id, transport, read, write, purpose) in [
            ("unscoped", "udp", false, false, None),
            (
                "wrong-kind",
                "tcp",
                false,
                false,
                Some(TypedPurpose::UdpFixedPeer),
            ),
            (
                "raw-read",
                "udp",
                true,
                false,
                Some(TypedPurpose::UdpFixedPeer),
            ),
            (
                "raw-write",
                "modbus_tcp",
                false,
                true,
                Some(TypedPurpose::ModbusTcpRead),
            ),
        ] {
            assert!(
                register_device(
                    &mut devices,
                    &mut seen,
                    &mut owned,
                    device(id, transport, read, write),
                    false,
                    purpose
                )
                .is_err()
            );
        }
        assert!(devices.is_empty());
        assert_eq!(owned.len(), 4); // rejected allocated IDs must still be retired
        assert!(
            register_device(
                &mut devices,
                &mut seen,
                &mut owned,
                device("good", "udp", false, false),
                false,
                Some(TypedPurpose::UdpReceiveOnly)
            )
            .is_ok()
        );
    }
    #[test]
    fn absent_worker_is_disabled_and_only_adjacent_regular_file_is_discovered() {
        let root = std::env::temp_dir().join(format!(
            "janus-worker-path-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let app = root.join(format!("janus-ui{}", std::env::consts::EXE_SUFFIX));
        let worker = root.join(format!(
            "janus-automation-lua{}",
            std::env::consts::EXE_SUFFIX
        ));
        assert!(worker_path_for_executable(&app).is_none());
        std::fs::create_dir(&worker).unwrap();
        assert!(worker_path_for_executable(&app).is_none());
        std::fs::remove_dir(&worker).unwrap();
        std::fs::File::create_new(&worker).unwrap();
        assert_eq!(worker_path_for_executable(&app), Some(worker.clone()));
        std::fs::remove_file(worker).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn no_source_or_grants_before_matching_handshake() {
        for peer in [
            "",
            "janus/lua-worker/1.0",
            "janus/lua-worker/1.1",
            "janus/lua-host/1.1",
            "janus/lua-host/1.2",
            "janus/lua-worker/1.2",
            READY,
        ] {
            let mut input = vec![];
            if !peer.is_empty() {
                put(&mut input, &peer).unwrap();
            }
            let mut written = vec![];
            let result = negotiate(&mut input.as_slice(), &mut written);
            assert!(get::<(String, Options)>(&mut written.as_slice()).is_err());
            let mut ready = vec![];
            accept_handshake(&mut written.as_slice(), &mut ready).unwrap();
            assert_eq!(get::<String>(&mut ready.as_slice()).unwrap(), READY);
            if peer == READY {
                assert!(result.is_ok())
            } else {
                assert_eq!(result.unwrap_err(), WORKER_MISMATCH)
            }
        }
        let mut source = vec![];
        put(&mut source, &("janus.send('no')", Options::default())).unwrap();
        let mut reply = vec![];
        assert!(accept_handshake(&mut source.as_slice(), &mut reply).is_err());
        assert!(reply.is_empty());
    }
}
