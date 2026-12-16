#![cfg(windows)]
use janus_core::mcp_bridge::*;
use std::{
    io,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "private subprocess, not a standalone test"]
fn ipc_child() -> io::Result<()> {
    if std::env::var_os("JANUS_PRIVATE_IPC_TEST_CHILD").is_none() {
        return Ok(());
    }
    // The test harness owns stdout. Keep stderr exclusive to the fixture.
    let mut input = io::stdin().lock();
    let mut output = io::stderr().lock();
    while let Some(request) = read_request(&mut input)? {
        write_reply(
            &mut output,
            Reply {
                id: request.id,
                body: ReplyBody::Refused(Refusal::Unauthorized),
            },
        )?;
    }
    Ok(())
}

#[test]
fn inherit_two_pipes_for_bounded_round_trip() -> io::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--ignored", "--exact", "ipc_child", "--nocapture"])
        .env("JANUS_PRIVATE_IPC_TEST_CHILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stderr.take().unwrap();
    let (done, result) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let run = (|| -> io::Result<_> {
            write_request(
                &mut input,
                Request {
                    id: 100,
                    body: RequestBody::ChartSummary,
                },
            )?;
            let first = read_reply(&mut output)?;
            write_request(
                &mut input,
                Request {
                    id: 101,
                    body: RequestBody::ChartPause {
                        expected_revision: 7,
                    },
                },
            )?;
            let second = read_reply(&mut output)?;
            drop(input);
            Ok((first, second, read_reply(&mut output)?))
        })();
        let _ = done.send(run);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let replies = result.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if replies.is_ok() && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            None => {
                let _ = child.kill();
                break child.wait()?;
            }
        }
    };
    worker.join().expect("child I/O thread must not panic");
    let (first, second, eof) = replies.expect("child protocol fixture timed out")?;
    assert!(status.success());
    assert_eq!(
        first,
        Some(Reply {
            id: 100,
            body: ReplyBody::Refused(Refusal::Unauthorized)
        })
    );
    assert_eq!(
        second,
        Some(Reply {
            id: 101,
            body: ReplyBody::Refused(Refusal::Unauthorized)
        })
    );
    assert_eq!(eof, None);
    Ok(())
}

#[test]
fn exact_one_instance() -> io::Result<()> {
    use janus_core::mcp_bridge::pairing::Host;
    use janus_core::mcp_bridge::windows::{ExpectedPeer, PrivateServer};
    use std::time::Instant;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let instant = Instant::now();
            let locator = Host::new(instant).unwrap().locator(instant).unwrap();
            let listening = PrivateServer::create(locator)?;
            assert!(PrivateServer::create(locator).is_err());
            assert!(ExpectedPeer::open(std::process::id()).is_err());
            drop(listening);
            assert!(PrivateServer::create(locator).is_ok());
            Ok(())
        })
}

struct Reap(Child);
impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn test_runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

#[test]
#[ignore = "named-pipe subprocess, not a standalone test"]
fn named_pipe_child() -> io::Result<()> {
    use janus_core::mcp_bridge::{
        pairing::{Challenge, Client},
        windows::{ExpectedPeer, connect},
    };
    use std::{io::Read as _, time::Instant};
    if std::env::var_os("JANUS_PRIVATE_NAMED_PIPE_TEST").is_none() {
        return Ok(());
    }
    let mut bootstrap = io::stdin().lock();
    let mut pid = [0; 4];
    let mut invite = [0; 32];
    bootstrap.read_exact(&mut pid)?;
    bootstrap.read_exact(&mut invite)?;
    let peer = ExpectedPeer::open(u32::from_le_bytes(pid))?;
    test_runtime()?.block_on(async {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(3);
        let mut client = Client::from_direct_invitation(invite, now).unwrap();
        let mut pipe = connect(client.locator(now).unwrap(), peer, deadline).await?;
        let ctx = pipe.peer_context()?;
        pipe.write_all(&client.nonce(now).unwrap(), deadline)
            .await?;
        let mut challenge = [0; 64];
        pipe.read_exact(&mut challenge, deadline).await?;
        let (hello, pending) = client
            .verify_host(
                ctx,
                Challenge {
                    nonce: challenge[..32].try_into().unwrap(),
                    host_proof: challenge[32..].try_into().unwrap(),
                },
                Instant::now(),
            )
            .unwrap();
        pipe.write_all(&hello, deadline).await?;
        let mut approval = pending.approve_locally(Instant::now()).unwrap();
        let mut host_proof = [0; 32];
        pipe.read_exact(&mut host_proof, deadline).await?;
        pipe.write_all(&approval.proof(Instant::now()).unwrap(), deadline)
            .await?;
        let _paired = approval.verify_peer(host_proof, Instant::now()).unwrap();
        let mut message = [0; 9];
        pipe.read_exact(&mut message, deadline).await?;
        assert_eq!(read_request(&mut &message[..])?.unwrap().id, 456);
        // A generic typed transport failure only, never reads or mutates a chart.
        let mut result = Vec::new();
        write_reply(
            &mut result,
            Reply {
                id: 456,
                body: ReplyBody::Refused(Refusal::Unauthorized),
            },
        )?;
        pipe.write_all(&result, deadline).await?;
        // Parent deliberately waits on an idle channel until its deadline.
        assert!(pipe.read_exact(&mut [0; 1], deadline).await.is_err());
        Ok(())
    })
}

