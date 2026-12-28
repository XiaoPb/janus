//! Capture on the decoder path so the first sample in the start ACK packet is retained.
use super::*;
use crate::{SessionKey, factory_mpt::Owner};
use janus_protocols::session::StructuredEvent;
use janus_tools::factory::{
    Item,
    capture::{Admission, Capture, CaptureAnalysis},
    profile::{Chip, Profile},
};

pub(super) struct StartAck {
    pub(super) session: SessionKey,
    pub(super) binding: StreamBinding,
    pub(super) route: String,
    pub(super) mask: u32,
    pub(super) request: crate::RequestId,
    pub(super) serial: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app_service) struct Stamp {
    device: DeviceId,
    generation: u64,
    ordinal: u64,
    time_ms: u64,
}
struct Armed {
    owner: Owner,
    item: Item,
    request: crate::RequestId,
    serial: u64,
}
struct Fence {
    stamp: Stamp,
    ack: StartAck,
    armed: Armed,
}
#[derive(Default)]
pub(super) struct Ingress {
    ordinal: u64,
    armed: Option<Armed>,
    start: Option<Fence>,
    live: Option<Live>,
}
impl Ingress {
    pub(super) fn stamp(
        &mut self,
        device: DeviceId,
        generation: u64,
        time_ms: u64,
    ) -> Option<Stamp> {
        self.ordinal = match self.ordinal.checked_add(1) {
            Some(next) => next,
            None => {
                self.start = None;
                self.armed = None;
                return None;
            }
        };
        Some(Stamp {
            device,
            generation,
            ordinal: self.ordinal,
            time_ms,
        })
    }
    /// Arm before the service next pumps RX, only from the owning factory
    /// job's start submission. This records an expectation, not authority.
    pub(super) fn arm(
        &mut self,
        transactions: &transactions::Transactions,
        owner: &Owner,
        item: Item,
        request: crate::RequestId,
    ) -> Result<(), String> {
        let serial = transactions
            .pending_measurement_start(owner, request)
            .ok_or("no exact pending start")?;
        if matches!(item, Item::ChipInit | Item::ChipUid)
            || self.armed.as_ref().is_some_and(|a| a.serial == serial)
        {
            return Err("invalid or duplicate start expectation".into());
        }
        self.start = None;
        self.armed = Some(Armed {
            owner: owner.clone(),
            item,
            request,
            serial,
        });
        Ok(())
    }

    pub(super) fn observe(&mut self, stamp: Option<Stamp>, route: &str, ack: Option<StartAck>) {
        let Some(ack) = ack else { return };
        let Some(armed) = self.armed.take() else {
            return;
        };
        self.start = None;
        if let Some(stamp) = stamp
            && stamp.device == ack.binding.device_id
            && stamp.generation == ack.binding.generation
            && route == ack.route
            && armed.request == ack.request
            && armed.serial == ack.serial
            && armed.owner.session == ack.session
            && armed.owner.binding == ack.binding
            && armed.owner.route == ack.route
        {
            self.start = Some(Fence { stamp, ack, armed });
        }
    }
    pub(super) fn take(
        &mut self,
        transactions: &transactions::Transactions,
        owner: &Owner,
        request: crate::RequestId,
        profile: &Profile,
        item: Item,
    ) -> Result<Adapter, String> {
        let fence = self.start.as_ref().ok_or("no matched start fence")?;
        let ack = &fence.ack;
        if !transactions.current_start(ack)
            || &fence.armed.owner != owner
            || fence.armed.item != item
            || ack.request != request
            || ack.session != owner.session
            || ack.binding != owner.binding
            || ack.route != owner.route
            || !matches!(
                (profile.chip, owner.binding.protocol.id, ack.mask),
                (Chip::Gh3036, "gh-rpc", 64) | (Chip::Gh3220, "gh-uprotocol", 1)
            )
        {
            return Err("stale or mismatched start fence".into());
        }
        // Consume once before construction. An invalid profile cannot leave a
        // reusable ACK. This is still not permission to release a factory run.
        let fence = self.start.take().ok_or("start fence consumed")?;
        Ok(Adapter {
            capture: Capture::new(
                profile,
                item,
                (owner.clone(), item),
                fence.stamp.time_ms,
                fence.stamp.ordinal,
            )?,
        })
    }
}
pub(in crate::app_service) struct Adapter {
    capture: Capture<(Owner, Item)>,
}
impl Adapter {
    pub(super) fn offer(
        &mut self,
        current: &Owner,
        item: Item,
        stamp: Stamp,
        route: &str,
        event: &StructuredEvent,
    ) -> Result<Admission, String> {
        if stamp.device != current.binding.device_id
            || stamp.generation != current.binding.generation
            || route != current.route
        {
            return Ok(Admission::OtherSource);
        }
        self.capture.push(
            &(current.clone(), item),
            stamp.ordinal,
            stamp.time_ms,
            event,
        )
    }
    pub(in crate::app_service) fn finish(self) -> Result<CaptureAnalysis, String> {
        self.capture.finish()
    }
}

