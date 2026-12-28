//! Owned anonymous-pipe worker process. This module never discovers or loads a vendor
//! executable; only a trusted internal caller may construct the complete command.
//! The worker must not create descendants inheriting these pipe handles. Termination
//! and joining is scoped to this exact child, not a process name or system service.
use super::rtt_vendor_contract::{CloseReceipt, Frame, Opcode, Sequence};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Debug)]
enum Out {
    Hello([u8; 16]),
    Request(Frame),
}
#[derive(Debug)]
enum In {
    Hello([u8; 16]),
    Reply(Frame),
}

#[derive(Debug, Clone, Copy)]
pub struct ProcessExit {
    pub status: ExitStatus,
    pub forced: bool,
    /// Whether both pipes ended normally with no unread frames. This is not a
    /// hardware-release acknowledgement; only close() can confirm that.
    pub clean_pipe: bool,
}

/// A matched close receipt and the independently reaped child/IPC evidence.
pub struct CloseEvidence {
    pub receipt: io::Result<CloseReceipt>,
    pub exit: io::Result<ProcessExit>,
}
impl CloseEvidence {
    pub fn clean_exit(&self) -> bool {
        self.exit
            .as_ref()
            .is_ok_and(|e| e.status.success() && !e.forced && e.clean_pipe)
    }
    pub fn release_confirmed(&self) -> bool {
        self.clean_exit() && self.receipt.as_ref().is_ok_and(|r| r.released)
    }
    pub fn cleanup_confirmed(&self) -> bool {
        self.release_confirmed() && self.receipt.as_ref().is_ok_and(|r| r.stopped)
    }
}

