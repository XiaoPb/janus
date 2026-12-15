//! Worker owns no transport. One outstanding request; writes complete on the matching TX.
use super::*;
use flume::{Receiver, Sender};
enum Request {
    Send(Vec<u8>, Sender<u64>),
    Read(usize, Instant, Sender<Vec<u8>>),
    Finish(Result<(), String>),
}
pub struct ExternalHost {
    deadline: Arc<std::sync::OnceLock<Instant>>,
    requests: Sender<Request>,
    cancel: Arc<AtomicBool>,
}
pub(super) struct Bridge {
    deadline: Arc<std::sync::OnceLock<Instant>>,
    requests: Receiver<Request>,
    pub(super) cancel: Arc<AtomicBool>,
    read: Option<(usize, Instant, Sender<Vec<u8>>)>,
    write: Option<Sender<u64>>,
    bytes: VecDeque<u8>,
}
pub(super) enum Next {
    Send(Vec<u8>),
    Idle,
    Done,
}
impl ExternalHost {
    /// The worker sets this once before invoking any script callbacks.
    pub fn set_deadline(&self, deadline: Instant) {
        let _ = self.deadline.set(deadline);
    }
    pub fn cancellation(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
    fn wait<T>(&self, rx: Receiver<T>) -> Result<T, String> {
        while !self.cancel.load(Ordering::Acquire) {
            let mut timeout = Duration::from_millis(20);
            if let Some(deadline) = self.deadline.get() {
                timeout = timeout.min(deadline.saturating_duration_since(Instant::now()));
                if timeout.is_zero() {
                    self.cancel.store(true, Ordering::Release);
                    return Err("script timeout".into());
                }
            }
            match rx.recv_timeout(timeout) {
                Ok(v) => return Ok(v),
                Err(flume::RecvTimeoutError::Disconnected) => break,
                Err(_) => {}
            }
        }
        Err("cancelled".into())
    }
    pub fn send(&mut self, bytes: &[u8]) -> Result<u64, String> {
        if bytes.is_empty() || bytes.len() > WINDOW {
            return Err("invalid write".into());
        }
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::Send(bytes.to_vec(), tx))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)
    }
    pub fn read(&mut self, max: usize, timeout_ms: u64) -> Result<Vec<u8>, String> {
        if max == 0 || max > WINDOW || timeout_ms > 600_000 {
            return Err("invalid read".into());
        }
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::Read(
                max,
                Instant::now() + Duration::from_millis(timeout_ms),
                tx,
            ))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)
    }
    pub fn finish(&mut self, result: Result<(), String>) {
        let _ = self.requests.try_send(Request::Finish(result));
    }
}
impl Bridge {
    pub(super) fn new() -> (Self, ExternalHost) {
        let (tx, rx) = flume::bounded(1);
        let deadline = Arc::new(std::sync::OnceLock::new());
        let cancel = Arc::new(AtomicBool::new(false));
        (
            Self {
                deadline: deadline.clone(),
                requests: rx,
                cancel: cancel.clone(),
                read: None,
                write: None,
                bytes: Default::default(),
            },
            ExternalHost {
                deadline,
                requests: tx,
                cancel,
            },
        )
    }
    pub(super) fn receive(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.bytes.len() + bytes.len() > WINDOW {
            return Err("script RX overflow".into());
        }
        self.bytes.extend(bytes);
        Ok(())
    }
    pub(super) fn written(&mut self, id: u64) {
        if let Some(tx) = self.write.take() {
            let _ = tx.try_send(id);
        }
    }
    pub(super) fn check(&self) -> Result<(), String> {
        if self
            .deadline
            .get()
            .is_some_and(|until| Instant::now() >= *until)
        {
            self.cancel.store(true, Ordering::Release);
            return Err("script timeout".into());
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        Ok(())
    }
    pub(super) fn poll(&mut self) -> Result<Next, String> {
        self.check()?;
        if self.read.is_none() {
            match self.requests.try_recv() {
                Ok(Request::Send(bytes, tx)) => {
                    self.write = Some(tx);
                    return Ok(Next::Send(bytes));
                }
                Ok(Request::Read(max, until, tx)) => self.read = Some((max, until, tx)),
                Ok(Request::Finish(r)) => {
                    r?;
                    return Ok(Next::Done);
                }
                Err(flume::TryRecvError::Disconnected) => return Err("worker closed".into()),
                Err(_) => {}
            }
        }
        if self
            .read
            .as_ref()
            .is_some_and(|(_, until, _)| !self.bytes.is_empty() || Instant::now() >= *until)
        {
            let (max, _, tx) = self.read.take().unwrap();
            let _ = tx.try_send(self.bytes.drain(..max.min(self.bytes.len())).collect());
        }
        Ok(Next::Idle)
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_script_cannot_leave_a_pending_send_after_a_stall() {
        let (mut bridge, mut host) = Bridge::new();
        host.set_deadline(Instant::now() + Duration::from_millis(15));
        assert!(host.send(b"late").is_err());
        assert!(host.cancellation().load(Ordering::Acquire));
        assert!(bridge.poll().is_err());
        assert!(bridge.write.is_none());
    }
}
