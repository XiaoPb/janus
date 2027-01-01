//! A local, passive MQTT dashboard decoder. One exact confirmed subscription,
//! one physical GUI session, and one independent binding generation.
use super::*;
use crate::{Control, RequestId, Route, SendRequest, SessionKey, TransportEvent, mqtt::MqttQos};
use std::collections::BTreeMap;

pub(in crate::app_service) struct MqttFeed {
    pub(in crate::app_service) stream: PlainStream,
    pub(in crate::app_service) topic: String,
    pub(in crate::app_service) generation: u64,
    /// Only locally admitted Dashboard publish requests; no unrelated TX events.
    publishes: BTreeMap<RequestId, Option<Result<(), String>>>,
    invalidated: bool,
}

fn exact_topic(topic: &str) -> bool {
    !topic.is_empty() && topic.len() <= u16::MAX as usize && !topic.contains(['\0', '#', '+'])
}

impl MqttFeed {
    fn new(
        topic: String,
        generation: u64,
        start: Instant,
        config: ProtocolConfig,
    ) -> Result<Self, Error> {
        if !exact_topic(&topic) || topic.starts_with("$share/") {
            return Err(Error::InvalidConfiguration(
                "exact MQTT subscription required".into(),
            ));
        }
        if !MessageProtocol::supports(&config.id) {
            return Err(Error::InvalidConfiguration(
                "unsupported MQTT message protocol".into(),
            ));
        }
        let (codec, protocol) = config.open()?;
        let mut stream = PlainStream::new("mqtt", start);
        stream.boundary = Instant::now();
        stream.codec = codec;
        stream.protocol = protocol;
        Ok(Self {
            stream,
            topic,
            generation,
            publishes: BTreeMap::new(),
            invalidated: false,
        })
    }

    fn binding(&self, device_id: DeviceId) -> StreamBinding {
        StreamBinding {
            device_id,
            transport: TransportType::Mqtt,
            generation: self.generation,
            protocol: *self.stream.protocol,
        }
    }

    fn observe(&mut self, event: &TransportEvent) {
        let stream = &mut self.stream;
        match event {
            TransportEvent::Data { packet, request_id } => {
                if packet.direction == Direction::Tx {
                    if let Some(receipt) = request_id.and_then(|id| self.publishes.get_mut(&id)) {
                        if receipt.is_none() {
                            *receipt = Some(Ok(()));
                        }
                    }
                    return;
                }
                if self.invalidated
                    || packet.boundary != crate::Boundary::Message
                    || !matches!(&packet.route, Route::Topic(topic) if topic == &self.topic)
                    || packet.timestamp < stream.boundary
                {
                    return;
                }
                let time_ms = packet
                    .timestamp
                    .saturating_duration_since(stream.started)
                    .as_millis() as u64;
                stream.history.observed(time_ms);
                let history = &mut stream.history;
                let (errors, unmatched) = MessageProtocol::receive_codec(
                    &mut stream.codec,
                    stream.protocol.id,
                    &packet.payload,
                    |fields, text| {
                        if let Some(sink) = history.csv.as_mut()
                            && packet.timestamp >= sink.since
                        {
                            for (name, value) in &fields {
                                sink.offer_numbers(time_ms, name, *value);
                            }
                            for (name, value) in &text {
                                sink.offer_text(time_ms, name, value);
                            }
                        }
                        history.record(&self.topic, time_ms, fields, text);
                    },
                );
                history.message_diagnostics(errors, unmatched);
            }
            TransportEvent::SendFailed { request_id, error } => {
                if let Some(receipt) = self.publishes.get_mut(request_id) {
                    if receipt.is_none() {
                        *receipt = Some(Err(error.to_string()));
                    }
                }
            }
            // Publish success is emitted by mqtt_sent after the relevant QoS
            // transport confirmation. CommandCompleted belongs to controls.
            _ => {}
        }
    }
}

impl AppService {
    fn mqtt_dashboard_local(&self, key: SessionKey) -> bool {
        self.session_key(key.session_id) == Some(key)
            && !self.lua_owns_session(key)
            && !self.mqtt_sessions.contains_key(&key.session_id)
            && self
                .live_session(key)
                .is_some_and(|s| s.state == crate::TransportState::Open && s.capabilities.topics)
    }

    pub fn mqtt_dashboard_topics(&self, key: SessionKey) -> Vec<String> {
        if !self.mqtt_dashboard_local(key) {
            return Vec::new();
        }
        self.mqtt_views.confirmed_dashboard_topics(key)
    }

    pub fn bind_mqtt_dashboard(
        &mut self,
        key: SessionKey,
        topic: &str,
        config: ProtocolConfig,
    ) -> Result<StreamBinding, Error> {
        if !self.mqtt_dashboard_local(key) || !self.mqtt_views.dashboard_topic_confirmed(key, topic)
        {
            return Err(Error::InvalidConfiguration(
                "exact confirmed local MQTT subscription required".into(),
            ));
        }
        if let Some(Connection::Hardware { stream, .. }) = self.connections.get(&key.session_id)
            && let Some(feed) = stream.mqtt_feed.as_ref()
        {
            self.require_idle_csv_binding(feed.binding(key.session_id))?;
            if feed.publishes.values().any(Option::is_none) {
                return Err(Error::Operation("MQTT dashboard publish pending".into()));
            }
        }
        let Some(Connection::Hardware { stream, generation }) =
            self.connections.get_mut(&key.session_id)
        else {
            return Err(Error::DeviceNotFound(key.session_id));
        };
        if stream.source != "mqtt" {
            return Err(Error::InvalidConfiguration("not MQTT".into()));
        }
        let next = generation
            .load(Ordering::Acquire)
            .checked_add(1)
            .ok_or_else(|| Error::Operation("MQTT binding generation exhausted".into()))?;
        let feed = MqttFeed::new(topic.into(), next, stream.started, config)?;
        let binding = feed.binding(key.session_id);
        stream.mqtt_feed = Some(Box::new(feed));
        generation.store(next, Ordering::Release);
        Ok(binding)
    }

