//! Per-session MQTT worker. No automatic retries or subscription replay.
//! Poll a ticket with try_recv; a dropped ticket does not cancel a command.
//! Stop/drop cancels queued requests, waits for the current exchange and disconnects.
//! Only call blocking connect/stop/drop outside the UI event loop.
pub use crate::app_service::mqtt_service::Event;
use janus_transports::mqtt::Mqtt311Client;
/// Negotiated protocol version of a live MQTT session.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MqttVersion {
    #[default]
    #[serde(rename = "3.1.1")]
    V311,
    #[serde(rename = "5")]
    V5,
}

pub use janus_transports::mqtt::{
    CleartextCredentials, Mqtt5RetainHandling, Mqtt5SubscribeOptions, Mqtt311Options, MqttConnAck,
    MqttQos, MqttTopicFilter, MqttWill, MqttWillQos, Publication, valid_filter,
};
use std::{
    io::{self, ErrorKind},
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const CAPACITY: usize = 8;

#[derive(Debug)]
pub enum Request {
    Subscribe(String),
    /// Completion means written, not broker-acknowledged.
    Publish(Publication),
    /// One message, or None on idle timeout.
    Receive,
    /// Drops all subscriptions and pending messages; subscribe again explicitly.
    Reconnect,
}

pub type Ticket = Receiver<io::Result<Reply>>;
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Complete,
    Received(Option<Publication>),
}

/// Provider must bound all exchanges, including shutdown.
pub trait Provider: Send + 'static {
    fn execute(&mut self, request: Request) -> io::Result<Reply>;
    fn disconnect(&mut self) -> io::Result<()>;
}

impl Provider for Mqtt311Client {
    fn execute(&mut self, request: Request) -> io::Result<Reply> {
        match request {
            Request::Subscribe(topic) => self.subscribe(&topic)?,
            Request::Publish(p) => self.publish(&p.topic, &p.payload, p.retain)?,
            Request::Receive => return self.receive().map(Reply::Received),
            Request::Reconnect => self.reconnect()?,
        }
        Ok(Reply::Complete)
    }
    fn disconnect(&mut self) -> io::Result<()> {
        Mqtt311Client::disconnect(self)
    }
}

type Job = (Request, SyncSender<io::Result<Reply>>);
pub struct Session {
    tx: Option<SyncSender<Job>>,
    closing: Arc<AtomicBool>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl Session {
    /// Exact topics, clean session, QoS 0, plain TCP. Limit each I/O phase
    /// to two seconds so shutdown never inherits the transport's 300s maximum.
    pub fn connect(addr: SocketAddr, id: &str, timeout: Duration) -> io::Result<Self> {
        if timeout > Duration::from_secs(2) {
            return Err(ErrorKind::InvalidInput.into());
        }
        Self::start(Mqtt311Client::connect(addr, id, timeout)?)
    }

    pub fn start(mut provider: impl Provider) -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<Job>(CAPACITY);
        let closing = Arc::new(AtomicBool::new(false));
        let flag = closing.clone();
        let worker = thread::Builder::new()
            .name("janus-mqtt".into())
            .spawn(move || {
                for (request, reply) in rx {
                    if flag.load(Ordering::Acquire) {
                        let _ = reply.send(Err(ErrorKind::Interrupted.into()));
                    } else {
                        let _ = reply.send(provider.execute(request));
                    }
                }
                provider.disconnect()
            })?;
        Ok(Self {
            tx: Some(tx),
            closing,
            worker: Some(worker),
        })
    }

    /// Full queue returns WouldBlock without evicting older commands.
    pub fn submit(&self, mut request: Request) -> io::Result<Ticket> {
        let (topic, size) = match &mut request {
            Request::Subscribe(s) => (Some(s), 0),
            Request::Publish(p) => (Some(&mut p.topic), p.payload.len()),
            _ => (None, 0),
        };
        if let Some(topic) = topic {
            if topic.is_empty()
                || topic.len() > u16::MAX as usize
                || topic.contains(['\0', '#', '+'])
                || size > 1024 * 1024 - 2 - topic.len()
            {
                return Err(ErrorKind::InvalidInput.into());
            }
            topic.shrink_to_fit();
        }
        if let Request::Publish(p) = &mut request {
            p.payload.shrink_to_fit();
        }
        let (reply, ticket) = mpsc::sync_channel(1);
        self.tx
            .as_ref()
            .ok_or(ErrorKind::NotConnected)?
            .try_send((request, reply))
            .map_err(|e| match e {
                TrySendError::Full(_) => ErrorKind::WouldBlock,
                TrySendError::Disconnected(_) => ErrorKind::NotConnected,
            })?;
        Ok(ticket)
    }

    pub fn stop(&mut self) -> io::Result<()> {
        self.closing.store(true, Ordering::Release);
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            return worker
                .join()
                .map_err(|_| io::Error::other("MQTT worker panicked"))?;
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