pub struct WorkerProcess {
    child: Child,
    tx: Option<SyncSender<Out>>,
    rx: Receiver<In>,
    writer: Option<JoinHandle<io::Result<()>>>,
    reader: Option<JoinHandle<io::Result<()>>>,
    seq: Sequence,
    active: bool,
    exit: Option<ProcessExit>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    shutdown: std::os::unix::net::UnixStream,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid RTT worker response")
}
fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "RTT worker unavailable")
}
fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "RTT worker response timeout")
}
impl WorkerProcess {
    /// Start and perform the version handshake. The expected hello is a wire
    /// protocol discriminator, not authentication; trust is established by the
    /// caller's executable identity/launch policy before passing the Command.
    pub fn spawn(
        mut trusted_command: Command,
        hello: [u8; 16],
        startup_timeout: Duration,
    ) -> io::Result<Self> {
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let (child, mut input, output) = {
            let mut child = trusted_command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let input = child.stdin.take().expect("piped stdin");
            let output = child.stdout.take().expect("piped stdout");
            (child, input, output)
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let (child, mut input, output, shutdown) = {
            use std::os::{fd::OwnedFd, unix::net::UnixStream};
            // Both peer credentials refer to this parent at socketpair creation.
            // Rust creates close-on-exec descriptors; only child stdin/out are passed.
            let (parent, peer) = UnixStream::pair()?;
            let input = parent.try_clone()?;
            let shutdown = parent.try_clone()?;
            let read = Stdio::from(OwnedFd::from(peer.try_clone()?));
            let write = Stdio::from(OwnedFd::from(peer));
            let child = trusted_command
                .stdin(read)
                .stdout(write)
                .stderr(Stdio::null())
                .spawn()?;
            (child, input, parent, shutdown)
        };
        // Command retains configured socket descriptors; release them before any
        // handshake or error-cleanup join to ensure child exit produces EOF.
        drop(trusted_command);
        let (tx, outgoing) = mpsc::sync_channel::<Out>(1);
        let (incoming, rx) = mpsc::sync_channel::<In>(1);
        // Establish ownership before any fallible thread creation; Drop handles
        // partial initialization, handshake mismatch and startup timeout.
        let mut process = Self {
            child,
            tx: Some(tx),
            rx,
            writer: None,
            reader: None,
            seq: Sequence::default(),
            active: false,
            exit: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            shutdown,
        };
        process.writer = Some(
            thread::Builder::new()
                .name("rtt-worker-write".into())
                .spawn(move || {
                    while let Ok(msg) = outgoing.recv() {
                        match msg {
                            Out::Hello(hello) => input.write_all(&hello)?,
                            Out::Request(frame) => frame.put(&mut input)?,
                        }
                        input.flush()?;
                    }
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    let _ = input.shutdown(std::net::Shutdown::Write);
                    Ok(())
                })?,
        );
        process.reader = Some(
            thread::Builder::new()
                .name("rtt-worker-read".into())
                .spawn(move || {
                    let mut output = BufReader::new(output);
                    let mut received = [0; 16];
                    output.read_exact(&mut received)?;
                    incoming
                        .try_send(In::Hello(received))
                        .map_err(|_| invalid())?;
                    // EOF exactly at a frame boundary is distinct from a short/malformed frame.
                    // Never wait on a full channel: an unsolicited reply invalidates this epoch.
                    while !output.fill_buf()?.is_empty() {
                        let frame = Frame::get(&mut output)?;
                        incoming.try_send(In::Reply(frame)).map_err(|_| invalid())?;
                    }
                    Ok(())
                })?,
        );
        process.send(Out::Hello(hello))?;
        match process.receive(startup_timeout)? {
            In::Hello(received) if received == hello => {
                process.active = true;
                Ok(process)
            }
            _ => Err(invalid()),
        }
    }

    fn send(&self, message: Out) -> io::Result<()> {
        self.tx
            .as_ref()
            .ok_or_else(closed)?
            .try_send(message)
            .map_err(|_| closed())
    }

    fn receive(&self, timeout: Duration) -> io::Result<In> {
        self.rx.recv_timeout(timeout).map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => timed_out(),
            mpsc::RecvTimeoutError::Disconnected => closed(),
        })
    }

    fn retire(&mut self) {
        self.active = false;
        self.seq.abandon();
        self.tx.take();
    }

    /// Single synchronous in-flight operation. A local invalid request is never
    /// sent. All wire errors retire the epoch; in particular a timed-out write
    /// can have had an unknown side effect and must never be automatically retried.
    pub fn call(
        &mut self,
        opcode: Opcode,
        payload: Vec<u8>,
        timeout: Duration,
    ) -> io::Result<Frame> {
        if !self.active {
            return Err(closed());
        }
        // A frame waiting before a request is necessarily unsolicited.
        match self.rx.try_recv() {
            Ok(_) => {
                self.retire();
                return Err(invalid());
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.retire();
                return Err(closed());
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
        let request = self.seq.request(opcode, payload)?;
        let result = (|| {
            self.send(Out::Request(request))?;
            let In::Reply(reply) = self.receive(timeout)? else {
                return Err(invalid());
            };
            self.seq.reply(&reply)?;
            Ok(reply)
        })();
        if result.is_err() || opcode == Opcode::Close {
            self.retire();
        }
        result
    }

    /// Preserve both independent observations even when one fails. A worker
    /// report alone cannot release the claim without a clean reaped child.
    pub fn close_with_evidence(
        &mut self,
        io_timeout: Duration,
        exit_grace: Duration,
    ) -> CloseEvidence {
        let receipt = self
            .call(Opcode::Close, Vec::new(), io_timeout)
            .and_then(|frame| CloseReceipt::decode(&frame.payload).ok_or_else(invalid));
        let exit = self.finish(exit_grace);
        CloseEvidence { receipt, exit }
    }

    /// All-or-nothing cleanup result for test/standalone callers which need both stages.
    #[allow(dead_code)]
    pub fn close(&mut self, io_timeout: Duration, exit_grace: Duration) -> io::Result<()> {
        let evidence = self.close_with_evidence(io_timeout, exit_grace);
        if evidence.cleanup_confirmed() {
            return Ok(());
        }
        evidence.exit?;
        evidence.receipt?;
        Err(io::Error::other("RTT worker close unconfirmed"))
    }

    /// Drop stdin, wait at most grace for the worker to exit voluntarily, then
    /// terminate and reap only the owned child handle, and join both pipe threads.
    /// Success here describes process cleanup, not hardware cleanup.
    pub fn finish(&mut self, grace: Duration) -> io::Result<ProcessExit> {
        if let Some(exit) = self.exit {
            return Ok(exit);
        }
        self.retire();
        let started = Instant::now();
        let mut forced = false;
        let status = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() < grace => {
                    thread::sleep(
                        Duration::from_millis(5).min(grace.saturating_sub(started.elapsed())),
                    );
                }
                _ => {
                    forced = true;
                    // It may have exited between try_wait and kill. Reap even
                    // when kill failed due to that race; do not act on any PID.
                    if let Err(error) = self.child.kill() {
                        if let Some(status) = self.child.try_wait()? {
                            break status;
                        }
                        return Err(error);
                    }
                    break self.child.wait()?;
                }
            }
        };
        // A vendor library must not retain IPC via another process. If a fork
        // nevertheless holds a descriptor, child reaping alone cannot yield EOF.
        // Bound the join and actively break the local socket, marking closure
        // unconfirmed (never turn a forced transport shutdown into clean Close).
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let socket_broken = {
            let until =
                Instant::now() + grace.clamp(Duration::from_millis(100), Duration::from_secs(2));
            let unfinished = || {
                self.writer.as_ref().is_some_and(|h| !h.is_finished())
                    || self.reader.as_ref().is_some_and(|h| !h.is_finished())
            };
            while !forced && unfinished() && Instant::now() < until {
                thread::sleep(Duration::from_millis(5));
            }
            if forced || unfinished() {
                let _ = self.shutdown.shutdown(std::net::Shutdown::Both);
                true
            } else {
                false
            }
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let socket_broken = false;
        let writer_clean = self
            .writer
            .take()
            .is_none_or(|writer| matches!(writer.join(), Ok(Ok(()))));
        let reader_clean = self
            .reader
            .take()
            .is_none_or(|reader| matches!(reader.join(), Ok(Ok(()))));
        let no_unread_frames = matches!(self.rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        let exit = ProcessExit {
            status,
            forced,
            clean_pipe: !socket_broken && writer_clean && reader_clean && no_unread_frames,
        };
        self.exit = Some(exit);
        Ok(exit)
    }
}
impl Drop for WorkerProcess {
    fn drop(&mut self) {
        let _ = self.finish(Duration::ZERO);
    }
}
