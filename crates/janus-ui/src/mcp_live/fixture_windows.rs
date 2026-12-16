//! Separate-process test over anonymous redirected handles only.
//! This is deliberately not MCP stdio, Windows IPC discovery, or a production listener.
use super::*;
use janus_core::mcp_bridge as wire;
use std::{
    ffi::OsStr,
    io::{self, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Instant,
};

const CHILD_TEST: &str = "mcp_live::fixture_windows::private_child_entry";
const CHILD_MODE: &str = "JANUS_MCP_PRIVATE_FIXTURE";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

fn action(request: wire::Request) -> Call {
    match request.body {
        wire::RequestBody::ChartSummary => Call::Summary,
        wire::RequestBody::ChartStatistics => Call::Statistics,
        wire::RequestBody::ChartPause { expected_revision } => Call::Pause { expected_revision },
        wire::RequestBody::FactoryOfflineOpen
        | wire::RequestBody::FactoryOfflineRun
        | wire::RequestBody::FactoryOfflineReport
        | wire::RequestBody::FactoryOfflineCancel
        | wire::RequestBody::UartCaptureStart
        | wire::RequestBody::UartCaptureStatus
        | wire::RequestBody::UartCaptureStop
        | wire::RequestBody::GhRpcRequestLinkStatus
        | wire::RequestBody::UartRequestClose
        | wire::RequestBody::UartRequestOpen
        | wire::RequestBody::UartOpenStatus
        | wire::RequestBody::UartRehearsalStart
        | wire::RequestBody::UartRehearsalStatus
        | wire::RequestBody::UartRehearsalStop => {
            panic!("non-chart request on chart-only fixture")
        }
    }
}

fn wire_state(summary: Summary) -> wire::ChartState {
    let transport = match summary.transport {
        ViewTransport::Uart => wire::ChartTransport::Uart,
        ViewTransport::Ble => wire::ChartTransport::Ble,
        ViewTransport::Tcp => wire::ChartTransport::Tcp,
    };
    wire::ChartState {
        transport,
        paused: summary.paused,
        revision: summary.revision,
    }
}

fn wire_reply(reply: Result<Reply, Rejected>) -> wire::ReplyBody {
    use wire::{Refusal, ReplyBody};
    match reply {
        Ok(Reply::Summary(state)) => ReplyBody::ChartSummary(wire_state(state)),
        Ok(Reply::Statistics(stats)) => ReplyBody::ChartStatistics(stats),
        Ok(Reply::Paused(state)) => ReplyBody::ChartPaused(wire_state(state)),
        Ok(Reply::AwaitingApproval(_)) => panic!("pending approval must remain inside Janus"),
        Err(Rejected::Unauthorized) => ReplyBody::Refused(Refusal::Unauthorized),
        Err(Rejected::StaleTarget | Rejected::StaleRevision) => ReplyBody::Refused(Refusal::Stale),
        Err(Rejected::InvalidTicket | Rejected::Exhausted) => {
            ReplyBody::Refused(Refusal::Cancelled)
        }
        Err(Rejected::Pending) => ReplyBody::Refused(Refusal::Busy),
    }
}

/// The test runner's stdout belongs to Rust's harness and is discarded; only
/// our explicitly redirected stdin (responses) and stderr (requests) are used.
#[test]
fn private_child_entry() {
    let Some(mode) = std::env::var_os(CHILD_MODE) else {
        return;
    };
    if std::env::args()
        .skip(1)
        .ne(["--exact", CHILD_TEST, "--nocapture"])
    {
        return;
    }
    use wire::{Refusal, ReplyBody, Request, RequestBody};
    let mut input = BufReader::new(io::stdin().lock());
    let mut out = io::stderr().lock();
    let mut exchange = |id, body, expected| {
        wire::write_request(&mut out, Request { id, body }).unwrap();
        assert_eq!(
            wire::read_reply(&mut input).unwrap(),
            Some(wire::Reply { id, body: expected }),
        );
    };

    let baseline = wire::ChartState {
        transport: wire::ChartTransport::Tcp,
        paused: false,
        revision: 0,
    };
    let paused = wire::ChartState {
        paused: true,
        revision: 1,
        ..baseline
    };
    match mode.to_str().unwrap() {
        "approve" => {
            exchange(
                1,
                RequestBody::ChartSummary,
                ReplyBody::ChartSummary(baseline),
            );
            exchange(
                2,
                RequestBody::ChartPause {
                    expected_revision: 0,
                },
                ReplyBody::ChartPaused(paused),
            );
            exchange(
                3,
                RequestBody::ChartSummary,
                ReplyBody::ChartSummary(paused),
            );
            exchange(
                4,
                RequestBody::ChartPause {
                    expected_revision: 0,
                },
                ReplyBody::Refused(Refusal::Stale),
            );
            exchange(
                5,
                RequestBody::ChartSummary,
                ReplyBody::Refused(Refusal::Unauthorized),
            );
        }
        "foreign" => exchange(
            1,
            RequestBody::ChartSummary,
            ReplyBody::Refused(Refusal::Unauthorized),
        ),
        "silent" => assert!(wire::read_reply(&mut input).unwrap().is_none()),
        "bad-command" => {
            // A valid frame envelope with an unsupported action kind.
            out.write_all(b"JM\x01\x40\x00\x01\x00\x00\x00").unwrap();
            out.flush().unwrap();
            assert!(wire::read_reply(&mut input).unwrap().is_none());
        }
        "oversized" => {
            // Malformed length: do not wait for that many body bytes.
            out.write_all(b"JM\x01\x02\xff\x01\x00\x00\x00").unwrap();
            out.flush().unwrap();
            assert!(wire::read_reply(&mut input).unwrap().is_none());
        }
        _ => panic!("unrecognized child fixture mode"),
    }
}

struct FixtureChild {
    child: Child,
    input: Option<ChildStdin>,
    requests: Receiver<io::Result<Option<wire::Request>>>,
}

impl FixtureChild {
    fn start(mode: &str) -> Self {
        let executable = std::env::current_exe().unwrap();
        let mut command = Command::new(&executable);
        command
            .current_dir(executable.parent().unwrap())
            .args(["--exact", CHILD_TEST, "--nocapture"])
            .env_clear()
            .env(CHILD_MODE, mode)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // Keep only the Windows root needed to load system DLLs, not user
        // settings, broker keys, terminals, paths or arbitrary configuration.
        if let Some(root) = std::env::var_os(OsStr::new("SystemRoot")) {
            command.env("SystemRoot", root);
        }
        let mut child = command.spawn().unwrap();
        let input = child.stdin.take();
        let read = child.stderr.take().unwrap();
        let (tx, requests) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut reader = BufReader::new(read);
            loop {
                let next = wire::read_request(&mut reader);
                let done = !matches!(next, Ok(Some(_)));
                if tx.send(next).is_err() || done {
                    return;
                }
            }
        });
        Self {
            child,
            input,
            requests,
        }
    }

    fn request(&self) -> io::Result<wire::Request> {
        self.request_by(IO_TIMEOUT)
    }

    fn request_by(&self, timeout: Duration) -> io::Result<wire::Request> {
        self.requests
            .recv_timeout(timeout)
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??
            .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }

    fn reply(&mut self, request: wire::Request, result: Result<Reply, Rejected>) {
        wire::write_reply(
            self.input.as_mut().unwrap(),
            wire::Reply {
                id: request.id,
                body: wire_reply(result),
            },
        )
        .unwrap();
    }

    fn finish(mut self) {
        self.input.take();
        let deadline = Instant::now() + IO_TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(
                    status.success(),
                    "isolated child rejected the exchange: {status}"
                );
                return;
            }
            assert!(Instant::now() < deadline, "isolated child did not stop");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for FixtureChild {
    fn drop(&mut self) {
        self.input.take();
        // On assertion/timeout retire only this test's own child, never another
        // Janus process. Successful exits have already been reaped.
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
fn private_process_requires_local_pause_approval_and_rejects_stale_or_revoked_request() {
    let mut child = FixtureChild::start("approve");
    let target = super::tests::target(4, 8, 15);
    let mut view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
    let mut permit = Reducer::default();
    let now = Instant::now();
    let host = permit.issue(target, now.elapsed(), &view).unwrap();
    let first = child.request().unwrap();
    assert_eq!(action(first), Call::Summary);
    child.reply(
        first,
        permit.call(host, action(first), now.elapsed(), &view),
    );

    let request = child.request().unwrap();
    let pending = permit
        .call(host, action(request), now.elapsed(), &view)
        .unwrap();
    let Reply::AwaitingApproval(ticket) = pending else {
        panic!("pause must wait for the operator");
    };
    assert!(
        !view.observe(target).unwrap().paused,
        "the child request cannot mutate the view"
    );

    // This second, physically distinct child is not the locally paired host.
    // Even while the authorized child's request is pending, it gets no state.
    let mut foreign = FixtureChild::start("foreign");
    let unrelated = foreign.request().unwrap();
    assert_eq!(action(unrelated), Call::Summary);
    foreign.reply(
        unrelated,
        permit.call(HostEpoch(u64::MAX), action(unrelated), now.elapsed(), &view),
    );
    foreign.finish();

    child.reply(request, permit.approve(ticket, now.elapsed(), &mut view));
    assert!(view.observe(target).unwrap().paused);

    for expected in [
        Call::Summary,
        Call::Pause {
            expected_revision: 0,
        },
    ] {
        let request = child.request().unwrap();
        assert_eq!(action(request), expected);
        child.reply(
            request,
            permit.call(host, action(request), now.elapsed(), &view),
        );
    }
    let request = child.request().unwrap();
    permit.transport_lost(host);
    child.reply(
        request,
        permit.call(host, action(request), now.elapsed(), &view),
    );
    child.finish();
    assert_eq!(view.observe(target).unwrap().revision, 1);
}

#[test]
fn private_process_malformed_input_closes_the_channel_without_authorization() {
    for mode in ["bad-command", "oversized"] {
        let fixture = FixtureChild::start(mode);
        assert_eq!(
            fixture.request().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        // No call submitted to a reducer and no response to corrupt input.
        fixture.finish();
    }
}

#[test]
fn private_process_silent_peer_reaches_the_deadline_without_a_call() {
    let child = FixtureChild::start("silent");
    let error = child.request_by(Duration::from_millis(30)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    child.finish();
}
