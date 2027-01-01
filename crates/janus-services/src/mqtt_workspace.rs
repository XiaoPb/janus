use crate::mqtt::{MqttQos, MqttVersion};
use crate::{AppService, Direction, Error, Route, SessionKey, TransportEvent};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::time::SystemTime;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    sync::Arc,
};

#[derive(Debug, Clone)]
pub struct MqttMessage {
    pub sequence: u64,
    pub timestamp_ms: u64,
    pub direction: Direction,
    pub topic: String,
    pub retain: bool,
    pub mqtt_qos: Option<MqttQos>,
    pub payload: Arc<[u8]>,
}
#[derive(Clone, Debug, Default)]
pub struct MqttSnapshot {
    pub subscriptions: Vec<String>,
    pub granted_qos: BTreeMap<String, MqttQos>,
    pub pending: Vec<String>,
    pub pending_unsubscribes: Vec<String>,
    pub messages: Vec<Arc<MqttMessage>>,
    pub evicted: u64,
    /// All incoming messages for this session, independent of cursor and eviction.
    pub total_rx: u64,
    /// Incoming messages still in the session ring (not the filtered view).
    pub cached_rx: usize,
}
#[derive(Default)]
pub(crate) struct Views {
    sessions: HashMap<SessionKey, View>,
    ordinal: u64,
}
#[derive(Default)]
struct View {
    ready: Option<janus_transports::mqtt::MqttReady>,
    version: MqttVersion,
    subscriptions: BTreeMap<Arc<str>, Option<MqttQos>>,
    pending_grants: BTreeMap<u64, MqttQos>,
    pending_removals: BTreeMap<u64, Arc<str>>,
    pending: BTreeMap<u64, String>,
    messages: VecDeque<(u64, Arc<MqttMessage>)>,
    bytes: usize,
    evicted: u64,
    total_rx: u64,
    cached_rx: usize,
}
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_ROWS: usize = 5000;
// Include both pending and confirmed UTF-8 topic names in the same budget.
// Keeps even a full refresh of the Vec<String> compatibility API small.
const TOPIC_BYTES: usize = 64 * 1024;
const TOTAL_TOPIC_BYTES: usize = 16 * TOPIC_BYTES;
const TOPIC_COUNT: usize = 1024;
const TOTAL_TOPIC_COUNT: usize = 16 * TOPIC_COUNT;
impl MqttMessage {
    fn cost(&self) -> usize {
        self.payload.len() + self.topic.len() + size_of::<Self>() + 64
    }
}
impl View {
    fn evict(&mut self) {
        if let Some((_, item)) = self.messages.pop_front() {
            self.bytes -= item.cost();
            self.cached_rx -= usize::from(item.direction == Direction::Rx);
            self.evicted += 1;
        }
    }
    fn snapshot(&self, after: u64) -> MqttSnapshot {
        let first = self.messages.partition_point(|(_, m)| m.sequence <= after);
        MqttSnapshot {
            subscriptions: self.subscriptions.keys().map(|f| f.to_string()).collect(),
            granted_qos: self
                .subscriptions
                .iter()
                .filter_map(|(f, qos)| Some((f.to_string(), (*qos)?)))
                .collect(),
            pending_unsubscribes: self
                .pending_removals
                .values()
                .map(|f| f.to_string())
                .collect(),
            pending: self.pending.values().cloned().collect(),
            messages: self
                .messages
                .range(first..)
                .map(|(_, m)| m.clone())
                .collect(),
            evicted: self.evicted,
            total_rx: self.total_rx,
            cached_rx: self.cached_rx,
        }
    }
}
impl Views {
    /// A dashboard feed must bind a concrete, broker-confirmed subscription.
    /// A wildcard or shared subscription may still be displayed in the ordinary
    /// MQTT UI, but cannot silently authorize a derived exact-topic feed.
    pub(crate) fn dashboard_topic_confirmed(&self, key: SessionKey, topic: &str) -> bool {
        !topic.is_empty()
            && !topic.contains(['\0', '#', '+'])
            && !topic.starts_with("$share/")
            && self.sessions.get(&key).is_some_and(|view| {
                view.subscriptions.get(topic).is_some_and(Option::is_some)
                    && !view
                        .pending_removals
                        .values()
                        .any(|filter| &**filter == topic)
            })
    }

