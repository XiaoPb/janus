//! Display-only RTT defmt decoding. Raw data continues through the normal bus.
use defmt_decoder::{DecodeError, Encoding, Table};
use std::{collections::VecDeque, io::Read, path::Path};

const ELF_LIMIT: u64 = 128 * 1024 * 1024;
const FRAME_LIMIT: usize = 16 * 1024;
const HISTORY_LIMIT: usize = 512;
const LINE_LIMIT: usize = 1024;

#[derive(Debug)]
pub(crate) struct Log {
    table: std::sync::Arc<Table>,
    buffered: Vec<u8>,
    rows: VecDeque<String>,
    discarding: bool,
}

impl Log {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let mut data = Vec::new();
        std::fs::File::open(path)?
            .take(ELF_LIMIT + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > ELF_LIMIT || !data.starts_with(b"\x7fELF") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid defmt ELF",
            ));
        }
        let table = Table::parse(&data)
            .map_err(std::io::Error::other)?
            .filter(|table| !table.is_empty())
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "ELF has no defmt table")
            })?;
        Ok(Self::new(table))
    }

    fn new(table: Table) -> Self {
        Self {
            table: std::sync::Arc::new(table),
            buffered: Vec::new(),
            rows: VecDeque::new(),
            discarding: false,
        }
    }

    pub fn fresh(&self) -> Self {
        Self {
            table: self.table.clone(),
            buffered: Vec::new(),
            rows: VecDeque::new(),
            discarding: false,
        }
    }

    pub fn lines(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.rows.iter().map(String::as_str)
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        match self.table.encoding() {
            Encoding::Rzcobs => self.feed_rzcobs(bytes),
            Encoding::Raw => self.feed_raw(bytes),
            _ => {}
        }
    }

    fn feed_rzcobs(&mut self, bytes: &[u8]) {
        for b in bytes {
            if *b == 0 {
                if !self.discarding && !self.buffered.is_empty() {
                    self.buffered.push(0);
                    let row = {
                        let mut decoder = self.table.new_stream_decoder();
                        decoder.received(&self.buffered);
                        decoder.decode().ok().map(|frame| display(&frame))
                    };
                    if let Some(row) = row {
                        self.push(row);
                    }
                }
                self.buffered.clear();
                self.discarding = false;
            } else if !self.discarding {
                if self.buffered.len() == FRAME_LIMIT {
                    self.buffered.clear();
                    self.discarding = true;
                } else {
                    self.buffered.push(*b);
                }
            }
        }
    }

    fn feed_raw(&mut self, bytes: &[u8]) {
        if self.discarding {
            return;
        } // Raw has no synchronization byte.
        if self.buffered.len().saturating_add(bytes.len()) > FRAME_LIMIT {
            self.buffered.clear();
            self.discarding = true;
            return;
        }
        self.buffered.extend_from_slice(bytes);
        let mut used = 0;
        while used < self.buffered.len() {
            match self.table.decode(&self.buffered[used..]) {
                Ok((frame, n)) if n != 0 => {
                    let row = display(&frame);
                    used += n;
                    self.push(row);
                }
                Err(DecodeError::UnexpectedEof) => break,
                _ => {
                    self.discarding = true;
                    used = self.buffered.len();
                }
            }
        }
        self.buffered.drain(..used);
    }

    fn push(&mut self, row: String) {
        if self.rows.len() == HISTORY_LIMIT {
            self.rows.pop_front();
        }
        self.rows.push_back(row);
    }
}

fn display(frame: &defmt_decoder::Frame<'_>) -> String {
    // Keep the visible line allocation bounded even if a format string is long.
    use std::fmt::Write;
    struct Bounded(String);
    impl Write for Bounded {
        fn write_str(&mut self, value: &str) -> std::fmt::Result {
            let mut count = value.len().min(LINE_LIMIT.saturating_sub(self.0.len()));
            while !value.is_char_boundary(count) {
                count -= 1;
            }
            self.0.push_str(&value[..count]);
            if count == value.len() {
                Ok(())
            } else {
                Err(std::fmt::Error)
            }
        }
    }
    let mut line = Bounded(String::new());
    let _ = write!(&mut line, "{}", frame.display(false));
    line.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(encoding: &str) -> Table {
        serde_json::from_value(serde_json::json!({
            "timestamp": null, "bitflags": {}, "encoding": encoding,
            "entries": { "1": { "string": { "tag": "Info", "string": "sample" }, "raw_symbol": "test" } }
        })).unwrap()
    }

    #[test]
    fn split_raw_frames_decode_independently_of_chunks() {
        let mut log = Log::new(table("Raw"));
        log.feed(&[1]);
        assert_eq!(log.lines().count(), 0);
        log.feed(&[0, 1, 0]);
        assert_eq!(
            log.lines().filter(|line| line.contains("sample")).count(),
            2
        );
    }

    #[test]
    fn damaged_rzcobs_recovers_at_the_next_delimiter() {
        let mut log = Log::new(table("Rzcobs"));
        log.feed(&vec![1; FRAME_LIMIT + 1]);
        assert!(log.discarding);
        log.feed(&[0, 1, 0x7e]);
        assert_eq!(log.lines().count(), 0);
        log.feed(&[0]);
        assert_eq!(
            log.lines().filter(|line| line.contains("sample")).count(),
            1
        );
    }
}