#[test]
fn owned_process_pipe_auth_and_cancelled_pending_read() -> io::Result<()> {
    use janus_core::mcp_bridge::{
        pairing::Host,
        windows::{ExpectedPeer, PrivateServer},
    };
    use std::{io::Write as _, time::Instant};

    test_runtime()?.block_on(async {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(3);
        let mut host = Host::new(now).unwrap();
        let locator = host.locator(now).unwrap();
        let server = PrivateServer::create(locator)?;
        let mut child = Reap(
            Command::new(std::env::current_exe()?)
                .args(["--ignored", "--exact", "named_pipe_child", "--nocapture"])
                .env("JANUS_PRIVATE_NAMED_PIPE_TEST", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()?,
        );
        let peer = ExpectedPeer::open(child.0.id())?;
        let mut bootstrap = child.0.stdin.take().unwrap();
        bootstrap.write_all(&std::process::id().to_le_bytes())?;
        bootstrap.write_all(host.direct_invitation(now).unwrap())?;
        drop(bootstrap);
        let mut pipe = server.accept(peer, deadline).await?;
        let ctx = pipe.peer_context()?;
        let mut nonce = [0; 32];
        pipe.read_exact(&mut nonce, deadline).await?;
        let challenge = host.challenge(ctx, nonce, Instant::now()).unwrap();
        let mut body = [0; 64];
        body[..32].copy_from_slice(&challenge.nonce);
        body[32..].copy_from_slice(&challenge.host_proof);
        pipe.write_all(&body, deadline).await?;
        let mut proof = [0; 32];
        pipe.read_exact(&mut proof, deadline).await?;
        let mut approved = host
            .verify_client(proof, Instant::now())
            .unwrap()
            .approve_locally(Instant::now())
            .unwrap();
        pipe.write_all(&approved.proof(Instant::now()).unwrap(), deadline)
            .await?;
        pipe.read_exact(&mut proof, deadline).await?;
        let paired = approved.verify_peer(proof, Instant::now()).unwrap();
        assert!(paired.matches_channel(pipe.peer_context()?, locator));
        let mut request = Vec::new();
        write_request(
            &mut request,
            Request {
                id: 456,
                body: RequestBody::ChartSummary,
            },
        )?;
        pipe.write_all(&request, deadline).await?;
        let mut result = [0; 10];
        pipe.read_exact(&mut result, deadline).await?;
        assert_eq!(
            read_reply(&mut &result[..])?.unwrap(),
            Reply {
                id: 456,
                body: ReplyBody::Refused(Refusal::Unauthorized)
            }
        );
        // Second idle read's outer cancellation must drop the inner connection,
        // even though the operation's own deadline remains in the future.
        assert!(
            tokio::time::timeout(
                Duration::from_millis(100),
                pipe.read_exact(&mut [0; 1], deadline)
            )
            .await
            .is_err()
        );
        assert!(pipe.peer_context().is_err());
        let status = loop {
            if let Some(status) = child.0.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        assert!(status.success());
        Ok(())
    })
}

#[test]
fn idle_accept_expires_and_releases_instance() -> io::Result<()> {
    use janus_core::mcp_bridge::{
        pairing::Host,
        windows::{ExpectedPeer, PrivateServer},
    };
    use std::time::Instant;
    test_runtime()?.block_on(async {
        let now = Instant::now();
        let name = Host::new(now).unwrap().locator(now).unwrap();
        let listener = PrivateServer::create(name)?;
        let child = Reap(
            Command::new(std::env::current_exe()?)
                .args(["--ignored", "--exact", "ipc_child", "--nocapture"])
                .env("JANUS_PRIVATE_IPC_TEST_CHILD", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let expected = ExpectedPeer::open(child.0.id())?;
        let err = listener
            .accept(expected, Instant::now() + Duration::from_millis(100))
            .await
            .err()
            .expect("idle pipe cannot be accepted");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        // Windows can complete an already-cancelled overlapped accept on a
        // subsequent reactor tick. Real invitations always choose a fresh name.
        let release_deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match PrivateServer::create(name) {
                Ok(_) => break,
                Err(error) if Instant::now() >= release_deadline => return Err(error),
                Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        }
        Ok(())
    })
}

#[test]
fn same_logon_wrong_owned_process_never_gets_a_channel() -> io::Result<()> {
    use janus_core::mcp_bridge::{
        pairing::Host,
        windows::{ExpectedPeer, PrivateServer},
    };
    use std::{io::Write as _, time::Instant};
    test_runtime()?.block_on(async {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(3);
        let mut host = Host::new(now).unwrap();
        let server = PrivateServer::create(host.locator(now).unwrap())?;
        let mut expected = Reap(
            Command::new(std::env::current_exe()?)
                .args(["--ignored", "--exact", "ipc_child", "--nocapture"])
                .env("JANUS_PRIVATE_IPC_TEST_CHILD", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let held_expected = ExpectedPeer::open(expected.0.id())?;
        let mut actual = Reap(
            Command::new(std::env::current_exe()?)
                .args(["--ignored", "--exact", "named_pipe_child", "--nocapture"])
                .env("JANUS_PRIVATE_NAMED_PIPE_TEST", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let mut bootstrap = actual.0.stdin.take().unwrap();
        bootstrap.write_all(&std::process::id().to_le_bytes())?;
        bootstrap.write_all(host.direct_invitation(now).unwrap())?;
        drop(bootstrap);
        let error = server
            .accept(held_expected, deadline)
            .await
            .err()
            .expect("wrong owned process must be rejected");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        // Keep the expected PID live through validation; do not test unrelated PIDs.
        assert!(expected.0.try_wait()?.is_none());
        Ok(())
    })
}

#[test]
fn candidate_entry_is_not_a_raw_pipe() {
    fn host_entry(
        server: janus_core::mcp_bridge::windows::PrivateServer,
        deadline: std::time::Instant,
    ) -> impl std::future::Future<Output = io::Result<janus_core::mcp_bridge::windows::HostCandidate>>
    {
        server.accept_candidate(deadline)
    }
    let _ = host_entry;
}

#[test]
#[ignore = "sealed candidate subprocess, not a standalone test"]
fn sealed_candidate_child() -> io::Result<()> {
    use janus_core::mcp_bridge::{pairing::Client, windows::connect_candidate};
    use std::{io::Read as _, time::Instant};
    let Some(mode) = std::env::var_os("JANUS_PRIVATE_CANDIDATE_TEST") else {
        return Ok(());
    };
    let mut bootstrap = io::stdin().lock();
    let mut invite = [0; 32];
    bootstrap.read_exact(&mut invite)?;
    drop(bootstrap);
    test_runtime()?.block_on(async {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(3);
        let mut client = Client::from_direct_invitation(invite, now).unwrap();
        let candidate = connect_candidate(&mut client, deadline).await?;
        let pending = candidate.prove(client, deadline).await?;
        let channel = pending.confirm_locally(deadline).await;
        if mode == "deny" {
            assert!(channel.is_err());
            return Ok(());
        }
        let mut channel = channel?;
        if mode == "drop-pending" {
            let (signal, control) = std::sync::mpsc::sync_channel(2);
            std::thread::spawn(move || {
                for _ in 0..2 {
                    if io::stdin().read_exact(&mut [0]).is_err() || signal.send(()).is_err() {
                        break;
                    }
                }
            });
            // The parent signals only after it sees the pending request and a live pipe.
            {
                let mut pending = std::pin::pin!(channel.round_trip(
                    Request {
                        id: 82,
                        body: RequestBody::ChartPause {
                            expected_revision: 0
                        },
                    },
                    deadline,
                ));
                loop {
                    assert!(Instant::now() < deadline);
                    match control.try_recv() {
                        Ok(()) => break,
                        Err(std::sync::mpsc::TryRecvError::Empty) => {}
                        Err(error) => return Err(io::Error::other(error)),
                    }
                    assert!(
                        tokio::time::timeout(Duration::from_millis(5), pending.as_mut())
                            .await
                            .is_err()
                    );
                }
            }
            drop(channel);
            // Remain alive until the parent has proved the disconnected endpoint is rejected.
            loop {
                assert!(Instant::now() < deadline);
                match control.try_recv() {
                    Ok(()) => break,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        tokio::time::sleep(Duration::from_millis(5)).await
                    }
                    Err(error) => return Err(io::Error::other(error)),
                }
            }
            return Ok(());
        }
        if matches!(
            mode.to_str(),
            Some("rehearsal" | "rehearsal-bad-start" | "rehearsal-bad-stop" | "rehearsal-cross")
        ) {
            use janus_core::mcp_bridge::UartRehearsalStatus as State;
            assert!(
                channel
                    .receive_roster(deadline)
                    .await?
                    .is_uart_wait_only_rehearsal()
            );
            let call = |id, body| Request { id, body };
            match mode.to_str() {
                Some("rehearsal-cross") => assert!(
                    channel
                        .round_trip(call(1, RequestBody::UartRequestClose), deadline)
                        .await
                        .is_err()
                ),
                Some("rehearsal-bad-start") => assert!(
                    channel
                        .round_trip(call(1, RequestBody::UartRehearsalStart), deadline)
                        .await
                        .is_err()
                ),
                Some("rehearsal-bad-stop") => assert!(
                    channel
                        .round_trip(call(1, RequestBody::UartRehearsalStop), deadline)
                        .await
                        .is_err()
                ),
                _ => {
                    for (id, body, status) in [
                        (1, RequestBody::UartRehearsalStatus, State::Idle),
                        (2, RequestBody::UartRehearsalStart, State::Running),
                        (3, RequestBody::UartRehearsalStatus, State::Paused),
                        (4, RequestBody::UartRehearsalStop, State::Stopped),
                    ] {
                        assert_eq!(
                            channel.round_trip(call(id, body), deadline).await?,
                            ReplyBody::UartRehearsal(status)
                        );
                    }
                }
            }
            return Ok(());
        }
        if matches!(
            mode.to_str(),
            Some("draft-open" | "draft-open-denied" | "draft-open-wrong-ack" | "draft-open-cross")
        ) {
            use janus_core::mcp_bridge::UartOpenStatus as State;
            assert!(channel.receive_roster(deadline).await?.is_uart_draft_open());
            let call = |id, body| Request { id, body };
            if mode == "draft-open-cross" {
                assert!(
                    channel
                        .round_trip(call(1, RequestBody::UartRequestClose), deadline)
                        .await
                        .is_err()
                );
                return Ok(());
            }
            assert_eq!(
                channel
                    .round_trip(call(1, RequestBody::UartOpenStatus), deadline)
                    .await?,
                ReplyBody::UartOpen(State::Idle)
            );
            let answer = channel
                .round_trip(call(2, RequestBody::UartRequestOpen), deadline)
                .await;
            if mode == "draft-open-wrong-ack" {
                assert!(answer.is_err());
                return Ok(());
            }
            let admitted = mode == "draft-open";
            assert_eq!(
                answer?,
                if admitted {
                    ReplyBody::OpenRequested
                } else {
                    ReplyBody::Refused(Refusal::Cancelled)
                }
            );
            if admitted {
                assert_eq!(
                    channel
                        .round_trip(call(3, RequestBody::UartOpenStatus), deadline)
                        .await?,
                    ReplyBody::UartOpen(State::Opening)
                );
            }
            assert_eq!(
                channel
                    .round_trip(call(4, RequestBody::UartOpenStatus), deadline)
                    .await?,
                ReplyBody::UartOpen(if admitted {
                    State::Opened
                } else {
                    State::Cancelled
                })
            );
            assert!(
                channel
                    .round_trip(call(5, RequestBody::UartRequestOpen), deadline)
                    .await
                    .is_err()
            );
            return Ok(());
        }
        if mode == "close" || mode == "close-deny" || mode == "close-wrong-ack" {
            assert_eq!(
                channel.receive_roster(deadline).await?,
                GrantRoster::UartIdleClose
            );
            let request = Request {
                id: 4,
                body: RequestBody::UartRequestClose,
            };
            let outcome = channel.round_trip(request, deadline).await;
            if mode == "close-wrong-ack" {
                assert!(outcome.is_err());
                return Ok(());
            }
            assert_eq!(
                outcome?,
                if mode == "close" {
                    ReplyBody::CloseRequested
                } else {
                    ReplyBody::Refused(Refusal::Cancelled)
                }
            );
            let repeat = Request { id: 5, ..request };
            assert!(channel.round_trip(repeat, deadline).await.is_err());
            return Ok(());
        }
        if mode == "gh-rpc" {
            assert!(
                channel
                    .receive_roster(deadline)
                    .await?
                    .is_gh_rpc_link_status()
            );
            assert_eq!(
                channel
                    .round_trip(
                        Request {
                            id: 2,
                            body: RequestBody::GhRpcRequestLinkStatus
                        },
                        deadline
                    )
                    .await?,
                ReplyBody::GhRpcLinkStatusQueued
            );
            return Ok(());
        }
        if mode == "capture"
            || mode == "capture-cross"
            || mode == "chart-capture-cross"
            || mode == "capture-bad-ack"
        {
            let roster = channel.receive_roster(deadline).await?;
            assert_eq!(roster.is_uart_capture(), mode != "chart-capture-cross");
            if mode != "capture" {
                let body = match mode.to_str() {
                    Some("capture-cross") => RequestBody::FactoryOfflineReport,
                    Some("chart-capture-cross") => RequestBody::UartCaptureStart,
                    _ => RequestBody::UartCaptureStop,
                };
                assert!(
                    channel
                        .round_trip(Request { id: 101, body }, deadline)
                        .await
                        .is_err()
                );
                return Ok(());
            }
            for (index, (body, status)) in [
                (RequestBody::UartCaptureStatus, UartCaptureStatus::Idle),
                (RequestBody::UartCaptureStart, UartCaptureStatus::Starting),
                (RequestBody::UartCaptureStatus, UartCaptureStatus::Active),
                (RequestBody::UartCaptureStop, UartCaptureStatus::Draining),
                (RequestBody::UartCaptureStatus, UartCaptureStatus::Finished),
            ]
            .into_iter()
            .enumerate()
            {
                assert_eq!(
                    channel
                        .round_trip(
                            Request {
                                id: 101 + index as u32,
                                body
                            },
                            deadline
                        )
                        .await?,
                    ReplyBody::UartCapture(status)
                );
            }
            return Ok(());
        }
        if mode == "factory" || mode == "factory-cross" || mode == "chart-factory-cross" {
            let roster = channel.receive_roster(deadline).await?;
            assert_eq!(roster.is_factory(), mode != "chart-factory-cross");
            if mode != "factory" {
                let body = if mode == "factory-cross" {
                    RequestBody::ChartSummary
                } else {
                    RequestBody::FactoryOfflineRun
                };
                assert!(
                    channel
                        .round_trip(Request { id: 91, body }, deadline)
                        .await
                        .is_err()
                );
                return Ok(());
            }
            for (index, (body, phase)) in [
                (RequestBody::FactoryOfflineOpen, FactoryPhase::Ready),
                (RequestBody::FactoryOfflineRun, FactoryPhase::Running),
                (
                    RequestBody::FactoryOfflineReport,
                    FactoryPhase::AwaitingEnvironment,
                ),
                (RequestBody::FactoryOfflineCancel, FactoryPhase::Cancelled),
            ]
            .into_iter()
            .enumerate()
            {
                let reply = channel
                    .round_trip(
                        Request {
                            id: 91 + index as u32,
                            body,
                        },
                        deadline,
                    )
                    .await?;
                let ReplyBody::FactoryOffline(status) = reply else {
                    panic!("wrong typed reply");
                };
                assert_eq!(status.phase(), phase);
                assert_eq!(status.total(), 6);
                assert_eq!(status.cleanup_complete(), phase == FactoryPhase::Cancelled);
            }
            return Ok(());
        }
        if mode == "stats" || mode == "stats-off" {
            let roster = channel.receive_roster(deadline).await?;
            assert_eq!(roster.has_statistics(), mode == "stats");
            let response = channel
                .round_trip(
                    Request {
                        id: 81,
                        body: RequestBody::ChartStatistics,
                    },
                    deadline,
                )
                .await;
            if mode == "stats-off" {
                assert!(response.is_err());
            } else {
                assert_eq!(
                    response?,
                    ReplyBody::ChartStatistics(
                        ChartStatistics::from_aggregates(5, 1.0, 5.0, 3.0).unwrap()
                    )
                );
            }
            return Ok(());
        }
        let reply = channel
            .round_trip(
                Request {
                    id: 81,
                    body: RequestBody::ChartSummary,
                },
                deadline,
            )
            .await;
        if mode == "legacy" {
            assert!(reply.is_err());
        } else {
            assert_eq!(reply?, ReplyBody::Refused(Refusal::Unauthorized));
        }
        Ok(())
    })
}

#[test]
fn sealed_candidate_requires_both_local_confirmations() -> io::Result<()> {
    use janus_core::mcp_bridge::{pairing::Host, windows::PrivateServer};
    use std::{io::Write as _, time::Instant};
    test_runtime()?.block_on(async {
        for mode in [
            "deny",
            "allow",
            "stats",
            "stats-off",
            "legacy",
            "factory",
            "factory-cross",
            "chart-factory-cross",
            "capture",
            "capture-cross",
            "chart-capture-cross",
            "capture-bad-ack",
            "gh-rpc",
            "close",
            "close-deny",
            "close-wrong-ack",
            "rehearsal",
            "rehearsal-bad-start",
            "rehearsal-bad-stop",
            "rehearsal-cross",
            "draft-open",
            "draft-open-denied",
            "draft-open-wrong-ack",
            "draft-open-cross",
        ] {
            let now = Instant::now();
            let deadline = now + Duration::from_secs(3);
            let mut host = Host::new(now).unwrap();
            let server = PrivateServer::create(host.locator(now).unwrap())?;
            let mut child = Reap(
                Command::new(std::env::current_exe()?)
                    .args([
                        "--ignored",
                        "--exact",
                        "sealed_candidate_child",
                        "--nocapture",
                    ])
                    .env("JANUS_PRIVATE_CANDIDATE_TEST", mode)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .spawn()?,
            );
            let mut bootstrap = child.0.stdin.take().unwrap();
            bootstrap.write_all(host.direct_invitation(now).unwrap())?;
            drop(bootstrap);
            let candidate = server.accept_candidate(deadline).await?;
            let mut pending = candidate.prove(&mut host, deadline).await?;
            assert_eq!(pending.peer_pid()?, child.0.id());
            assert_eq!(
                pending.peer_image_path()?.canonicalize()?,
                std::env::current_exe()?.canonicalize()?
            );
            assert!(host.direct_invitation(Instant::now()).is_err());
            if mode == "deny" {
                drop(pending);
            } else {
                let mut channel = pending.confirm_locally(deadline).await?;
                match mode {
                    "draft-open"
                    | "draft-open-denied"
                    | "draft-open-wrong-ack"
                    | "draft-open-cross" => {
                        use janus_core::mcp_bridge::UartOpenStatus as State;
                        channel
                            .publish_roster(GrantRoster::UartDraftOpen, deadline)
                            .await?;
                        if mode != "draft-open-cross" {
                            assert_eq!(
                                channel.receive_request(deadline).await?,
                                Request {
                                    id: 1,
                                    body: RequestBody::UartOpenStatus
                                }
                            );
                            channel
                                .reply(ReplyBody::UartOpen(State::Idle), deadline)
                                .await?;
                            assert_eq!(
                                channel.receive_request(deadline).await?,
                                Request {
                                    id: 2,
                                    body: RequestBody::UartRequestOpen
                                }
                            );
                            match mode {
                                "draft-open-wrong-ack" => assert!(
                                    channel
                                        .reply(ReplyBody::UartOpen(State::Opened), deadline)
                                        .await
                                        .is_err()
                                ),
                                "draft-open" => {
                                    channel.reply(ReplyBody::OpenRequested, deadline).await?;
                                    assert_eq!(
                                        channel.receive_request(deadline).await?,
                                        Request {
                                            id: 3,
                                            body: RequestBody::UartOpenStatus
                                        }
                                    );
                                    channel
                                        .reply(ReplyBody::UartOpen(State::Opening), deadline)
                                        .await?;
                                    assert_eq!(
                                        channel.receive_request(deadline).await?,
                                        Request {
                                            id: 4,
                                            body: RequestBody::UartOpenStatus
                                        }
                                    );
                                    channel
                                        .reply(ReplyBody::UartOpen(State::Opened), deadline)
                                        .await?;
                                }
                                _ => {
                                    channel
                                        .reply(ReplyBody::Refused(Refusal::Cancelled), deadline)
                                        .await?;
                                    assert_eq!(
                                        channel.receive_request(deadline).await?,
                                        Request {
                                            id: 4,
                                            body: RequestBody::UartOpenStatus
                                        }
                                    );
                                    channel
                                        .reply(ReplyBody::UartOpen(State::Cancelled), deadline)
                                        .await?;
                                }
                            }
                        }
                        assert!(channel.receive_request(deadline).await.is_err());
                    }

                    "rehearsal"
                    | "rehearsal-bad-start"
                    | "rehearsal-bad-stop"
                    | "rehearsal-cross" => {
                        use janus_core::mcp_bridge::UartRehearsalStatus as State;
                        channel
                            .publish_roster(GrantRoster::UartWaitOnlyRehearsal, deadline)
                            .await?;
                        if mode == "rehearsal-cross" {
                            assert!(channel.receive_request(deadline).await.is_err());
                        } else if mode == "rehearsal" {
                            for (id, body, status) in [
                                (1, RequestBody::UartRehearsalStatus, State::Idle),
                                (2, RequestBody::UartRehearsalStart, State::Running),
                                (3, RequestBody::UartRehearsalStatus, State::Paused),
                                (4, RequestBody::UartRehearsalStop, State::Stopped),
                            ] {
                                assert_eq!(
                                    channel.receive_request(deadline).await?,
                                    Request { id, body }
                                );
                                channel
                                    .reply(ReplyBody::UartRehearsal(status), deadline)
                                    .await?;
                            }
                        } else {
                            let (body, status) = if mode == "rehearsal-bad-start" {
                                (RequestBody::UartRehearsalStart, State::Completed)
                            } else {
                                (RequestBody::UartRehearsalStop, State::Running)
                            };
                            assert_eq!(channel.receive_request(deadline).await?.body, body);
                            assert!(
                                channel
                                    .reply(ReplyBody::UartRehearsal(status), deadline)
                                    .await
                                    .is_err()
                            );
                        }
                    }

                    "close" | "close-deny" | "close-wrong-ack" => {
                        channel
                            .publish_roster(GrantRoster::UartIdleClose, deadline)
                            .await?;
                        assert_eq!(
                            channel.receive_request(deadline).await?,
                            Request {
                                id: 4,
                                body: RequestBody::UartRequestClose,
                            }
                        );
                        let reply = match mode {
                            "close" => ReplyBody::CloseRequested,
                            "close-deny" => ReplyBody::Refused(Refusal::Cancelled),
                            _ => ReplyBody::GhRpcLinkStatusQueued,
                        };
                        let result = channel.reply(reply, deadline).await;
                        if mode == "close-wrong-ack" {
                            assert!(result.is_err());
                        } else {
                            result?;
                            // A peer must be able to read the first (and final)
                            // receipt while the host still holds the endpoint.
                            assert!(channel.receive_request(deadline).await.is_err());
                        }
                    }
                    "gh-rpc" => {
                        channel
                            .publish_roster(GrantRoster::GhRpcLinkStatus, deadline)
                            .await?;
                        assert_eq!(
                            channel.receive_request(deadline).await?,
                            Request {
                                id: 2,
                                body: RequestBody::GhRpcRequestLinkStatus
                            }
                        );
                        channel
                            .reply(ReplyBody::GhRpcLinkStatusQueued, deadline)
                            .await?;
                    }
                    "capture" => {
                        channel
                            .publish_roster(GrantRoster::UartCapture, deadline)
                            .await?;
                        for (index, (body, status)) in [
                            (RequestBody::UartCaptureStatus, UartCaptureStatus::Idle),
                            (RequestBody::UartCaptureStart, UartCaptureStatus::Starting),
                            (RequestBody::UartCaptureStatus, UartCaptureStatus::Active),
                            (RequestBody::UartCaptureStop, UartCaptureStatus::Draining),
                            (RequestBody::UartCaptureStatus, UartCaptureStatus::Finished),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            assert_eq!(
                                channel.receive_request(deadline).await?,
                                Request {
                                    id: 101 + index as u32,
                                    body
                                }
                            );
                            channel
                                .reply(ReplyBody::UartCapture(status), deadline)
                                .await?;
                        }
                    }
                    "capture-bad-ack" => {
                        channel
                            .publish_roster(GrantRoster::UartCapture, deadline)
                            .await?;
                        assert_eq!(
                            channel.receive_request(deadline).await?.body,
                            RequestBody::UartCaptureStop
                        );
                        assert!(
                            channel
                                .reply(ReplyBody::UartCapture(UartCaptureStatus::Active), deadline)
                                .await
                                .is_err()
                        );
                    }
                    "capture-cross" => {
                        channel
                            .publish_roster(GrantRoster::UartCapture, deadline)
                            .await?;
                        assert!(channel.receive_request(deadline).await.is_err());
                    }
                    "chart-capture-cross" => {
                        channel
                            .publish_roster(ChartRoster::with_statistics(true), deadline)
                            .await?;
                        assert!(channel.receive_request(deadline).await.is_err());
                    }
                    "factory" => {
                        channel
                            .publish_roster(GrantRoster::FactoryOffline, deadline)
                            .await?;
                        for (index, (body, phase, counted)) in [
                            (RequestBody::FactoryOfflineOpen, FactoryPhase::Ready, 0),
                            (RequestBody::FactoryOfflineRun, FactoryPhase::Running, 0),
                            (
                                RequestBody::FactoryOfflineReport,
                                FactoryPhase::AwaitingEnvironment,
                                5,
                            ),
                            (
                                RequestBody::FactoryOfflineCancel,
                                FactoryPhase::Cancelled,
                                5,
                            ),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            assert_eq!(
                                channel.receive_request(deadline).await?,
                                Request {
                                    id: 91 + index as u32,
                                    body
                                }
                            );
                            channel
                                .reply(
                                    ReplyBody::FactoryOffline(
                                        FactoryOfflineStatus::new(
                                            phase,
                                            6,
                                            counted,
                                            0,
                                            0,
                                            phase == FactoryPhase::Cancelled,
                                        )
                                        .unwrap(),
                                    ),
                                    deadline,
                                )
                                .await?;
                        }
                    }
                    "factory-cross" => {
                        channel
                            .publish_roster(GrantRoster::FactoryOffline, deadline)
                            .await?;
                        assert!(channel.receive_request(deadline).await.is_err());
                    }
                    "chart-factory-cross" => {
                        channel
                            .publish_roster(ChartRoster::with_statistics(true), deadline)
                            .await?;
                        assert!(channel.receive_request(deadline).await.is_err());
                    }
                    "legacy" => {
                        assert!(
                            channel
                                .publish_roster(ChartRoster::with_statistics(true), deadline)
                                .await
                                .is_err()
                        );
                    }
                    "stats-off" => {
                        channel
                            .publish_roster(ChartRoster::with_statistics(false), deadline)
                            .await?;
                        assert!(channel.receive_request(deadline).await.is_err());
                    }
                    "stats" => {
                        channel
                            .publish_roster(ChartRoster::with_statistics(true), deadline)
                            .await?;
                        assert_eq!(
                            channel.receive_request(deadline).await?,
                            Request {
                                id: 81,
                                body: RequestBody::ChartStatistics
                            }
                        );
                        channel
                            .reply(
                                ReplyBody::ChartStatistics(
                                    ChartStatistics::from_aggregates(5, 1.0, 5.0, 3.0).unwrap(),
                                ),
                                deadline,
                            )
                            .await?;
                    }
                    _ => {
                        assert_eq!(
                            channel.receive_request(deadline).await?,
                            Request {
                                id: 81,
                                body: RequestBody::ChartSummary
                            }
                        );
                        channel
                            .reply(ReplyBody::Refused(Refusal::Unauthorized), deadline)
                            .await?;
                    }
                }
                // Keep this process/channel live while the child receives the actual reply.
                loop {
                    if let Some(status) = child.0.try_wait()? {
                        assert!(status.success());
                        break;
                    }
                    if Instant::now() >= deadline {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                continue;
            }
            loop {
                if let Some(status) = child.0.try_wait()? {
                    assert!(status.success());
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        Ok(())
    })
}

#[test]
#[ignore = "owned pre-confirmation transport fixture"]
fn early_chart_child() -> io::Result<()> {
    use janus_core::mcp_bridge::windows::{ExpectedPeer, connect};
    use std::{io::Read as _, time::Instant};
    if std::env::var_os("JANUS_PRIVATE_EARLY_CHART_TEST").is_none() {
        return Ok(());
    }
    let mut bytes = [0; 20];
    io::stdin().read_exact(&mut bytes)?;
    test_runtime()?.block_on(async {
        let peer = ExpectedPeer::open(u32::from_le_bytes(bytes[..4].try_into().unwrap()))?;
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut pipe = connect(bytes[4..].try_into().unwrap(), peer, deadline).await?;
        let mut request = Vec::new();
        write_request(
            &mut request,
            Request {
                id: 1,
                body: RequestBody::ChartSummary,
            },
        )?;
        pipe.write_all(&request, deadline).await?;
        let mut response = [0xAA; 1];
        let error = pipe.read_exact(&mut response, deadline).await.unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(response, [0xAA]);
        Ok(())
    })
}

#[test]
fn pre_confirmation_chart_frame_yields_no_metadata() -> io::Result<()> {
    use janus_core::mcp_bridge::{pairing::Host, windows::PrivateServer};
    use std::{io::Write as _, time::Instant};
    test_runtime()?.block_on(async {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(3);
        let mut host = Host::new(now).unwrap();
        let locator = host.locator(now).unwrap();
        let server = PrivateServer::create(locator)?;
        let mut child = Reap(
            Command::new(std::env::current_exe()?)
                .args(["--ignored", "--exact", "early_chart_child", "--nocapture"])
                .env("JANUS_PRIVATE_EARLY_CHART_TEST", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()?,
        );
        let mut bootstrap = child.0.stdin.take().unwrap();
        bootstrap.write_all(&std::process::id().to_le_bytes())?;
        bootstrap.write_all(&locator)?;
        drop(bootstrap);
        let candidate = server.accept_candidate(deadline).await?;
        let error = candidate
            .prove(&mut host, deadline)
            .await
            .err()
            .expect("cannot relay pre-confirmation");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        loop {
            if let Some(status) = child.0.try_wait()? {
                assert!(status.success());
                break;
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok(())
    })
}

#[test]
fn pending_pause_liveness_refuses_closed_child_endpoint() -> io::Result<()> {
    use janus_core::mcp_bridge::{
        pairing::Host,
        windows::{PipeLiveness, PrivateServer},
    };
    use std::{io::Write as _, time::Instant};
    fn shareable<T: Send + Sync + Clone>() {}
    shareable::<PipeLiveness>();
    test_runtime()?.block_on(async {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(3);
        let mut host = Host::new(now).unwrap();
        let server = PrivateServer::create(host.locator(now).unwrap())?;
        let mut child = Reap(
            Command::new(std::env::current_exe()?)
                .args([
                    "--ignored",
                    "--exact",
                    "sealed_candidate_child",
                    "--nocapture",
                ])
                .env("JANUS_PRIVATE_CANDIDATE_TEST", "drop-pending")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()?,
        );
        let mut control = child.0.stdin.take().unwrap();
        control.write_all(host.direct_invitation(now).unwrap())?;
        let candidate = server.accept_candidate(deadline).await?;
        let pending = candidate.prove(&mut host, deadline).await?;
        let mut channel = pending.confirm_locally(deadline).await?;
        let gate = channel.liveness_guard()?;
        assert_eq!(
            channel.receive_request(deadline).await?,
            Request {
                id: 82,
                body: RequestBody::ChartPause {
                    expected_revision: 0
                },
            }
        );
        gate.check()?;
        control.write_all(&[1])?;
        while gate.check().is_ok() {
            assert!(Instant::now() < deadline, "closed endpoint not observed");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The pipe closure, not process death, invalidated local approval.
        assert!(child.0.try_wait()?.is_none());
        let copy = gate.clone();
        drop(channel);
        assert!(copy.check().is_err());
        control.write_all(&[2])?;
        drop(control);
        loop {
            if let Some(status) = child.0.try_wait()? {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok(())
    })
}
