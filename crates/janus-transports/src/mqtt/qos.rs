//! Connection-local bounded MQTT 3.1.1 QoS state. No persisted replay.
use super::INVALID;
use crate::session::{RequestId, SendRequest};
use bytes::Bytes;
use rumqttc::mqttbytes::{
    QoS,
    v4::{Packet, PubRel, Publish},
};
use std::{
    collections::{HashMap, VecDeque},
    io,
};
use tokio::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum MqttQos {
    #[default]
    AtMostOnce,
    AtLeastOnce,
    ExactlyOnce,
}
impl From<MqttQos> for QoS {
    fn from(qos: MqttQos) -> Self {
        match qos {
            MqttQos::AtMostOnce => Self::AtMostOnce,
            MqttQos::AtLeastOnce => Self::AtLeastOnce,
            MqttQos::ExactlyOnce => Self::ExactlyOnce,
        }
    }
}
impl From<QoS> for MqttQos {
    fn from(qos: QoS) -> Self {
        match qos {
            QoS::AtMostOnce => Self::AtMostOnce,
            QoS::AtLeastOnce => Self::AtLeastOnce,
            QoS::ExactlyOnce => Self::ExactlyOnce,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReplyKind {
    Sub,
    Unsub,
    PubAck,
    PubRec,
    PubComp,
}
pub(super) enum Kind {
    Subscribe(MqttQos),
    Unsubscribe,
    Publish {
        stage: ReplyKind,
        request: SendRequest,
    },
}
impl Kind {
    fn expected(&self) -> ReplyKind {
        match self {
            Self::Subscribe(_) => ReplyKind::Sub,
            Self::Unsubscribe => ReplyKind::Unsub,
            Self::Publish { stage, .. } => *stage,
        }
    }
}
pub(super) struct Pending {
    pub(super) request: RequestId,
    pub(super) deadline: Instant,
    pub(super) kind: Kind,
}
pub(super) enum Progress {
    Finished(Pending),
    SendRelease,
}
const LIMIT_BYTES: usize = 8 * 1024 * 1024;
const LIMIT_COUNT: usize = 32;

#[derive(Default)]
pub(super) struct Inflight {
    next: u16,
    outgoing: HashMap<u16, Pending>,
    wire_order: VecDeque<u16>,
    incoming: HashMap<u16, (Option<Publish>, Instant)>,
    rx_bytes: usize,
    tx_bytes: usize,
}
impl Inflight {
    pub(super) fn next_id(&mut self) -> io::Result<u16> {
        (0..u16::MAX)
            .find_map(|_| {
                self.next = if self.next == u16::MAX {
                    1
                } else {
                    self.next + 1
                };
                (!self.outgoing.contains_key(&self.next)).then_some(self.next)
            })
            .ok_or_else(|| io::Error::other("no MQTT packet identifier available"))
    }
    pub(super) fn may_publish(&self, bytes: usize) -> bool {
        self.tx_bytes.saturating_add(bytes) <= LIMIT_BYTES
    }
    pub(super) fn insert(&mut self, id: u16, item: Pending) {
        if let Kind::Publish { request, .. } = &item.kind {
            self.tx_bytes += request.payload.len();
        }
        assert!(self.outgoing.insert(id, item).is_none());
        self.wire_order.push_back(id);
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.outgoing
            .values()
            .map(|p| p.deadline)
            .chain(self.incoming.values().map(|(_, d)| *d))
            .min()
    }
    pub(super) fn acknowledge(
        &mut self,
        id: u16,
        ack: ReplyKind,
        now: Instant,
    ) -> io::Result<Progress> {
        let p = self.outgoing.get_mut(&id).ok_or_else(invalid_ack)?;
        if now >= p.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let expected = p.kind.expected();
        if ack == ReplyKind::PubRec && matches!(expected, ReplyKind::PubRec | ReplyKind::PubComp) {
            if let Kind::Publish { stage, .. } = &mut p.kind
                && *stage == ReplyKind::PubRec
            {
                *stage = ReplyKind::PubComp;
                self.wire_order.retain(|&x| x != id);
                self.wire_order.push_back(id);
            }
            return Ok(Progress::SendRelease);
        }
        if expected != ack {
            return Err(invalid_ack());
        }
        let done = self
            .outgoing
            .remove(&id)
            .expect("validated packet identifier");
        self.wire_order.retain(|&x| x != id);
        if let Kind::Publish { request, .. } = &done.kind {
            self.tx_bytes -= request.payload.len();
        }
        Ok(Progress::Finished(done))
    }
    pub(super) fn has_incoming(&self, id: u16) -> bool {
        self.incoming.contains_key(&id)
    }

    pub(super) fn publish_count(&self) -> usize {
        self.outgoing
            .values()
            .filter(|p| matches!(p.kind, Kind::Publish { .. }))
            .count()
    }

    pub(super) fn deny_publish(
        &mut self,
        id: u16,
        stage: ReplyKind,
        now: Instant,
    ) -> io::Result<Pending> {
        let p = self.outgoing.get(&id).ok_or_else(invalid_ack)?;
        if now >= p.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if !matches!(p.kind, Kind::Publish { stage: active, .. } if active == stage) {
            return Err(invalid_ack());
        }
        let p = self
            .outgoing
            .remove(&id)
            .expect("validated packet identifier");
        self.wire_order.retain(|&x| x != id);
        let Kind::Publish { request, .. } = &p.kind else {
            unreachable!()
        };
        self.tx_bytes -= request.payload.len();
        Ok(p)
    }

    pub(super) fn accept_qos2(&mut self, publish: Publish, deadline: Instant) -> io::Result<()> {
        // Retransmissions before PUBREL are acknowledged again but cannot
        // replace the original payload or extend its deadline.
        let old = self.incoming.get(&publish.pkid);
        if old.is_some_and(|(p, _)| p.is_some()) {
            return Ok(());
        }
        // A sender may not resend its old PUBLISH after PUBREL; a PUBLISH
        // reusing a delivered ID therefore starts a new transaction.
        let cost = rx_cost(&publish);
        if (old.is_none() && self.incoming.len() >= LIMIT_COUNT)
            || self.rx_bytes.saturating_add(cost) > LIMIT_BYTES
        {
            return Err(io::Error::other("MQTT incoming QoS 2 capacity exceeded"));
        }
        self.rx_bytes += cost;
        self.incoming
            .insert(publish.pkid, (Some(publish), deadline));
        Ok(())
    }
    pub(super) fn has_ambiguous_filter(&self) -> bool {
        self.outgoing
            .values()
            .any(|p| !matches!(p.kind, Kind::Publish { .. }))
    }
    pub(super) fn replay(&self) -> io::Result<Vec<Packet>> {
        self.wire_order
            .iter()
            .map(|&id| {
                let Kind::Publish { stage, request } = &self.outgoing[&id].kind else {
                    return Err(io::Error::other(
                        "MQTT filter outcome unknown; recovery stopped",
                    ));
                };
                if *stage == ReplyKind::PubComp {
                    return Ok(Packet::PubRel(PubRel::new(id)));
                }
                let crate::session::Route::Topic(topic) = &request.route else {
                    return Err(INVALID.into());
                };
                let qos = match stage {
                    ReplyKind::PubAck => QoS::AtLeastOnce,
                    ReplyKind::PubRec => QoS::ExactlyOnce,
                    _ => return Err(INVALID.into()),
                };
                let mut p = Publish::from_bytes(
                    topic.clone(),
                    qos,
                    Bytes::copy_from_slice(&request.payload),
                );
                p.pkid = id;
                p.dup = true;
                p.retain = request.retain;
                Ok(Packet::Publish(p))
            })
            .collect()
    }
    pub(super) fn mark_delivered(&mut self, id: u16) -> Option<(Publish, Instant)> {
        let (slot, deadline) = self.incoming.get_mut(&id)?;
        let p = slot.take()?;
        self.rx_bytes -= rx_cost(&p);
        Some((p, *deadline))
    }
    pub(super) fn finish_incoming(&mut self, id: u16) {
        if self.incoming.get(&id).is_some_and(|(p, _)| p.is_none()) {
            self.incoming.remove(&id);
        }
    }
    pub(super) fn release_incoming(&mut self, id: u16) -> Option<(Publish, Instant)> {
        let (p, deadline) = self.incoming.remove(&id)?;
        let p = p?;
        self.rx_bytes -= rx_cost(&p);
        Some((p, deadline))
    }
}
fn rx_cost(p: &Publish) -> usize {
    p.topic.len() + p.payload.len()
}
fn invalid_ack() -> io::Error {
    io::Error::new(INVALID, "unexpected MQTT acknowledgment")
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use std::time::Duration;

    #[test]
    fn allocator_wraps_without_reusing_live_filter_or_publish_ids() {
        let mut state = Inflight {
            next: u16::MAX - 1,
            ..Default::default()
        };
        let deadline = Instant::now() + Duration::from_secs(1);
        let first = state.next_id().unwrap();
        assert_eq!(first, u16::MAX);
        state.insert(
            first,
            Pending {
                request: 1,
                deadline,
                kind: Kind::Subscribe(MqttQos::AtMostOnce),
            },
        );
        let second = state.next_id().unwrap();
        assert_eq!(second, 1);
        state.insert(
            second,
            Pending {
                request: 2,
                deadline,
                kind: Kind::Publish {
                    stage: ReplyKind::PubAck,
                    request: SendRequest::topic("a", vec![1]),
                },
            },
        );
        state.next = u16::MAX - 1;
        assert_eq!(state.next_id().unwrap(), 2);
        assert!(
            state
                .acknowledge(first, ReplyKind::PubAck, Instant::now())
                .is_err()
        );
        let Progress::Finished(p) = state
            .acknowledge(first, ReplyKind::Sub, Instant::now())
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(p.request, 1);
        assert!(
            state
                .acknowledge(first, ReplyKind::Sub, Instant::now())
                .is_err()
        );
    }

    #[test]
    fn marker_survives_unknown_pubcomp_flush_without_repeating_delivery() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut state = Inflight::default();
        let mut packet = Publish::from_bytes("a", QoS::ExactlyOnce, Bytes::from_static(&[0, 255]));
        packet.pkid = 4;
        packet.retain = true;
        state.accept_qos2(packet.clone(), deadline).unwrap();
        assert_eq!(state.mark_delivered(4), Some((packet.clone(), deadline)));
        // The write failed before finish_incoming. Another PUBREL on the
        // resumed socket cannot produce a second application event.
        assert_eq!(state.deadline(), Some(deadline));
        assert_eq!(state.rx_bytes, 0);
        assert!(state.mark_delivered(4).is_none());
        state.finish_incoming(4);
        assert_eq!(state.deadline(), None);
        // A subsequent PUBLISH with the same identifier is new work.
        state.accept_qos2(packet.clone(), deadline).unwrap();
        assert_eq!(state.mark_delivered(4), Some((packet, deadline)));
    }

    #[test]
    fn replay_wire_order_follows_publish_and_first_release_transitions() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let mut state = Inflight::default();
        for (id, stage) in [
            (65535, ReplyKind::PubAck),
            (1, ReplyKind::PubRec),
            (2, ReplyKind::PubRec),
            (3, ReplyKind::PubRec),
        ] {
            let mut request = SendRequest::topic("a", [0, 255]);
            request.retain = true;
            state.insert(
                id,
                Pending {
                    request: u64::from(id),
                    deadline,
                    kind: Kind::Publish { stage, request },
                },
            );
        }
        for id in [3, 2, 3] {
            assert!(matches!(
                state.acknowledge(id, ReplyKind::PubRec, now),
                Ok(Progress::SendRelease)
            ));
        }
        let mut bytes = bytes::BytesMut::new();
        for packet in state.replay().unwrap() {
            packet.write(&mut bytes, 1024).unwrap();
        }
        assert_eq!(
            &bytes[..],
            &[
                0x3b, 7, 0, 1, b'a', 255, 255, 0, 255, 0x3d, 7, 0, 1, b'a', 0, 1, 0, 255, 0x62, 2,
                0, 3, 0x62, 2, 0, 2,
            ]
        );
        assert_eq!(state.deadline(), Some(deadline));
    }

    #[test]
    fn incoming_qos2_count_and_byte_bounds_and_duplicate_deadline() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut state = Inflight::default();
        for pkid in 1..=LIMIT_COUNT as u16 {
            let mut p = Publish::from_bytes("x", QoS::ExactlyOnce, Bytes::new());
            p.pkid = pkid;
            state.accept_qos2(p.clone(), deadline).unwrap();
            assert!(
                state
                    .accept_qos2(p, deadline + Duration::from_secs(10))
                    .is_ok()
            );
        }
        let mut p = Publish::from_bytes("x", QoS::ExactlyOnce, Bytes::new());
        p.pkid = 33;
        assert!(state.accept_qos2(p, deadline).is_err());
        assert_eq!(state.deadline(), Some(deadline));
        let mut state = Inflight::default();
        let body = Bytes::from(vec![0; 1024 * 1024 - 1]);
        for pkid in 1..=8 {
            let mut p = Publish::from_bytes("x", QoS::ExactlyOnce, body.clone());
            p.pkid = pkid;
            state.accept_qos2(p, deadline).unwrap();
        }
        let mut p = Publish::from_bytes("x", QoS::ExactlyOnce, body);
        p.pkid = 9;
        assert!(state.accept_qos2(p.clone(), deadline).is_err());
        state.release_incoming(1).unwrap();
        state.accept_qos2(p, deadline).unwrap();
    }
}
