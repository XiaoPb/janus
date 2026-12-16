//! In-memory one-use invitation and transcript authentication.
//!
//! This is not a listener, a human-consent detector, or a live chart grant.
//! The caller must obtain both process identities from a trusted local
//! transport, verify them independently, and invoke confirmation only after
//! its own operator approves. An adapter holding the invitation is trusted to
//! enforce its local prompt; the wire cannot prove a person saw either prompt.
//! Supply current monotonic timestamps, never timestamps cached on earlier
//! queued events. Observing expiry or time reversal retires that state.
//! No value returned here should be written to process args, settings or logs.
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::time::{Duration, Instant};

const INVITE_TTL: Duration = Duration::from_secs(60);
const HANDSHAKE_TTL: Duration = Duration::from_secs(10);
const MAX_ATTEMPTS: u8 = 3;
const DOMAIN: &[u8] = b"janus/local-mcp/pairing/v1\0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    RandomUnavailable,
    Context,
    Expired,
    Closed,
    Busy,
    InvalidProof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerContext {
    host_pid: u32,
    adapter_pid: u32,
    logon_session: u32,
}

impl PeerContext {
    /// Identifiers independently observed and checked by the local transport.
    /// Do not construct this from a claimed pid in an MCP request.
    pub fn new(host_pid: u32, adapter_pid: u32, logon_session: u32) -> Result<Self, Error> {
        if host_pid == 0 || adapter_pid == 0 || host_pid == adapter_pid {
            return Err(Error::Context);
        }
        Ok(Self {
            host_pid,
            adapter_pid,
            logon_session,
        })
    }
}

struct Invite([u8; 32]);

impl Invite {
    fn key(&self) -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA256, &self.0)
    }

    fn locator(&self) -> [u8; 16] {
        let digest = hmac::sign(&self.key(), b"janus/local-mcp/pairing/v1/locator");
        digest.as_ref()[..16].try_into().unwrap()
    }
}

/// Wire challenge, not an application grant. Opaque proof bytes are never a
/// substitute for authenticated private-channel ownership.
pub struct Challenge {
    pub nonce: [u8; 32],
    pub host_proof: [u8; 32],
}

struct Transcript {
    time: Window,
    bytes: [u8; 92],
    context: PeerContext,
}

struct Window {
    last_observed: Instant,
    deadline: Instant,
    retired: bool,
}

impl Window {
    fn until(issued: Instant, duration: Duration) -> Result<Self, Error> {
        let deadline = issued.checked_add(duration).ok_or(Error::Expired)?;
        Ok(Self {
            last_observed: issued,
            deadline,
            retired: false,
        })
    }

    fn check(&mut self, now: Instant) -> Result<(), Error> {
        if self.retired || now < self.last_observed || now >= self.deadline {
            self.retired = true;
            return Err(Error::Expired);
        }
        self.last_observed = now;
        Ok(())
    }

    fn handshake(&mut self, now: Instant) -> Result<Self, Error> {
        self.check(now)?;
        let mut limit = Self::until(now, HANDSHAKE_TTL)?;
        limit.deadline = limit.deadline.min(self.deadline);
        Ok(limit)
    }
}

impl Transcript {
    fn new(
        time: Window,
        locator: [u8; 16],
        peer: PeerContext,
        host_nonce: [u8; 32],
        client_nonce: [u8; 32],
    ) -> Self {
        let mut bytes = [0; 92];
        bytes[..16].copy_from_slice(&locator);
        bytes[16..20].copy_from_slice(&peer.host_pid.to_be_bytes());
        bytes[20..24].copy_from_slice(&peer.adapter_pid.to_be_bytes());
        bytes[24..28].copy_from_slice(&peer.logon_session.to_be_bytes());
        bytes[28..60].copy_from_slice(&host_nonce);
        bytes[60..].copy_from_slice(&client_nonce);
        Self {
            time,
            bytes,
            context: peer,
        }
    }

