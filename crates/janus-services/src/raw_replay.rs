//! Offline, read-only replay of a closed, immutable RecordingSink segment.
//! Run on a worker. Index validation is incremental; v1 has no checksum,
//! completion marker or way to recover unindexed trailing data.
use crate::{Direction, SessionKey};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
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

pub struct RawReplay {
    index: BufReader<File>,
    data: File,
    data_len: u64,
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
        let (idx, data) = if segment
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dat"))
            && !segment.is_dir()
        {
            (segment.with_extension("idx"), segment.to_owned())
        } else {
            (segment.join("capture.idx"), segment.join("capture.bin"))
        };
        let mut index = BufReader::new(File::open(idx)?);
        let data = File::open(data)?;
        let data_len = data.metadata()?.len();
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
        Ok(Self {
            index,
            data,
            data_len,
            session,
            start,
            cursor: start,
        })
    }

    pub fn session(&self) -> SessionKey {
        self.session
    }
    /// Zero-based ordinal of the next chunk. EOF is one past the last chunk.
    pub fn position(&self) -> u64 {
        self.cursor.row
    }

    fn step(&mut self, c: Cursor) -> io::Result<Option<(Cursor, Direction)>> {
        self.index.seek(SeekFrom::Start(c.index_pos))?;
        let Some(s) = line(&mut self.index)? else {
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
        let mut c = if target < self.position() {
            self.start
        } else {
            self.cursor
        };
        while c.row < target {
            c = self
                .step(c)?
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "frame beyond EOF"))?
                .0;
        }
        self.cursor = c;
        Ok(())
    }

    /// TX is metadata only. EOF and errors leave the next-frame position intact.
    pub fn next_frame(&mut self) -> io::Result<Option<RawFrame>> {
        let offset = self.cursor.offset;
        let Some((next, direction)) = self.step(self.cursor)? else {
            return Ok(None);
        };
        self.data.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0; (next.offset - offset) as usize];
        self.data.read_exact(&mut bytes)?;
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
        fs::write(dir.join("capture.bin"), [0, 255, b'x', 42])?;
        let mut reader = RawReplay::open(&dir)?;
        assert_eq!(reader.session(), KEY);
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
    fn short_read_does_not_advance() -> io::Result<()> {
        let dir = fixture("short")?;
        let mut r = RawReplay::open(&dir)?;
        fs::write(dir.join("capture.bin"), [0])?;
        assert_eq!(
            r.next_frame().unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(r.position(), 0);
        drop(r);
        fs::remove_dir_all(dir)
    }
}