struct Live {
    owner: Owner,
    item: Item,
    request: crate::RequestId,
    profile: Profile,
    adapter: Option<Adapter>,
    failed: bool,
    expired: bool,
}
impl History {
    pub(in crate::app_service) fn arm_capture(
        &mut self,
        owner: &Owner,
        item: Item,
        request: crate::RequestId,
        profile: &Profile,
    ) -> Result<(), String> {
        if !self.transactions.factory_reserved || self.ingress.live.is_some() {
            return Err("unreserved or duplicate capture".into());
        }
        self.ingress.arm(&self.transactions, owner, item, request)?;
        self.ingress.live = Some(Live {
            owner: owner.clone(),
            item,
            request,
            profile: profile.clone(),
            adapter: None,
            failed: false,
            expired: false,
        });
        Ok(())
    }
    pub(super) fn capture_raw(
        &mut self,
        stamp: Option<Stamp>,
        route: &str,
        event: &StructuredEvent,
    ) {
        let Some(mut live) = self.ingress.live.take() else {
            return;
        };
        if stamp.is_none() || !self.transactions.factory_reserved {
            live.failed = true;
        } else if !live.failed && !live.expired {
            if self.ingress.start.is_some() {
                match self.ingress.take(
                    &self.transactions,
                    &live.owner,
                    live.request,
                    &live.profile,
                    live.item,
                ) {
                    Ok(adapter) => live.adapter = Some(adapter),
                    Err(_) => live.failed = true,
                }
            } else if let (Some(a), Some(stamp)) = (&mut live.adapter, stamp) {
                // A late observation cannot reopen the window. Keep it incomplete
                // until the job clock requests stop with IdleTimeout. A completed
                // window stays frozen while the stop acknowledgement is in flight.
                if stamp.time_ms >= a.capture.deadline_ms() && !a.capture.ready() {
                    live.expired = true;
                } else {
                    live.failed = a
                        .offer(&live.owner, live.item, stamp, route, event)
                        .is_err();
                }
            }
        }
        self.ingress.live = Some(live);
    }
    pub(in crate::app_service) fn capture_ready(
        &self,
        owner: &Owner,
        item: Item,
    ) -> Result<bool, ()> {
        let live = self
            .ingress
            .live
            .as_ref()
            .filter(|l| &l.owner == owner && l.item == item && !l.failed)
            .ok_or(())?;
        Ok(live.adapter.as_ref().ok_or(())?.capture.ready())
    }
    pub(in crate::app_service) fn retire_capture(&mut self, owner: &Owner) -> Option<Adapter> {
        if self.ingress.live.as_ref().is_none_or(|l| &l.owner != owner) {
            return None;
        }
        self.ingress.start = None;
        self.ingress.armed = None;
        self.ingress.live.take().filter(|l| !l.failed)?.adapter
    }
}