    fn message(&self, purpose: u8) -> Vec<u8> {
        let mut message = Vec::with_capacity(DOMAIN.len() + 1 + self.bytes.len());
        message.extend_from_slice(DOMAIN);
        message.push(purpose);
        message.extend_from_slice(&self.bytes);
        message
    }

    fn sign(&self, key: &hmac::Key, purpose: u8) -> [u8; 32] {
        hmac::sign(key, &self.message(purpose))
            .as_ref()
            .try_into()
            .unwrap()
    }

    fn verify(&self, key: &hmac::Key, purpose: u8, proof: &[u8; 32]) -> Result<(), Error> {
        hmac::verify(key, &self.message(purpose), proof).map_err(|_| Error::InvalidProof)
    }
}

const HOST_HELLO: u8 = 1;
const CLIENT_HELLO: u8 = 2;
const HOST_CONFIRM: u8 = 3;
const CLIENT_CONFIRM: u8 = 4;

fn random() -> Result<[u8; 32], Error> {
    let mut value = [0; 32];
    SystemRandom::new()
        .fill(&mut value)
        .map_err(|_| Error::RandomUnavailable)?;
    Ok(value)
}

/// Host owns one invitation and at most one in-progress challenge.
pub struct Host {
    invite: Option<Invite>,
    time: Window,
    attempts: u8,
    pending: Option<Transcript>,
}

impl Host {
    pub fn new(now: Instant) -> Result<Self, Error> {
        Ok(Self {
            invite: Some(Invite(random()?)),
            time: Window::until(now, INVITE_TTL)?,
            attempts: 0,
            pending: None,
        })
    }

    /// Pass only directly to a trusted native operator UI. Borrowed; not an
    /// IPC field or process configuration. The caller owns clearing its UI.
    pub fn direct_invitation(&mut self, now: Instant) -> Result<&[u8; 32], Error> {
        self.check(now)?;
        Ok(&self.invite.as_ref().ok_or(Error::Closed)?.0)
    }

    pub fn locator(&mut self, now: Instant) -> Result<[u8; 16], Error> {
        self.check(now)?;
        Ok(self.invite.as_ref().ok_or(Error::Closed)?.locator())
    }

    fn check(&mut self, now: Instant) -> Result<(), Error> {
        if self.invite.is_none() {
            return Err(Error::Closed);
        }
        if let Err(err) = self.time.check(now) {
            self.revoke();
            return Err(err);
        }
        Ok(())
    }

    pub fn challenge(
        &mut self,
        context: PeerContext,
        client_nonce: [u8; 32],
        now: Instant,
    ) -> Result<Challenge, Error> {
        self.check(now)?;
        if let Some(pending) = &mut self.pending {
            if pending.time.check(now).is_ok() {
                return Err(Error::Busy);
            }
            self.abandon_attempt();
        }
        let invite = self.invite.as_ref().ok_or(Error::Closed)?;
        let nonce = random()?;
        let transcript = Transcript::new(
            self.time.handshake(now)?,
            invite.locator(),
            context,
            nonce,
            client_nonce,
        );
        let host_proof = transcript.sign(&invite.key(), HOST_HELLO);
        self.attempts += 1;
        self.pending = Some(transcript);
        Ok(Challenge { nonce, host_proof })
    }

    /// Treat a connection closing before proof as a consumed attempt.
    pub fn abandon_attempt(&mut self) {
        self.pending = None;
        if self.attempts >= MAX_ATTEMPTS {
            self.revoke();
        }
    }

    pub fn verify_client(
        &mut self,
        proof: [u8; 32],
        now: Instant,
    ) -> Result<AwaitingApproval, Error> {
        self.check(now)?;
        let mut transcript = self.pending.take().ok_or(Error::Closed)?;
        let key = self.invite.as_ref().ok_or(Error::Closed)?.key();
        let verified = transcript
            .time
            .check(now)
            .and_then(|()| transcript.verify(&key, CLIENT_HELLO, &proof));
        match verified {
            Ok(()) => {
                self.revoke();
                Ok(AwaitingApproval {
                    key,
                    transcript,
                    host: true,
                })
            }
            Err(err) => {
                self.abandon_attempt();
                Err(err)
            }
        }
    }

