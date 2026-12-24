//! Local client authorization for a native MCP listener.
//! Bind the listener to LOOPBACK and validate Host/Origin separately.
use sha2::{Digest, Sha256};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::{Duration, Instant, SystemTime},
};
use subtle::ConstantTimeEq;

pub const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;
pub const MAX_CLIENTS: usize = 16;
const TRUST_MILLIS: u64 = 15 * 24 * 60 * 60 * 1000;
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);

pub fn listen_address(port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(LOOPBACK, port)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClientId([u8; 16]);

/// The caller may copy this credential into a native client's Authorization
/// header. Do not include it in metadata, URLs, or diagnostics.
pub struct ClientToken(String);

impl ClientToken {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

struct Grant {
    id: ClientId,
    digest: [u8; 32],
    deadline: Instant,
    state: State,
    saved: Option<TrustRecord>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Issued,
    AwaitingApproval,
    Trusted,
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Denied,
    FirstUse(ClientId),
    AwaitingApproval,
    Trusted(ClientId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IssueError {
    #[error("local client limit reached")]
    Limit,
    #[error("secure random generation unavailable")]
    Entropy,
}

/// Stores only a verifier, never the bearer. The record survives lease expiry.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustRecord {
    id: ClientId,
    digest: [u8; 32],
    approved_unix_ms: u64,
}

impl TrustRecord {
    pub fn id(&self) -> ClientId {
        self.id
    }

    fn valid_at(&self, wall_ms: Option<u64>) -> bool {
        wall_ms
            .and_then(|ms| ms.checked_sub(self.approved_unix_ms))
            .is_some_and(|elapsed| elapsed < TRUST_MILLIS)
    }
}

fn unix_ms() -> Option<u64> {
    let elapsed = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    elapsed.as_millis().try_into().ok()
}

#[derive(Default)]
pub struct LocalAuth {
    grants: Vec<Grant>,
}

impl LocalAuth {
    /// Issues an invitation. This does not authorize calls.
    pub fn issue(&mut self, now: Instant) -> Result<(ClientId, ClientToken), IssueError> {
        self.prune(now);
        if self.grants.len() >= MAX_CLIENTS {
            return Err(IssueError::Limit);
        }
        let mut id = ClientId([0; 16]);
        getrandom::fill(&mut id.0).map_err(|_| IssueError::Entropy)?;
        if self.grants.iter().any(|grant| grant.id == id) {
            return Err(IssueError::Entropy);
        }
        let deadline = now.checked_add(APPROVAL_TIMEOUT).ok_or(IssueError::Limit)?;
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| IssueError::Entropy)?;
        let mut token = String::with_capacity(64);
        for byte in bytes {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            token.push(HEX[usize::from(byte >> 4)] as char);
            token.push(HEX[usize::from(byte & 15)] as char);
        }
        self.grants.push(Grant {
            id,
            digest: Sha256::digest(token.as_bytes()).into(),
            deadline,
            state: State::Issued,
            saved: None,
        });

        Ok((id, ClientToken(token)))
    }

    /// Authenticate a value from the Authorization header, never a query value.
    /// FirstUse asks the desktop to show a prompt; concurrent retries coalesce.
    pub fn authorize(&mut self, header: &str, now: Instant) -> Decision {
        self.authorize_at(header, now, unix_ms())
    }

    fn authorize_at(&mut self, header: &str, now: Instant, wall_ms: Option<u64>) -> Decision {
        self.prune(now);
        let Some((scheme, token)) = header.split_once(' ') else {
            return Decision::Denied;
        };
        if !scheme.eq_ignore_ascii_case("bearer")
            || token.len() != 64
            || !token
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Decision::Denied;
        }
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let mut found = None;
        for (index, grant) in self.grants.iter().enumerate() {
            if bool::from(grant.digest.ct_eq(&digest)) {
                found = Some(index);
            }
        }
        let Some(index) = found else {
            return Decision::Denied;
        };
        let grant = &mut self.grants[index];
        if grant.state == State::Trusted
            && !grant
                .saved
                .as_ref()
                .is_some_and(|record| record.valid_at(wall_ms))
        {
            grant.state = State::Expired;
        }
        match grant.state {
            State::Expired => {
                let Some(deadline) = now.checked_add(APPROVAL_TIMEOUT) else {
                    return Decision::Denied;
                };
                grant.deadline = deadline;
                grant.state = State::AwaitingApproval;
                Decision::FirstUse(grant.id)
            }
            State::Issued => {
                grant.state = State::AwaitingApproval;
                Decision::FirstUse(grant.id)
            }
            State::AwaitingApproval => Decision::AwaitingApproval,
            State::Trusted => Decision::Trusted(grant.id),
        }
    }

    pub fn from_records(records: Vec<TrustRecord>, now: Instant) -> Option<Self> {
        if records.len() > MAX_CLIENTS
            || records.iter().enumerate().any(|(i, r)| {
                r.approved_unix_ms == 0
                    || records[..i]
                        .iter()
                        .any(|other| other.id == r.id || other.digest == r.digest)
            })
        {
            return None;
        }
        Some(Self {
            grants: records
                .into_iter()
                .map(|record| Grant {
                    id: record.id,
                    digest: record.digest,
                    deadline: now,
                    state: State::Trusted,
                    saved: Some(record),
                })
                .collect(),
        })
    }

    pub fn records(&self) -> impl Iterator<Item = &TrustRecord> {
        self.grants.iter().filter_map(|g| g.saved.as_ref())
    }

    /// Build the record before committing trust, so the desktop can save first.
    pub fn approval_record(
        &self,
        id: ClientId,
        ticket: Instant,
        now: Instant,
    ) -> Option<TrustRecord> {
        self.approval_record_at(id, ticket, now, unix_ms())
    }

    fn approval_record_at(
        &self,
        id: ClientId,
        ticket: Instant,
        now: Instant,
        wall_ms: Option<u64>,
    ) -> Option<TrustRecord> {
        let grant = self.grants.iter().find(|g| {
            g.id == id && g.state == State::AwaitingApproval && g.deadline == ticket && now < ticket
        })?;
        Some(TrustRecord {
            id,
            digest: grant.digest,
            approved_unix_ms: wall_ms.filter(|ms| *ms > 0)?,
        })
    }

    pub fn commit_approval(&mut self, record: TrustRecord) {
        if let Some(grant) = self.grants.iter_mut().find(|g| {
            g.id == record.id && g.digest == record.digest && g.state == State::AwaitingApproval
        }) {
            grant.state = State::Trusted;
            grant.saved = Some(record);
        }
    }

    pub fn approve(&mut self, id: ClientId, now: Instant) -> bool {
        let Some(record) = self
            .approval_ticket(id, now)
            .and_then(|ticket| self.approval_record(id, ticket, now))
        else {
            return false;
        };
        self.commit_approval(record);
        true
    }

    pub fn is_trusted(&self, id: ClientId) -> bool {
        self.is_trusted_at(id, unix_ms())
    }

    /// Evaluate every grant against one wall-clock observation. The resident
    /// scheduler uses this before submitting autonomous device operations.
    pub fn is_trusted_at(&self, id: ClientId, wall_ms: Option<u64>) -> bool {
        self.grants.iter().any(|g| {
            g.id == id
                && g.state == State::Trusted
                && g.saved.as_ref().is_some_and(|r| r.valid_at(wall_ms))
        })
    }

    /// Remaining duration of this exact current trust record. Callers can pin a
    /// monotonic resource deadline; renewing trust never extends such a lease.
    pub fn trusted_remaining(&self, id: ClientId) -> Option<Duration> {
        let now = unix_ms()?;
        let record = self
            .grants
            .iter()
            .find(|g| g.id == id && g.state == State::Trusted)?
            .saved
            .as_ref()?;
        let elapsed = now.checked_sub(record.approved_unix_ms)?;
        TRUST_MILLIS
            .checked_sub(elapsed)
            .filter(|n| *n > 0)
            .map(Duration::from_millis)
    }

    pub fn pending_approval(&self, id: ClientId, now: Instant) -> bool {
        self.approval_ticket(id, now).is_some()
    }

    pub fn approval_ticket(&self, id: ClientId, now: Instant) -> Option<Instant> {
        self.grants
            .iter()
            .find(|g| g.id == id && g.state == State::AwaitingApproval && now < g.deadline)
            .map(|g| g.deadline)
    }

    /// Cancelling a renewal never deletes the saved identity.
    pub fn cancel_prompt(&mut self, id: ClientId, ticket: Instant, reject_invite: bool) {
        self.grants.retain_mut(|g| {
            if g.id != id || g.state != State::AwaitingApproval || g.deadline != ticket {
                return true;
            }
            g.state = if g.saved.is_some() {
                State::Expired
            } else if reject_invite {
                return false;
            } else {
                State::Issued
            };
            true
        });
    }

    pub fn revoke(&mut self, id: ClientId) -> bool {
        let before = self.grants.len();
        self.grants.retain(|grant| grant.id != id);
        self.grants.len() != before
    }

    fn prune(&mut self, now: Instant) {
        self.grants.retain_mut(|g| {
            if g.saved.is_none() {
                return now < g.deadline;
            }
            if g.state == State::AwaitingApproval && now >= g.deadline {
                g.state = State::Expired;
            }
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_requires_first_use_then_approval_and_revocation_is_exact() {
        let now = Instant::now();
        let mut auth = LocalAuth::default();
        let (id, secret) = auth.issue(now).unwrap();
        let (other, other_secret) = auth.issue(now).unwrap();
        let value = format!("Bearer {}", secret.expose());
        assert!(!auth.approve(id, now));
        assert_eq!(auth.authorize(secret.expose(), now), Decision::Denied);
        assert_eq!(auth.authorize(&value, now), Decision::FirstUse(id));
        assert_eq!(auth.authorize(&value, now), Decision::AwaitingApproval);
        assert!(auth.approve(id, now));
        assert_eq!(auth.authorize(&value, now), Decision::Trusted(id));
        assert!(auth.revoke(id));
        assert_eq!(auth.authorize(&value, now), Decision::Denied);
        assert_eq!(
            auth.authorize(&format!("Bearer {}", other_secret.expose()), now),
            Decision::FirstUse(other)
        );
    }

    #[test]
    fn saved_client_renews_at_day_fifteen_without_rotating_token() {
        let now = Instant::now();
        let wall = 1_800_000_000_000;
        let mut auth = LocalAuth::default();
        let (id, token) = auth.issue(now).unwrap();
        let header = format!("Bearer {}", token.expose());
        assert_eq!(
            auth.authorize_at(&header, now, Some(wall)),
            Decision::FirstUse(id)
        );
        let ticket = auth.approval_ticket(id, now).unwrap();
        assert_eq!(auth.records().count(), 0);
        let record = auth
            .approval_record_at(id, ticket, now, Some(wall))
            .unwrap();
        auth.commit_approval(record);
        let saved = serde_json::to_string(&auth.records().collect::<Vec<_>>()).unwrap();
        assert!(!saved.contains(token.expose()));
        let mut auth = LocalAuth::from_records(serde_json::from_str(&saved).unwrap(), now).unwrap();
        let expiry = wall + TRUST_MILLIS;
        assert_eq!(
            auth.authorize_at(&header, now, Some(expiry - 1)),
            Decision::Trusted(id)
        );
        assert_eq!(
            auth.authorize_at(&header, now, Some(expiry)),
            Decision::FirstUse(id)
        );
        assert_eq!(
            auth.authorize_at(&header, now, Some(expiry)),
            Decision::AwaitingApproval
        );
        let ticket = auth.approval_ticket(id, now).unwrap();
        auth.cancel_prompt(id, ticket, true);
        assert_eq!(auth.records().count(), 1);
        let later = now + Duration::from_secs(1);
        assert_eq!(
            auth.authorize_at(&header, later, Some(expiry + 1000)),
            Decision::FirstUse(id)
        );
        assert!(
            auth.approval_record_at(id, ticket, later, Some(expiry))
                .is_none()
        );
        let fresh_ticket = auth.approval_ticket(id, later).unwrap();
        let renewed = auth
            .approval_record_at(id, fresh_ticket, later, Some(expiry + 1000))
            .unwrap();
        auth.commit_approval(renewed);
        assert_eq!(
            auth.authorize_at(&header, later, Some(expiry + TRUST_MILLIS + 999)),
            Decision::Trusted(id)
        );
        assert!(auth.revoke(id));
        let mut auth = LocalAuth::from_records(auth.records().cloned().collect(), later).unwrap();
        assert_eq!(
            auth.authorize_at(&header, later, Some(expiry + 1000)),
            Decision::Denied
        );
    }

    #[test]
    fn stale_invites_do_not_authorize_or_exhaust_capacity_forever() {
        let now = Instant::now();
        let mut auth = LocalAuth::default();
        let (id, secret) = auth.issue(now).unwrap();
        for _ in 1..MAX_CLIENTS {
            assert!(auth.issue(now).is_ok());
        }
        assert!(matches!(auth.issue(now), Err(IssueError::Limit)));
        let expires = now + APPROVAL_TIMEOUT;
        assert!(!auth.approve(id, expires));
        assert_eq!(
            auth.authorize(&format!("Bearer {}", secret.expose()), expires),
            Decision::Denied
        );
        assert!(auth.issue(expires).is_ok());
        assert_eq!(listen_address(123).ip(), &Ipv4Addr::LOCALHOST);
    }
}
