//! Windows-only test proof for a fixed metadata file, not terminal/payload capture.
//! AppService must atomically consume the trusted exact CaptureId permit once,
//! validate the current grant/root, and acquire the shared manual/assisted writer
//! slot before opening. WriterSlot only excludes concurrent workers; it is not
//! a replay ledger. Opened means the new header was written and flushed, not
//! durable. Closed is sent after handles/ownership are released; normal
//! completion attempts sync, and errors can leave an incomplete local file.
//! Logical cancellation does not interrupt a synchronous OS storage call.
//! The directory helper checks for reparse points and holds components against
//! rename/delete, but shares metadata writes. Pathname-based open is not proof
//! against concurrent same-user reparse mutation. Deploy only with a trusted,
//! non-adversarial app root, or replace this boundary with handle-relative,
//! no-reparse creation and verify final file identity before writing.
//! When reusing the actual Recorder, meter encoded outputs (headers, raw index,
//! escaped logs and every transport sidecar), not transport bytes or queue length.
use super::{CaptureId, Current, LIMITS, Limits, Scope};
use janus_core::TransportType;
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

const HEADER: &[u8; 5] = b"JMC\x01\0";
const RECORD: usize = 13;
const POLL: Duration = Duration::from_millis(20);
const QUEUE: usize = 16;
const STOP: u8 = 1;
const OVERRUN: u8 = 2;

#[derive(Clone, Copy)]
struct AppliedRoot<'a> {
    // Internal value from trusted settings only, never a wire field.
    dir: &'a Path,
    revision: u64,
}

