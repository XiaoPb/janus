//! MQTT uses the same live session and bus as other transports. The legacy
//! request/reply facade below observes that stream, never reads the socket.
use super::*;
use crate::{
    Control, Packet, RequestId, Route, SendRequest, SessionKey, TransportEvent,
    mqtt::{Publication, Reply, Request},
};
use janus_transports::TransportError;
use std::{
    collections::VecDeque,
    io::{self, ErrorKind},
    net::SocketAddr,
};

#[derive(Debug)]
pub struct Event {
    pub session: SessionKey,
    pub endpoint: SocketAddr,
    pub client_id: String,
    pub result: io::Result<Reply>,
}

enum Pending {
    Command(RequestId),
    Receive(Instant),
    Ready(io::Result<Reply>),
}

pub(super) struct Actor {
    pub(super) key: SessionKey,
    endpoint: SocketAddr,
    client_id: String,
    timeout: Duration,
    pending: Option<Pending>,
    // Only legacy consumers need a pull queue.
    inbox: Option<VecDeque<Publication>>,
    terminal: Option<io::Error>,
    retired: bool,
}

fn io_error(error: &TransportError) -> io::Error {
    match error {
        TransportError::Io(kind, msg) => io::Error::new(*kind, msg.clone()),
        TransportError::Diagnosed { incident, .. } => {
            // The ordered service event already owns this incident; preserve
            // the legacy kind and human error without reporting it again.
            let kind = incident.io_kind.unwrap_or(match incident.reason {
                janus_core::diagnostic::Reason::NotOpen => ErrorKind::NotConnected,
                janus_core::diagnostic::Reason::QueueFull => ErrorKind::WouldBlock,
                janus_core::diagnostic::Reason::Invalid => ErrorKind::InvalidInput,
                _ => ErrorKind::Other,
            });
            io::Error::new(kind, error.display_with_diagnostic())
        }
        TransportError::InvalidConfiguration(_) => {
            io::Error::new(ErrorKind::InvalidInput, error.to_string())
        }
        TransportError::NotOpen => ErrorKind::NotConnected.into(),
        TransportError::QueueFull => ErrorKind::WouldBlock.into(),
        _ => io::Error::other(error.to_string()),
    }
}

impl AppService {
    /// Service-thread handshake. Subsequent RX needs no Receive command.
    pub fn connect_mqtt(
        &mut self,
        endpoint: SocketAddr,
        client_id: &str,
        timeout: Duration,
    ) -> io::Result<SessionKey> {
        if self.mode != ServiceMode::Hardware {
            return Err(ErrorKind::Unsupported.into());
        }
        if timeout.is_zero() || timeout > Duration::from_secs(2) {
            return Err(ErrorKind::InvalidInput.into());
        }
        if self
            .mqtt_sessions
            .values()
            .any(|a| a.endpoint == endpoint && a.client_id == client_id)
        {
            return Err(ErrorKind::AlreadyExists.into());
        }
        let key = SessionKey {
            session_id: self.next_device_id,
            epoch: 1,
        };
        self.start_mqtt(key, endpoint, client_id, timeout)?;
        self.next_device_id += 1;
        self.mqtt_sessions.insert(
            key.session_id,
            Actor {
                key,
                endpoint,
                client_id: client_id.into(),
                timeout,
                pending: None,
                inbox: None,
                terminal: None,
                retired: false,
            },
        );
        Ok(key)
    }

    fn start_mqtt(
        &mut self,
        key: SessionKey,
        endpoint: SocketAddr,
        client_id: &str,
        timeout: Duration,
    ) -> io::Result<()> {
        let driver = janus_transports::mqtt::session(endpoint, client_id, timeout);
        let stream = PlainStream::new("mqtt", Instant::now());
        self.devices
            .connect_session_io(key, driver)
            .map_err(|error| {
                crate::device_manager::report_transport_io(
                    janus_core::diagnostic::Domain::Mqtt,
                    error,
                )
            })?;
        self.connections.insert(
            key.session_id,
            Connection::Hardware {
                generation: Arc::new(AtomicU64::new(key.epoch)),
                stream,
            },
        );
        self.automation_devices.insert(
            key.session_id,
            crate::automation_plans::DeviceIdentity::Mqtt {
                endpoint: endpoint.to_string(),
                client_id: client_id.into(),
                tls: false,
            },
        );
        self.publish_connected(key.session_id, TransportType::Mqtt);
        Ok(())
    }

