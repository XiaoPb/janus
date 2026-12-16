//! MQTT 5 clean-start wire adaptation. Connection state stays in the shared actor.
use super::{INPUT, LIMIT, MqttQos, MqttTopicFilter};
use rumqttc::v5::mqttbytes::v5::{Filter, RetainForwardRule, Subscribe, SubscribeProperties};
use std::{fmt, io};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mqtt5RetainHandling {
    #[default]
    Always,
    NewOnly,
    Never,
}

/// A single-filter MQTT 5 SUBSCRIBE's options and ordered properties.
#[derive(Clone, Eq, PartialEq)]
pub struct Mqtt5SubscribeOptions {
    qos: MqttQos,
    identifier: Option<u32>,
    no_local: bool,
    retain_as_published: bool,
    retain_handling: Mqtt5RetainHandling,
    user_properties: Vec<(String, String)>,
}

impl fmt::Debug for Mqtt5SubscribeOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mqtt5SubscribeOptions")
            .field("qos", &self.qos)
            .field("identifier", &self.identifier)
            .field("no_local", &self.no_local)
            .field("retain_as_published", &self.retain_as_published)
            .field("retain_handling", &self.retain_handling)
            .field("user_property_count", &self.user_properties.len())
            .finish()
    }
}

impl Mqtt5SubscribeOptions {
    pub fn new(
        qos: MqttQos,
        identifier: Option<u32>,
        no_local: bool,
        retain_as_published: bool,
        retain_handling: Mqtt5RetainHandling,
        user_properties: Vec<(String, String)>,
    ) -> io::Result<Self> {
        if identifier.is_some_and(|id| !(1..=268_435_455).contains(&id))
            || user_properties.len() > 64
        {
            return Err(io::Error::new(
                INPUT,
                "invalid MQTT 5 subscription identifier or property count",
            ));
        }
        let mut total = 5;
        for (name, value) in &user_properties {
            if !valid_string(name) || !valid_string(value) {
                return Err(io::Error::new(INPUT, "invalid MQTT 5 user property string"));
            }
            total += 5 + name.len() + value.len();
            if total > 64 * 1024 {
                return Err(io::Error::new(
                    INPUT,
                    "MQTT 5 subscription properties exceed size limit",
                ));
            }
        }
        Ok(Self {
            qos,
            identifier,
            no_local,
            retain_as_published,
            retain_handling,
            user_properties,
        })
    }

    pub fn qos(&self) -> MqttQos {
        self.qos
    }

    pub fn identifier(&self) -> Option<u32> {
        self.identifier
    }
    pub fn no_local(&self) -> bool {
        self.no_local
    }
    pub fn retain_as_published(&self) -> bool {
        self.retain_as_published
    }
    pub fn retain_handling(&self) -> Mqtt5RetainHandling {
        self.retain_handling
    }
    pub fn user_properties(&self) -> &[(String, String)] {
        &self.user_properties
    }

    pub(super) fn plain(qos: MqttQos) -> Self {
        Self {
            qos,
            identifier: None,
            no_local: false,
            retain_as_published: false,
            retain_handling: Mqtt5RetainHandling::Always,
            user_properties: Vec::new(),
        }
    }

    pub(crate) fn validate_filter(&self, filter: &MqttTopicFilter) -> io::Result<()> {
        validate_filter(filter)?;
        if self.no_local && filter.as_str().starts_with("$share/") {
            return Err(io::Error::new(
                INPUT,
                "No Local is invalid on a shared subscription",
            ));
        }
        Ok(())
    }

    pub(super) fn wire(self, id: u16, filter: MqttTopicFilter) -> Subscribe {
        let filter = Filter {
            path: filter.into_string(),
            qos: qos5(self.qos),
            nolocal: self.no_local,
            preserve_retain: self.retain_as_published,
            retain_forward_rule: match self.retain_handling {
                Mqtt5RetainHandling::Always => RetainForwardRule::OnEverySubscribe,
                Mqtt5RetainHandling::NewOnly => RetainForwardRule::OnNewSubscribe,
                Mqtt5RetainHandling::Never => RetainForwardRule::Never,
            },
        };
        Subscribe {
            pkid: id,
            filters: vec![filter],
            properties: Some(SubscribeProperties {
                id: self.identifier.map(|x| x as usize),
                user_properties: self.user_properties,
            }),
        }
    }
}

