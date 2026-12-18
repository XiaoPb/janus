//! Resident MQTT options. Applications never infer an RX topic from a shared filter.
use super::*;
use janus_services::mqtt::{Mqtt5RetainHandling, Mqtt5SubscribeOptions, MqttQos, MqttVersion};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Subscription {
    pub(super) topic: String,
    pub(super) filter: String,
    qos: MqttQos,
    v5: Option<Mqtt5SubscribeOptions>,
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    qos: Option<u8>,
    shared_group: Option<String>,
    identifier: Option<u32>,
    no_local: Option<bool>,
    retain_as_published: Option<bool>,
    retain_handling: Option<RetainHandling>,
    user_properties: Option<Vec<UserProperty>>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum RetainHandling {
    Always,
    NewOnly,
    Never,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct UserProperty {
    name: String,
    value: String,
}

pub(super) fn subscription_schema() -> Value {
    json!({
        "type":"object","additionalProperties":false,"properties":{
            "qos":{"type":"integer","minimum":0,"maximum":2},
            "shared_group":{"type":"string","minLength":1,"maxLength":128},
            "identifier":{"type":"integer","minimum":1,"maximum":268435455},
            "no_local":{"type":"boolean"},
            "retain_as_published":{"type":"boolean"},
            "retain_handling":{"enum":["always","new_only","never"]},
            "user_properties":{"type":"array","maxItems":16,"items":{
                "type":"object","additionalProperties":false,"required":["name","value"],"properties":{
                    "name":{"type":"string","maxLength":256},
                    "value":{"type":"string","maxLength":256}
                }
            }}
        }
    })
}

fn qos(value: u8) -> Option<MqttQos> {
    Some(match value {
        0 => MqttQos::AtMostOnce,
        1 => MqttQos::AtLeastOnce,
        2 => MqttQos::ExactlyOnce,
        _ => return None,
    })
}

impl Subscription {
    pub(super) fn parse(
        topic: &str,
        options: Option<&Value>,
        version: MqttVersion,
    ) -> Result<Option<Self>, &'static str> {
        if topic.is_empty() {
            return if options.is_none() {
                Ok(None)
            } else {
                Err("MQTT subscription options require an exact receive topic")
            };
        }
        if !direct_topic(topic) || topic.chars().any(char::is_control) {
            return Err("Use an exact MQTT receive topic");
        }
        if options.is_some_and(|value| {
            !value
                .as_object()
                .is_some_and(|o| o.values().all(|field| !field.is_null()))
        }) {
            return Err("Invalid MQTT subscription options");
        }
        let o: Options = options
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()
            .map_err(|_| "Invalid MQTT subscription options")?
            .unwrap_or_default();
        let qos = qos(o.qos.unwrap_or(0)).ok_or("Invalid MQTT subscription QoS")?;
        let use_v5 = o.shared_group.is_some()
            || o.identifier.is_some()
            || o.no_local.is_some()
            || o.retain_as_published.is_some()
            || o.retain_handling.is_some()
            || o.user_properties.is_some();
        if use_v5 && version != MqttVersion::V5 {
            return Err("Advanced subscription options require MQTT 5");
        }
        let filter = match o.shared_group {
            Some(group) => {
                if group.is_empty()
                    || group.len() > 128
                    || group.contains(['/', '+', '#'])
                    || group.chars().any(char::is_control)
                    || o.no_local == Some(true)
                {
                    return Err("Invalid MQTT 5 shared group or No Local option");
                }
                format!("$share/{group}/{topic}")
            }
            None => topic.to_owned(),
        };
        let v5 = if use_v5 {
            let properties = o.user_properties.unwrap_or_default();
            if properties.len() > 16
                || properties
                    .iter()
                    .any(|p| p.name.len() > 256 || p.value.len() > 256)
            {
                return Err("MQTT user properties exceed the MCP limit");
            }
            Some(
                Mqtt5SubscribeOptions::new(
                    qos,
                    o.identifier,
                    o.no_local.unwrap_or(false),
                    o.retain_as_published.unwrap_or(false),
                    match o.retain_handling {
                        None | Some(RetainHandling::Always) => Mqtt5RetainHandling::Always,
                        Some(RetainHandling::NewOnly) => Mqtt5RetainHandling::NewOnly,
                        Some(RetainHandling::Never) => Mqtt5RetainHandling::Never,
                    },
                    properties.into_iter().map(|p| (p.name, p.value)).collect(),
                )
                .map_err(|_| "Invalid MQTT 5 subscription options")?,
            )
        } else {
            None
        };
        Ok(Some(Self {
            topic: topic.to_owned(),
            filter,
            qos,
            v5,
        }))
    }

    pub(super) fn control(&self) -> Control {
        match &self.v5 {
            Some(options) => Control::Mqtt5Subscribe(self.filter.clone(), options.clone()),
            None => Control::MqttSubscribe(self.filter.clone(), self.qos),
        }
    }
}

pub(super) fn publish(
    state: &RouteState,
    service: &mut janus_services::AppService,
    key: SessionKey,
    tx: &str,
    bytes: Vec<u8>,
    args: &serde_json::Map<String, Value>,
) -> Result<u64, &'static str> {
    if tx.is_empty() {
        return Err("MQTT publishing not configured");
    }
    let advanced = args.contains_key("qos") || args.contains_key("retain");
    let request = SendRequest::topic(tx.to_owned(), bytes);
    if !advanced {
        return service
            .send_request(key, request)
            .map_err(|_| "Transport request rejected");
    }
    if !state.owned || !state.permissions.connections {
        return Err("Advanced publishing requires a connection opened by this client");
    }
    let qos = direct_number::<u8>(args, "qos", Some(0))
        .and_then(qos)
        .ok_or("Invalid MQTT publication QoS")?;
    let retain = match args.get("retain") {
        None => false,
        Some(Value::Bool(value)) => *value,
        _ => return Err("Invalid MQTT retain flag"),
    };
    service
        .execute_manual(
            key,
            Control::MqttPublish(SendRequest { retain, ..request }, qos),
        )
        .map_err(|_| "Transport request rejected")
}