    fn mqtt_actor(&mut self, key: SessionKey) -> io::Result<&mut Actor> {
        self.mqtt_sessions
            .get_mut(&key.session_id)
            .filter(|a| a.key == key)
            .ok_or_else(|| ErrorKind::NotConnected.into())
    }

    pub(super) fn handle_mqtt_event(&mut self, key: SessionKey, event: &TransportEvent) {
        if let TransportEvent::Data { packet, .. } = event {
            self.message(key, packet);
        }
        // Only the legacy request/reply API needs an inbox.
        let Ok(a) = self.mqtt_actor(key) else { return };
        let mut completion = None;
        match event {
            TransportEvent::Data { packet, request_id } => {
                if let Some(id) = request_id {
                    completion = Some((*id, Ok(Reply::Complete)));
                } else if let (Some(inbox), Route::Topic(topic)) = (&mut a.inbox, &packet.route) {
                    if inbox.len() >= 32 {
                        a.terminal = Some(io::Error::other("legacy MQTT receiver lagged"));
                        a.inbox = None;
                    } else {
                        inbox.push_back(Publication {
                            topic: topic.clone(),
                            payload: packet.payload.to_vec(),
                            retain: packet.retain,
                        });
                    }
                }
            }
            TransportEvent::CommandCompleted { request_id, result } => {
                completion = Some((
                    *request_id,
                    result.as_ref().map(|_| Reply::Complete).map_err(io_error),
                ))
            }
            TransportEvent::SendFailed { request_id, error } => {
                completion = Some((*request_id, Err(io_error(error))))
            }
            TransportEvent::Error(error) => a.terminal = Some(io_error(error)),
            TransportEvent::Closed { .. } => {
                a.terminal
                    .get_or_insert_with(|| ErrorKind::UnexpectedEof.into());
            }
            _ => {}
        }
        if let Some((id, result)) = completion {
            let a = self.mqtt_actor(key).expect("active MQTT session");
            if matches!(a.pending, Some(Pending::Command(other)) if id == other) {
                a.pending = Some(Pending::Ready(result));
            }
        }
    }

    // A publication is a complete message. Never carry decoder state or a
    // partial UTF-8 sequence across messages, even on the same topic.
    fn message(&mut self, key: SessionKey, packet: &Packet) {
        let Route::Topic(topic) = &packet.route else {
            return;
        };
        let device_id = key.session_id;
        let direction = packet.direction;
        let Some(Connection::Hardware { stream, generation }) =
            self.connections.get_mut(&device_id)
        else {
            return;
        };
        let generation = generation.load(Ordering::Acquire);
        if let Some(writer) = self.recordings.get_mut(&device_id) {
            writer.offer_message(packet);
        }
        let direction_name = if direction == Direction::Rx {
            "rx"
        } else {
            "tx"
        };
        self.event_bus.publish(AppEvent::FrameReceived {
            device_id,
            frame: janus_core::Frame {
                device_id,
                timestamp: packet.timestamp,
                direction,
                channel: format!("mqtt/{topic}/{direction_name}"),
                value: None,
                raw: packet.payload.to_vec(),
            },
        });
        let text = String::from_utf8_lossy(&packet.payload);
        self.event_bus.publish(AppEvent::TextLine {
            device_id,
            direction,
            line: format!("[{topic}] {text}"),
        });
        if direction != Direction::Rx || packet.timestamp < stream.boundary {
            return;
        }
        let Ok(text) = std::str::from_utf8(&packet.payload) else {
            return;
        };
        for line in text.lines() {
            let Some((field, value)) = parse_key_value(line) else {
                continue;
            };
            if stream.key.as_deref().is_some_and(|k| k != field) {
                continue;
            }
            let channel = format!("{}/{topic}/{field}", topic.len());
            let ts = packet
                .timestamp
                .saturating_duration_since(stream.started)
                .as_secs_f64()
                .max(stream.last_ts.next_up());
            stream.last_ts = ts;
            self.pipeline.push_stream(
                "mqtt",
                *stream.protocol,
                device_id,
                generation,
                &channel,
                PlotSample { ts, value },
            );
            self.event_bus.publish(AppEvent::PlotPoint {
                device_id,
                channel,
                ts,
                value,
                generation,
            });
        }
    }