fn valid_string(s: &str) -> bool {
    s.len() <= u16::MAX as usize && !s.contains('\0')
}

pub(super) fn validate_filter(filter: &MqttTopicFilter) -> io::Result<()> {
    if let Some(rest) = filter.as_str().strip_prefix("$share/") {
        let Some((group, inner)) = rest.split_once('/') else {
            return Err(io::Error::new(INPUT, "invalid MQTT 5 shared subscription"));
        };
        if group.is_empty() || group.contains(['+', '#']) || inner.is_empty() {
            return Err(io::Error::new(INPUT, "invalid MQTT 5 shared subscription"));
        }
    }
    Ok(())
}

pub(super) fn qos5(qos: MqttQos) -> rumqttc::v5::mqttbytes::QoS {
    use rumqttc::v5::mqttbytes::QoS;
    match qos {
        MqttQos::AtMostOnce => QoS::AtMostOnce,
        MqttQos::AtLeastOnce => QoS::AtLeastOnce,
        MqttQos::ExactlyOnce => QoS::ExactlyOnce,
    }
}

use super::INVALID;
use bytes::{Buf, BytesMut};
use rumqttc::{mqttbytes::v4, v5::mqttbytes::v5 as wire};

pub(super) enum Incoming {
    Shared(v4::Packet),
    ConnAck(wire::ConnAck),
    UnsubDenied(u16),
    PublishDenied(u16, super::qos::ReplyKind),
    ReleaseMissing(u16),
    Disconnect,
}

