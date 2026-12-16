//! Sealed local candidate, proof and operator-confirmation phases.
//! Never pass route, chart state, revision or tool arguments pre-confirmation.
use super::{
    ExpectedPeer, PipeIo, PipeLiveness, PrivatePipe, PrivateServer, check_deadline, denied,
    open_client,
};
use crate::mcp_bridge::{
    ChartRoster, GrantRoster, HEADER, MAX_BODY, Reply, ReplyBody, Request, RequestBody,
    UartCaptureStatus, UartRehearsalStatus,
    pairing::{AwaitingApproval, Challenge, Client, Host},
    read_reply, read_request, write_reply, write_request,
};
use std::{
    io,
    path::PathBuf,
    time::{Duration, Instant},
};

const HELLO: [u8; 4] = *b"JP\x01\x01";
const CHALLENGE: [u8; 4] = *b"JP\x01\x02";
const PROOF: [u8; 4] = *b"JP\x01\x03";
const HOST_APPROVAL: [u8; 4] = *b"JP\x01\x04";
const CLIENT_APPROVAL: [u8; 4] = *b"JP\x01\x05";
const ROSTER: [u8; 4] = *b"JR\x02\x01";
const ROSTER_ACK: [u8; 4] = *b"JR\x02\x02";

struct Candidate {
    pipe: PrivatePipe,
    locator: [u8; 16],
}

impl Candidate {
    fn from_observed(io: PipeIo, locator: [u8; 16], deadline: Instant) -> io::Result<Self> {
        let (_, _, pid) = io.remote_ids()?;
        let mut pipe = PrivatePipe::new(io, ExpectedPeer::open(pid)?);
        pipe.peer_context()?;
        check_deadline(deadline)?;
        Ok(Self { pipe, locator })
    }
}

pub struct HostCandidate(Candidate);
pub struct AdapterCandidate(Candidate);

impl PrivateServer {
    /// Opens a channel only for the sealed pairing protocol, not chart requests.
    pub async fn accept_candidate(self, deadline: Instant) -> io::Result<HostCandidate> {
        let locator = self.1;
        let io = self.accept_io(deadline).await?;
        Ok(HostCandidate(Candidate::from_observed(
            io, locator, deadline,
        )?))
    }
}

/// Performs local OS peer checks only; does not authenticate an installed image.
pub async fn connect_candidate(
    client: &mut Client,
    deadline: Instant,
) -> io::Result<AdapterCandidate> {
    check_deadline(deadline)?;
    let locator = client.locator(Instant::now()).map_err(|_| denied())?;
    Ok(AdapterCandidate(Candidate::from_observed(
        open_client(locator)?,
        locator,
        deadline,
    )?))
}

async fn receive<const N: usize>(
    pipe: &mut PrivatePipe,
    header: [u8; 4],
    deadline: Instant,
) -> io::Result<[u8; N]> {
    let mut received = [0; 4];
    pipe.read_exact(&mut received, deadline).await?;
    if received != header {
        return Err(denied());
    }
    let mut data = [0; N];
    pipe.read_exact(&mut data, deadline).await?;
    Ok(data)
}

async fn send(
    pipe: &mut PrivatePipe,
    header: [u8; 4],
    body: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    if body.len() > 64 {
        return Err(denied());
    }
    let mut frame = [0; 68];
    frame[..4].copy_from_slice(&header);
    frame[4..4 + body.len()].copy_from_slice(body);
    pipe.write_all(&frame[..4 + body.len()], deadline).await
}

// Retire the outstanding attempt even if an async handshake is cancelled.
struct Attempt<'a>(&'a mut Host);

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        self.0.abandon_attempt();
    }
}

