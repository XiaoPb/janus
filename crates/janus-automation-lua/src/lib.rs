//! Host side of the optional worker. No Lua VM is linked into the desktop application.
//! Each call has a private child and pipes. The host, not the script, chooses the device.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, VecDeque},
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
        }
    }
}
const MAX_DEVICES: usize = 8;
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
            || self
                .connect_aliases
                .iter()
                .any(|a| a.trim().is_empty() || a.len() > 128 || !aliases.insert(a))
        {
            return Err("invalid connection aliases".into());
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
                .any(|d| !d.valid() || !ids.insert(&d.id))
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
    let p = std::env::current_exe().ok()?.with_file_name(format!(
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
    Protocol(String, String, Value),
    Transport(String, String, Value),
    Done(Result<Report, String>),
}
#[derive(Serialize, Deserialize)]
pub enum Response {
    Sent(u64),
    Connected(Device),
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
pub const WORKER_MISMATCH: &str = "Lua worker API 1.1 handshake failed";
const HELLO: &str = "janus/lua-host/1.1";
const READY: &str = "janus/lua-worker/1.1";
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
    let mut owned = Vec::new();
    let result = run_inner(worker, script, options, cancel, host, &mut owned);
    let mut cleanup = Ok(());
    for id in owned.iter().rev() {
        if let Err(e) = host.close_device(id) {
            cleanup = Err(e);
        }
    }
    result.and_then(|r| cleanup.map(|()| r))
}
fn grant<'a>(devices: &'a [Device], id: &str) -> Result<&'a Device, String> {
    devices
        .iter()
        .find(|d| d.id == id)
        .ok_or_else(|| "unknown device".into())
}
fn valid_serial_config(params: &Value) -> bool {
    let Some(params) = params.as_object().filter(|obj| obj.len() == 4) else {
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
    owned: &mut Vec<String>,
) -> Result<Report, String> {
    let mut devices = options.checked_devices()?;
    let mut seen: std::collections::BTreeSet<_> = devices.iter().map(|d| d.id.clone()).collect();
    let initial = devices.len();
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
                } else if devices.len() >= MAX_DEVICES
                    || seen.len() - initial >= MAX_PROVISIONED_IDS
                {
                    Err("device_limit".into())
                } else {
                    host.connect(&alias, ms.min(remaining)).and_then(|dev| {
                        if !seen.insert(dev.id.clone()) {
                            // Do not close a borrowed live ID, even if the allocator is buggy.
                            if !devices.iter().any(|d| d.id == dev.id) {
                                owned.push(dev.id);
                            }
                            return Err("device_id_collision".into());
                        }
                        owned.push(dev.id.clone());
                        if !dev.valid() {
                            return Err("invalid_device".into());
                        }
                        devices.push(dev.clone());
                        Ok(Response::Connected(dev))
                    })
                }
            }
            Request::CloseDevice(id) if !options.check_only => {
                if let Some(i) = owned.iter().position(|active| active == &id) {
                    host.close_device(&id).map(|()| {
                        owned.remove(i);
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
            Request::Transport(id, op, params) if !options.check_only && params.is_object() => {
                let d = grant(&devices, &id)?;
                let allowed = match (op.as_str(), d.transport.as_str()) {
                    ("next_notification", "ble") | ("next_message", "mqtt") => Some(d.read),
                    ("mqtt_publish", "mqtt") => Some(d.write),
                    ("serial_configure", "uart") => Some(d.write && owned.contains(&id)),
                    _ => None,
                };
                match allowed {
                    None => Err("unsupported".into()),
                    Some(false) => Err("permission_denied".into()),
                    Some(true) if op == "serial_configure" => {
                        if !valid_serial_config(&params) {
                            Err("invalid_argument".into())
                        } else {
                            let applied = host.transport(&id, &op, params);
                            applied.and_then(|applied| {
                                if valid_serial_config(&applied) {
                                    Ok(Response::Value(applied))
                                } else {
                                    Err("invalid_response".into())
                                }
                            })
                        }
                    }
                    Some(true) => host.transport(&id, &op, params).map(Response::Value),
                }
            }
            Request::Protocol(id, op, params) if !options.check_only && params.is_object() => {
                let dev = grant(&devices, &id)?;
                let allowed = match op.as_str() {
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
    fn no_source_or_grants_before_matching_handshake() {
        for peer in ["", "janus/lua-worker/1.0", "janus/lua-host/1.1", READY] {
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
