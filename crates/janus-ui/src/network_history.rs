//! Local non-secret successful connection settings. Loading never opens a transport.
use janus_services::mqtt::MqttVersion;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::SocketAddr,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

const FILE: &str = "network-history-v1.json";
const LOCK: &str = "network-history-v1.lock";
const UDP_FILE: &str = "network-udp-history-v1.json";
const UDP_MAX_RECORDS: usize = 128;
const UDP_BYTES: u64 = 64 * 1024;
const BYTES: u64 = 8 * 1024 * 1024;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Client {
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Broker {
    pub address: Client,
    pub client_id: String,
    pub protocol: MqttVersion,
    pub tls: bool,
    pub ca_path: String,
    pub websocket_path: Option<String>,
    pub clean: bool,
    pub keep_alive: u16,
    /// Requested value, not the broker's per-connection override. Older history omitted it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mqtt5_session_expiry: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Completed {
    Udp(Udp),
    Client(Client),
    Listener(SocketAddr),
    Broker(Broker),
}

/// Owns the write queue independently of the UI executor. Normal app shutdown
/// closes the queue and waits for already-accepted completions to reach disk.
pub(super) struct Writer {
    sender: Option<std::sync::mpsc::Sender<Completed>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Writer {
    pub fn new(
        root: std::path::PathBuf,
    ) -> io::Result<(
        Self,
        tokio::sync::mpsc::UnboundedReceiver<io::Result<History>>,
    )> {
        let (sender, requests) = std::sync::mpsc::channel();
        let (finished, results) = tokio::sync::mpsc::unbounded_channel();
        let worker = std::thread::Builder::new()
            .name("janus-network-history".into())
            .spawn(move || {
                for record in requests {
                    let result = History::persist_with_retry(&root, record);
                    let _ = finished.send(result);
                }
            })?;
        Ok((
            Self {
                sender: Some(sender),
                worker: Some(worker),
            },
            results,
        ))
    }

    pub fn submit(&self, record: Completed) -> bool {
        self.sender
            .as_ref()
            .is_some_and(|sender| sender.send(record).is_ok())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default, Debug, Eq, PartialEq, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct History {
    // The legacy disk schema remains byte-for-byte compatible. UDP has a
    // separate strict versioned file so downgrades can still load history.
    #[serde(skip)]
    pub udp: Vec<Udp>,
    #[serde(skip)]
    pub udp_error: bool,
    pub clients: Vec<Client>,
    pub listeners: Vec<SocketAddr>,
    pub brokers: Vec<Broker>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    version: u16,
    history: History,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UdpFileData {
    version: u16,
    records: Vec<Udp>,
}

pub(super) fn unavailable(en: bool) -> &'static str {
    if en {
        "Connection history unavailable"
    } else {
        "连接记录不可用"
    }
}

pub(super) fn startup_probe() -> bool {
    cfg!(debug_assertions)
        && std::env::var_os("JANUS_NETWORK_HISTORY_PROBE").is_some()
        && std::env::args().any(|arg| arg == "--smoke-hardware")
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn prepend<T: Eq>(list: &mut Vec<T>, value: T) {
    list.retain(|old| old != &value);
    list.insert(0, value);
}

impl Client {
    fn normalize(&mut self) {
        let trimmed = self.host.trim();
        let literal = trimmed
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(trimmed);
        self.host = literal
            .parse::<std::net::IpAddr>()
            .map_or_else(|_| literal.to_ascii_lowercase(), |ip| ip.to_string());
    }
    fn valid(&self) -> bool {
        self.port != 0
            && !self.host.is_empty()
            && self.host.len() <= 255
            && (self.host.parse::<std::net::IpAddr>().is_ok()
                || self
                    .host
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_')))
    }

    pub fn caption(&self) -> String {
        format!(
            "{}:{}",
            if self.host.contains(':') && !self.host.starts_with('[') {
                format!("[{}]", self.host)
            } else {
                self.host.clone()
            },
            self.port
        )
    }
}

impl Broker {
    fn valid(&self) -> bool {
        self.address.valid()
            && (self.protocol == MqttVersion::V5 || self.mqtt5_session_expiry == 0)
            && !self.client_id.is_empty()
            && self.client_id.len() <= u16::MAX as usize
            && !self.client_id.contains('\0')
            && !self.ca_path.contains("-----BEGIN")
            && !self.ca_path.chars().any(char::is_control)
            && self.websocket_path.as_deref().is_none_or(|path| {
                janus_services::MqttProfile::valid_websocket_endpoint(
                    &self.address.host,
                    self.address.port,
                    path,
                    self.tls,
                )
            })
    }

    pub fn caption(&self) -> String {
        let wire = match (self.tls, self.websocket_path.is_some()) {
            (false, false) => "TCP",
            (true, false) => "TLS",
            (false, true) => "WS",
            (true, true) => "WSS",
        };
        let version = if self.protocol == MqttVersion::V5 {
            "5.0"
        } else {
            "3.1.1"
        };
        let mut label = format!(
            "{}{} · {} · {} · {}",
            self.address.caption(),
            self.websocket_path.as_deref().unwrap_or_default(),
            self.client_id
                .chars()
                .map(|ch| if ch.is_control() { '�' } else { ch })
                .take(80)
                .collect::<String>(),
            wire,
            version
        );
        if self.mqtt5_session_expiry != 0 {
            use std::fmt::Write as _;
            let _ = write!(label, " \u{b7} {}s", self.mqtt5_session_expiry);
        }
        label
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Udp {
    pub bind: SocketAddr,
    pub peer: Option<SocketAddr>,
    pub fixed: bool,
}
impl Udp {
    fn valid(&self) -> bool {
        super::udp::config(
            &self.bind.to_string(),
            &self.peer.map(|v| v.to_string()).unwrap_or_default(),
            self.fixed,
        )
        .is_some()
    }
    pub(super) fn caption(&self) -> String {
        format!(
            "{} {}{}",
            self.bind,
            if self.fixed { "↔" } else { "→" },
            self.peer
                .map(|v| v.to_string())
                .unwrap_or_else(|| "—".into())
        )
    }
}
impl History {
    fn valid(&self) -> bool {
        self.clients.iter().all(Client::valid)
            && self.listeners.iter().all(|addr| {
                let ip = addr.ip().to_canonical();
                !ip.is_unspecified() && !ip.is_multicast() && ip != std::net::Ipv4Addr::BROADCAST
            })
            && self.brokers.iter().all(Broker::valid)
    }

    pub fn load(root: &Path) -> io::Result<Self> {
        let mut history = Self::load_base(root)?;
        match Self::load_udp(root) {
            Ok(records) => history.udp = records,
            Err(_) => history.udp_error = true,
        }
        Ok(history)
    }

    fn read_bounded(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
        match fs::symlink_metadata(path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
            Ok(m) if !m.is_file() || m.len() > limit => return Err(invalid()),
            _ => {}
        }
        let mut bytes = Vec::new();
        File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(invalid());
        }
        Ok(Some(bytes))
    }

    fn load_base(root: &Path) -> io::Result<Self> {
        let Some(bytes) = Self::read_bounded(&root.join(FILE), BYTES)? else {
            return Ok(Self::default());
        };
        let file: FileData = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if file.version != 1 || !file.history.valid() {
            return Err(invalid());
        }
        Ok(file.history)
    }

    fn load_udp(root: &Path) -> io::Result<Vec<Udp>> {
        let Some(bytes) = Self::read_bounded(&root.join(UDP_FILE), UDP_BYTES)? else {
            return Ok(Vec::new());
        };
        let file: UdpFileData = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if file.version != 1
            || file.records.len() > UDP_MAX_RECORDS
            || !file.records.iter().all(Udp::valid)
        {
            return Err(invalid());
        }
        Ok(file.records)
    }

    pub fn local() -> io::Result<Self> {
        let dir = crate::platform_paths::config_dir().ok_or(io::ErrorKind::NotFound)?;
        Self::load(&dir)
    }

    fn persist_with_retry(root: &Path, completed: Completed) -> io::Result<Self> {
        let mut history = Self::default();
        const RETRIES: usize = 10;
        for attempt in 0..=RETRIES {
            match history.remember(root, completed.clone()) {
                Ok(()) => return Ok(history),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock && attempt < RETRIES => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("the final attempt always returns")
    }

    pub fn remember(&mut self, root: &Path, completed: Completed) -> io::Result<()> {
        // A persistent sidecar coordinates different Janus processes. Never
        // wait on the UI thread; on contention keep the prior file intact.
        fs::create_dir_all(root)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(LOCK))?;
        lock.try_lock()?;
        // Re-read after acquiring the lock rather than overwrite newer entries.
        let mut updated = Self::load(root)?;
        match completed {
            Completed::Udp(v) => {
                // Never overwrite a corrupt UDP file or touch the old TCP/MQTT file.
                if updated.udp_error || !v.valid() {
                    return Err(invalid());
                }
                prepend(&mut updated.udp, v);
                updated.udp.truncate(UDP_MAX_RECORDS);
                let data = UdpFileData {
                    version: 1,
                    records: updated.udp.clone(),
                };
                let bytes = serde_json::to_vec_pretty(&data).map_err(io::Error::other)?;
                Self::write_atomic(root, UDP_FILE, UDP_BYTES, &bytes)?;
                *self = updated;
                return Ok(());
            }
            Completed::Client(mut v) => {
                v.normalize();
                prepend(&mut updated.clients, v);
            }
            Completed::Listener(v) => prepend(&mut updated.listeners, v),
            Completed::Broker(mut v) => {
                v.address.normalize();
                prepend(&mut updated.brokers, v);
            }
        }
        if !updated.valid() {
            return Err(invalid());
        }
        let data = FileData {
            version: 1,
            history: updated,
        };
        let bytes = serde_json::to_vec_pretty(&data).map_err(io::Error::other)?;
        Self::write_atomic(root, FILE, BYTES, &bytes)?;
        *self = data.history;
        Ok(())
    }

    fn write_atomic(root: &Path, filename: &str, limit: u64, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() as u64 > limit {
            return Err(invalid());
        }
        let temporary = root.join(format!(
            ".{filename}.{}.{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = File::create_new(&temporary)?;
        let result = file.write_all(bytes).and_then(|_| file.sync_all());
        drop(file);
        if let Err(err) = result.and_then(|_| fs::rename(&temporary, root.join(filename))) {
            let _ = fs::remove_file(&temporary);
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "janus-history-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn broker(tls: bool, path: Option<&str>, protocol: MqttVersion) -> Broker {
        Broker {
            address: Client {
                host: "broker.invalid".into(),
                port: 8883,
            },
            client_id: "client-one".into(),
            tls,
            ca_path: String::new(),
            websocket_path: path.map(str::to_owned),
            protocol,
            clean: true,
            keep_alive: 60,
            mqtt5_session_expiry: 0,
        }
    }

    #[test]
    fn udp_history_is_separate_and_round_trips_ephemeral_bind() {
        let root = scratch();
        let mut h = History::default();
        let udp = Udp {
            bind: "127.0.0.1:0".parse().unwrap(),
            peer: Some("127.0.0.1:55".parse().unwrap()),
            fixed: true,
        };
        let client = Client {
            host: "example.invalid".into(),
            port: 5000,
        };
        h.remember(&root, Completed::Client(client.clone()))
            .unwrap();
        let original = fs::read(root.join(FILE)).unwrap();
        h.remember(&root, Completed::Udp(udp.clone())).unwrap();
        h.remember(&root, Completed::Udp(udp.clone())).unwrap();
        assert_eq!(History::load(&root).unwrap().udp, vec![udp.clone()]);
        assert_eq!(h.clients, vec![client.clone()]);
        assert_eq!(fs::read(root.join(FILE)).unwrap(), original);
        assert!(root.join(UDP_FILE).is_file());
        // A bad new file cannot erase old valid history or be silently replaced.
        let bad = br#"{"version":1,"records":[],"unknown":true}"#;
        fs::write(root.join(UDP_FILE), bad).unwrap();
        let reopened = History::load(&root).unwrap();
        assert_eq!(reopened.clients, vec![client]);
        assert!(reopened.udp.is_empty() && reopened.udp_error);
        assert!(h.remember(&root, Completed::Udp(udp)).is_err());
        assert_eq!(fs::read(root.join(FILE)).unwrap(), original);
        h.remember(
            &root,
            Completed::Listener("127.0.0.1:9000".parse().unwrap()),
        )
        .unwrap();
        assert_eq!(fs::read(root.join(UDP_FILE)).unwrap(), bad);
        assert!(h.udp_error);
        fs::remove_file(root.join(FILE)).unwrap();
        fs::remove_file(root.join(UDP_FILE)).unwrap();
        fs::remove_file(root.join(LOCK)).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn base_history_schema_does_not_import_combined_udp_field() {
        let combined =
            br#"{"version":1,"history":{"clients":[],"listeners":[],"brokers":[],"udp":[]}}"#;
        assert!(serde_json::from_slice::<FileData>(combined).is_err());
    }

    #[test]
    fn mqtt5_history_reopens_requested_expiries_and_preserves_legacy_records() {
        let root = scratch();
        fs::create_dir(&root).unwrap();
        let mut legacy = broker(false, Some("/mqtt"), MqttVersion::V5);
        legacy.clean = false;
        let mut before = serde_json::to_value(FileData {
            version: 1,
            history: History {
                brokers: vec![legacy.clone()],
                ..Default::default()
            },
        })
        .unwrap();
        before["history"]["brokers"][0]
            .as_object_mut()
            .unwrap()
            .remove("mqtt5_session_expiry");
        fs::write(root.join(FILE), serde_json::to_vec(&before).unwrap()).unwrap();
        let mut history = History::load(&root).unwrap();
        assert_eq!(history.brokers, [legacy.clone()]);
        let with_expiry = |seconds: u32| {
            let mut candidate = serde_json::to_value(&legacy).unwrap();
            candidate["mqtt5_session_expiry"] = seconds.into();
            serde_json::from_value::<Broker>(candidate).unwrap()
        };
        let first = with_expiry(30_u32);
        let second = with_expiry(120_u32);
        for broker in [&first, &second, &first] {
            history
                .remember(&root, Completed::Broker(broker.clone()))
                .unwrap();
        }
        let reopened = History::load(&root).unwrap();
        assert_eq!(reopened.brokers, [first.clone(), second.clone(), legacy]);
        assert_ne!(first.caption(), second.caption());
        let written = fs::read_to_string(root.join(FILE)).unwrap();
        for forbidden in [
            "username",
            "password",
            "recovery",
            "will",
            "session_present",
        ] {
            assert!(!written.contains(forbidden));
        }
        fs::remove_file(root.join(FILE)).unwrap();
        fs::remove_file(root.join(LOCK)).unwrap();
        fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn successful_configuration_reopens_in_its_own_lane() {
        let root = scratch();
        let mut history = History::load(&root).unwrap();
        assert!(!root.exists(), "startup and read do not write a file");
        for n in 1..=25 {
            history
                .remember(
                    &root,
                    Completed::Client(Client {
                        host: "example.invalid".into(),
                        port: 9000 + n,
                    }),
                )
                .unwrap();
        }
        let client = Client {
            host: "example.invalid".into(),
            port: 9001,
        };
        history
            .remember(
                &root,
                Completed::Client(Client {
                    host: "Example.INVALID".into(),
                    port: client.port,
                }),
            )
            .unwrap();
        let listeners: [SocketAddr; 2] = [
            "127.0.0.1:9000".parse().unwrap(),
            "[::1]:0".parse().unwrap(),
        ];
        for addr in listeners {
            history.remember(&root, Completed::Listener(addr)).unwrap();
        }
        history
            .remember(&root, Completed::Listener(listeners[0]))
            .unwrap();
        let brokers = [
            broker(false, None, MqttVersion::V311),
            broker(true, None, MqttVersion::V311),
            broker(true, Some("/mqtt"), MqttVersion::V311),
            broker(true, Some("/mqtt"), MqttVersion::V5),
            broker(true, Some("/mqtt/alternate"), MqttVersion::V5),
        ];
        for entry in &brokers {
            history
                .remember(&root, Completed::Broker(entry.clone()))
                .unwrap();
        }
        history
            .remember(&root, Completed::Broker(brokers[3].clone()))
            .unwrap();
        let reopened = History::load(&root).unwrap();
        assert_eq!(reopened, history);
        assert_eq!(reopened.clients.len(), 25, "no recent-record eviction");
        assert_eq!(reopened.clients[0], client);
        assert_eq!(reopened.listeners, listeners);
        assert_eq!(reopened.brokers.len(), brokers.len());
        assert_eq!(reopened.brokers[0], brokers[3]);
        assert!(brokers.iter().all(|b| reopened.brokers.contains(b)));
        let written = fs::read_to_string(root.join(FILE)).unwrap();
        for field in [
            "password", "username", "token", "will", "recovery", "consent",
        ] {
            assert!(!written.contains(&format!("\"{field}\"")));
        }
        fs::remove_file(root.join(FILE)).unwrap();
        fs::remove_file(root.join(LOCK)).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn maximum_client_id_and_long_ca_path_match_connection_contract() {
        let root = scratch();
        let mut history = History::default();
        let mut record = broker(true, Some("/mqtt"), MqttVersion::V5);
        record.client_id = "c".repeat(u16::MAX as usize);
        record.ca_path = format!("X:\\{}/ca.pem", "long-directory-name/".repeat(200));
        assert!(record.ca_path.len() > 2048);
        assert!(janus_services::mqtt::Mqtt311Options::new(record.client_id.clone()).is_ok());
        history
            .remember(&root, Completed::Broker(record.clone()))
            .unwrap();
        assert_eq!(History::load(&root).unwrap().brokers, [record]);
        fs::remove_file(root.join(FILE)).unwrap();
        fs::remove_file(root.join(LOCK)).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn simultaneous_writer_cannot_overwrite_or_block_and_sequential_writers_merge() {
        let root = scratch();
        fs::create_dir_all(&root).unwrap();
        let lock = File::create_new(root.join(LOCK)).unwrap();
        lock.try_lock().unwrap();
        let mut first = History::default();
        let mut second = History::default();
        assert!(
            first
                .remember(
                    &root,
                    Completed::Listener("127.0.0.1:9000".parse().unwrap())
                )
                .is_err()
        );
        assert!(!root.join(FILE).exists());
        drop(lock);
        first
            .remember(
                &root,
                Completed::Listener("127.0.0.1:9000".parse().unwrap()),
            )
            .unwrap();
        second
            .remember(
                &root,
                Completed::Listener("127.0.0.1:9001".parse().unwrap()),
            )
            .unwrap();
        assert_eq!(second.listeners.len(), 2);
        fs::remove_file(root.join(FILE)).unwrap();
        fs::remove_file(root.join(LOCK)).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn pending_success_retries_automatically_after_writer_releases_lock() {
        let root = scratch();
        fs::create_dir_all(&root).unwrap();
        let lock = File::create_new(root.join(LOCK)).unwrap();
        lock.try_lock().unwrap();
        let requested = "127.0.0.1:0".parse().unwrap();
        let (started, running) = std::sync::mpsc::channel();
        let worker = std::thread::spawn({
            let root = root.clone();
            move || {
                started.send(()).unwrap();
                History::persist_with_retry(&root, Completed::Listener(requested))
            }
        });
        running.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(55));
        assert!(!root.join(FILE).exists());
        drop(lock);
        assert_eq!(worker.join().unwrap().unwrap().listeners, [requested]);
        assert_eq!(History::load(&root).unwrap().listeners, [requested]);
        fs::remove_file(root.join(FILE)).unwrap();
        fs::remove_file(root.join(LOCK)).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn dropping_writer_drains_all_successes_without_an_active_ui_receiver() {
        let root = scratch();
        let (writer, receiver) = Writer::new(root.clone()).unwrap();
        let first = "127.0.0.1:0".parse().unwrap();
        let second = "127.0.0.1:9001".parse().unwrap();
        assert!(writer.submit(Completed::Listener(first)));
        assert!(writer.submit(Completed::Listener(second)));
        drop(receiver);
        drop(writer);
        assert_eq!(History::load(&root).unwrap().listeners, [second, first]);
        fs::remove_file(root.join(FILE)).unwrap();
        fs::remove_file(root.join(LOCK)).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn accepted_broker_then_eof_keeps_immutable_startup_success() {
        use std::{
            net::TcpListener,
            thread,
            time::{Duration, Instant},
        };
        let root = scratch();
        let broker = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = broker.local_addr().unwrap();
        let peer = thread::spawn(move || {
            let (mut socket, _) = broker.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut head = [0; 2];
            socket.read_exact(&mut head).unwrap();
            assert_eq!(head[0], 0x10);
            let mut connect = vec![0; usize::from(head[1])];
            socket.read_exact(&mut connect).unwrap();
            socket.write_all(&[0x20, 2, 0, 0]).unwrap();
            // Drop the socket immediately after the accepted CONNACK.
        });
        let mut record = self::broker(false, None, MqttVersion::V311);
        record.address = Client {
            host: endpoint.ip().to_string(),
            port: endpoint.port(),
        };
        let prepared = janus_services::NetworkTarget::MqttTcp {
            host: record.address.host.clone(),
            port: record.address.port,
            client_id: record.client_id.clone(),
        }
        .open()
        .expect("Opened proves this successful CONNECT");
        peer.join().unwrap();
        let mut service = janus_services::AppService::new();
        let key = service.attach_network(prepared).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while service.mqtt_connack(key).is_some() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            service.mqtt_connack(key).is_none(),
            "readiness already cleared by EOF"
        );
        let mut history = History::default();
        history
            .remember(&root, Completed::Broker(record.clone()))
            .unwrap();
        assert_eq!(History::load(&root).unwrap().brokers, [record]);
        fs::remove_file(root.join(FILE)).unwrap();
        fs::remove_file(root.join(LOCK)).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn corrupt_or_newer_history_is_never_overwritten() {
        let root = scratch();
        fs::create_dir_all(&root).unwrap();
        let initial = br#"{"version":2,"history":{"clients":[],"listeners":[],"brokers":[]}}"#;
        let path = root.join(FILE);
        fs::write(&path, initial).unwrap();
        let mut fallback = History::default();
        assert!(History::load(&root).is_err());
        assert!(
            fallback
                .remember(
                    &root,
                    Completed::Listener("127.0.0.1:9000".parse().unwrap())
                )
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), initial);
        assert_eq!(fallback, History::default());
        fs::remove_file(path).unwrap();
        fs::remove_file(root.join(LOCK)).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
