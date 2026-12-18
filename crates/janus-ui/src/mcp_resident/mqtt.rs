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
        assert_eq!(job.mqtt_filter().as_deref(), Some("$share/workers/r"));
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
}
