//! Immutable MQTT 3.1.1 client settings; credentials are held only in memory.
use super::{INPUT, LIMIT, client_field, valid_topic};
use rumqttc::mqttbytes::{
    QoS,
    v4::{Connect, LastWill},
};
use std::{
    fmt, io,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CleartextCredentials {
    #[default]
    Reject,
    /// Credentials become visible on the network; requires explicit opt-in.
    Allow,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MqttWillQos {
    AtMostOnce,
    AtLeastOnce,
    ExactlyOnce,
}
pub struct MqttWill {
    topic: String,
    payload: Vec<u8>,
    qos: MqttWillQos,
    retain: bool,
}
impl MqttWill {
    pub fn new(
        topic: impl Into<String>,
        payload: impl Into<Vec<u8>>,
        qos: MqttWillQos,
        retain: bool,
    ) -> io::Result<Self> {
        let topic = topic.into();
        let payload = payload.into();
        if !valid_topic(&topic) || payload.len() > u16::MAX as usize {
            return Err(io::Error::new(INPUT, "invalid MQTT will topic or payload"));
        }
        Ok(Self {
            topic,
            payload,
            qos,
            retain,
        })
    }
}
struct Credentials {
    username: String,
    password: Option<String>,
    cleartext: CleartextCredentials,
}
pub struct Mqtt311Options {
    client_id: String,
    clean_session: bool,
    recover_in_process: bool,
    mqtt5_session: (u32, bool),
    keep_alive: u16,
    credentials: Option<Credentials>,
    will: Option<MqttWill>,
    dial_scope: Option<crate::DialScope>,
}
impl fmt::Debug for Mqtt311Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mqtt311Options")
            .field("client_id", &self.client_id)
            .field("clean_session", &self.clean_session)
            .field("keep_alive", &self.keep_alive)
            .field("credentials_configured", &self.credentials.is_some())
            .field("will_configured", &self.will.is_some())
            .finish()
    }
}
impl Mqtt311Options {
    pub fn new(id: impl Into<String>) -> io::Result<Self> {
        let options = Self::legacy(id.into());
        client_field(&options.client_id)?;
        Ok(options)
    }
    pub(super) fn legacy(client_id: String) -> Self {
        Self {
            client_id,
            clean_session: true,
            recover_in_process: false,
            mqtt5_session: (0, false),
            keep_alive: 0,
            credentials: None,
            will: None,
            dial_scope: None,
        }
    }
    /// Enable address filtering for a managed direct connection.
    pub fn set_dial_scope(&mut self, scope: crate::DialScope) {
        self.dial_scope = Some(scope);
    }
    pub(super) fn dial_scope(&self) -> Option<crate::DialScope> {
        self.dial_scope
    }
    pub fn client_id(&self) -> &str {
        &self.client_id
    }
    /// A subscription cannot survive this connection or be restored on retry.
    pub fn is_transient_session(&self) -> bool {
        self.clean_session && !self.recover_in_process && self.mqtt5_session == (0, false)
    }
    pub fn with_clean_session(mut self, clean_session: bool) -> Self {
        self.clean_session = clean_session;
        self
    }
    /// Opt into one bounded recovery attempt during this logical connection.
    /// Requires Clean Session=false and locally retained state. No disk replay.
    pub fn with_in_process_recovery(mut self) -> io::Result<Self> {
        if self.clean_session {
            return Err(io::Error::new(
                INPUT,
                "MQTT in-process recovery requires Clean Session off",
            ));
        }
        self.recover_in_process = true;
        Ok(self)
    }
    pub(super) fn recover_in_process(&self) -> bool {
        self.recover_in_process
    }
    /// MQTT 5 Session Expiry Interval in seconds (zero deletes broker state).
    /// Recovery is single-attempt, in memory only, and needs a nonzero expiry.
    /// Clean Start is independent; a retry always uses Clean Start=false.
    pub fn with_mqtt5_session(mut self, expiry: u32, recover: bool) -> io::Result<Self> {
        if (expiry == 0 && recover) || self.recover_in_process {
            return Err(io::Error::new(
                INPUT,
                "invalid MQTT 5 session recovery policy",
            ));
        }
        self.mqtt5_session = (expiry, recover);
        Ok(self)
    }
    pub(super) fn mqtt5_session(&self) -> (u32, bool) {
        self.mqtt5_session
    }
    pub fn with_keep_alive(mut self, keep_alive: Duration) -> io::Result<Self> {
        if keep_alive.subsec_nanos() != 0 {
            return Err(io::Error::new(
                INPUT,
                "MQTT keepalive must be a whole number of seconds",
            ));
        }
        self.keep_alive = u16::try_from(keep_alive.as_secs())
            .map_err(|_| io::Error::new(INPUT, "MQTT keepalive exceeds protocol range"))?;
        Ok(self)
    }
    pub fn with_credentials(
        mut self,
        username: impl Into<String>,
        password: Option<String>,
        cleartext: CleartextCredentials,
    ) -> io::Result<Self> {
        let username = username.into();
        if username.is_empty()
            || username.len() > u16::MAX as usize
            || username.contains('\0')
            || password
                .as_ref()
                .is_some_and(|p| p.is_empty() || p.len() > u16::MAX as usize)
        {
            return Err(io::Error::new(
                INPUT,
                "invalid MQTT credentials length or username",
            ));
        }
        self.credentials = Some(Credentials {
            username,
            password,
            cleartext,
        });
        Ok(self)
    }
    pub fn with_will(mut self, will: MqttWill) -> Self {
        self.will = Some(will);
        self
    }
    pub(super) fn connect(&self, tls: bool) -> io::Result<Connect> {
        client_field(&self.client_id)?;
        if self.clean_session && self.recover_in_process {
            return Err(io::Error::new(
                INPUT,
                "MQTT in-process recovery requires Clean Session off",
            ));
        }
        if !tls
            && self
                .credentials
                .as_ref()
                .is_some_and(|c| c.cleartext != CleartextCredentials::Allow)
        {
            return Err(io::Error::new(
                INPUT,
                "MQTT credentials require TLS or explicit cleartext opt-in",
            ));
        }
        let mut connect = Connect::new(&self.client_id);
        connect.clean_session = self.clean_session;
        connect.keep_alive = self.keep_alive;
        if let Some(w) = &self.will {
            connect.last_will = Some(LastWill::new(
                w.topic.clone(),
                w.payload.clone(),
                match w.qos {
                    MqttWillQos::AtMostOnce => QoS::AtMostOnce,
                    MqttWillQos::AtLeastOnce => QoS::AtLeastOnce,
                    MqttWillQos::ExactlyOnce => QoS::ExactlyOnce,
                },
                w.retain,
            ));
        }
        if let Some(c) = &self.credentials {
            // rumqttc v4 encodes an empty password as absent (valid username-only).
            connect.set_login(c.username.clone(), c.password.clone().unwrap_or_default());
        }
        if connect.size() > LIMIT {
            return Err(io::Error::new(
                INPUT,
                "MQTT CONNECT exceeds maximum packet size",
            ));
        }
        Ok(connect)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MqttConnAck {
    pub session_present: bool,
}
type MqttReadyState = Option<(MqttConnAck, Option<u32>)>;

#[derive(Clone, Default)]
pub struct MqttReady(Arc<Mutex<MqttReadyState>>);
impl MqttReady {
    /// Most recent accepted CONNACK, cleared when a new worker starts.
    ///
    /// Sample this after that cycle's Opened event. A raw Session emits Opening
    /// before the worker starts, so Opening alone does not reset this snapshot.
    pub fn snapshot(&self) -> Option<MqttConnAck> {
        self.0.lock().unwrap().map(|(ack, _)| ack)
    }
    /// Effective MQTT 5 Session Expiry Interval after broker negotiation.
    pub fn mqtt5_session_expiry(&self) -> Option<u32> {
        self.0.lock().unwrap().and_then(|(_, expiry)| expiry)
    }
    pub(super) fn set(&self, value: Option<(MqttConnAck, Option<u32>)>) {
        *self.0.lock().unwrap() = value;
    }
}