    pub fn clear_mqtt_dashboard(&mut self, binding: StreamBinding) -> Result<(), Error> {
        self.require_idle_csv_binding(binding)?;
        let Some(Connection::Hardware { stream, .. }) =
            self.connections.get_mut(&binding.device_id)
        else {
            return Err(Error::DeviceNotFound(binding.device_id));
        };
        if stream
            .mqtt_feed
            .as_ref()
            .is_none_or(|feed| feed.binding(binding.device_id) != binding)
        {
            return Err(Error::Operation("stale MQTT dashboard binding".into()));
        }
        if stream
            .mqtt_feed
            .as_ref()
            .is_some_and(|feed| feed.publishes.values().any(Option::is_none))
        {
            return Err(Error::Operation("MQTT dashboard publish pending".into()));
        }
        stream.mqtt_feed = None;
        Ok(())
    }

    pub fn mqtt_dashboard_binding(&self, device_id: DeviceId) -> Option<StreamBinding> {
        let key = self.session_key(device_id)?;
        if !self.mqtt_dashboard_local(key) {
            return None;
        }
        let Connection::Hardware { stream, .. } = self.connections.get(&device_id)? else {
            return None;
        };
        let feed = stream.mqtt_feed.as_ref()?;
        if feed.invalidated {
            return None;
        }
        self.mqtt_views
            .dashboard_topic_confirmed(key, &feed.topic)
            .then(|| feed.binding(device_id))
    }

    pub(in crate::app_service) fn mqtt_dashboard_route(
        &self,
        binding: StreamBinding,
    ) -> Result<String, Error> {
        if self.mqtt_dashboard_binding(binding.device_id) != Some(binding) {
            return Err(Error::Operation("stale MQTT dashboard binding".into()));
        }
        let Some(Connection::Hardware { stream, .. }) = self.connections.get(&binding.device_id)
        else {
            return Err(Error::DeviceNotFound(binding.device_id));
        };
        Ok(stream
            .mqtt_feed
            .as_ref()
            .expect("validated feed")
            .topic
            .clone())
    }

    pub(in crate::app_service) fn observe_mqtt_dashboard(
        &mut self,
        key: SessionKey,
        event: &TransportEvent,
    ) {
        if self.session_key(key.session_id) != Some(key) {
            return;
        }
        let Some(Connection::Hardware { stream, .. }) = self.connections.get_mut(&key.session_id)
        else {
            return;
        };
        if let Some(feed) = stream.mqtt_feed.as_mut() {
            if matches!(event, TransportEvent::Closed { .. }) {
                stream.mqtt_feed = None;
            } else {
                // Retire a feed permanently when its exact subscription is
                // lost. Keep pending publish receipts until terminal delivery.
                if !self.mqtt_views.dashboard_topic_confirmed(key, &feed.topic) {
                    feed.invalidated = true;
                    feed.stream.history.csv.take();
                }
                feed.observe(event);
            }
        }
    }

    pub fn acquisition_mqtt_is_open(&self, key: SessionKey, binding: StreamBinding) -> bool {
        key.session_id == binding.device_id
            && self.session_key(binding.device_id) == Some(key)
            && self.mqtt_dashboard_binding(binding.device_id) == Some(binding)
            && self.mqtt_connack(key).is_some()
    }

    pub fn acquisition_mqtt_publish(
        &mut self,
        key: SessionKey,
        binding: StreamBinding,
        topic: &str,
        payload: Vec<u8>,
        qos: MqttQos,
    ) -> Result<RequestId, Error> {
        if !self.acquisition_mqtt_is_open(key, binding) || !exact_topic(topic) {
            return Err(Error::InvalidConfiguration(
                "valid live MQTT binding and explicit exact publish topic required".into(),
            ));
        }
        let Some(Connection::Hardware { stream, .. }) =
            self.connections.get_mut(&binding.device_id)
        else {
            return Err(Error::DeviceNotFound(binding.device_id));
        };
        let feed = stream.mqtt_feed.as_mut().expect("validated feed");
        if feed.publishes.len() >= 128 {
            if let Some(id) = feed
                .publishes
                .iter()
                .find_map(|(id, status)| status.is_some().then_some(*id))
            {
                feed.publishes.remove(&id);
            } else {
                return Err(Error::Operation(
                    "MQTT dashboard publish receipt capacity reached".into(),
                ));
            }
        }
        let id = self.execute_manual(
            key,
            Control::MqttPublish(SendRequest::topic(topic, payload), qos),
        )?;
        let Some(Connection::Hardware { stream, .. }) =
            self.connections.get_mut(&binding.device_id)
        else {
            return Err(Error::DeviceNotFound(binding.device_id));
        };
        stream
            .mqtt_feed
            .as_mut()
            .expect("validated feed")
            .publishes
            .insert(id, None);
        Ok(id)
    }

    pub fn mqtt_acquisition_status(
        &self,
        key: SessionKey,
        id: RequestId,
    ) -> Option<Result<(), String>> {
        if !self.mqtt_dashboard_local(key) {
            return None;
        }
        let Connection::Hardware { stream, .. } = self.connections.get(&key.session_id)? else {
            return None;
        };
        stream.mqtt_feed.as_ref()?.publishes.get(&id)?.clone()
    }
}