impl HostCandidate {
    pub async fn prove(self, host: &mut Host, deadline: Instant) -> io::Result<HostPending> {
        let mut candidate = self.0;
        if host.locator(Instant::now()).map_err(|_| denied())? != candidate.locator {
            return Err(denied());
        }
        let client_nonce = receive(&mut candidate.pipe, HELLO, deadline).await?;
        let ctx = candidate.pipe.peer_context()?;
        let challenge = host
            .challenge(ctx, client_nonce, Instant::now())
            .map_err(|_| denied())?;
        let attempt = Attempt(host);
        let deadline = deadline.min(Instant::now() + Duration::from_secs(10));
        let mut challenge_body = [0; 64];
        challenge_body[..32].copy_from_slice(&challenge.nonce);
        challenge_body[32..].copy_from_slice(&challenge.host_proof);
        send(&mut candidate.pipe, CHALLENGE, &challenge_body, deadline).await?;
        let proof = receive(&mut candidate.pipe, PROOF, deadline).await?;
        let pending = attempt
            .0
            .verify_client(proof, Instant::now())
            .map_err(|_| denied())?;
        Ok(Pending { candidate, pending })
    }
}

impl AdapterCandidate {
    pub async fn prove(self, mut client: Client, deadline: Instant) -> io::Result<AdapterPending> {
        let mut candidate = self.0;
        if client.locator(Instant::now()).map_err(|_| denied())? != candidate.locator {
            return Err(denied());
        }
        let nonce = client.nonce(Instant::now()).map_err(|_| denied())?;
        send(&mut candidate.pipe, HELLO, &nonce, deadline).await?;
        let body: [u8; 64] = receive(&mut candidate.pipe, CHALLENGE, deadline).await?;
        let ctx = candidate.pipe.peer_context()?;
        let (proof, pending) = client
            .verify_host(
                ctx,
                Challenge {
                    nonce: body[..32].try_into().unwrap(),
                    host_proof: body[32..].try_into().unwrap(),
                },
                Instant::now(),
            )
            .map_err(|_| denied())?;
        send(&mut candidate.pipe, PROOF, &proof, deadline).await?;
        Ok(Pending { candidate, pending })
    }
}

pub type HostPending = Pending<true>;
pub type AdapterPending = Pending<false>;

/// Local UI must independently inspect the expected installed app/adapter and
/// ask for operator consent. Drop this type to deny and close the pipe.
pub struct Pending<const IS_HOST: bool> {
    candidate: Candidate,
    pending: AwaitingApproval,
}

impl<const IS_HOST: bool> Pending<IS_HOST> {
    /// For trusted local UI only. PID does not identify an executable or
    /// authorize an app action; don't expose it to MCP discovery or tools.
    pub fn peer_pid(&mut self) -> io::Result<u32> {
        self.candidate.pipe.peer_context()?;
        Ok(self.candidate.pipe.peer.pid)
    }

    /// Reported image location, not proof of publisher or file authenticity.
    /// Use only for independently validating installed app/adapter identity.
    pub fn peer_image_path(&mut self) -> io::Result<PathBuf> {
        self.candidate.pipe.peer_context()?;
        let result = self.candidate.pipe.peer.image_path();
        if result.is_err() {
            self.candidate.pipe.io.take();
            return result;
        }
        self.candidate.pipe.peer_context()?;
        result
    }

    pub async fn confirm_locally(
        self,
        deadline: Instant,
    ) -> io::Result<AuthenticatedPipe<IS_HOST>> {
        let mut candidate = self.candidate;
        check_deadline(deadline)?;
        let mut approval = self
            .pending
            .approve_locally(Instant::now())
            .map_err(|_| denied())?;
        let proof = approval.proof(Instant::now()).map_err(|_| denied())?;
        let (local, remote) = if IS_HOST {
            (HOST_APPROVAL, CLIENT_APPROVAL)
        } else {
            (CLIENT_APPROVAL, HOST_APPROVAL)
        };
        send(&mut candidate.pipe, local, &proof, deadline).await?;
        let received = receive(&mut candidate.pipe, remote, deadline).await?;
        let paired = approval
            .verify_peer(received, Instant::now())
            .map_err(|_| denied())?;
        if !paired.matches_channel(candidate.pipe.peer_context()?, candidate.locator) {
            return Err(denied());
        }
        Ok(AuthenticatedPipe {
            pipe: Some(candidate.pipe),
            pending_request: None,
            roster: None,
            started: false,
            open_admitted: false,
        })
    }
}