#[derive(Clone, Copy)]
struct Change {
    id: u64,
    subscribe: bool,
    granted: Option<MqttQos>,
}

pub(super) struct Receive {
    subscription: Subscription,
    broker_qos: Option<MqttQos>,
    active: bool,
    pending: Option<Change>,
    last: Option<(u64, bool)>,
}

impl Receive {
    pub(super) fn active(subscription: Subscription, qos: MqttQos) -> Self {
        Self {
            subscription,
            broker_qos: Some(qos),
            active: true,
            pending: None,
            last: None,
        }
    }

    pub(super) fn allows_ingress(&self) -> bool {
        self.active
    }

    pub(super) fn observe(&mut self, event: &TransportEvent) {
        let Some(change) = self.pending.as_mut() else {
            return;
        };
        match event {
            TransportEvent::MqttSubscriptionGranted { request_id, qos }
                if *request_id == change.id && change.subscribe =>
            {
                change.granted = Some(*qos);
            }
            TransportEvent::CommandCompleted { request_id, result } if *request_id == change.id => {
                let ok = result.is_ok() && (!change.subscribe || change.granted.is_some());
                if ok {
                    self.broker_qos = change.granted;
                    self.active = change.subscribe;
                }
                // Failed unsubscribe leaves the broker grant present, but stays
                // closed locally. Ask for a fresh unsubscribe before re-enabling.
                self.last = Some((change.id, ok));
                self.pending = None;
            }
            _ => {}
        }
    }

    fn info(&self, id: Option<u64>) -> Value {
        let status = match id {
            Some(id) if self.pending.is_some_and(|change| change.id == id) => "pending",
            Some(id) if self.last == Some((id, true)) => "completed",
            Some(id) if self.last == Some((id, false)) => "failed",
            Some(_) => return failure("Unknown MQTT subscription request"),
            None => "ready",
        };
        output(json!({
            "status":status,
            "topic":self.subscription.topic,
            "active":self.active,
            "broker_subscribed":self.broker_qos.is_some(),
            "granted_qos":self.broker_qos.map(|qos| qos as u8),
            "pending":self.pending.map(|change| change.id)
        }))
    }
}

pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "mqtt_subscribe" | "mqtt_unsubscribe" | "mqtt_subscription_status"
    )
}

pub(super) fn allows(global: Permissions, mask: u16) -> bool {
    global.connections
        && Direct::route_permissions(mask, global).receive
        && mask & Direct::Mqtt.bit() != 0
}

pub(super) fn tools(global: Permissions, mask: u16) -> Vec<Value> {
    if !allows(global, mask) {
        return Vec::new();
    }
    [
        (
            "mqtt_subscribe",
            "Enable the exact receive subscription declared in mqtt_open.",
        ),
        (
            "mqtt_unsubscribe",
            "Disable the declared receive subscription and clear local receive data.",
        ),
        (
            "mqtt_subscription_status",
            "Read receive state or poll an exact subscription request.",
        ),
    ]
    .into_iter()
    .map(|(name, description)| {
        let mut props = json!({"device":{"type":"integer","minimum":1}});
        if name == "mqtt_subscription_status" {
            props["id"] = json!({"type":"integer","minimum":0});
        }
        json!({"name":name,"description":description,"inputSchema":{
            "type":"object","additionalProperties":false,"required":["device"],"properties":props
        }})
    })
    .collect()
}

pub(super) fn change_subscription(
    state: &mut RouteState,
    service: &mut janus_services::AppService,
    name: &str,
    args: &serde_json::Map<String, Value>,
) -> Value {
    let Some(key) = state
        .binding
        .filter(|_| state.owned && state.permissions.connections && state.permissions.receive)
    else {
        return failure(
            "MQTT subscription control requires a receive-enabled connection opened by this client",
        );
    };
    let Some(rx) = state.mqtt_receive.as_mut() else {
        return failure("The client-owned MQTT connection has no declared receive topic");
    };
    if name == "mqtt_subscription_status" {
        let id = match (args.len(), args.get("id").and_then(Value::as_u64)) {
            (0, _) => None,
            (1, Some(id)) => Some(id),
            _ => return failure("Invalid MQTT subscription request ID"),
        };
        return rx.info(id);
    }
    if !args.is_empty() {
        return failure("MQTT subscription control cannot change the declared filter or options");
    }
    if rx.pending.is_some() {
        return failure("MQTT subscription request already pending");
    }
    let subscribe = name == "mqtt_subscribe";
    let control = match (subscribe, rx.active, rx.broker_qos.is_some()) {
        (true, true, true) | (false, _, false) => return rx.info(None),
        (true, false, true) => {
            return failure("Retry the refused MQTT unsubscribe before re-enabling receive");
        }
        (true, _, false) => rx.subscription.control(),
        (false, _, true) => Control::Unsubscribe(rx.subscription.filter.clone()),
    };
    let Ok(id) = service.execute(key, control) else {
        return failure("MQTT subscription request rejected");
    };
    rx.active = false;
    rx.last = None;
    rx.pending = Some(Change {
        id,
        subscribe,
        granted: None,
    });
    let now = Instant::now();
    state.bound_at = Some(now);
    state.recent.clear();
    state.mqtt_protocol = None;
    automation::stop_receive_run(state, service, key, now);
    output(json!({"queued":id,"status":"pending"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use janus_services::{AppService, EventFilter, MqttProfile};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc::sync_channel;

    fn packet(peer: &mut TcpStream) -> (u8, Vec<u8>) {
        let mut header = [0; 2];
        peer.read_exact(&mut header).unwrap();
        assert!(header[1] < 128);
        let mut body = vec![0; usize::from(header[1])];
        peer.read_exact(&mut body).unwrap();
        (header[0], body)
    }

    fn body(reply: Value) -> Value {
        assert_ne!(reply["isError"], true, "{reply:?}");
        serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn rejects_mqtt5_options_for_311_and_rejects_filter_scope_expansion() {
        for options in [
            json!({"shared_group":"a/b"}),
            json!({"shared_group":"bad+"}),
            json!({"shared_group":"a","no_local":true}),
            json!({"qos":3}),
            json!({"qos":null}),
            json!({"identifier":0}),
            json!({"retain_handling":"unknown"}),
            json!({"user_properties":[{"name":"x","value":"\u{0000}"}]}),
            json!({"topic":"other"}),
        ] {
            assert!(Subscription::parse("rx", Some(&options), MqttVersion::V5).is_err());
        }
        assert!(
            Subscription::parse("rx", Some(&json!({"identifier":1})), MqttVersion::V311).is_err()
        );
        assert!(Subscription::parse("", Some(&json!({})), MqttVersion::V5).is_err());
        assert!(Subscription::parse("a/#", None, MqttVersion::V5).is_err());
        assert!(Subscription::parse("$share/external/a", None, MqttVersion::V5).is_err());
        assert!(matches!(
            Subscription::parse("rx", Some(&json!({"qos":2})), MqttVersion::V311)
                .unwrap()
                .unwrap()
                .control(),
            Control::MqttSubscribe(_, MqttQos::ExactlyOnce)
        ));
    }

    #[test]
    fn shared_exact_mqtt5_and_retained_qos2_publish_follow_real_broker_acks() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sub_seen_tx, sub_seen_rx) = sync_channel(1);
        let (sub_ack_tx, sub_ack_rx) = sync_channel(1);
        let (may_publish_input_tx, may_publish_input_rx) = sync_channel(1);
        let (pub_seen_tx, pub_seen_rx) = sync_channel(1);
        let (pub_comp_tx, pub_comp_rx) = sync_channel(1);
        let (done_tx, done_rx) = sync_channel(1);
        let broker = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
            let (head, connect) = packet(&mut peer);
            assert_eq!(head, 0x10);
            assert_eq!(&connect[..8], b"\0\x04MQTT\x05\x02");
            peer.write_all(&[0x20, 3, 0, 0, 0]).unwrap();
            let (head, sub) = packet(&mut peer);
            assert_eq!(head, 0x82);
            assert_eq!(sub[2], 16);
            assert_eq!(&sub[3..19], b"\x0b\x07\x26\0\x01k\0\x01a\x26\0\x01k\0\x01b");
            assert_eq!(&sub[19..], b"\0\x10$share/workers/r\x29");
            sub_seen_tx.send(()).unwrap();
            sub_ack_rx.recv_timeout(Duration::from_secs(6)).unwrap();
            peer.write_all(&[0x90, 4, sub[0], sub[1], 0, 1]).unwrap();
            may_publish_input_rx
                .recv_timeout(Duration::from_secs(6))
                .unwrap();
            for (topic, payload) in [(b'r', b'A'), (b'x', b'X')] {
                peer.write_all(&[0x30, 5, 0, 1, topic, 0, payload]).unwrap();
            }
            let (head, publish) = packet(&mut peer);
            assert_eq!(head, 0x35, "QoS2 + retain");
            assert_eq!(&publish[..3], b"\0\x01t");
            assert_eq!(&publish[5..], b"\0\xab");
            let id = [publish[3], publish[4]];
            peer.write_all(&[0x50, 2, id[0], id[1]]).unwrap();
            assert_eq!(packet(&mut peer), (0x62, id.to_vec()));
            pub_seen_tx.send(()).unwrap();
            pub_comp_rx.recv_timeout(Duration::from_secs(6)).unwrap();
            peer.write_all(&[0x70, 2, id[0], id[1]]).unwrap();
            done_rx.recv_timeout(Duration::from_secs(6)).unwrap();
        });
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let events = app.subscribe(EventFilter::all());
        let target = connection::Target::Mqtt(
            Box::new(MqttProfile {
                host: "localhost".into(),
                port,
                plain_tcp: true,
                protocol: MqttVersion::V5,
                ..Default::default()
            }),
            Subscription::parse(
                "r",
                Some(&json!({
                    "shared_group":"workers","qos":1,"identifier":7,
                    "retain_as_published":true,"retain_handling":"never",
                    "user_properties":[{"name":"k","value":"a"},{"name":"k","value":"b"}]
                })),
                MqttVersion::V5,
            )
            .unwrap(),
            "t".into(),
            janus_services::DialScope::Local,
            None,
        );
        let mut job = connection::Job::start(&app, &target).unwrap();
        let limit = Instant::now() + Duration::from_secs(5);
        loop {
            app.pump();
            assert!(job.poll(&mut app).unwrap().is_none());
            if sub_seen_rx.try_recv().is_ok() {
                break;
            }
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(2));
        }
        sub_ack_tx.send(()).unwrap();
        let key = loop {
            app.pump();
            if let Some(key) = job.poll(&mut app).unwrap() {
                break key;
            }
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(
            job.mqtt_receive(&app, key).unwrap().subscription.filter,
            "$share/workers/r"
        );
        let mut route = RouteState::new(
            key,
            job.scope(&app, &target, key).unwrap(),
            Level::Advanced.permissions(),
        );
        let client = LocalAuth::default().issue(Instant::now()).unwrap().0;
        let send = json!({"hex":"ab","qos":2,"retain":true});
        assert_eq!(
            execute_bound(&mut route, &mut app, client, "mqtt_send", send.clone())["isError"],
            true
        );
        route.owned = true;
        assert_eq!(
            execute_bound(
                &mut route,
                &mut app,
                client,
                "mqtt_send",
                json!({
                    "hex":"ab","qos":2,"retain":true,"topic":"other"
                })
            )["isError"],
            true
        );
        may_publish_input_tx.send(()).unwrap();
        let queued = body(execute_bound(
            &mut route,
            &mut app,
            client,
            "mqtt_send",
            send,
        ));
        pub_seen_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let poll = json!({"id":queued["queued"]});
        assert_eq!(
            body(execute_bound(
                &mut route,
                &mut app,
                client,
                "mqtt_poll",
                poll.clone()
            ))["status"],
            "pending"
        );
        pub_comp_tx.send(()).unwrap();
        loop {
            app.pump();
            while let Ok(event) = events.try_recv() {
                route.observe(&event);
            }
            if body(execute_bound(
                &mut route,
                &mut app,
                client,
                "mqtt_poll",
                poll.clone(),
            ))["status"]
                == "completed"
            {
                break;
            }
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(route.recent.iter().copied().collect::<Vec<_>>(), b"A");
        done_tx.send(()).unwrap();
        broker.join().unwrap();
    }

    #[test]
    fn dynamic_mqtt_denied_acks_do_not_revive_receive_or_an_old_auto_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sync_tx, sync_rx) = sync_channel::<()>(1);
        let broker = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
            let (hello, first_connect) = packet(&mut peer);
            assert_eq!(hello, 0x10);
            peer.write_all(&[0x20, 3, 0, 0, 0]).unwrap();
            let (head, body) = packet(&mut peer);
            assert_eq!(head, 0x82);
            assert_eq!(&body[2..], b"\0\0\x01r\0");
            peer.write_all(&[0x90, 4, body[0], body[1], 0, 0]).unwrap();

            for (expected_head, ack_head, reason) in [
                (0xa2, 0xb0, 0x87), // Not authorized.
                (0xa2, 0xb0, 0),    // Retry successfully.
                (0x82, 0x90, 0x87), // Refused SUBACK.
                (0x82, 0x90, 0),    // Retry successfully.
            ] {
                let (head, body) = packet(&mut peer);
                assert_eq!(head, expected_head);
                assert_eq!(&body[2..5], b"\0\0\x01");
                assert_eq!(body[5], b'r');
                sync_rx.recv_timeout(Duration::from_secs(6)).unwrap();
                // While the mutation is pending, a message already in flight
                // can precede its ACK. It must never reactivate local RX.
                peer.write_all(&[0x30, 5, 0, 1, b'r', 0, b'x']).unwrap();
                peer.write_all(&[ack_head, 4, body[0], body[1], 0, reason])
                    .unwrap();
            }
            // Old reply matched "x"; check that no automatic publish follows
            // a fresh subscription. Fresh data must still reach the MCP reader.
            peer.write_all(&[0x30, 5, 0, 1, b'r', 0, b'z']).unwrap();
            sync_rx.recv_timeout(Duration::from_secs(6)).unwrap();
            let (head, _) = packet(&mut peer);
            assert_eq!(head, 0xe0, "expected DISCONNECT, not an automatic publish");

            let (mut fresh, _) = listener.accept().unwrap();
            fresh
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            let (hello, second_connect) = packet(&mut fresh);
            assert_eq!(hello, 0x10);
            assert_ne!(
                first_connect, second_connect,
                "the new lease has a fresh client ID"
            );
            fresh.write_all(&[0x20, 3, 0, 0, 0]).unwrap();
            let (head, body) = packet(&mut fresh);
            assert_eq!(head, 0x82);
            assert_eq!(&body[2..], b"\0\0\x01r\0");
            fresh.write_all(&[0x90, 4, body[0], body[1], 0, 0]).unwrap();
            sync_rx.recv_timeout(Duration::from_secs(6)).unwrap();
            fresh.write_all(&[0x30, 5, 0, 1, b'r', 0, b'n']).unwrap();
            assert_eq!(packet(&mut fresh).0, 0xe0);
        });
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let events = app.subscribe(EventFilter::all());
        let target = connection::Target::Mqtt(
            Box::new(MqttProfile {
                host: "localhost".into(),
                port,
                plain_tcp: true,
                protocol: MqttVersion::V5,
                ..Default::default()
            }),
            Subscription::parse("r", None, MqttVersion::V5).unwrap(),
            "t".into(),
            janus_services::DialScope::Local,
            None,
        );
        let mut job = connection::Job::start(&app, &target).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let key = loop {
            app.pump();
            if let Some(key) = job.poll(&mut app).unwrap() {
                break key;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        };
        job.handle = Some((1, key));
        let mut route = RouteState::new(
            key,
            job.scope(&app, &target, key).unwrap(),
            Level::Advanced.permissions(),
        );
        route.owned = true;
        route.mqtt_receive = job.mqtt_receive(&app, key);
        let client = LocalAuth::default().issue(Instant::now()).unwrap().0;
        let mutate = |route: &mut RouteState, app: &mut AppService, method, args: Value| {
            change_subscription(route, app, method, args.as_object().unwrap())
        };
        let pump = |app: &mut AppService, route: &mut RouteState| {
            let now = Instant::now();
            app.pump();
            while let Ok(event) = events.try_recv() {
                route.observe(&event);
            }
            app.automation_tick_timers(now);
            app.automation_tick_non_timers(now);
        };
        assert_eq!(
            mutate(
                &mut route,
                &mut app,
                "mqtt_unsubscribe",
                json!({"topic":"x"})
            )["isError"],
            true
        );
        let bound = protocol::execute(
            &mut route,
            &mut app,
            "protocol_bind",
            json!({"topic":"r","protocol":"json-lines","rule":{"pointer":"/x","channel":"value"}})
                .as_object()
                .unwrap(),
            false,
        );
        assert_eq!(body(bound)["topic"], "r");
        route.recent.push_back(b'q');
        let reply = json!({"rules":[{"mode":"text","pattern":"x","hex":"ab","limit":3}],"duration_ms":30_000});
        let launched = body(automation::execute(
            &mut route,
            &mut app,
            "automation_start_reply",
            reply.as_object().unwrap(),
        ));
        let run = launched["run"].as_u64().unwrap();
        let mut previous = 0;
        for (method, outcome, broker_active, local_active) in [
            ("mqtt_unsubscribe", "failed", true, false),
            ("mqtt_unsubscribe", "completed", false, false),
            ("mqtt_subscribe", "failed", false, false),
            ("mqtt_subscribe", "completed", true, true),
        ] {
            let id = body(mutate(&mut route, &mut app, method, json!({})))["queued"]
                .as_u64()
                .unwrap();
            previous = id;
            assert!(!route.mqtt_rx_active());
            assert!(route.recent.is_empty());
            assert!(route.mqtt_protocol.is_none());
            assert!(route.run.is_none());
            assert_eq!(
                app.automation_snapshot(key)
                    .filter(|snapshot| snapshot.id == run)
                    .unwrap()
                    .state,
                janus_services::automation::AutomationState::Stopped
            );
            assert_eq!(
                execute_bound(&mut route, &mut app, client, "mqtt_read", json!({}))["isError"],
                true
            );
            assert_eq!(
                automation::execute(
                    &mut route,
                    &mut app,
                    "automation_start_reply",
                    reply.as_object().unwrap()
                )["isError"],
                true
            );
            assert_eq!(
                body(mutate(
                    &mut route,
                    &mut app,
                    "mqtt_subscription_status",
                    json!({"id":id})
                ))["status"],
                "pending"
            );
            assert_eq!(
                mutate(&mut route, &mut app, method, json!({}))["isError"],
                true
            );
            assert_eq!(
                mutate(
                    &mut route,
                    &mut app,
                    "mqtt_subscription_status",
                    json!({"id":id+1})
                )["isError"],
                true
            );
            sync_tx.send(()).unwrap();
            loop {
                pump(&mut app, &mut route);
                let status = body(mutate(
                    &mut route,
                    &mut app,
                    "mqtt_subscription_status",
                    json!({"id":id}),
                ));
                if status["status"] != "pending" {
                    assert_eq!(status["status"], outcome);
                    assert_eq!(status["broker_subscribed"], broker_active);
                    assert_eq!(status["active"], local_active);
                    assert_eq!(
                        job.poll(&mut app).unwrap(),
                        Some(key),
                        "RX controls don't orphan the connection lease"
                    );
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(2));
            }
            if broker_active && !local_active {
                assert_eq!(
                    mutate(&mut route, &mut app, "mqtt_subscribe", json!({}))["isError"],
                    true
                );
            }
        }
        while route.recent.is_empty() {
            pump(&mut app, &mut route);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            body(execute_bound(
                &mut route,
                &mut app,
                client,
                "mqtt_read",
                json!({})
            ))["hex"],
            "7a"
        );
        sync_tx.send(()).unwrap();
        job.close(&mut app).unwrap();
        let mut fresh_job = connection::Job::start(&app, &target).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let fresh_key = loop {
            pump(&mut app, &mut route);
            if let Some(key) = fresh_job.poll(&mut app).unwrap() {
                break key;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_ne!(fresh_key, key);
        assert!(route.binding.is_none());
        let mut fresh_route = RouteState::new(
            fresh_key,
            fresh_job.scope(&app, &target, fresh_key).unwrap(),
            Level::Advanced.permissions(),
        );
        fresh_route.owned = true;
        fresh_route.mqtt_receive = fresh_job.mqtt_receive(&app, fresh_key);
        assert!(fresh_route.recent.is_empty());
        assert!(fresh_route.mqtt_protocol.is_none());
        assert!(fresh_route.run.is_none());
        assert_eq!(
            mutate(
                &mut fresh_route,
                &mut app,
                "mqtt_subscription_status",
                json!({"id":previous})
            )["isError"],
            true
        );
        sync_tx.send(()).unwrap();
        while fresh_route.recent.is_empty() {
            pump(&mut app, &mut fresh_route);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            body(execute_bound(
                &mut fresh_route,
                &mut app,
                client,
                "mqtt_read",
                json!({})
            ))["hex"],
            "6e"
        );
        fresh_job.close(&mut app).unwrap();
        broker.join().unwrap();
    }

    #[test]
    fn mqtt_ack_only_commits_matching_ordered_requests_and_fresh_routes_have_no_receipts() {
        let subscription = Subscription::parse("r", None, MqttVersion::V5)
            .unwrap()
            .unwrap();
        let mut rx = Receive::active(subscription.clone(), MqttQos::AtMostOnce);
        rx.pending = Some(Change {
            id: 20,
            subscribe: true,
            granted: None,
        });
        rx.active = false;
        rx.observe(&TransportEvent::MqttSubscriptionGranted {
            request_id: 19,
            qos: MqttQos::AtMostOnce,
        });
        rx.observe(&TransportEvent::CommandCompleted {
            request_id: 19,
            result: Ok(()),
        });
        assert!(rx.pending.is_some());
        assert!(!rx.active);
        rx.observe(&TransportEvent::CommandCompleted {
            request_id: 20,
            result: Ok(()),
        });
        assert_eq!(body(rx.info(Some(20)))["status"], "failed");
        assert!(!rx.active);
        let fresh = Receive::active(subscription, MqttQos::AtMostOnce);
        assert_eq!(fresh.info(Some(20))["isError"], true);
        assert!(fresh.active);
    }
}