pub(super) fn decode(mut data: BytesMut, prefix: usize) -> io::Result<Incoming> {
    use super::qos::ReplyKind;
    use wire::Packet as P;
    let bad = || io::Error::from(INVALID);
    let header = data[0];
    let mut body = &data[prefix..];
    if header == 0xe0 && body.is_empty() {
        return Ok(Incoming::Disconnect);
    }
    match header {
        0x20 if body[0] & !1 == 0 => {
            body = &body[2..];
            properties(&mut body, Context::ConnAck)?;
            if !body.is_empty() {
                return Err(bad());
            }
        }
        0x20 => return Err(bad()),
        0x90 | 0xb0 => {
            body = &body[2..];
            properties(&mut body, Context::Ack)?;
            if body.len() != 1 {
                return Err(bad());
            }
        }
        0x40 | 0x50 | 0x62 | 0x70 if body.len() >= 4 => {
            body = &body[3..];
            properties(&mut body, Context::Ack)?;
            if !body.is_empty() {
                return Err(bad());
            }
        }
        0xe0 => {
            // A reason byte alone uses the implicit empty property set.
            let mut with_empty;
            if body.len() == 1 {
                with_empty = BytesMut::from(&[header, 2, body[0], 0][..]);
                let _ = P::read(&mut with_empty, Some(LIMIT as u32)).map_err(|_| bad())?;
                return Ok(Incoming::Disconnect);
            }
            body = &body[1..];
            properties(&mut body, Context::Disconnect)?;
            if !body.is_empty() {
                return Err(bad());
            }
        }
        0x30..=0x3f => {
            // rumqttc 0.25.1 overcounts each Subscription Identifier by one
            // byte while consuming properties. Validate the real envelope and
            // project only the fields Janus's transport event can represent.
            let topic = mqtt_string(&mut body)?.to_owned();
            let qos = match header >> 1 & 3 {
                0 => rumqttc::mqttbytes::QoS::AtMostOnce,
                1 => rumqttc::mqttbytes::QoS::AtLeastOnce,
                2 => rumqttc::mqttbytes::QoS::ExactlyOnce,
                _ => return Err(bad()),
            };
            let pkid = if header & 6 == 0 {
                0
            } else {
                u16::from_be_bytes(take(&mut body)?)
            };
            properties(&mut body, Context::Publish)?;
            let payload = data.split_off(data.len() - body.len()).freeze();
            return Ok(Incoming::Shared(v4::Packet::Publish(v4::Publish {
                dup: header & 8 != 0,
                qos,
                retain: header & 1 != 0,
                topic,
                pkid,
                payload,
            })));
        }
        _ => {}
    }
    let value = P::read(&mut data, Some(LIMIT as u32)).map_err(|_| bad())?;
    Ok(Incoming::Shared(match value {
        P::ConnAck(p) => return Ok(Incoming::ConnAck(p)),
        P::SubAck(p) if p.return_codes.len() == 1 => {
            let code = match p.return_codes[0] {
                wire::SubscribeReasonCode::Success(qos) => {
                    v4::SubscribeReasonCode::Success(qos4(qos))
                }
                _ => v4::SubscribeReasonCode::Failure,
            };
            v4::Packet::SubAck(v4::SubAck::new(p.pkid, vec![code]))
        }
        P::UnsubAck(p) if p.reasons.len() == 1 => {
            if !matches!(
                p.reasons[0],
                wire::UnsubAckReason::Success | wire::UnsubAckReason::NoSubscriptionExisted
            ) {
                return Ok(Incoming::UnsubDenied(p.pkid));
            }
            v4::Packet::UnsubAck(v4::UnsubAck::new(p.pkid))
        }
        P::PubAck(p) => {
            if !matches!(
                p.reason,
                wire::PubAckReason::Success | wire::PubAckReason::NoMatchingSubscribers
            ) {
                return Ok(Incoming::PublishDenied(p.pkid, ReplyKind::PubAck));
            }
            v4::Packet::PubAck(v4::PubAck::new(p.pkid))
        }
        P::PubRec(p) => {
            if !matches!(
                p.reason,
                wire::PubRecReason::Success | wire::PubRecReason::NoMatchingSubscribers
            ) {
                return Ok(Incoming::PublishDenied(p.pkid, ReplyKind::PubRec));
            }
            v4::Packet::PubRec(v4::PubRec::new(p.pkid))
        }
        P::PubRel(p) => {
            if p.reason != wire::PubRelReason::Success {
                return Ok(Incoming::ReleaseMissing(p.pkid));
            }
            v4::Packet::PubRel(v4::PubRel::new(p.pkid))
        }
        P::PubComp(p) => {
            if p.reason != wire::PubCompReason::Success {
                return Ok(Incoming::PublishDenied(p.pkid, ReplyKind::PubComp));
            }
            v4::Packet::PubComp(v4::PubComp::new(p.pkid))
        }
        P::PingResp(_) => v4::Packet::PingResp,
        P::Disconnect(_) => return Ok(Incoming::Disconnect),
        _ => return Err(bad()),
    }))
}

/// Validate bounds and cardinality before giving packets to the borrowed codec.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    ConnAck,
    Ack,
    Publish,
    Disconnect,
}

fn properties(body: &mut &[u8], context: Context) -> io::Result<()> {
    let bad = || io::Error::from(INVALID);
    let size = varint(body)?;
    if size > body.len() {
        return Err(bad());
    }
    let (mut data, tail) = body.split_at(size);
    *body = tail;
    let mut seen = 0u64;
    while !data.is_empty() {
        let kind = varint(&mut data)?;
        if kind >= 64 {
            return Err(bad());
        }
        let bit = 1 << kind;
        let repeated = matches!(kind, 0x0b | 0x26);
        if !repeated && seen & bit != 0 {
            return Err(bad());
        }
        seen |= bit;
        match (context, kind) {
            (_, 0x26) => {
                mqtt_string(&mut data)?;
                mqtt_string(&mut data)?;
            }
            (Context::ConnAck | Context::Ack | Context::Disconnect, 0x1f)
            | (Context::ConnAck, 0x12 | 0x15 | 0x1a | 0x1c)
            | (Context::Disconnect, 0x1c)
            | (Context::Publish, 0x03 | 0x08) => {
                mqtt_string(&mut data)?;
            }
            (Context::ConnAck, 0x11 | 0x27) | (Context::Publish, 0x02) => {
                take::<4>(&mut data)?;
            }
            (Context::ConnAck, 0x13 | 0x21 | 0x22) => {
                take::<2>(&mut data)?;
            }
            (Context::ConnAck, 0x24 | 0x25 | 0x28..=0x2a) | (Context::Publish, 0x01) => {
                if take::<1>(&mut data)?[0] > 1 {
                    return Err(bad());
                }
            }
            (Context::ConnAck, 0x16) | (Context::Publish, 0x09) => {
                mqtt_bytes(&mut data)?;
            }
            (Context::Publish, 0x0b) if varint(&mut data)? != 0 => {}
            // No alias maximum was advertised; DISCONNECT must not change expiry.
            _ => return Err(bad()),
        }
    }
    Ok(())
}

