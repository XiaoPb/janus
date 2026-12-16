#![cfg(windows)]
use janus_core::mcp_bridge::*;
use std::{
    io,
    process::{Command, Stdio},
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