    pub(crate) fn confirmed_dashboard_topics(&self, key: SessionKey) -> Vec<String> {
        self.sessions
            .get(&key)
            .map(|view| {
                view.subscriptions
                    .keys()
                    .filter(|topic| self.dashboard_topic_confirmed(key, topic))
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }
    pub(crate) fn validate(&self, key: SessionKey, topic: &str) -> Result<(), Error> {
        let mut total_bytes = 0;
        let mut total_count = 0;
        for (session, v) in &self.sessions {
            let count = v.pending.len() + v.subscriptions.len();
            let bytes = v
                .pending
                .values()
                .map(String::as_str)
                .chain(v.subscriptions.keys().map(AsRef::as_ref))
                .map(str::len)
                .sum::<usize>();
            total_bytes += bytes;
            total_count += count;
            if *session == key {
                if v.subscriptions.contains_key(topic) || v.pending.values().any(|t| t == topic) {
                    return Err(Error::Operation(
                        "MQTT topic already subscribed or pending".into(),
                    ));
                }
                if count >= TOPIC_COUNT || bytes.saturating_add(topic.len()) > TOPIC_BYTES {
                    return Err(Error::Operation(
                        "MQTT session topic capacity exceeded".into(),
                    ));
                }
            }
        }
        if topic.len() > TOPIC_BYTES
            || total_bytes.saturating_add(topic.len()) > TOTAL_TOPIC_BYTES
            || total_count >= TOTAL_TOPIC_COUNT
        {
            return Err(Error::Operation("MQTT topic capacity exceeded".into()));
        }
        Ok(())
    }
    pub(crate) fn validate_remove(&self, key: SessionKey, filter: &str) -> Result<Arc<str>, Error> {
        let Some(view) = self.sessions.get(&key) else {
            return Err(Error::Operation("MQTT filter is not confirmed".into()));
        };
        if view.pending_removals.values().any(|f| f.as_ref() == filter) {
            return Err(Error::Operation("MQTT unsubscribe already pending".into()));
        }
        // Reuse the confirmed string allocation, so a removal can always be
        // requested for a confirmed entry, including at a full topic quota.
        view.subscriptions
            .get_key_value(filter)
            .map(|(filter, _)| filter.clone())
            .ok_or_else(|| Error::Operation("MQTT filter is not confirmed".into()))
    }

    pub(crate) fn pending_remove(&mut self, key: SessionKey, id: u64, filter: Arc<str>) {
        self.sessions
            .entry(key)
            .or_default()
            .pending_removals
            .insert(id, filter);
    }

    pub(crate) fn connected(
        &mut self,
        key: SessionKey,
        ready: janus_transports::mqtt::MqttReady,
        version: MqttVersion,
    ) {
        let view = self.sessions.entry(key).or_default();
        view.ready = Some(ready);
        view.version = version;
    }

    pub(crate) fn pending(&mut self, key: SessionKey, id: u64, topic: String) {
        self.sessions
            .entry(key)
            .or_default()
            .pending
            .insert(id, topic);
    }
    pub(crate) fn observe(&mut self, key: SessionKey, sequence: u64, event: &TransportEvent) {
        match event {
            TransportEvent::MqttSubscriptionGranted { request_id, qos } => {
                if let Some(v) = self.sessions.get_mut(&key)
                    && v.pending.contains_key(request_id)
                {
                    v.pending_grants.entry(*request_id).or_insert(*qos);
                }
            }
            TransportEvent::CommandCompleted { request_id, result } => {
                if let Some(v) = self.sessions.get_mut(&key) {
                    let qos = v.pending_grants.remove(request_id);
                    if let Some(filter) = v.pending.remove(request_id)
                        && result.is_ok()
                    {
                        v.subscriptions.insert(Arc::from(filter), qos);
                    }
                    if let Some(filter) = v.pending_removals.remove(request_id)
                        && result.is_ok()
                    {
                        v.subscriptions.remove(&filter);
                    }
                }
            }
            TransportEvent::Closed { .. } => {
                self.sessions.remove(&key);
            }
            TransportEvent::Data { packet, .. } => {
                let Route::Topic(topic) = &packet.route else {
                    return;
                };
                let timestamp_ms =
                    janus_core::time::unix_ms_at_capture(packet.timestamp).unwrap_or_default();
                let m = Arc::new(MqttMessage {
                    sequence,
                    timestamp_ms,
                    direction: packet.direction,
                    topic: topic.clone(),
                    retain: packet.retain,
                    mqtt_qos: packet.mqtt_qos,
                    payload: packet.payload.clone(),
                });
                let v = self.sessions.entry(key).or_default();
                let rx = m.direction == Direction::Rx;
                v.total_rx = v.total_rx.saturating_add(u64::from(rx));
                if m.cost() > MAX_BYTES {
                    v.evicted += 1;
                    return;
                }
                self.ordinal += 1;
                v.cached_rx += usize::from(rx);
                v.bytes += m.cost();
                v.messages.push_back((self.ordinal, m));
                while v.bytes > MAX_BYTES || v.messages.len() > MAX_ROWS {
                    v.evict();
                }
                while self.sessions.values().map(|v| v.bytes).sum::<usize>() > 4 * MAX_BYTES
                    || self
                        .sessions
                        .values()
                        .map(|v| v.messages.len())
                        .sum::<usize>()
                        > 4 * MAX_ROWS
                {
                    let Some(oldest) = self
                        .sessions
                        .values_mut()
                        .filter(|s| !s.messages.is_empty())
                        .min_by_key(|v| v.messages[0].0)
                    else {
                        break;
                    };
                    oldest.evict();
                }
            }
            _ => {}
        }
    }
}
impl AppService {
    /// The negotiated protocol for this exact live MQTT session.
    pub fn mqtt_version(&self, key: SessionKey) -> Option<MqttVersion> {
        let live = self.live_session(key)?;
        if live.state != crate::TransportState::Open || !live.capabilities.topics {
            return None;
        }
        Some(
            self.mqtt_views
                .sessions
                .get(&key)
                .map_or(MqttVersion::V311, |v| v.version),
        )
    }

    /// The broker's actual current connection acknowledgement, not a local
    /// inference from Clean Session nor an entry reusable across epochs.
    pub fn mqtt_connack(&self, key: SessionKey) -> Option<janus_transports::mqtt::MqttConnAck> {
        let live = self.live_session(key)?;
        if live.state != crate::TransportState::Open || !live.capabilities.topics {
            return None;
        }
        self.mqtt_views
            .sessions
            .get(&key)?
            .ready
            .as_ref()?
            .snapshot()
    }

    pub fn mqtt5_session_expiry(&self, key: SessionKey) -> Option<u32> {
        self.mqtt_connack(key)?;
        self.mqtt_views
            .sessions
            .get(&key)?
            .ready
            .as_ref()?
            .mqtt5_session_expiry()
    }

    pub fn mqtt_snapshot(&self, key: SessionKey) -> Option<MqttSnapshot> {
        self.mqtt_snapshot_since(key, 0)
    }
    /// Only current-epoch rows newer than the caller's high water mark.
    pub fn mqtt_snapshot_since(&self, key: SessionKey, after: u64) -> Option<MqttSnapshot> {
        if !self.live_session(key)?.capabilities.topics {
            return None;
        }
        Some(
            self.mqtt_views
                .sessions
                .get(&key)
                .map(|v| v.snapshot(after))
                .unwrap_or_default(),
        )
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MqttProfile {
    pub id: String,
    pub name: String,
    pub group: String,
    pub host: String,
    pub client_id: String,
    pub ca_path: String,
    /// Missing in v1 profiles written before cleartext transport selection; always default to TLS.
    #[serde(default)]
    pub plain_tcp: bool,
    /// An explicit WebSocket HTTP path. None preserves the original TCP/TLS choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub websocket_path: Option<String>,
    #[serde(default, skip_serializing_if = "is_mqtt311")]
    pub protocol: MqttVersion,
    #[serde(default = "default_clean_session")]
    pub clean_session: bool,
    /// Older profiles only saved a 3.1.1 flag, even if MQTT 5 was selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mqtt5_clean_start: Option<bool>,
    /// A broker setting only, not a promise that Janus can replay after restart.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mqtt5_session_expiry: u32,
    #[serde(default)]
    pub keep_alive: u16,
    pub port: u16,
    pub collapsed: bool,
}
fn is_mqtt311(version: &MqttVersion) -> bool {
    *version == MqttVersion::V311
}
fn is_zero(value: &u32) -> bool {
    *value == 0
}
fn default_clean_session() -> bool {
    true
}

impl Default for MqttProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            group: String::new(),
            host: String::new(),
            client_id: String::new(),
            ca_path: String::new(),
            plain_tcp: false,
            websocket_path: None,
            protocol: MqttVersion::default(),
            clean_session: default_clean_session(),
            mqtt5_clean_start: None,
            mqtt5_session_expiry: 0,
            keep_alive: 0,
            port: 0,
            collapsed: false,
        }
    }
}

impl MqttProfile {
    /// Profiles accept an origin path, not a full URL or credential-bearing query.
    pub fn valid_websocket_path(path: &str) -> bool {
        path.starts_with('/')
            && !path.starts_with("//")
            && path.len() <= 768
            && path
                .bytes()
                .all(|b| (0x21..=0x7e).contains(&b) && !matches!(b, b'?' | b'#' | b'\\'))
    }