fn varint(data: &mut &[u8]) -> io::Result<usize> {
    let mut value = 0;
    for shift in [0, 7, 14, 21] {
        let [byte] = take(data)?;
        value |= usize::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return if shift > 0 && byte == 0 {
                Err(INVALID.into())
            } else {
                Ok(value)
            };
        }
    }
    Err(INVALID.into())
}

fn take<const N: usize>(data: &mut &[u8]) -> io::Result<[u8; N]> {
    let head = data.first_chunk::<N>().ok_or(INVALID)?;
    let out = *head;
    data.advance(N);
    Ok(out)
}

fn mqtt_bytes<'a>(data: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let size = usize::from(u16::from_be_bytes(take(data)?));
    if data.len() < size {
        return Err(INVALID.into());
    }
    let (bytes, tail) = data.split_at(size);
    *data = tail;
    Ok(bytes)
}

fn mqtt_string<'a>(data: &mut &'a [u8]) -> io::Result<&'a str> {
    let text = std::str::from_utf8(mqtt_bytes(data)?).map_err(|_| io::Error::from(INVALID))?;
    if !valid_string(text) {
        return Err(INVALID.into());
    }
    Ok(text)
}

fn qos4(qos: rumqttc::v5::mqttbytes::QoS) -> rumqttc::mqttbytes::QoS {
    use rumqttc::{mqttbytes::QoS as Old, v5::mqttbytes::QoS};
    match qos {
        QoS::AtMostOnce => Old::AtMostOnce,
        QoS::AtLeastOnce => Old::AtLeastOnce,
        QoS::ExactlyOnce => Old::ExactlyOnce,
    }
}

pub(super) fn encode_connect(p: v4::Connect, expiry: u32) -> io::Result<BytesMut> {
    let props = wire::ConnectProperties {
        session_expiry_interval: (expiry != 0).then_some(expiry),
        max_packet_size: Some(LIMIT as u32),
        receive_maximum: Some(32),
        ..wire::ConnectProperties::new()
    };
    encode5(
        wire::Packet::Connect(
            wire::Connect {
                client_id: p.client_id,
                clean_start: p.clean_session,
                keep_alive: p.keep_alive,
                properties: Some(props),
            },
            p.last_will.map(|w| wire::LastWill {
                topic: w.topic.into(),
                message: w.message,
                qos: qos5(w.qos.into()),
                retain: w.retain,
                properties: None,
            }),
            p.login.map(|p| wire::Login::new(p.username, p.password)),
        ),
        LIMIT as u32,
    )
}