    /// Start a clean connection, retiring the prior epoch even on failure.
    /// Re-subscribe explicitly. On failure retrieve the new key via session_key.
    pub fn reconnect_mqtt(&mut self, key: SessionKey) -> io::Result<SessionKey> {
        let a = self.mqtt_actor(key)?;
        let (addr, client, timeout) = (a.endpoint, a.client_id.clone(), a.timeout);
        if self.devices.key(key.session_id).is_some() {
            self.close_hardware(key.session_id)
                .map_err(|e| io::Error::other(e.to_string()))?;
        }
        let fresh = SessionKey {
            epoch: key.epoch + 1,
            ..key
        };
        let a = self.mqtt_actor(key)?;
        a.key = fresh;
        a.inbox = None;
        a.pending = None;
        a.retired = true;
        a.terminal = None;
        self.start_mqtt(fresh, addr, &client, timeout)?;
        self.mqtt_actor(fresh)?.retired = false;
        Ok(fresh)
    }

    /// Legacy single-request API. New callers use execute/send_request and
    /// subscribe to AppEvent::Transport.
    pub fn mqtt_submit(&mut self, key: SessionKey, request: Request) -> io::Result<SessionKey> {
        let a = self.mqtt_actor(key)?;
        if a.pending.is_some() {
            return Err(ErrorKind::WouldBlock.into());
        }
        if matches!(request, Request::Reconnect) {
            let result = self.reconnect_mqtt(key);
            let a = self.mqtt_sessions.get_mut(&key.session_id).unwrap();
            a.pending = Some(Pending::Ready(result.map(|_| Reply::Complete)));
            return Ok(a.key);
        }
        if a.retired {
            return Err(ErrorKind::NotConnected.into());
        }
        if let Request::Subscribe(topic) | Request::Publish(Publication { topic, .. }) = &request {
            let size = match &request {
                Request::Publish(p) => p.payload.len(),
                _ => 0,
            };
            if topic.is_empty()
                || topic.len() > u16::MAX as usize
                || topic.contains(['\0', '#', '+'])
                || size > 1024 * 1024 - 2 - topic.len()
            {
                return Err(ErrorKind::InvalidInput.into());
            }
        }
        a.inbox.get_or_insert_default();
        let pending = match request {
            Request::Receive => Pending::Receive(Instant::now() + a.timeout),
            Request::Subscribe(topic) => Pending::Command(
                self.execute(key, Control::Subscribe(topic))
                    .map_err(|e| io::Error::other(e.to_string()))?,
            ),
            Request::Publish(p) => {
                let mut request = SendRequest::topic(p.topic, p.payload);
                request.retain = p.retain;
                Pending::Command(
                    self.send_request(key, request)
                        .map_err(|e| io::Error::other(e.to_string()))?,
                )
            }
            Request::Reconnect => unreachable!(),
        };
        self.mqtt_actor(key)?.pending = Some(pending);
        Ok(key)
    }

    pub fn mqtt_poll(&mut self, key: SessionKey) -> io::Result<Option<Event>> {
        self.mqtt_actor(key)?;
        self.dispatch_ready();
        let a = self.mqtt_actor(key)?;
        let result = match a.pending.take() {
            Some(Pending::Ready(result)) => result,
            Some(Pending::Receive(deadline)) => {
                if let Some(p) = a.inbox.as_mut().and_then(VecDeque::pop_front) {
                    Ok(Reply::Received(Some(p)))
                } else if let Some(e) = a.terminal.take() {
                    a.retired = true;
                    Err(e)
                } else if Instant::now() >= deadline {
                    Ok(Reply::Received(None))
                } else {
                    a.pending = Some(Pending::Receive(deadline));
                    return Ok(None);
                }
            }
            other => {
                a.pending = other;
                return Ok(None);
            }
        };
        Ok(Some(Event {
            session: key,
            endpoint: a.endpoint,
            client_id: a.client_id.clone(),
            result,
        }))
    }

    pub fn disconnect_mqtt(&mut self, key: SessionKey) -> io::Result<bool> {
        let discarded = self.mqtt_actor(key)?.pending.is_some();
        if self.devices.key(key.session_id).is_some() {
            self.close_hardware(key.session_id)
                .map_err(|e| io::Error::other(e.to_string()))?;
        }
        self.mqtt_sessions.remove(&key.session_id);
        Ok(discarded)
    }
}
