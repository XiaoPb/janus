//! Offline, read-only replay of a closed, immutable RecordingSink segment.
//! Run on a worker. Index validation is incremental; v1 has no checksum,
//! completion marker or way to recover unindexed trailing data. A structurally
//! readable prefix is not a checksum-verified or necessarily complete capture.
use crate::{Direction, SessionKey};
use std::{
    fs::{self, File, Metadata},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

/// Replay policy, not a change to the recorder's v1 wire format.
pub const MAX_FRAME_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug)]
pub struct RawFrame {
    pub elapsed_ms: u64,
    pub direction: Direction,
    pub offset: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, Default)]
struct Cursor {
    row: u64,
    index_pos: u64,
    offset: u64,
    last_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LegacyStatus {
    /// Even a clean index EOF cannot prove integrity or completion in v1.
    LegacyUnverified,
    /// Only the preceding structurally valid frames are usable.
    RecoveredPrefix { reason: String },
    /// A source changed after opening. Reopen explicitly rather than skipping.
    SourceChanged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacySummary {
    pub status: LegacyStatus,
    /// Zero-based ordinal of first invalid frame (or count at clean EOF).
    pub frames: u64,
    pub bytes: u64,
    pub duration_ms: u64,
}

#[derive(Debug, PartialEq, Eq)]
struct SourceStamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(windows)]
    created: u64,
}
impl SourceStamp {
    fn from_metadata(meta: &Metadata) -> io::Result<Self> {
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err(invalid_path());
        }
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;
        #[cfg(windows)]
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid_path());
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            len: meta.len(),
            modified: meta.modified()?,
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
            #[cfg(windows)]
            created: meta.creation_time(),
        })
    }
}
fn invalid_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "select a regular, local legacy capture file or directory",
    )
}
// Reject final-component links, ADS and non-regular files, and verify the opened
// handle against the pathname snapshot. Windows holds directory handles and
// denies delete sharing; Unix uses the no-follow/non-blocking open flags on
// the two supported Unix desktop targets to avoid a substituted link or FIFO.
fn open_source(path: &Path) -> io::Result<(File, SourceStamp)> {
    let name = path.file_name().ok_or_else(invalid_path)?.to_string_lossy();
    if name.contains(':') || name.ends_with([' ', '.']) {
        return Err(invalid_path());
    }
    let initial = SourceStamp::from_metadata(&fs::symlink_metadata(path)?)?;
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(3).custom_flags(0x0020_0000); // OPEN_REPARSE_POINT
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0x20000 | 0x800); // O_NOFOLLOW | O_NONBLOCK
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0x100 | 0x4); // O_NOFOLLOW | O_NONBLOCK
    }
    let file = options.open(path)?;
    if SourceStamp::from_metadata(&file.metadata()?)? != initial
        || SourceStamp::from_metadata(&fs::symlink_metadata(path)?)? != initial
    {
        return Err(source_changed());
    }
    Ok((file, initial))
}
fn source_changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "legacy capture source changed; reopen explicitly",
    )
}

pub struct RawReplay {
    index: BufReader<File>,
    data: File,
    data_len: u64,
    index_path: PathBuf,
    data_path: PathBuf,
    index_stamp: SourceStamp,
    data_stamp: SourceStamp,
    _directory_guards: Vec<File>,
    status: LegacyStatus,
    session: SessionKey,
    start: Cursor,
    cursor: Cursor,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid Janus v1 capture index or frame range",
    )
}
fn decimal(s: &str) -> io::Result<u64> {
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    s.parse().map_err(|_| invalid())
}

// Even three u64::MAX fields, direction and separators fit within 80 bytes.
fn line(index: &mut BufReader<File>) -> io::Result<Option<String>> {
    let mut s = String::new();
    if index.take(80).read_line(&mut s)? == 0 {
        return Ok(None);
    }
    if s.pop() != Some('\n') {
        return Err(invalid());
    }
    Ok(Some(s))
}