pub(super) fn encode(packet: v4::Packet, max: u32) -> io::Result<BytesMut> {
    use v4::Packet as V4;
    use wire::Packet as V5;
    let p = match packet {
        V4::Unsubscribe(p) => V5::Unsubscribe(wire::Unsubscribe {
            pkid: p.pkid,
            filters: p.topics,
            properties: None,
        }),
        V4::Publish(p) => V5::Publish(wire::Publish {
            dup: p.dup,
            qos: qos5(p.qos.into()),
            retain: p.retain,
            topic: p.topic.into(),
            pkid: p.pkid,
            payload: p.payload,
            properties: None,
        }),
        V4::PubAck(p) => V5::PubAck(wire::PubAck::new(p.pkid, None)),
        V4::PubRec(p) => V5::PubRec(wire::PubRec::new(p.pkid, None)),
        V4::PubRel(p) => V5::PubRel(wire::PubRel::new(p.pkid, None)),
        V4::PubComp(p) => V5::PubComp(wire::PubComp::new(p.pkid, None)),
        V4::PingReq => V5::PingReq(wire::PingReq),
        V4::Disconnect => V5::Disconnect(wire::Disconnect::new(
            wire::DisconnectReasonCode::NormalDisconnection,
        )),
        _ => return Err(INPUT.into()),
    };
    encode5(p, max)
}

pub(super) fn encode5(packet: wire::Packet, max: u32) -> io::Result<BytesMut> {
    let mut bytes = BytesMut::new();
    packet.write(&mut bytes, Some(max)).map_err(|_| {
        io::Error::new(
            INPUT,
            "MQTT 5 packet exceeds negotiated limits or is invalid",
        )
    })?;
    if bytes.len() > max as usize {
        return Err(io::Error::new(
            INPUT,
            "MQTT 5 packet exceeds negotiated packet size",
        ));
    }
    Ok(bytes)
}

pub(super) struct Limits {
    pub(super) packet_size: u32,
    pub(super) receive_max: usize,
    pub(super) qos: MqttQos,
    pub(super) retain: bool,
    pub(super) keep_alive: Option<u16>,
    pub(super) expiry: Option<u32>,
    identifiers: bool,
    wildcard: bool,
    shared: bool,
}
impl Limits {
    pub(super) fn from_ack(ack: wire::ConnAck, clean: bool) -> io::Result<Self> {
        let bad = || io::Error::from(INVALID);
        if ack.session_present && (clean || ack.code != wire::ConnectReturnCode::Success) {
            return Err(bad());
        }
        if ack.code != wire::ConnectReturnCode::Success {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "broker refused MQTT 5 CONNECT",
            ));
        }
        let p = ack.properties;
        if p.as_ref().is_some_and(|p| {
            p.authentication_method.is_some()
                || p.authentication_data.is_some()
                || p.max_packet_size == Some(0)
                || p.receive_max == Some(0)
        }) {
            return Err(bad());
        }
        let flag = |x| match x {
            None | Some(1) => Ok(true),
            Some(0) => Ok(false),
            _ => Err(bad()),
        };
        Ok(Self {
            packet_size: p
                .as_ref()
                .and_then(|p| p.max_packet_size)
                .unwrap_or(LIMIT as u32)
                .min(LIMIT as u32),
            receive_max: usize::from(p.as_ref().and_then(|p| p.receive_max).unwrap_or(u16::MAX)),
            qos: match p.as_ref().and_then(|p| p.max_qos) {
                None => MqttQos::ExactlyOnce,
                Some(0) => MqttQos::AtMostOnce,
                Some(1) => MqttQos::AtLeastOnce,
                _ => return Err(bad()),
            },
            keep_alive: p.as_ref().and_then(|p| p.server_keep_alive),
            expiry: p.as_ref().and_then(|p| p.session_expiry_interval),
            retain: flag(p.as_ref().and_then(|p| p.retain_available))?,
            identifiers: flag(
                p.as_ref()
                    .and_then(|p| p.subscription_identifiers_available),
            )?,
            wildcard: flag(p.as_ref().and_then(|p| p.wildcard_subscription_available))?,
            shared: flag(p.as_ref().and_then(|p| p.shared_subscription_available))?,
        })
    }

    pub(super) fn allows_subscribe(
        &self,
        filter: &MqttTopicFilter,
        opt: &Mqtt5SubscribeOptions,
    ) -> bool {
        (self.identifiers || opt.identifier.is_none())
            && (self.wildcard || !filter.as_str().contains(['+', '#']))
            && (self.shared || !filter.as_str().starts_with("$share/"))
    }
}