    /// Retires only the invitation and challenge still owned by this host.
    /// After successful proof, also drop any transferred approval state, the
    /// paired channel and its app grant, and close the actual IPC handles.
    pub fn revoke(&mut self) {
        self.invite = None;
        self.pending = None;
    }
}

pub struct Client {
    invite: Invite,
    nonce: [u8; 32],
    time: Window,
}

impl Client {
    /// The buffer is entered directly into trusted native UI, never received
    /// from the MCP host or as process configuration.
    pub fn from_direct_invitation(invite: [u8; 32], now: Instant) -> Result<Self, Error> {
        Ok(Self {
            invite: Invite(invite),
            nonce: random()?,
            time: Window::until(now, HANDSHAKE_TTL)?,
        })
    }

    pub fn locator(&mut self, now: Instant) -> Result<[u8; 16], Error> {
        self.time.check(now)?;
        Ok(self.invite.locator())
    }

    pub fn nonce(&mut self, now: Instant) -> Result<[u8; 32], Error> {
        self.time.check(now)?;
        Ok(self.nonce)
    }

    pub fn verify_host(
        mut self,
        independently_verified: PeerContext,
        challenge: Challenge,
        now: Instant,
    ) -> Result<([u8; 32], AwaitingApproval), Error> {
        self.time.check(now)?;
        let locator = self.invite.locator();
        let transcript = Transcript::new(
            self.time,
            locator,
            independently_verified,
            challenge.nonce,
            self.nonce,
        );
        let key = self.invite.key();
        transcript.verify(&key, HOST_HELLO, &challenge.host_proof)?;
        let proof = transcript.sign(&key, CLIENT_HELLO);
        Ok((
            proof,
            AwaitingApproval {
                key,
                transcript,
                host: false,
            },
        ))
    }
}

#[must_use = "drop to deny, or approve only after a trusted local operator action"]
pub struct AwaitingApproval {
    key: hmac::Key,
    transcript: Transcript,
    host: bool,
}

impl AwaitingApproval {
    pub fn approve_locally(mut self, now: Instant) -> Result<LocalApproval, Error> {
        self.transcript.time.check(now)?;
        Ok(LocalApproval(self))
    }
}

#[must_use = "drop to deny, or verify peer confirmation on the same transport"]
pub struct LocalApproval(AwaitingApproval);

impl LocalApproval {
    pub fn proof(&mut self, now: Instant) -> Result<[u8; 32], Error> {
        let state = &mut self.0;
        state.transcript.time.check(now)?;
        Ok(state.transcript.sign(
            &state.key,
            if state.host {
                HOST_CONFIRM
            } else {
                CLIENT_CONFIRM
            },
        ))
    }

    pub fn verify_peer(self, proof: [u8; 32], now: Instant) -> Result<Paired, Error> {
        let mut state = self.0;
        state.transcript.time.check(now)?;
        state.transcript.verify(
            &state.key,
            if state.host {
                CLIENT_CONFIRM
            } else {
                HOST_CONFIRM
            },
            &proof,
        )?;
        Ok(Paired {
            context: state.transcript.context,
            locator: state.transcript.bytes[..16].try_into().unwrap(),
        })
    }
}

/// Local state transition marker; never serialized or accepted as a chart grant.
/// The live caller must attach it only to the same authenticated channel.
#[must_use]
pub struct Paired {
    context: PeerContext,
    locator: [u8; 16],
}