    pub(crate) fn websocket_endpoint(host: &str, port: u16, path: &str, tls: bool) -> String {
        let host = host.trim().trim_matches(['[', ']']);
        let host = if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
            format!("[{ip}]")
        } else {
            host.trim_end_matches('.').to_ascii_lowercase()
        };
        format!("{}://{host}:{port}{path}", if tls { "wss" } else { "ws" })
    }

    /// A WebSocket route must also fit in the stable device/automation identity.
    pub fn valid_websocket_endpoint(host: &str, port: u16, path: &str, tls: bool) -> bool {
        Self::valid_websocket_path(path)
            && Self::websocket_endpoint(host, port, path, tls).len() <= 1024
    }

    /// Prefer v2 if present, without replacing an unreadable v2 by older endpoints.
    pub fn load_book(dir: &Path) -> io::Result<Vec<Self>> {
        let current = dir.join("mqtt-profiles-v2.json");
        match fs::symlink_metadata(&current) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                load_mqtt_profiles(&dir.join("mqtt-profiles-v1.json"))
            }
            Ok(meta) if meta.is_file() => read_profiles(&current, 2),
            Ok(_) => Err(io::ErrorKind::InvalidData.into()),
            Err(error) => Err(error),
        }
    }

    /// Write only after explicit Save/Delete, and preserve v1 for old executables.
    pub fn save_book(dir: &Path, profiles: &[Self]) -> io::Result<()> {
        Self::load_book(dir)?;
        save_profiles(&dir.join("mqtt-profiles-v2.json"), 2, profiles)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profiles {
    version: u32,
    profiles: Vec<MqttProfile>,
}
fn validate(file: &Profiles) -> io::Result<()> {
    let mut ids = BTreeSet::new();
    if file.profiles.len() > 256
        || file.profiles.iter().any(|p| {
            p.id.trim().is_empty()
                || !ids.insert(&p.id)
                || p.port == 0
                || p.host.trim().is_empty()
                || p.host.contains(['@', '/', '?', '#'])
                || p.client_id.trim().is_empty()
                || p.client_id.len() > u16::MAX as usize
                || p.ca_path.contains("-----BEGIN")
                || ((p.mqtt5_clean_start.is_some() || p.mqtt5_session_expiry != 0)
                    && (file.version != 2 || p.protocol != MqttVersion::V5))
                || (p.mqtt5_clean_start == Some(false) && p.mqtt5_session_expiry == 0)
                || p.websocket_path.as_deref().is_some_and(|path| {
                    file.version != 2
                        || !MqttProfile::valid_websocket_endpoint(
                            &p.host,
                            p.port,
                            path,
                            !p.plain_tcp,
                        )
                })
                || [&p.id, &p.name, &p.group, &p.host, &p.client_id, &p.ca_path]
                    .iter()
                    .any(|s| s.chars().any(char::is_control))
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}
const LIMIT: u64 = 1024 * 1024;
pub fn load_mqtt_profiles(path: &Path) -> io::Result<Vec<MqttProfile>> {
    match read_profiles(path, 1) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        result => result,
    }
}
fn read_profiles(path: &Path, version: u32) -> io::Result<Vec<MqttProfile>> {
    let file = File::open(path)?;
    let mut bytes = vec![];
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT as usize {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let data: Profiles = serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    if data.version != version {
        return Err(io::ErrorKind::InvalidData.into());
    }
    validate(&data)?;
    Ok(data.profiles)
}
pub fn save_mqtt_profiles(path: &Path, profiles: &[MqttProfile]) -> io::Result<()> {
    save_profiles(path, 1, profiles)
}
fn save_profiles(path: &Path, version: u32, profiles: &[MqttProfile]) -> io::Result<()> {
    let data = Profiles {
        version,
        profiles: profiles.to_vec(),
    };
    validate(&data)?;
    let bytes = serde_json::to_vec_pretty(&data)?;
    if bytes.len() > LIMIT as usize {
        return Err(io::ErrorKind::InvalidData.into());
    }
    match read_profiles(path, version) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let mut f = File::create_new(&name)?;
    let write = f.write_all(&bytes).and_then(|_| f.sync_all());
    drop(f);
    let result = write.and_then(|_| fs::rename(&name, path));
    if result.is_err() {
        let _ = fs::remove_file(&name);
    }
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn dashboard_topics_never_infer_a_concrete_subscription() {
        let key = SessionKey {
            session_id: 1,
            epoch: 1,
        };
        let mut views = super::Views::default();
        let view = views.sessions.entry(key).or_default();
        view.subscriptions
            .insert(Arc::from("sensor/#"), Some(MqttQos::AtMostOnce));
        view.subscriptions.insert(
            Arc::from("$share/group/sensor/value"),
            Some(MqttQos::AtMostOnce),
        );
        view.subscriptions.insert(Arc::from("sensor/pending"), None);
        assert!(views.confirmed_dashboard_topics(key).is_empty());
        assert!(!views.dashboard_topic_confirmed(key, "sensor/value"));
        views
            .sessions
            .get_mut(&key)
            .unwrap()
            .subscriptions
            .insert(Arc::from("sensor/value"), Some(MqttQos::AtMostOnce));
        assert_eq!(views.confirmed_dashboard_topics(key), vec!["sensor/value"]);
        assert!(!views.dashboard_topic_confirmed(SessionKey { epoch: 2, ..key }, "sensor/value"));
        views.pending_remove(key, 42, Arc::from("sensor/value"));
        assert!(!views.dashboard_topic_confirmed(key, "sensor/value"));
    }
    use super::*;
    use crate::{Boundary, Packet};
    use std::time::Instant;
    fn key(id: u64) -> SessionKey {
        SessionKey {
            session_id: id,
            epoch: 1,
        }
    }
    fn data(len: usize) -> TransportEvent {
        TransportEvent::Data {
            packet: Packet {
                timestamp: Instant::now(),
                direction: Direction::Rx,
                route: Route::Topic("sensor".into()),
                boundary: Boundary::Message,
                payload: vec![1; len].into(),
                retain: true,
                mqtt_qos: None,
            },
            request_id: None,
        }
    }
    #[test]
    fn mqtt_profile_protocol_is_backward_compatible_and_v5_roundtrips() {
        let mut json = serde_json::to_value(MqttProfile::default()).unwrap();
        assert!(json.get("protocol").is_none());
        let legacy: MqttProfile = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(legacy.protocol, MqttVersion::V311);
        json["protocol"] = serde_json::json!("5");
        let v5: MqttProfile = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(v5.protocol, MqttVersion::V5);
        assert_eq!(serde_json::to_value(v5).unwrap(), json);
    }

    #[test]
    fn session_and_global_budgets_evict_oldest() {
        let mut views = Views::default();
        let item = data(1);
        for i in 1..=5001 {
            views.observe(key(1), i, &item);
        }
        let v = views.sessions.get(&key(1)).unwrap();
        assert_eq!(v.evicted, 1);
        assert_eq!(v.snapshot(5000).messages.len(), 1);
        let delta = v.snapshot(5000);
        assert_eq!((delta.cached_rx, delta.total_rx), (5000, 5001));
        let mut tx = data(1);
        if let TransportEvent::Data { packet, .. } = &mut tx {
            packet.direction = Direction::Tx;
        }
        views.observe(key(1), 5002, &tx);
        let mixed = views.sessions[&key(1)].snapshot(5002);
        assert_eq!((mixed.cached_rx, mixed.total_rx), (4999, 5001));
        let large = data(7 * 1024 * 1024);
        for i in 1..=5 {
            views.observe(key(i), 6000, &large);
        }
        assert_eq!(views.sessions[&key(1)].messages.len(), 0);
        assert_eq!(views.sessions[&key(1)].cached_rx, 0);
        assert_eq!(views.sessions[&key(5)].messages.len(), 1);
        views.observe(key(5), 6001, &large);
        assert_eq!(views.sessions[&key(5)].evicted, 1);
    }
    #[test]
    fn topic_quota_includes_pending_and_confirmed_across_epochs() {
        let mut views = Views::default();
        let long = "x".repeat(TOPIC_BYTES - 1);
        for id in 1..=16 {
            let k = key(id);
            views.validate(k, &long).unwrap();
            views.pending(k, 1, long.clone());
            assert!(views.validate(k, &long).is_err());
            views.observe(
                k,
                1,
                &TransportEvent::CommandCompleted {
                    request_id: 1,
                    result: Ok(()),
                },
            );
            assert!(views.validate(k, &long).is_err());
            views.validate(k, "y").unwrap();
            views.pending(k, 2, "y".into());
            assert!(views.validate(k, "z").is_err());
            assert_eq!(views.sessions[&k].subscriptions.len(), 1);
        }
        assert!(views.validate(key(17), "a").is_err());
        views.observe(
            key(1),
            2,
            &TransportEvent::Closed {
                reason: "done".into(),
            },
        );
        views.validate(key(17), "a").unwrap();
    }
    #[test]
    fn unsubscribe_is_exact_epoch_ack_bound_and_does_not_need_more_topic_quota() {
        let mut views = Views::default();
        let k = key(1);
        let wrong_epoch = SessionKey {
            epoch: k.epoch + 1,
            ..k
        };
        let filter = "a".repeat(TOPIC_BYTES);
        views.validate(k, &filter).unwrap();
        views.pending(k, 1, filter.clone());
        let complete = |request_id, result| TransportEvent::CommandCompleted { request_id, result };
        views.observe(k, 1, &complete(1, Ok(())));
        assert!(views.validate(k, "extra").is_err());
        let shared = views.validate_remove(k, &filter).unwrap();
        assert!(Arc::ptr_eq(
            &shared,
            views.sessions[&k]
                .subscriptions
                .get_key_value(filter.as_str())
                .unwrap()
                .0
        ));
        views.pending_remove(k, 2, shared);
        views.observe(wrong_epoch, 2, &complete(2, Ok(())));
        views.observe(k, 2, &complete(5, Ok(())));
        assert!(views.sessions[&k].snapshot(0).pending_unsubscribes.len() == 1);
        views.observe(
            k,
            3,
            &complete(2, Err(janus_transports::TransportError::Unsupported)),
        );
        assert_eq!(
            views.sessions[&k].snapshot(0).subscriptions.as_slice(),
            std::slice::from_ref(&filter)
        );
        assert!(
            views.sessions[&k]
                .snapshot(0)
                .pending_unsubscribes
                .is_empty()
        );
        let shared = views.validate_remove(k, &filter).unwrap();
        views.pending_remove(k, 3, shared);
        views.observe(k, 4, &complete(3, Ok(())));
        assert!(views.sessions[&k].snapshot(0).subscriptions.is_empty());
        views.validate(k, "free").unwrap();
    }

    #[test]
    fn completion_must_match_and_succeed() {
        let mut views = Views::default();
        let k = key(1);
        views.pending(k, 2, "a".into());
        let grant = TransportEvent::MqttSubscriptionGranted {
            request_id: 2,
            qos: MqttQos::AtLeastOnce,
        };
        views.observe(
            SessionKey {
                epoch: k.epoch + 1,
                ..k
            },
            1,
            &grant,
        );
        assert!(views.sessions[&k].pending_grants.is_empty());
        views.observe(k, 1, &grant);
        assert!(views.sessions[&k].snapshot(0).granted_qos.is_empty());
        views.observe(
            k,
            1,
            &TransportEvent::CommandCompleted {
                request_id: 1,
                result: Ok(()),
            },
        );
        assert_eq!(views.sessions[&k].pending.len(), 1);
        views.observe(
            k,
            2,
            &TransportEvent::CommandCompleted {
                request_id: 2,
                result: Err(janus_transports::TransportError::NotOpen),
            },
        );
        assert!(views.sessions[&k].subscriptions.is_empty());
        assert!(views.sessions[&k].pending.is_empty());
        assert!(views.sessions[&k].pending_grants.is_empty());
    }
    #[test]
    fn save_only_non_secret_configuration_and_preserve_bad_files() {
        let path = std::env::temp_dir().join(format!(
            "janus-mqtt-profile-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(load_mqtt_profiles(&path).unwrap().is_empty());
        let mut p = MqttProfile {
            id: "1".into(),
            client_id: "example".into(),
            host: "localhost".into(),
            port: 8883,
            ..Default::default()
        };
        save_mqtt_profiles(&path, std::slice::from_ref(&p)).unwrap();
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let record = saved["profiles"][0].as_object_mut().unwrap();
        for name in [
            "username",
            "password",
            "will",
            "cleartext_credentials",
            "session_present",
        ] {
            assert!(!record.contains_key(name), "transient input leaked: {name}");
        }
        for key in ["plain_tcp", "clean_session", "keep_alive"] {
            record.remove(key);
        }
        fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        let old = load_mqtt_profiles(&path).unwrap().remove(0);
        assert!(!old.plain_tcp);
        assert!(old.clean_session);
        assert_eq!(old.keep_alive, 0);
        p.clean_session = false;
        p.keep_alive = 20;
        p.plain_tcp = true;
        p.name = "copy".into();
        save_mqtt_profiles(&path, std::slice::from_ref(&p)).unwrap();
        assert_eq!(load_mqtt_profiles(&path).unwrap(), vec![p.clone()]);
        p.host = "mqtt://user:pw@test".into();
        assert!(save_mqtt_profiles(&path, &[p]).is_err());
        for invalid in [
            "{",
            "{\"version\":2,\"profiles\":[]}",
            "{\"version\":1,\"profiles\":[],\"password\":true}",
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(save_mqtt_profiles(&path, &[]).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn websocket_profile_book_keeps_rollback_file_and_rejects_invalid_new_book() {
    let path = std::env::temp_dir().join(format!("janus-mqtt-profile-v2-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            for name in ["mqtt-profiles-v1.json", "mqtt-profiles-v2.json"] {
                let _ = fs::remove_file(self.0.join(name));
            }
            let _ = fs::remove_dir(&self.0);
        }
    }
    let fixture = Fixture(path);
    let dir = &fixture.0;
    let legacy = dir.join("mqtt-profiles-v1.json");
    let current = dir.join("mqtt-profiles-v2.json");
    let mut raw = MqttProfile {
        id: "raw".into(),
        name: "raw".into(),
        host: "localhost".into(),
        client_id: "fixture".into(),
        port: 1883,
        plain_tcp: true,
        ..Default::default()
    };
    save_mqtt_profiles(&legacy, std::slice::from_ref(&raw)).unwrap();
    let original = fs::read(&legacy).unwrap();
    assert_eq!(MqttProfile::load_book(dir).unwrap(), vec![raw.clone()]);
    assert!(!current.exists(), "opening the book must not migrate it");
    let mut websocket = MqttProfile {
        id: "websocket".into(),
        name: "ws".into(),
        ..raw.clone()
    };
    websocket.websocket_path = Some("/gateway/mqtt".into());
    assert!(save_mqtt_profiles(&legacy, std::slice::from_ref(&websocket)).is_err());
    assert_eq!(fs::read(&legacy).unwrap(), original);
    raw.name = "edited only in v2".into();
    let all = vec![raw, websocket];
    MqttProfile::save_book(dir, &all).unwrap();
    assert_eq!(MqttProfile::load_book(dir).unwrap(), all);
    assert_eq!(fs::read(&legacy).unwrap(), original);
    assert_eq!(load_mqtt_profiles(&legacy).unwrap()[0].name, "raw");
    assert!(
        load_mqtt_profiles(&current).is_err(),
        "v2 cannot be read as a v1 payload"
    );
    fs::write(&current, b"{invalid").unwrap();
    assert_eq!(
        MqttProfile::load_book(dir).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(MqttProfile::save_book(dir, &all).is_err());
    assert_eq!(fs::read(&current).unwrap(), b"{invalid");
    assert_eq!(fs::read(&legacy).unwrap(), original);
}

#[test]
fn websocket_canonical_endpoint_bounds() {
    let host = format!(
        "{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(61)
    );
    let path = format!("/{}", "p".repeat(758));
    assert_eq!(
        MqttProfile::websocket_endpoint(&host, 65535, &path, true).len(),
        1024
    );
    assert!(MqttProfile::valid_websocket_endpoint(
        &host, 65535, &path, true
    ));
    assert!(MqttProfile::valid_websocket_endpoint(
        &format!("{host}."),
        65535,
        &path,
        true
    ));
    assert!(!MqttProfile::valid_websocket_endpoint(
        &host,
        65535,
        &format!("{path}p"),
        true
    ));
    assert!(MqttProfile::valid_websocket_endpoint(
        &host,
        65535,
        &format!("{path}p"),
        false
    ));
}

#[test]
fn mqtt5_session_policy_is_v2_only_without_saving_recovery_permission() {
    let dir = std::env::temp_dir().join(format!("janus-mqtt-session-v2-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let v1 = dir.join("mqtt-profiles-v1.json");
    let v2 = dir.join("mqtt-profiles-v2.json");
    let mut p = MqttProfile {
        id: "v5".into(),
        name: "v5".into(),
        host: "localhost".into(),
        client_id: "fixture".into(),
        port: 1883,
        protocol: MqttVersion::V5,
        clean_session: false,
        ..Default::default()
    };
    save_mqtt_profiles(&v1, &[p.clone()]).unwrap();
    let before = fs::read(&v1).unwrap();
    let old = &MqttProfile::load_book(&dir).unwrap()[0];
    assert!(old.mqtt5_clean_start.unwrap_or(true));
    assert_eq!(old.mqtt5_session_expiry, 0);
    p.mqtt5_clean_start = Some(false);
    p.mqtt5_session_expiry = 300;
    assert!(save_mqtt_profiles(&v1, &[p.clone()]).is_err());
    MqttProfile::save_book(&dir, &[p.clone()]).unwrap();
    assert_eq!(MqttProfile::load_book(&dir).unwrap(), vec![p.clone()]);
    assert_eq!(fs::read(&v1).unwrap(), before);
    let serialized = fs::read_to_string(&v2).unwrap();
    assert!(!serialized.contains("recover"));
    p.protocol = MqttVersion::V311;
    assert!(MqttProfile::save_book(&dir, &[p]).is_err());
    assert_eq!(fs::read_to_string(&v2).unwrap(), serialized);
    fs::remove_file(v1).unwrap();
    fs::remove_file(v2).unwrap();
    fs::remove_dir(dir).unwrap();
}
