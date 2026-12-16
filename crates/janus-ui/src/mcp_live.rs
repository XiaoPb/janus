//! Test-gated authorization contract for a future local-only MCP bridge.
//! No server, serialized grants, UI, or transport mutation is wired to this module.
use janus_services::{SessionKey, StreamBinding};
use std::time::Duration;

#[cfg(all(test, windows))]
mod fixture_windows;

const GRANT_TTL: Duration = Duration::from_secs(15 * 60);
const APPROVAL_TTL: Duration = Duration::from_secs(10);

/// Internal identity. It must never be serialized to a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) tab: usize,
    pub(crate) binding: StreamBinding,
    pub(crate) key: SessionKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HostEpoch(u64);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ticket(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewTransport {
    Uart,
    Ble,
    Tcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) transport: ViewTransport,
    pub(crate) paused: bool,
    pub(crate) revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Call {
    Summary,
    Pause { expected_revision: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    Summary(Summary),
    AwaitingApproval(Ticket),
    Paused(Summary),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rejected {
    Unauthorized,
    StaleTarget,
    StaleRevision,
    Pending,
    InvalidTicket,
    Exhausted,
}

pub(crate) trait View {
    fn observe(&self, target: Target) -> Option<Summary>;
    /// A compare-and-set of display state only; never resumes or alters a device.
    fn pause(&mut self, target: Target, expected_revision: u64) -> Result<Summary, Rejected>;
}

#[derive(Clone, Copy)]
struct Grant {
    host: HostEpoch,
    target: Target,
    expires: Duration,
}

#[derive(Clone, Copy)]
struct Pending {
    ticket: Ticket,
    expected_revision: u64,
    expires: Duration,
}

#[derive(Default)]
pub(crate) struct Reducer {
    // Shared checked counter for pairing epochs and approval tickets. Never reuse.
    serial: u64,
    grant: Option<Grant>,
    pending: Option<Pending>,
    latest: Duration,
}

impl Reducer {
    fn allocate(&mut self) -> Result<u64, Rejected> {
        let Some(next) = self.serial.checked_add(1) else {
            self.revoke();
            return Err(Rejected::Exhausted);
        };
        self.serial = next;
        Ok(next)
    }

    fn clock(&mut self, now: Duration) -> Result<(), Rejected> {
        if now < self.latest {
            self.revoke();
            return Err(Rejected::Unauthorized);
        }
        self.latest = now;
        if self.grant.is_some_and(|grant| now >= grant.expires) {
            self.revoke();
        }
        if self.pending.is_some_and(|request| now >= request.expires) {
            self.pending = None;
        }
        Ok(())
    }

    pub(crate) fn issue(
        &mut self,
        target: Target,
        now: Duration,
        view: &impl View,
    ) -> Result<HostEpoch, Rejected> {
        self.revoke();
        self.clock(now)?;
        let _ = view.observe(target).ok_or(Rejected::StaleTarget)?;
        let expires = now.checked_add(GRANT_TTL).ok_or(Rejected::Exhausted)?;
        let host = HostEpoch(self.allocate()?);
        self.grant = Some(Grant {
            host,
            target,
            expires,
        });
        Ok(host)
    }

    fn refresh(&mut self, now: Duration, view: &impl View) -> Result<(Grant, Summary), Rejected> {
        self.clock(now)?;
        let grant = self.grant.ok_or(Rejected::Unauthorized)?;
        let Some(summary) = view.observe(grant.target) else {
            self.revoke();
            return Err(Rejected::StaleTarget);
        };
        Ok((grant, summary))
    }

    pub(crate) fn call(
        &mut self,
        host: HostEpoch,
        call: Call,
        now: Duration,
        view: &impl View,
    ) -> Result<Reply, Rejected> {
        if !self.grant.is_some_and(|grant| grant.host == host) {
            return Err(Rejected::Unauthorized);
        }
        let (grant, summary) = self.refresh(now, view)?;
        match call {
            Call::Summary => Ok(Reply::Summary(summary)),
            Call::Pause { expected_revision } => {
                if expected_revision != summary.revision {
                    return Err(Rejected::StaleRevision);
                }
                if self.pending.is_some() {
                    return Err(Rejected::Pending);
                }
                if summary.paused {
                    return Ok(Reply::Paused(summary));
                }
                let expires = now
                    .checked_add(APPROVAL_TTL)
                    .ok_or(Rejected::Exhausted)?
                    .min(grant.expires);
                let ticket = Ticket(self.allocate()?);
                self.pending = Some(Pending {
                    ticket,
                    expected_revision,
                    expires,
                });
                Ok(Reply::AwaitingApproval(ticket))
            }
        }
    }

    pub(crate) fn approve(
        &mut self,
        ticket: Ticket,
        now: Duration,
        view: &mut impl View,
    ) -> Result<Reply, Rejected> {
        let (grant, seen) = self.refresh(now, view)?;
        let Some(request) = self.pending.filter(|p| p.ticket == ticket) else {
            return Err(Rejected::InvalidTicket);
        };
        self.pending = None; // one use even on failed compare-and-set
        if seen.revision != request.expected_revision {
            return Err(Rejected::StaleRevision);
        }
        match view.pause(grant.target, request.expected_revision) {
            Ok(summary) => Ok(Reply::Paused(summary)),
            Err(error) => {
                if error == Rejected::StaleTarget {
                    self.revoke();
                }
                Err(error)
            }
        }
    }

    /// App lifecycle tick: retire a disconnected/replaced target without
    /// waiting for a client to make another request.
    pub(crate) fn poll(&mut self, now: Duration, view: &impl View) -> bool {
        self.refresh(now, view).is_ok()
    }

    pub(crate) fn revoke(&mut self) {
        self.pending = None;
        self.grant = None;
    }

    pub(crate) fn transport_lost(&mut self, host: HostEpoch) {
        if self.grant.is_some_and(|grant| grant.host == host) {
            self.revoke();
        }
    }

    pub(crate) fn dismiss(&mut self, ticket: Ticket) {
        if self.pending.is_some_and(|request| request.ticket == ticket) {
            self.pending = None;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use janus_services::TransportType;

    pub(crate) fn target(id: u64, epoch: u64, generation: u64) -> Target {
        Target {
            tab: id as usize + 3,
            key: SessionKey {
                session_id: id,
                epoch,
            },
            binding: StreamBinding {
                device_id: id,
                transport: TransportType::Tcp,
                generation,
                protocol: janus_services::ProtocolDescriptor {
                    id: "plain-text",
                    version: 1,
                    name: "PlainText",
                    max_frame_bytes: 4096,
                },
            },
        }
    }

    struct Mock {
        identity: Target,
        state: Summary,
        pauses: usize,
    }

    impl Mock {
        fn new() -> Self {
            Self {
                identity: target(1, 2, 3),
                state: Summary {
                    transport: ViewTransport::Tcp,
                    paused: false,
                    revision: 0,
                },
                pauses: 0,
            }
        }
        fn local_toggle(&mut self) {
            self.state.paused = !self.state.paused;
            self.state.revision += 1;
        }
    }

    impl View for Mock {
        fn observe(&self, key: Target) -> Option<Summary> {
            (key == self.identity).then_some(self.state)
        }
        fn pause(&mut self, key: Target, expected_revision: u64) -> Result<Summary, Rejected> {
            if key != self.identity {
                return Err(Rejected::StaleTarget);
            }
            if self.state.revision != expected_revision {
                return Err(Rejected::StaleRevision);
            }
            if !self.state.paused {
                self.local_toggle();
                self.pauses += 1;
            }
            Ok(self.state)
        }
    }

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn pending(permit: &mut Reducer, host: HostEpoch, now: u64, view: &Mock) -> Ticket {
        match permit
            .call(
                host,
                Call::Pause {
                    expected_revision: view.state.revision,
                },
                at(now),
                view,
            )
            .unwrap()
        {
            Reply::AwaitingApproval(ticket) => ticket,
            other => panic!("expected approved view action ticket, got {other:?}"),
        }
    }

    #[test]
    fn explicit_local_approval_pauses_only_the_bound_view_once() {
        let mut permit = Reducer::default();
        let mut view = Mock::new();
        assert_eq!(
            permit.call(HostEpoch(1), Call::Summary, at(0), &view),
            Err(Rejected::Unauthorized)
        );
        let host = permit.issue(view.identity, at(1), &view).unwrap();
        assert_eq!(
            permit.call(host, Call::Summary, at(1), &view),
            Ok(Reply::Summary(view.state))
        );
        assert_eq!(
            permit.call(
                host,
                Call::Pause {
                    expected_revision: 1
                },
                at(1),
                &view
            ),
            Err(Rejected::StaleRevision),
        );
        let ticket = pending(&mut permit, host, 2, &view);
        assert!(!view.state.paused);
        assert_eq!(
            permit.call(
                host,
                Call::Pause {
                    expected_revision: 0
                },
                at(2),
                &view
            ),
            Err(Rejected::Pending),
        );
        assert_eq!(
            permit.approve(Ticket(123), at(2), &mut view),
            Err(Rejected::InvalidTicket)
        );
        assert!(matches!(
            permit.approve(ticket, at(3), &mut view),
            Ok(Reply::Paused(Summary {
                paused: true,
                revision: 1,
                ..
            }))
        ));
        assert_eq!(
            permit.approve(ticket, at(4), &mut view),
            Err(Rejected::InvalidTicket)
        );
        assert_eq!(
            permit.call(
                host,
                Call::Pause {
                    expected_revision: 1
                },
                at(4),
                &view
            ),
            Ok(Reply::Paused(view.state)),
        );
        assert_eq!(view.pauses, 1);
    }

    #[test]
    fn stale_local_resume_or_source_identity_never_pauses_a_replacement_target() {
        let mut permit = Reducer::default();
        let mut view = Mock::new();
        let host = permit.issue(view.identity, at(1), &view).unwrap();
        let ticket = pending(&mut permit, host, 2, &view);
        view.local_toggle();
        view.local_toggle();
        assert!(!view.state.paused);
        assert_eq!(
            permit.approve(ticket, at(3), &mut view),
            Err(Rejected::StaleRevision)
        );
        let ticket = pending(&mut permit, host, 4, &view);
        let original = view.identity;
        view.identity = target(1, 3, 3);
        assert_eq!(
            permit.approve(ticket, at(5), &mut view),
            Err(Rejected::StaleTarget)
        );
        view.identity = original; // a stale host must not revive even if a view reappears
        assert_eq!(
            permit.call(host, Call::Summary, at(6), &view),
            Err(Rejected::Unauthorized)
        );
        assert_eq!(view.pauses, 0);
    }

    #[test]
    fn second_host_and_unchanged_tab_id_cannot_leak_or_revive_a_grant() {
        let mut permit = Reducer::default();
        let mut view = Mock::new();
        let host = permit.issue(view.identity, at(1), &view).unwrap();
        let foreign = HostEpoch(999);
        assert_eq!(
            permit.call(foreign, Call::Summary, at(1), &view),
            Err(Rejected::Unauthorized)
        );

        let ticket = pending(&mut permit, host, 2, &view);
        let original = view.identity;
        view.identity.binding.generation += 1;
        assert!(!permit.poll(at(2), &view));
        view.identity = original;
        assert_eq!(
            permit.approve(ticket, at(3), &mut view),
            Err(Rejected::Unauthorized)
        );
        assert_eq!(view.pauses, 0);

        let host = permit.issue(view.identity, at(4), &view).unwrap();
        assert_eq!(
            permit.call(host, Call::Summary, at(3), &view),
            Err(Rejected::Unauthorized)
        );
        assert!(!permit.poll(at(4), &view));
    }

    #[test]
    fn tickets_cannot_outlive_expiration_dismissal_or_the_confirmed_host() {
        let mut permit = Reducer::default();
        let mut view = Mock::new();
        let old = permit.issue(view.identity, at(1), &view).unwrap();
        let ticket = pending(&mut permit, old, 2, &view);
        assert_eq!(
            permit.approve(ticket, at(12), &mut view),
            Err(Rejected::InvalidTicket)
        );
        let ticket = pending(&mut permit, old, 12, &view);
        permit.dismiss(ticket);
        assert_eq!(
            permit.approve(ticket, at(12), &mut view),
            Err(Rejected::InvalidTicket)
        );
        let ticket = pending(&mut permit, old, 12, &view);
        let fresh = permit.issue(view.identity, at(13), &view).unwrap();
        permit.transport_lost(old);
        assert_eq!(
            permit.approve(ticket, at(13), &mut view),
            Err(Rejected::InvalidTicket)
        );
        let ticket = pending(&mut permit, fresh, 14, &view);
        permit.transport_lost(fresh);
        assert_eq!(
            permit.approve(ticket, at(15), &mut view),
            Err(Rejected::Unauthorized)
        );
        let h = permit.issue(view.identity, at(20), &view).unwrap();
        assert_eq!(
            permit.call(h, Call::Summary, at(920), &view),
            Err(Rejected::Unauthorized)
        );
        assert_eq!(view.pauses, 0);
    }
}