impl RawReplay {
    pub fn open(segment: &Path) -> io::Result<Self> {
        let parent = segment.parent().ok_or_else(invalid_path)?;
        // Validate before performing any lookup of the selected final component.
        let mut guards = crate::protocol_csv::naming::checked_directory(parent)?;
        let selected = fs::symlink_metadata(segment)?;
        let (idx, data) = if selected.is_dir() {
            guards.extend(crate::protocol_csv::naming::checked_directory(segment)?);
            (segment.join("capture.idx"), segment.join("capture.bin"))
        } else {
            let ext = segment.extension().ok_or_else(invalid_path)?;
            if ext.eq_ignore_ascii_case("dat") {
                (segment.with_extension("idx"), segment.to_owned())
            } else if ext.eq_ignore_ascii_case("idx") {
                let flat = segment.with_extension("dat");
                let data = match fs::symlink_metadata(&flat) {
                    Err(error)
                        if error.kind() == io::ErrorKind::NotFound
                            && segment
                                .file_name()
                                .is_some_and(|name| name == "capture.idx") =>
                    {
                        parent.join("capture.bin")
                    }
                    Err(error) => return Err(error),
                    Ok(_) => flat,
                };
                (segment.to_owned(), data)
            } else {
                return Err(invalid_path());
            }
        };
        let (index_file, index_stamp) = open_source(&idx)?;
        let mut index = BufReader::new(index_file);
        let (data_file, data_stamp) = open_source(&data)?;
        let data_len = data_stamp.len;
        let header = line(&mut index)?.ok_or_else(invalid)?;
        let mut fields = header.split('\t');
        let (Some("JANUS-IDX"), Some("1"), Some(id), Some(epoch), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(invalid());
        };
        let session = SessionKey {
            session_id: decimal(id)?,
            epoch: decimal(epoch)?,
        };
        let start = Cursor {
            index_pos: index.stream_position()?,
            ..Cursor::default()
        };
        let mut replay = Self {
            index,
            data: data_file,
            data_len,
            index_path: idx,
            data_path: data,
            index_stamp,
            data_stamp,
            _directory_guards: guards,
            status: LegacyStatus::LegacyUnverified,
            session,
            start,
            cursor: start,
        };
        replay.verify_source()?;
        Ok(replay)
    }

    pub fn session(&self) -> SessionKey {
        self.session
    }
    /// Zero-based ordinal of the next chunk. EOF is one past the last chunk.
    pub fn position(&self) -> u64 {
        self.cursor.row
    }

    pub fn status(&self) -> &LegacyStatus {
        &self.status
    }

    fn verify_source(&mut self) -> io::Result<()> {
        let same = (|| -> io::Result<bool> {
            // Recheck directory ancestry on Unix before looking up a pathname.
            // Windows holds the original directory guards throughout playback.
            #[cfg(not(windows))]
            crate::protocol_csv::naming::checked_directory(
                self.index_path.parent().ok_or_else(invalid_path)?,
            )?;
            Ok(
                SourceStamp::from_metadata(&self.index.get_ref().metadata()?)? == self.index_stamp
                    && SourceStamp::from_metadata(&self.data.metadata()?)? == self.data_stamp
                    && SourceStamp::from_metadata(&fs::symlink_metadata(&self.index_path)?)?
                        == self.index_stamp
                    && SourceStamp::from_metadata(&fs::symlink_metadata(&self.data_path)?)?
                        == self.data_stamp,
            )
        })();
        if !matches!(same, Ok(true)) || self.status == LegacyStatus::SourceChanged {
            self.status = LegacyStatus::SourceChanged;
            return Err(source_changed());
        }
        Ok(())
    }

