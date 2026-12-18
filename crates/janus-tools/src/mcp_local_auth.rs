//! Process-local authorization for a native MCP listener.
//! Bind the listener to LOOPBACK and validate Host/Origin separately.
use sha2::{Digest, Sha256};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

pub const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;
pub const MAX_CLIENTS: usize = 16;
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);

pub fn listen_address(port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(LOOPBACK, port)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Issued,
    AwaitingApproval,
    Trusted,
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
        });

        Ok((id, ClientToken(token)))
    }

    /// Authenticate a value from the Authorization header, never a query value.
    /// FirstUse asks the desktop to show a prompt; concurrent retries coalesce.
    pub fn authorize(&mut self, header: &str, now: Instant) -> Decision {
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
        match grant.state {
            State::Issued => {
                grant.state = State::AwaitingApproval;
                Decision::FirstUse(grant.id)
            }
            State::AwaitingApproval => Decision::AwaitingApproval,
            State::Trusted => Decision::Trusted(grant.id),
        }
    }

    /// Call only from the local UI for the exact prompt grant. Approval is
    /// intentionally process-local; it lasts until revocation or shutdown.
    pub fn approve(&mut self, id: ClientId, now: Instant) -> bool {
        self.prune(now);
        let Some(grant) = self
            .grants
            .iter_mut()
            .find(|g| g.id == id && g.state == State::AwaitingApproval)
        else {
            return false;
        };
        grant.state = State::Trusted;
        true
    }

    pub fn is_trusted(&self, id: ClientId) -> bool {
        self.grants
            .iter()
            .any(|g| g.id == id && g.state == State::Trusted)
    }

    pub fn pending_approval(&self, id: ClientId, now: Instant) -> bool {
        self.grants
            .iter()
            .any(|g| g.id == id && g.state == State::AwaitingApproval && now < g.deadline)
    }

    pub fn revoke(&mut self, id: ClientId) -> bool {
        let before = self.grants.len();
        self.grants.retain(|grant| grant.id != id);
        self.grants.len() != before
    }

    fn prune(&mut self, now: Instant) {
        self.grants
            .retain(|grant| grant.state == State::Trusted || now < grant.deadline);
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
