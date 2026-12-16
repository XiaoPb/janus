//! Connection-local bounded MQTT 3.1.1 QoS state. No persisted replay.
use super::INVALID;
use crate::session::{RequestId, SendRequest};
use rumqttc::mqttbytes::{QoS, v4::Publish};
use std::{collections::HashMap, io};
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
    incoming: HashMap<u16, (Publish, Instant)>,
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
            if let Kind::Publish { stage, .. } = &mut p.kind {
                *stage = ReplyKind::PubComp;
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
        if let Kind::Publish { request, .. } = &done.kind {
            self.tx_bytes -= request.payload.len();
        }
        Ok(Progress::Finished(done))
    }
    pub(super) fn accept_qos2(&mut self, publish: Publish, deadline: Instant) -> io::Result<()> {
        // Retransmissions before PUBREL are acknowledged again but cannot
        // replace the original payload or extend its deadline.
        if self.incoming.contains_key(&publish.pkid) {
            return Ok(());
        }
        let cost = rx_cost(&publish);
        if self.incoming.len() >= LIMIT_COUNT || self.rx_bytes.saturating_add(cost) > LIMIT_BYTES {
            return Err(io::Error::other("MQTT incoming QoS 2 capacity exceeded"));
        }
        self.rx_bytes += cost;
        self.incoming.insert(publish.pkid, (publish, deadline));
        Ok(())
    }
    pub(super) fn release_incoming(&mut self, id: u16) -> Option<(Publish, Instant)> {
        let (p, deadline) = self.incoming.remove(&id)?;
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
