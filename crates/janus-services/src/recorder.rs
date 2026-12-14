//! Per-segment bounded writer. No filesystem operation runs in pump/start/stop.
use crate::{Direction, SessionKey, recording::RecordingSink};
use janus_protocols::PlainTextProtocol;
use janus_transports::DataPacket;
use std::{
    io,
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordingStatus {
    Starting,
    Active,
    Draining,
    Finished,
    Failed(String),
}

const CAPACITY: usize = 256;
const MAX_PACKET: usize = 64 * 1024;

#[derive(Default)]
struct Progress {
    opened: AtomicBool,
    error: OnceLock<String>,
}

pub(crate) struct Recorder {
    queue: Option<SyncSender<DataPacket>>,
    progress: Arc<Progress>,
    worker: Option<JoinHandle<()>>,
}

impl Recorder {
    pub fn start(path: &Path, key: SessionKey, binary: bool, text: bool) -> io::Result<Self> {
        if !binary && !text {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no recording format selected",
            ));
        }
        let path = path.to_owned();
        let started = Instant::now();
        Self::spawn(CAPACITY, move |rx, progress| {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut sink = RecordingSink::create(&path, key, binary, text)?;
            progress.opened.store(true, Ordering::Release);
            // Separate L1 state: no pre-recording partial line can leak into
            // the segment, and plot rebinding cannot reset our decoder.
            let mut decoder = PlainTextProtocol::default();
            let mut ms = 0;
            for packet in rx {
                ms = ms.max(
                    packet
                        .timestamp
                        .saturating_duration_since(started)
                        .as_millis() as u64,
                );
                let direction = packet.direction;
                sink.chunk(key, ms, direction, &packet.payload)?;
                if text {
                    let mut write =
                        |line: &str| sink.line(key, ms, direction, &line.replace('\r', "\\r"));
                    match direction {
                        Direction::Rx => {
                            for line in decoder.feed(&packet.payload) {
                                write(&line.text)?
                            }
                        }
                        // A send is a complete command even without a newline.
                        Direction::Tx => {
                            for line in String::from_utf8_lossy(&packet.payload).lines() {
                                write(line)?
                            }
                        }
                    }
                }
            }
            if let Some(line) = decoder.flush() {
                sink.line(key, ms, Direction::Rx, &line.text.replace('\r', "\\r"))?
            }
            sink.finish()
        })
    }

    fn spawn(
        capacity: usize,
        run: impl FnOnce(mpsc::Receiver<DataPacket>, &Progress) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let (queue, rx) = mpsc::sync_channel(capacity);
        let progress = Arc::new(Progress::default());
        let target = progress.clone();
        let worker = thread::Builder::new()
            .name("janus-record".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(rx, &target)));
                if let Err(e) =
                    result.unwrap_or_else(|_| Err(io::Error::other("recording worker panicked")))
                {
                    let _ = target.error.set(e.to_string());
                }
            })?;
        Ok(Self {
            queue: Some(queue),
            worker: Some(worker),
            progress,
        })
    }

    pub fn done(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn status(&self) -> RecordingStatus {
        let done = self.done();
        if let Some(e) = self.progress.error.get() {
            return RecordingStatus::Failed(e.clone());
        }
        if done {
            if self.queue.is_some() {
                return RecordingStatus::Failed("recording worker exited unexpectedly".into());
            }
            return RecordingStatus::Finished;
        }
        if self.queue.is_none() {
            RecordingStatus::Draining
        } else if self.progress.opened.load(Ordering::Acquire) {
            RecordingStatus::Active
        } else {
            RecordingStatus::Starting
        }
    }
    pub fn stop(&mut self) {
        self.queue.take();
    }
    pub fn interrupt(&mut self, reason: String) {
        if self.queue.take().is_some() {
            let _ = self.progress.error.set(reason);
        }
    }
    pub fn offer(&mut self, packet: &DataPacket) {
        let Some(queue) = &self.queue else { return };
        if packet.payload.is_empty() {
            return;
        }
        if packet.payload.len() > MAX_PACKET {
            self.interrupt("recording packet exceeds 64 KiB".into());
            return;
        }
        if let Err(e) = queue.try_send(packet.clone()) {
            let reason = match e {
                TrySendError::Full(_) => "recording queue full; capture interrupted",
                TrySendError::Disconnected(_) => "recording worker disconnected",
            };
            self.interrupt(reason.into());
        }
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saturating_the_queue_closes_only_the_producer_and_drains_accepted_packets() {
        let (release, gate) = mpsc::channel();
        let (report, accepted) = mpsc::channel();
        let mut recorder = Recorder::spawn(1, move |rx, _| {
            gate.recv_timeout(std::time::Duration::from_secs(3))
                .unwrap();
            report
                .send(rx.into_iter().map(|p| p.payload).collect::<Vec<_>>())
                .unwrap();
            Ok(())
        })
        .unwrap();
        for n in 1..=3 {
            recorder.offer(&DataPacket {
                timestamp: Instant::now(),
                direction: Direction::Rx,
                payload: vec![n],
            });
        }
        assert!(
            matches!(recorder.status(),RecordingStatus::Failed(message) if message.contains("queue full"))
        );
        release.send(()).unwrap();
        drop(recorder);
        assert_eq!(accepted.recv().unwrap(), vec![vec![1]]);
    }
}
