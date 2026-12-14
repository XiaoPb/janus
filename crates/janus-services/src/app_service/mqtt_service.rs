//! Message-oriented side of AppService. Never mix PUBLISH boundaries or topics
//! into the device byte-stream decoder. Live protocol binding is not yet wired:
//! downstream decoders must key state by session, endpoint and concrete topic.
//! One in-flight exchange per session.
use super::{AppService, ServiceMode};
use crate::{
    SessionKey,
    mqtt::{Reply, Request, Session, Ticket},
};
use std::{
    io::{self, ErrorKind},
    net::SocketAddr,
    sync::mpsc::TryRecvError,
    time::Duration,
};

/// Each Received(Some(publication)) carries the concrete topic, even when
/// multiple subscriptions are active. Received(None) means idle, not EOF.
#[derive(Debug)]
pub struct Event {
    pub session: SessionKey,
    pub endpoint: SocketAddr,
    pub client_id: String,
    pub result: io::Result<Reply>,
}

pub(super) struct Actor {
    key: SessionKey,
    endpoint: SocketAddr,
    client_id: String,
    worker: Session,
    pending: Option<Ticket>,
    online: bool,
}

impl AppService {
    /// Blocking: call on the service thread. Only loopback, clean MQTT 3.1.1,
    /// exact topics and QoS 0. Use disconnect_mqtt, not byte-device disconnect.
    pub fn connect_mqtt(
        &mut self,
        endpoint: SocketAddr,
        client_id: &str,
        timeout: Duration,
    ) -> io::Result<SessionKey> {
        if self.mode != ServiceMode::Hardware {
            return Err(ErrorKind::Unsupported.into());
        }
        if self
            .mqtt_sessions
            .values()
            .any(|a| a.endpoint == endpoint && a.client_id == client_id)
        {
            return Err(ErrorKind::AlreadyExists.into());
        }
        let worker = Session::connect(endpoint, client_id, timeout)?;
        let key = SessionKey {
            session_id: self.next_device_id,
            epoch: 1,
        };
        self.next_device_id += 1;
        self.mqtt_sessions.insert(
            key.session_id,
            Actor {
                key,
                endpoint,
                client_id: client_id.into(),
                worker,
                pending: None,
                online: true,
            },
        );
        Ok(key)
    }

    fn mqtt_actor(&mut self, key: SessionKey) -> io::Result<&mut Actor> {
        self.mqtt_sessions
            .get_mut(&key.session_id)
            .filter(|a| a.key == key)
            .ok_or_else(|| ErrorKind::NotConnected.into())
    }

    /// Poll the returned key, including after reconnect failure. Each accepted
    /// reconnect immediately invalidates the old epoch. Re-subscribe explicitly.
    pub fn mqtt_submit(&mut self, key: SessionKey, request: Request) -> io::Result<SessionKey> {
        let actor = self.mqtt_actor(key)?;
        if actor.pending.is_some() {
            return Err(ErrorKind::WouldBlock.into());
        }
        let reconnect = matches!(request, Request::Reconnect);
        if !actor.online && !reconnect {
            return Err(ErrorKind::NotConnected.into());
        }
        actor.pending = Some(actor.worker.submit(request)?);
        if reconnect {
            actor.online = false;
            actor.key.epoch += 1;
        }
        Ok(actor.key)
    }

    /// Nonblocking; None means no completed request. EOF and broken exchanges
    /// produce one error event, then only an explicit reconnect is accepted.
    pub fn mqtt_poll(&mut self, key: SessionKey) -> io::Result<Option<Event>> {
        let actor = self.mqtt_actor(key)?;
        let Some(ticket) = &actor.pending else {
            return Ok(None);
        };
        let result = match ticket.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return Ok(None),
            Err(TryRecvError::Disconnected) => Err(ErrorKind::BrokenPipe.into()),
        };
        actor.pending = None;
        actor.online = match &result {
            Ok(_) => true,
            Err(e) => {
                actor.online
                    && matches!(
                        e.kind(),
                        ErrorKind::PermissionDenied | ErrorKind::InvalidInput
                    )
            }
        };
        Ok(Some(Event {
            session: key,
            endpoint: actor.endpoint,
            client_id: actor.client_id.clone(),
            result,
        }))
    }

    /// Blocking. Retire before stopping; returns true if an outstanding ticket was discarded (its operation may have run).
    pub fn disconnect_mqtt(&mut self, key: SessionKey) -> io::Result<bool> {
        self.mqtt_actor(key)?;
        let mut actor = self
            .mqtt_sessions
            .remove(&key.session_id)
            .ok_or(ErrorKind::NotConnected)?;
        let discarded = actor.pending.take().is_some();
        actor.worker.stop()?;
        Ok(discarded)
    }
}