/// Transport access is not authority: host still validates a fresh local app
/// grant for the exact target; every pause requires separate local approval.
pub struct AuthenticatedPipe<const IS_HOST: bool> {
    pipe: Option<PrivatePipe>,
    pending_request: Option<Request>,
    roster: Option<GrantRoster>,
    started: bool,
    open_admitted: bool,
}

async fn read_frame(
    pipe: &mut PrivatePipe,
    deadline: Instant,
) -> io::Result<([u8; HEADER + MAX_BODY], usize)> {
    let mut frame = [0; HEADER + MAX_BODY];
    pipe.read_exact(&mut frame[..HEADER], deadline).await?;
    let len = usize::from(frame[4]);
    if len > MAX_BODY {
        return Err(denied());
    }
    if len > 0 {
        pipe.read_exact(&mut frame[HEADER..HEADER + len], deadline)
            .await?;
    }
    Ok((frame, HEADER + len))
}

fn valid_reply(request: Request, body: ReplyBody) -> bool {
    matches!(
        (request.body, body),
        (_, ReplyBody::Refused(_))
            | (RequestBody::ChartSummary, ReplyBody::ChartSummary(_))
            | (RequestBody::ChartPause { .. }, ReplyBody::ChartPaused(_))
            | (RequestBody::ChartStatistics, ReplyBody::ChartStatistics(_))
            | (
                RequestBody::FactoryOfflineOpen
                    | RequestBody::FactoryOfflineRun
                    | RequestBody::FactoryOfflineReport
                    | RequestBody::FactoryOfflineCancel,
                ReplyBody::FactoryOffline(_)
            )
            | (RequestBody::UartCaptureStatus, ReplyBody::UartCapture(_))
            | (RequestBody::UartRequestClose, ReplyBody::CloseRequested)
            | (RequestBody::UartRequestOpen, ReplyBody::OpenRequested)
            | (RequestBody::UartOpenStatus, ReplyBody::UartOpen(_))
            | (
                RequestBody::UartRehearsalStatus,
                ReplyBody::UartRehearsal(_)
            )
            | (
                RequestBody::UartRehearsalStart,
                ReplyBody::UartRehearsal(UartRehearsalStatus::Running)
            )
            | (
                RequestBody::UartRehearsalStop,
                ReplyBody::UartRehearsal(
                    UartRehearsalStatus::Stopping | UartRehearsalStatus::Stopped
                )
            )
            | (
                RequestBody::GhRpcRequestLinkStatus,
                ReplyBody::GhRpcLinkStatusQueued
            )
            | (
                RequestBody::UartCaptureStart,
                ReplyBody::UartCapture(
                    UartCaptureStatus::Starting
                        | UartCaptureStatus::Active
                        | UartCaptureStatus::Failed,
                )
            )
            | (
                RequestBody::UartCaptureStop,
                ReplyBody::UartCapture(
                    UartCaptureStatus::Draining
                        | UartCaptureStatus::Finished
                        | UartCaptureStatus::Failed,
                )
            )
    )
}

impl<const IS_HOST: bool> AuthenticatedPipe<IS_HOST> {
    /// Read-only, non-owning guard; never retains a closed endpoint or a grant.
    pub fn liveness_guard(&self) -> io::Result<PipeLiveness> {
        self.pipe.as_ref().ok_or_else(denied)?.liveness_guard()
    }
}