#[derive(Clone, Copy)]
struct Sample {
    elapsed_ms: u64,
    tx: bool,
    byte_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Stopped,
    Limit,
    Overflow,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ack {
    Opened,
    Closed(End),
}

#[derive(Default)]
struct WriterSlot {
    owner: Arc<AtomicU64>,
}

struct Lease {
    owner: Arc<AtomicU64>,
    id: CaptureId,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self
            .owner
            .compare_exchange(self.id.0, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

struct Worker {
    events: Receiver<Ack>,
    queue: SyncSender<Sample>,
    halt: Arc<AtomicU8>,
}

impl Worker {
    fn submit(&self, sample: Sample) {
        if self.halt.load(Ordering::Acquire) == 0
            && matches!(
                self.queue.try_send(sample),
                Err(mpsc::TrySendError::Full(_))
            )
        {
            let _ = self
                .halt
                .compare_exchange(0, OVERRUN, Ordering::AcqRel, Ordering::Acquire);
        }
    }

    fn stop(&self) {
        let _ = self
            .halt
            .compare_exchange(0, STOP, Ordering::AcqRel, Ordering::Acquire);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

impl WriterSlot {
    fn start(
        &self,
        id: CaptureId,
        expected: Scope,
        current: Current,
        root: AppliedRoot<'_>,
        limits: Limits,
        reserved_at: Instant,
    ) -> io::Result<Worker> {
        if id.0 == 0
            || expected.owner.0 == 0
            || current.writer_busy
            || !current.matches(expected)
            || root.revision != expected.root_revision
            || limits.max_bytes < HEADER.len() as u64
            || limits.max_bytes > LIMITS.max_bytes
            || limits.max_duration.is_zero()
            || limits.max_duration > LIMITS.max_duration
            || reserved_at > Instant::now()
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let transport = match expected.binding.transport {
            TransportType::Serial => "uart",
            TransportType::BleNative => "ble",
            TransportType::Tcp => "tcp",
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        };
        let deadline = reserved_at
            .checked_add(limits.max_duration)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let applied = root.dir.to_owned();
        self.owner
            .compare_exchange(0, id.0, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        let lease = Lease {
            owner: self.owner.clone(),
            id,
        };
        let (queue, samples) = mpsc::sync_channel(QUEUE);
        let (ack, events) = mpsc::sync_channel(2);
        let halt = Arc::new(AtomicU8::new(0));
        let shutdown = halt.clone();
        std::thread::Builder::new()
            .name("janus-mcp-capture-fixture".into())
            .spawn(move || {
                let end = std::panic::catch_unwind(|| {
                    let selection = CapturePath {
                        root: &applied,
                        transport,
                        id,
                    };
                    worker(
                        selection,
                        deadline,
                        limits.max_bytes,
                        &shutdown,
                        &samples,
                        &ack,
                    )
                })
                .ok()
                .and_then(Result::ok)
                .unwrap_or(End::Failed);
                // The file and directory handles are already gone before slot release.
                drop(lease);
                let _ = ack.try_send(Ack::Closed(end));
            })?;
        Ok(Worker {
            events,
            queue,
            halt,
        })
    }
}

fn stop_reason(halt: &AtomicU8, deadline: Instant) -> Option<End> {
    match halt.load(Ordering::Acquire) {
        STOP => Some(End::Stopped),
        OVERRUN => Some(End::Overflow),
        _ if Instant::now() >= deadline => Some(End::Limit),
        _ => None,
    }
}

struct CapturePath<'a> {
    root: &'a Path,
    transport: &'static str,
    id: CaptureId,
}

fn worker(
    selection: CapturePath<'_>,
    deadline: Instant,
    max_bytes: u64,
    halt: &AtomicU8,
    samples: &Receiver<Sample>,
    ack: &SyncSender<Ack>,
) -> io::Result<End> {
    if let Some(reason) = stop_reason(halt, deadline) {
        return Ok(reason);
    }
    use crate::protocol_csv::naming::{checked_directory, create_recording_directory};
    let _hold_root = checked_directory(selection.root)?;
    let parent = selection
        .root
        .join("log")
        .join(selection.transport)
        .join("mcp");
    let _hold_parent = create_recording_directory(&parent)?;
    if let Some(reason) = stop_reason(halt, deadline) {
        return Ok(reason);
    }
    let Some(mut file) = reserve(&parent, selection.id, halt, deadline)? else {
        return Ok(stop_reason(halt, deadline).unwrap_or(End::Stopped));
    };
    file.write_all(HEADER)?;
    file.flush()?;
    if let Some(end) = stop_reason(halt, deadline) {
        file.sync_all()?;
        return Ok(end);
    }
    if ack.try_send(Ack::Opened).is_err() {
        file.sync_all()?;
        return Ok(End::Stopped);
    }
    // No content-dependent expansion or sidecar. An I/O error may leave a
    // partial local file but cannot exceed the already checked on-disk budget.
    let limit = (max_bytes - HEADER.len() as u64) / RECORD as u64;
    let mut written = 0;
    let mut last = 0;
    let end = loop {
        if let Some(reason) = stop_reason(halt, deadline) {
            break reason;
        }
        if written == limit {
            break End::Limit;
        }
        let wait = POLL.min(deadline.saturating_duration_since(Instant::now()));
        match samples.recv_timeout(wait) {
            Ok(sample) => {
                if let Some(reason) = stop_reason(halt, deadline) {
                    break reason;
                }
                if sample.elapsed_ms < last {
                    break End::Failed;
                }
                let mut data = [0; RECORD];
                data[..8].copy_from_slice(&sample.elapsed_ms.to_le_bytes());
                data[8] = u8::from(sample.tx);
                data[9..].copy_from_slice(&sample.byte_count.to_le_bytes());
                file.write_all(&data)?;
                written += 1;
                last = sample.elapsed_ms;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break End::Stopped,
        }
    };
    file.sync_all()?;
    Ok(end)
}

fn reserve(
    parent: &Path,
    id: CaptureId,
    halt: &AtomicU8,
    deadline: Instant,
) -> io::Result<Option<File>> {
    for n in 0..64 {
        if stop_reason(halt, deadline).is_some() {
            return Ok(None);
        }
        let name = format!("capture-{:016x}-{n:02}.jmc", id.0);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(1) // FILE_SHARE_READ only during capture
            .open(parent.join(name))
        {
            Ok(file) => return Ok(Some(file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}
#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(std::path::PathBuf);
    impl Temp {
        fn new() -> io::Result<Self> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir();
            for _ in 0..64 {
                let index = NEXT.fetch_add(1, Ordering::Relaxed);
                let target =
                    root.join(format!("janus-mcp-metadata-{}-{index}", std::process::id()));
                match std::fs::create_dir(&target) {
                    Ok(()) => return Ok(Self(target)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            }
            Err(io::ErrorKind::AlreadyExists.into())
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            // Unique directory created (never reused) by this test only.
            if self.0.parent() == Some(std::env::temp_dir().as_path()) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    fn context() -> (Scope, Current) {
        let scope = Scope {
            owner: super::super::OwnerEpoch(1),
            source: crate::SessionKey {
                session_id: 9,
                epoch: 1,
            },
            binding: super::super::StreamBinding {
                device_id: 9,
                generation: 1,
                transport: TransportType::Serial,
                protocol: crate::ProtocolDescriptor {
                    id: "plain-text",
                    version: 1,
                    name: "PlainText",
                    max_frame_bytes: 4096,
                },
            },
            root_revision: 7,
        };
        (
            scope,
            Current {
                scope,
                eligible: true,
                writer_busy: false,
            },
        )
    }

    #[test]
    fn header_and_every_record_count_toward_cap_and_do_not_disclose_identity() -> io::Result<()> {
        let isolated = Temp::new()?;
        let (scope, current) = context();
        let gate = WriterSlot::default();
        let flow = Limits {
            max_bytes: (HEADER.len() + RECORD * 2) as u64,
            max_duration: Duration::from_secs(3),
        };
        let root = AppliedRoot {
            dir: isolated.path(),
            revision: 7,
        };
        let worker = gate.start(CaptureId(87), scope, current, root, flow, Instant::now())?;
        assert_eq!(
            worker.events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Ack::Opened
        );
        assert!(
            gate.start(CaptureId(88), scope, current, root, flow, Instant::now())
                .is_err()
        );
        for n in 0..3 {
            worker.submit(Sample {
                elapsed_ms: n,
                tx: n == 1,
                byte_count: 153,
            });
        }
        assert_eq!(
            worker.events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Ack::Closed(End::Limit)
        );
        let log = isolated.path().join("log/uart/mcp");
        let names = std::fs::read_dir(log)?.collect::<Result<Vec<_>, _>>()?;
        assert_eq!(names.len(), 1);
        let data = std::fs::read(names[0].path())?;
        assert_eq!(data.len(), flow.max_bytes as usize);
        assert_eq!(&data[..HEADER.len()], HEADER);
        assert_eq!(
            &data[HEADER.len() + 9..HEADER.len() + 13],
            &153u32.to_le_bytes()
        );
        assert_eq!(gate.owner.load(Ordering::Acquire), 0);
        Ok(())
    }

    #[test]
    fn stale_root_or_failed_open_does_not_send_opened() -> io::Result<()> {
        let owned = Temp::new()?;
        let (scope, current) = context();
        let gate = WriterSlot::default();
        let stale = AppliedRoot {
            dir: owned.path(),
            revision: 3,
        };
        assert!(
            gate.start(CaptureId(1), scope, current, stale, LIMITS, Instant::now())
                .is_err()
        );
        assert!(!owned.path().join("log").exists());
        let invalid = owned.path().join("not-dir");
        std::fs::write(&invalid, b"keep")?;
        let root = AppliedRoot {
            dir: &invalid,
            revision: 7,
        };
        let worker = gate.start(CaptureId(2), scope, current, root, LIMITS, Instant::now())?;
        assert_eq!(
            worker.events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Ack::Closed(End::Failed)
        );
        assert_eq!(std::fs::read(invalid)?, b"keep");
        assert_eq!(gate.owner.load(Ordering::Acquire), 0);
        Ok(())
    }

    #[test]
    fn exact_deadline_is_refused_before_creating_a_directory() -> io::Result<()> {
        let isolated = Temp::new()?;
        let (scope, current) = context();
        let root = AppliedRoot {
            dir: isolated.path(),
            revision: 7,
        };
        let gate = WriterSlot::default();
        let now = Instant::now();
        let limits = Limits {
            max_bytes: 1024,
            max_duration: Duration::from_millis(10),
        };
        let worker = gate.start(
            CaptureId(9),
            scope,
            current,
            root,
            limits,
            now - limits.max_duration,
        )?;
        assert_eq!(
            worker.events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Ack::Closed(End::Limit)
        );
        assert!(!isolated.path().join("log").exists());
        Ok(())
    }
    #[test]
    fn no_clobber_and_owner_release_only_after_close() -> io::Result<()> {
        let isolated = Temp::new()?;
        let directory = isolated.path().join("log/uart/mcp");
        std::fs::create_dir_all(&directory)?;
        let previous = directory.join("capture-0000000000000001-00.jmc");
        std::fs::write(&previous, b"prior capture")?;
        let gate = WriterSlot::default();
        let (scope, current) = context();
        let root = AppliedRoot {
            dir: isolated.path(),
            revision: 7,
        };
        let worker = gate.start(CaptureId(1), scope, current, root, LIMITS, Instant::now())?;
        assert_eq!(
            worker.events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Ack::Opened
        );
        let other = gate.start(CaptureId(2), scope, current, root, LIMITS, Instant::now());
        assert!(matches!(other, Err(err) if err.kind() == io::ErrorKind::WouldBlock));
        assert!(std::fs::rename(&directory, isolated.path().join("cannot-rename-live")).is_err());
        worker.stop();
        worker.submit(Sample {
            elapsed_ms: 1,
            tx: false,
            byte_count: 4,
        });
        assert_eq!(
            worker.events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Ack::Closed(End::Stopped)
        );
        let new = directory.join("capture-0000000000000001-01.jmc");
        assert_eq!(std::fs::read(&new)?, HEADER);
        assert_eq!(std::fs::read(&previous)?, b"prior capture");
        // Exclusive file ownership ended before Closed was emitted.
        OpenOptions::new().write(true).open(&new)?;
        assert_eq!(gate.owner.load(Ordering::Acquire), 0);
        // Direct fixture calls can repeat an ID: this slot excludes concurrency,
        // not replay. Outer policy must reject the stale permit. Even when the
        // fixture bypasses it, both prior files remain unchanged.
        let repeated = gate.start(CaptureId(1), scope, current, root, LIMITS, Instant::now())?;
        assert_eq!(
            repeated
                .events
                .recv_timeout(Duration::from_secs(2))
                .unwrap(),
            Ack::Opened
        );
        repeated.stop();
        assert_eq!(
            repeated
                .events
                .recv_timeout(Duration::from_secs(2))
                .unwrap(),
            Ack::Closed(End::Stopped)
        );
        assert_eq!(
            std::fs::read(directory.join("capture-0000000000000001-02.jmc"))?,
            HEADER
        );
        assert_eq!(std::fs::read(new)?, HEADER);
        assert_eq!(std::fs::read(previous)?, b"prior capture");
        Ok(())
    }

    #[test]
    fn overflow_signal_is_out_of_band_and_sticky() {
        let (queue, _blocked) = mpsc::sync_channel(1);
        let (_ack, events) = mpsc::sync_channel(2);
        let halt = Arc::new(AtomicU8::new(0));
        let worker = Worker {
            events,
            queue,
            halt: halt.clone(),
        };
        let entry = Sample {
            elapsed_ms: 1,
            tx: false,
            byte_count: 20,
        };
        worker.submit(entry);
        worker.submit(entry);
        worker.stop();
        assert_eq!(
            stop_reason(&halt, Instant::now() + Duration::from_secs(1)),
            Some(End::Overflow)
        );
    }
}
