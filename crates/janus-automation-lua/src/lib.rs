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
        }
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
    Done(Result<Report, String>),
}
#[derive(Serialize, Deserialize)]
pub enum Response {
    Sent(u64),
    Data(Vec<u8>),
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
    let first = (script.to_owned(), options.clone());
    std::thread::Builder::new()
        .name("lua-ipc".into())
        .spawn(move || {
            if let Err(e) = put(&mut output, &first) {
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
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        if Instant::now() >= deadline {
            return Err("timeout".into());
        }
        let (id, request) = match rx.recv_timeout(Duration::from_millis(10)) {
            Ok(v) => v?,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => return Err("worker disconnected".into()),
        };
        seq += 1;
        if id != seq || seq > 10001 {
            return Err("invalid worker sequence".into());
        }
        if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err("cancelled or timed out".into());
        }
        let response = match request {
            Request::Done(report) => return report,
            Request::Send(bytes)
                if options.write
                    && !options.check_only
                    && !bytes.is_empty()
                    && bytes.len() <= 65536 =>
            {
                host.send(&bytes).map(Response::Sent)
            }
            Request::Read(max, ms)
                if options.read && !options.check_only && (1..=65536).contains(&max) =>
            {
                let budget = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64;
                host.read(max, ms.min(budget)).and_then(|b| {
                    if b.len() > max {
                        Err("host read overflow".into())
                    } else {
                        Ok(Response::Data(b))
                    }
                })
            }
            _ => return Err("capability or payload denied".into()),
        }
        .unwrap_or_else(Response::Error);
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        if Instant::now() >= deadline {
            return Err("timeout".into());
        }
        responses
            .try_send((id, response))
            .map_err(|_| "worker disconnected")?;
    }
}