impl AuthenticatedPipe<true> {
    /// Publish the locally granted scope once before any v2 requests.
    pub async fn publish_roster(
        &mut self,
        roster: impl Into<GrantRoster>,
        deadline: Instant,
    ) -> io::Result<()> {
        let mut pipe = self.pipe.take().ok_or_else(denied)?;
        if self.roster.is_some() || self.started {
            return Err(denied());
        }
        let roster = roster.into();
        let claimed = [roster.wire()];
        send(&mut pipe, ROSTER, &claimed, deadline).await?;
        if receive::<1>(&mut pipe, ROSTER_ACK, deadline).await? != claimed {
            return Err(denied());
        }
        self.roster = Some(roster);
        self.pipe = Some(pipe);
        Ok(())
    }

    pub async fn receive_request(&mut self, deadline: Instant) -> io::Result<Request> {
        let mut pipe = self.pipe.take().ok_or_else(denied)?;
        if self.pending_request.is_some() {
            return Err(denied());
        }
        let (frame, len) = read_frame(&mut pipe, deadline).await?;
        let request = read_request(&mut &frame[..len])?.ok_or_else(denied)?;
        let roster = self
            .roster
            .unwrap_or_else(|| ChartRoster::with_statistics(false).into());
        // An idle-close scope gets one final reply. Wait for EOF or the next
        // frame before retiring here, so the first reply stays readable.
        let opening = request.body == RequestBody::UartRequestOpen;
        if !roster.allows(request.body)
            || (roster.is_uart_idle_close() && self.started)
            || (opening && self.open_admitted)
        {
            return Err(denied());
        }
        self.open_admitted |= opening;
        self.started = true;
        self.pending_request = Some(request);
        self.pipe = Some(pipe);
        Ok(request)
    }

    pub async fn reply(&mut self, body: ReplyBody, deadline: Instant) -> io::Result<()> {
        let mut pipe = self.pipe.take().ok_or_else(denied)?;
        let request = self.pending_request.take().ok_or_else(denied)?;
        if !valid_reply(request, body) {
            return Err(denied());
        }
        let mut frame = Vec::new();
        write_reply(
            &mut frame,
            Reply {
                id: request.id,
                body,
            },
        )?;
        pipe.write_all(&frame, deadline).await?;
        self.pipe = Some(pipe);
        Ok(())
    }
}

impl AuthenticatedPipe<false> {
    /// Strict versioned handshake; never infer capabilities from tool names or
    /// fall back after an unexpected or missing roster.
    pub async fn receive_roster(&mut self, deadline: Instant) -> io::Result<GrantRoster> {
        let mut pipe = self.pipe.take().ok_or_else(denied)?;
        if self.roster.is_some() || self.started {
            return Err(denied());
        }
        let claimed = receive::<1>(&mut pipe, ROSTER, deadline).await?;
        let roster = GrantRoster::from_wire(claimed[0]).ok_or_else(denied)?;
        send(&mut pipe, ROSTER_ACK, &claimed, deadline).await?;
        self.roster = Some(roster);
        self.pipe = Some(pipe);
        Ok(roster)
    }
    pub async fn round_trip(
        &mut self,
        request: Request,
        deadline: Instant,
    ) -> io::Result<ReplyBody> {
        let mut pipe = self.pipe.take().ok_or_else(denied)?;
        let roster = self
            .roster
            .unwrap_or_else(|| ChartRoster::with_statistics(false).into());
        let opening = request.body == RequestBody::UartRequestOpen;
        if !roster.allows(request.body)
            || (roster.is_uart_idle_close() && self.started)
            || (opening && self.open_admitted)
        {
            return Err(denied());
        }
        self.open_admitted |= opening;
        self.started = true;
        let mut frame = Vec::new();
        write_request(&mut frame, request)?;
        pipe.write_all(&frame, deadline).await?;
        let (frame, len) = read_frame(&mut pipe, deadline).await?;
        let reply = read_reply(&mut &frame[..len])?.ok_or_else(denied)?;
        if reply.id != request.id || !valid_reply(request, reply.body) {
            return Err(denied());
        }
        self.pipe = Some(pipe);
        Ok(reply.body)
    }
}