    fn remember_failure(&mut self, error: &io::Error) {
        if self.status != LegacyStatus::SourceChanged
            && matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            )
        {
            self.status = LegacyStatus::RecoveredPrefix {
                reason: error.to_string(),
            };
        }
    }

    /// Validate the available prefix on a worker, with bounded memory and no
    /// payload reads. The active cursor is unchanged even on cancellation.
    pub fn validate_prefix(&mut self, cancel: &AtomicBool) -> io::Result<LegacySummary> {
        self.verify_source()?;
        let mut c = self.start;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "legacy validation cancelled",
                ));
            }
            if c.row % 4096 == 0 {
                self.verify_source()?;
            }
            let status = match self.step(c) {
                Ok(Some((next, _))) => {
                    c = next;
                    continue;
                }
                Ok(None) => LegacyStatus::LegacyUnverified,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                    ) =>
                {
                    LegacyStatus::RecoveredPrefix {
                        reason: error.to_string(),
                    }
                }
                Err(error) => {
                    self.verify_source()?;
                    return Err(error);
                }
            };
            self.verify_source()?;
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "legacy validation cancelled",
                ));
            }
            self.status = status.clone();
            return Ok(LegacySummary {
                status,
                frames: c.row,
                bytes: c.offset,
                duration_ms: c.last_ms,
            });
        }
    }

    fn step(&mut self, c: Cursor) -> io::Result<Option<(Cursor, Direction)>> {
        self.index.seek(SeekFrom::Start(c.index_pos))?;
        let Some(s) = line(&mut self.index)? else {
            if c.offset != self.data_len {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unindexed bytes remain at end of legacy capture",
                ));
            }
            return Ok(None);
        };
        let mut fields = s.split('\t');
        let (Some(ms), Some(tag), Some(offset), Some(len), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(invalid());
        };
        let direction = match tag {
            "RX" => Direction::Rx,
            "TX" => Direction::Tx,
            _ => return Err(invalid()),
        };
        let ms = decimal(ms)?;
        let len = decimal(len)?;
        let end = c.offset.checked_add(len).ok_or_else(invalid)?;
        if decimal(offset)? != c.offset
            || ms < c.last_ms
            || !(1..=MAX_FRAME_BYTES).contains(&len)
            || end > self.data_len
        {
            return Err(invalid());
        }
        Ok(Some((
            Cursor {
                row: c.row + 1,
                index_pos: self.index.stream_position()?,
                offset: end,
                last_ms: ms,
            },
            direction,
        )))
    }

    /// Validate skipped rows without reading their payloads. Seeking to EOF is
    /// valid; beyond EOF or across malformed rows fails without moving the cursor.
    pub fn seek_frame(&mut self, target: u64) -> io::Result<()> {
        self.seek_frame_with_cancel(target, &AtomicBool::new(false))
    }

    /// Cancellable worker variant. No cursor change on failure or cancellation.
    /// Legacy indexes are scanned sequentially, starting at the nearest of
    /// the current cursor and the beginning that does not exceed `target`.
    pub fn seek_frame_with_cancel(&mut self, target: u64, cancel: &AtomicBool) -> io::Result<()> {
        fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "legacy frame seek cancelled",
                ));
            }
            Ok(())
        }
        check_cancel(cancel)?;
        self.verify_source()?;
        let mut c = if target < self.position() {
            self.start
        } else {
            self.cursor
        };
        while c.row < target {
            check_cancel(cancel)?;
            if c.row % 4096 == 0 {
                self.verify_source()?;
            }
            c = match self.step(c) {
                Ok(Some((next, _))) => next,
                Ok(None) => {
                    self.verify_source()?;
                    check_cancel(cancel)?;
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "frame beyond EOF",
                    ));
                }
                Err(error) => {
                    self.verify_source()?;
                    self.remember_failure(&error);
                    return Err(error);
                }
            };
        }
        self.verify_source()?;
        check_cancel(cancel)?;
        self.cursor = c;
        Ok(())
    }

    /// Seek the first frame whose elapsed time is at least `target`. Legacy
    /// indexes have no sparse checkpoints, so this is a cancellable sequential
    /// worker operation. Clean EOF is valid; corruption and cancellation leave
    /// the active cursor unchanged.
    pub fn seek_time_ms(&mut self, target: u64, cancel: &AtomicBool) -> io::Result<()> {
        self.verify_source()?;
        let mut c = self.start;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "legacy time seek cancelled",
                ));
            }
            if c.row % 4096 == 0 {
                self.verify_source()?;
            }
            match self.step(c) {
                Ok(Some((next, _))) if next.last_ms < target => c = next,
                Ok(Some(_)) | Ok(None) => break,
                Err(error) => {
                    self.verify_source()?;
                    self.remember_failure(&error);
                    return Err(error);
                }
            }
        }
        self.verify_source()?;
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "legacy time seek cancelled",
            ));
        }
        self.cursor = c;
        Ok(())
    }

    /// TX is metadata only. EOF and errors leave the next-frame position intact.
    pub fn next_frame(&mut self) -> io::Result<Option<RawFrame>> {
        self.verify_source()?;
        let offset = self.cursor.offset;
        let (next, direction) = match self.step(self.cursor) {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                self.verify_source()?;
                return Ok(None);
            }
            Err(error) => {
                self.verify_source()?;
                self.remember_failure(&error);
                return Err(error);
            }
        };
        self.data.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0; (next.offset - offset) as usize];
        if let Err(error) = self.data.read_exact(&mut bytes) {
            self.verify_source()?;
            self.remember_failure(&error);
            return Err(error);
        }
        self.verify_source()?;
        self.cursor = next;
        Ok(Some(RawFrame {
            elapsed_ms: next.last_ms,
            direction,
            offset,
            bytes,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::RecordingSink;
    use std::{fs, path::PathBuf};
    const KEY: SessionKey = SessionKey {
        session_id: 7,
        epoch: 3,
    };
    fn fixture(name: &str) -> io::Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!("janus-replay-{name}-{}", std::process::id()));
        let mut sink = RecordingSink::create(&dir, KEY, true, false)?;
        sink.chunk(KEY, 1, Direction::Rx, &[0, 255])?;
        sink.chunk(KEY, 1, Direction::Tx, b"x")?;
        sink.finish()?;
        Ok(dir)
    }
    #[test]
    fn exact_replay_and_seek() -> io::Result<()> {
        let dir = fixture("exact")?;
        fs::write(dir.join("capture.bin"), [0, 255, b'x'])?;
        let mut reader = RawReplay::open(&dir)?;
        assert_eq!(reader.session(), KEY);
        assert_eq!(
            reader.validate_prefix(&AtomicBool::new(false))?,
            LegacySummary {
                status: LegacyStatus::LegacyUnverified,
                frames: 2,
                bytes: 3,
                duration_ms: 1,
            }
        );
        assert_eq!(reader.position(), 0);
        let first = reader.next_frame()?.unwrap();
        assert_eq!(
            (first.elapsed_ms, first.direction, first.offset, first.bytes),
            (1, Direction::Rx, 0, vec![0, 255])
        );
        assert_eq!(
            reader.seek_frame(3).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(reader.position(), 1);
        let second = reader.next_frame()?.unwrap();
        assert_eq!(
            (
                second.elapsed_ms,
                second.direction,
                second.offset,
                second.bytes
            ),
            (1, Direction::Tx, 2, vec![b'x'])
        );
        assert!(reader.next_frame()?.is_none());
        reader.seek_frame(0)?;
        reader.seek_frame(2)?;
        assert!(reader.next_frame()?.is_none());
        reader.seek_frame(1)?;
        assert_eq!(reader.next_frame()?.unwrap().bytes, b"x");
        reader.seek_time_ms(1, &AtomicBool::new(false))?;
        assert_eq!(reader.position(), 0); // duplicate timestamps select first
        reader.seek_time_ms(2, &AtomicBool::new(false))?;
        assert_eq!(reader.position(), 2);
        assert_eq!(
            reader
                .seek_time_ms(0, &AtomicBool::new(true))
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(reader.position(), 2);
        drop(reader);
        fs::remove_dir_all(dir)
    }
    #[test]
    fn unindexed_tail_is_not_clean_eof() -> io::Result<()> {
        let dir = fixture("tail")?;
        fs::write(dir.join("capture.bin"), [0, 255, b'x', 42])?;
        let mut reader = RawReplay::open(&dir)?;
        let summary = reader.validate_prefix(&AtomicBool::new(false))?;
        assert_eq!(
            (summary.frames, summary.bytes, summary.duration_ms),
            (2, 3, 1)
        );
        assert!(
            matches!(summary.status, LegacyStatus::RecoveredPrefix { ref reason } if reason.contains("unindexed"))
        );
        assert_eq!(reader.position(), 0);
        reader.seek_frame(2)?;
        assert_eq!(
            reader.next_frame().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(reader.position(), 2);
        drop(reader);
        fs::remove_dir_all(dir)
    }
    #[test]
    fn malformed_prefix_cannot_be_skipped() -> io::Result<()> {
        let dir = fixture("bad")?;
        let idx = dir.join("capture.idx");
        for header in [
            "",
            "JANUS-IDX\t2\t7\t3\n",
            "OTHER\t1\t7\t3\n",
            "JANUS-IDX\t1\t+7\t3\n",
            "JANUS-IDX\t1\t7\t3",
        ] {
            fs::write(&idx, header)?;
            assert!(RawReplay::open(&dir).is_err());
        }
        for bad in [
            "0\tTX\t2\t1\n",
            "1\tTX\t2\t0\n",
            "1\tTX\t2\t2\n",
            "1\tTX\t2\t1",
            "1\tTX\t3\t1\n",
            "1\tRX\t1\t1\n",
            "1\tXX\t2\t1\n",
            "1\tTX\t2\t18446744073709551615\n",
            "1\tTX\t2\t1\textra\n",
            &"1".repeat(500),
        ] {
            fs::write(&idx, format!("JANUS-IDX\t1\t7\t3\n1\tRX\t0\t2\n{bad}"))?;
            let mut r = RawReplay::open(&dir)?;
            let prefix = r.validate_prefix(&AtomicBool::new(false))?;
            assert_eq!((prefix.frames, prefix.bytes, prefix.duration_ms), (1, 2, 1));
            assert!(matches!(
                prefix.status,
                LegacyStatus::RecoveredPrefix { .. }
            ));
            assert_eq!(
                r.seek_frame(2).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(r.position(), 0);
            assert_eq!(r.next_frame()?.unwrap().bytes, [0, 255]);
            for _ in 0..2 {
                assert!(r.next_frame().is_err());
                assert_eq!(r.position(), 1);
            }
        }
        fs::remove_dir_all(dir)
    }
    #[test]
    fn selects_legacy_pairs_and_cancel_is_transactional() -> io::Result<()> {
        let dir = fixture("pairs")?;
        let mut old = RawReplay::open(&dir.join("capture.idx"))?;
        assert_eq!(old.next_frame()?.unwrap().bytes, [0, 255]);
        drop(old);
        fs::rename(dir.join("capture.bin"), dir.join("fixture.dat"))?;
        fs::rename(dir.join("capture.idx"), dir.join("fixture.idx"))?;
        for source in [dir.join("fixture.dat"), dir.join("fixture.idx")] {
            let mut r = RawReplay::open(&source)?;
            r.next_frame()?;
            assert_eq!(
                r.validate_prefix(&AtomicBool::new(true))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::Interrupted
            );
            assert_eq!(r.position(), 1);
            for target in [0, 1, 2] {
                assert_eq!(
                    r.seek_frame_with_cancel(target, &AtomicBool::new(true))
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::Interrupted
                );
                assert_eq!(r.position(), 1);
            }
            r.seek_frame_with_cancel(0, &AtomicBool::new(false))?;
            assert_eq!(r.next_frame()?.unwrap().bytes, [0, 255]);
            assert_eq!(r.next_frame()?.unwrap().bytes, b"x");
        }
        assert!(RawReplay::open(Path::new("fixture.dat")).is_err());
        #[cfg(windows)]
        assert!(RawReplay::open(Path::new(r"\\127.0.0.1\does-not-exist\fixture.dat")).is_err());
        fs::remove_file(dir.join("fixture.dat"))?;
        fs::remove_file(dir.join("fixture.idx"))?;
        fs::remove_dir(dir)
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_capture_pair() -> io::Result<()> {
        let dir = fixture("link")?;
        std::os::unix::fs::symlink(dir.join("capture.bin"), dir.join("bad.dat"))?;
        fs::copy(dir.join("capture.idx"), dir.join("bad.idx"))?;
        assert!(RawReplay::open(&dir.join("bad.dat")).is_err());
        fs::remove_file(dir.join("bad.dat"))?;
        fs::remove_file(dir.join("bad.idx"))?;
        fs::remove_file(dir.join("capture.bin"))?;
        fs::remove_file(dir.join("capture.idx"))?;
        fs::remove_dir(dir)
    }
    #[test]
    fn source_index_changes_are_not_a_recovered_prefix() -> io::Result<()> {
        let dir = fixture("index-change")?;
        let mut r = RawReplay::open(&dir)?;
        r.next_frame()?;
        fs::write(dir.join("capture.idx"), "JANUS-IDX\t1\t7\t3\n")?;
        assert!(
            r.seek_frame_with_cancel(0, &AtomicBool::new(false))
                .is_err()
        );
        assert_eq!(r.position(), 1);
        assert_eq!(r.status(), &LegacyStatus::SourceChanged);
        assert!(r.validate_prefix(&AtomicBool::new(false)).is_err());
        drop(r);
        fs::remove_file(dir.join("capture.bin"))?;
        fs::remove_file(dir.join("capture.idx"))?;
        fs::remove_dir(dir)
    }
    #[test]
    fn short_read_does_not_advance() -> io::Result<()> {
        let dir = fixture("short")?;
        let mut r = RawReplay::open(&dir)?;
        fs::write(dir.join("capture.bin"), [0])?;
        assert_eq!(
            r.next_frame().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(r.status(), &LegacyStatus::SourceChanged);
        assert_eq!(r.position(), 0);
        drop(r);
        fs::remove_dir_all(dir)
    }
}