impl Paired {
    /// Check only against identifiers from the same still-open local channel.
    pub fn matches_channel(&self, context: PeerContext, locator: [u8; 16]) -> bool {
        self.context == context && self.locator == locator
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> PeerContext {
        PeerContext::new(10, 11, 1).unwrap()
    }

    fn client(host: &mut Host, now: Instant) -> Client {
        Client::from_direct_invitation(*host.direct_invitation(now).unwrap(), now).unwrap()
    }

    fn ready(now: Instant) -> (Host, AwaitingApproval, AwaitingApproval, [u8; 32]) {
        let mut host = Host::new(now).unwrap();
        let mut client = client(&mut host, now);
        assert_eq!(host.locator(now).unwrap(), client.locator(now).unwrap());
        let challenge = host
            .challenge(context(), client.nonce(now).unwrap(), now)
            .unwrap();
        let (proof, client) = client.verify_host(context(), challenge, now).unwrap();
        let host_waiting = host.verify_client(proof, now).unwrap();
        (host, host_waiting, client, proof)
    }

    #[test]
    fn invite_never_replays_after_valid_proof() {
        let now = Instant::now();
        let (mut host, host_waiting, client, proof) = ready(now);
        assert_eq!(host.verify_client(proof, now).err(), Some(Error::Closed));
        assert_eq!(host.direct_invitation(now).err(), Some(Error::Closed));
        let mut host = host_waiting.approve_locally(now).unwrap();
        let mut client = client.approve_locally(now).unwrap();
        let host_proof = host.proof(now).unwrap();
        let client_proof = client.proof(now).unwrap();
        assert_ne!(host_proof, client_proof);
        let paired = host.verify_peer(client_proof, now).unwrap();
        let locator = paired.locator;
        assert!(paired.matches_channel(context(), locator));
        assert!(!paired.matches_channel(PeerContext::new(10, 21, 1).unwrap(), locator));
        assert!(!paired.matches_channel(context(), [0xFF; 16]));
        assert!(client.verify_peer(host_proof, now).is_ok());
    }

    #[test]
    fn wrong_proof_is_never_accepted_and_attempts_are_bounded() {
        let now = Instant::now();
        let mut host = Host::new(now).unwrap();
        let mut client = client(&mut host, now);
        for _ in 0..MAX_ATTEMPTS {
            let challenge = host
                .challenge(context(), client.nonce(now).unwrap(), now)
                .unwrap();
            assert_eq!(
                host.challenge(context(), client.nonce(now).unwrap(), now)
                    .err(),
                Some(Error::Busy)
            );
            // Reflection of the real host proof cannot count as an adapter proof.
            assert_eq!(
                host.verify_client(challenge.host_proof, now).err(),
                Some(Error::InvalidProof)
            );
        }
        assert_eq!(
            host.challenge(context(), client.nonce(now).unwrap(), now)
                .err(),
            Some(Error::Closed)
        );
        assert_eq!(host.locator(now).err(), Some(Error::Closed));
    }

    #[test]
    fn wrong_secret_cannot_verify_host_or_present_its_own_proof() {
        let now = Instant::now();
        let mut host = Host::new(now).unwrap();
        let mut wrong = *host.direct_invitation(now).unwrap();
        wrong[0] ^= 1;
        let mut client = Client::from_direct_invitation(wrong, now).unwrap();
        let challenge = host
            .challenge(context(), client.nonce(now).unwrap(), now)
            .unwrap();
        assert_eq!(
            client.verify_host(context(), challenge, now).err(),
            Some(Error::InvalidProof)
        );
        assert_eq!(
            host.verify_client([0; 32], now).err(),
            Some(Error::InvalidProof)
        );
        assert!(host.locator(now).is_ok());
    }

    #[test]
    fn context_and_attempt_nonce_are_both_authenticated() {
        let now = Instant::now();
        let mut host = Host::new(now).unwrap();
        let mut a = client(&mut host, now);
        let mut b = client(&mut host, now);
        assert_ne!(a.nonce(now).unwrap(), b.nonce(now).unwrap());
        let prior = host
            .challenge(context(), a.nonce(now).unwrap(), now)
            .unwrap();
        let (prior_proof, _) = a.verify_host(context(), prior, now).unwrap();
        host.abandon_attempt();
        let later = host
            .challenge(context(), b.nonce(now).unwrap(), now)
            .unwrap();
        assert_eq!(
            b.verify_host(PeerContext::new(10, 12, 1).unwrap(), later, now)
                .err(),
            Some(Error::InvalidProof)
        );
        assert_eq!(
            host.verify_client(prior_proof, now).err(),
            Some(Error::InvalidProof)
        );
    }

    #[test]
    fn expiry_revocation_and_missing_peer_approval_fail_closed() {
        let now = Instant::now();
        let mut host = Host::new(now).unwrap();
        assert_eq!(
            host.direct_invitation(now + INVITE_TTL).err(),
            Some(Error::Expired)
        );
        assert_eq!(host.direct_invitation(now).err(), Some(Error::Closed));

        let mut host = Host::new(now).unwrap();
        let mut client = client(&mut host, now);
        let challenge = host
            .challenge(context(), client.nonce(now).unwrap(), now)
            .unwrap();
        let (proof, _) = client.verify_host(context(), challenge, now).unwrap();
        host.revoke();
        assert_eq!(host.verify_client(proof, now).err(), Some(Error::Closed));

        let (_, host_waiting, adapter_waiting, hello_proof) = ready(now);
        assert_eq!(
            adapter_waiting.approve_locally(now + HANDSHAKE_TTL).err(),
            Some(Error::Expired)
        );
        let approved = host_waiting.approve_locally(now).unwrap();
        // Even a previously valid hello proof is not evidence of confirmation.
        assert_eq!(
            approved.verify_peer(hello_proof, now).err(),
            Some(Error::InvalidProof)
        );
    }

    #[test]
    fn expiry_observation_cannot_be_undone_by_earlier_queue_time() {
        let now = Instant::now();
        let (_, host, client, _) = ready(now);
        let mut host = host.approve_locally(now).unwrap();
        let mut client = client.approve_locally(now).unwrap();
        let peer = client.proof(now).unwrap();
        assert_eq!(host.proof(now + HANDSHAKE_TTL).err(), Some(Error::Expired));
        assert_eq!(host.verify_peer(peer, now).err(), Some(Error::Expired));
    }
    #[test]
    fn successful_reads_advance_clock_and_rollback_retires() {
        let now = Instant::now();
        let later = now + Duration::from_millis(1);
        let mut host = Host::new(now).unwrap();
        let mut client = client(&mut host, now);
        assert!(host.locator(later).is_ok());
        assert_eq!(host.direct_invitation(now).err(), Some(Error::Expired));
        assert_eq!(host.locator(later).err(), Some(Error::Closed));
        assert!(client.locator(later).is_ok());
        assert_eq!(client.nonce(now).err(), Some(Error::Expired));
        assert_eq!(client.nonce(later).err(), Some(Error::Expired));

        let (_, host, client, _) = ready(now);
        let mut host = host.approve_locally(now).unwrap();
        let mut client = client.approve_locally(now).unwrap();
        let peer = client.proof(now).unwrap();
        assert!(host.proof(later).is_ok());
        assert_eq!(host.verify_peer(peer, now).err(), Some(Error::Expired));
    }
    #[test]
    fn timeout_during_waiting_client_proof_consumes_attempt_and_never_authorizes() {
        let now = Instant::now();
        let mut host = Host::new(now).unwrap();
        let mut client = client(&mut host, now);
        let challenge = host
            .challenge(context(), client.nonce(now).unwrap(), now)
            .unwrap();
        let (proof, _) = client.verify_host(context(), challenge, now).unwrap();
        assert_eq!(
            host.verify_client(proof, now + HANDSHAKE_TTL).err(),
            Some(Error::Expired)
        );
        assert_eq!(
            host.verify_client(proof, now + HANDSHAKE_TTL).err(),
            Some(Error::Closed)
        );
    }
}
