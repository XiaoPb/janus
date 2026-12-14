//! Worker-owned, pull-paced playback. No timer threads, unbounded queues or sleeps.
use super::{Cell, CsvReplay, CsvRow, bad, check};
use std::{
    io::{self, BufRead, Seek},
    mem::size_of,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const ROW_LIMIT: usize = 512;
const PAYLOAD_LIMIT: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Paused,
    Playing,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug)]
pub struct PlaybackBatch {
    pub rows: Vec<CsvRow>,
    pub state: PlaybackState,
    /// Suggested worker wakeup. Zero means more data may be due; None means idle.
    pub wake_after: Option<Duration>,
    /// Valid prefix rows are still delivered if the following record fails.
    pub error: Option<io::Error>,
}

pub struct CsvPlayback<R> {
    source: CsvReplay<R>,
    state: PlaybackState,
    speed: f64,
    pending: Option<CsvRow>,
    last: Option<f64>,
    credit: Duration,
    limit: usize,
}

impl<R: BufRead + Seek> CsvPlayback<R> {
    pub fn new(source: CsvReplay<R>) -> Self {
        let width = size_of::<CsvRow>() + size_of::<Cell>() * source.columns().len();
        Self {
            source,
            state: PlaybackState::Paused,
            speed: 1.,
            pending: None,
            last: None,
            credit: Duration::ZERO,
            limit: ROW_LIMIT.min(PAYLOAD_LIMIT / width),
        }
    }

    /// Source index disambiguates duplicate names. Order matches each row's values.
    pub fn channels(&self) -> impl Iterator<Item = (usize, &str)> {
        self.source
            .columns()
            .iter()
            .map(|&i| (i, self.source.headers[i].as_str()))
    }
    pub fn state(&self) -> PlaybackState {
        self.state
    }
    pub fn set_speed(&mut self, speed: f64) -> io::Result<()> {
        if !speed.is_finite() || speed <= 0. {
            return Err(bad("invalid playback speed"));
        }
        self.speed = speed;
        Ok(())
    }
    /// Terminal states require a successful seek before playing again.
    pub fn play(&mut self) {
        if self.state == PlaybackState::Paused {
            self.state = PlaybackState::Playing;
        }
    }
    pub fn pause(&mut self) {
        if self.state == PlaybackState::Playing {
            self.state = PlaybackState::Paused;
        }
    }
    pub fn cancel(&mut self) {
        self.pending = None;
        self.state = PlaybackState::Cancelled;
    }
    /// Worker only. Flush any old caller-owned batches before changing position.
    pub fn seek(&mut self, index: u64, cancel: &AtomicBool) -> io::Result<()> {
        self.pending = None;
        self.last = None;
        self.credit = Duration::ZERO;
        let result = self.source.seek_row(index, cancel);
        self.state = match &result {
            Ok(()) if self.state == PlaybackState::Playing => PlaybackState::Playing,
            Ok(()) => PlaybackState::Paused,
            Err(_) if cancel.load(Ordering::Relaxed) => PlaybackState::Cancelled,
            Err(_) => PlaybackState::Failed,
        };
        result
    }

    /// Pass active wall time since the previous poll, excluding pauses. Poll once
    /// before changing speed. First row after open/seek is due immediately.
    /// At most 512 rows / 256 KiB of decoded payload plus one lookahead row.
    pub fn poll(&mut self, elapsed: Duration, cancel: &AtomicBool) -> PlaybackBatch {
        let mut batch = PlaybackBatch {
            rows: Vec::new(),
            state: self.state,
            wake_after: None,
            error: None,
        };
        if matches!(self.state, PlaybackState::Paused | PlaybackState::Playing)
            && cancel.load(Ordering::Relaxed)
        {
            self.cancel();
        }
        if self.state == PlaybackState::Playing {
            match self.advance(elapsed, cancel, &mut batch.rows) {
                Ok(wake) => batch.wake_after = wake,
                Err(_) if cancel.load(Ordering::Relaxed) => {
                    self.cancel();
                    batch.rows.clear();
                }
                Err(e) => {
                    self.state = PlaybackState::Failed;
                    batch.error = Some(e);
                }
            }
        }
        batch.state = self.state;
        batch
    }

    fn advance(
        &mut self,
        elapsed: Duration,
        cancel: &AtomicBool,
        rows: &mut Vec<CsvRow>,
    ) -> io::Result<Option<Duration>> {
        self.credit = self.credit.saturating_add(
            Duration::try_from_secs_f64(elapsed.as_secs_f64() * self.speed)
                .unwrap_or(Duration::MAX),
        );
        while rows.len() < self.limit {
            check(cancel)?;
            if self.pending.is_none() {
                self.pending = self.source.next_row()?;
            }
            check(cancel)?;
            let Some(next) = self.pending.as_ref() else {
                self.state = PlaybackState::Completed;
                return Ok(None);
            };
            if let Some(last) = self.last {
                let delay = Duration::try_from_secs_f64(next.time - last)
                    .map_err(|_| bad("CSV replay interval out of range"))?;
                if delay > self.credit {
                    let remaining = (delay - self.credit).as_secs_f64() / self.speed;
                    return Ok(Some(Duration::from_secs_f64(
                        remaining.clamp(0.000001, 0.1),
                    )));
                }
                self.credit -= delay;
            }
            self.last = Some(next.time);
            if rows.is_empty() {
                rows.reserve_exact(self.limit);
            }
            rows.push(self.pending.take().unwrap());
        }
        Ok(Some(Duration::ZERO))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::csv_replay::CsvConfig;
    use std::{
        fs::File,
        io::{Cursor, Write},
    };

    fn config() -> CsvConfig {
        CsvConfig {
            time: Some(0),
            columns: vec![],
            skip: 0,
        }
    }
    fn player(data: String) -> CsvPlayback<Cursor<String>> {
        let mut p = CsvPlayback::new(CsvReplay::new(Cursor::new(data), config()).unwrap());
        p.play();
        p
    }
    #[test]
    fn file_channels_pause_speed_seek_cancel() {
        let path = std::env::temp_dir().join(format!(
            "janus-play-{}-{}.csv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut file = File::create_new(&path).unwrap();
        writeln!(file, "info\nt,b,a\n42,9,1\n44,7,2\n44,8,3").unwrap();
        drop(file);
        let mut p = CsvPlayback::new(
            CsvReplay::open(
                &path,
                CsvConfig {
                    skip: 1,
                    columns: vec![2, 1],
                    ..config()
                },
            )
            .unwrap(),
        );
        let c = AtomicBool::new(false);
        assert_eq!(p.channels().collect::<Vec<_>>(), [(2, "a"), (1, "b")]);
        p.play();
        let start = p.poll(Duration::from_secs(1), &c);
        assert_eq!(start.rows.len(), 1);
        assert_eq!(start.rows[0].time, 42.);
        assert_eq!(start.rows[0].values, [Cell::Value(1.), Cell::Value(9.)]);
        p.pause();
        assert!(p.poll(Duration::MAX, &c).rows.is_empty());
        p.set_speed(2.).unwrap();
        p.play();
        assert!(p.poll(Duration::from_millis(499), &c).rows.is_empty());
        let done = p.poll(Duration::from_millis(1), &c);
        assert_eq!(done.rows.len(), 2);
        assert_eq!(done.state, PlaybackState::Completed);
        p.seek(0, &c).unwrap();
        p.play();
        assert_eq!(p.poll(Duration::ZERO, &c).rows[0].index, 0);
        p.seek(2, &c).unwrap();
        assert_eq!(p.poll(Duration::ZERO, &c).rows[0].index, 2);
        c.store(true, Ordering::Relaxed);
        assert!(p.seek(0, &c).is_err());
        assert_eq!(p.state(), PlaybackState::Cancelled);
        drop(p);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn deadlines_errors_and_cancel() {
        let c = AtomicBool::new(false);
        let mut p = player("t,x\n0,1\n1,2\n1e300,3".into());
        for speed in [0., -1., f64::NAN, f64::INFINITY] {
            assert!(p.set_speed(speed).is_err());
        }
        p.set_speed(f64::MIN_POSITIVE).unwrap();
        assert_eq!(
            p.poll(Duration::ZERO, &c).wake_after,
            Some(Duration::from_millis(100))
        );
        p.set_speed(f64::MAX).unwrap();
        let b = p.poll(Duration::MAX, &c);
        assert_eq!(b.rows.len(), 1);
        assert!(b.error.is_some());
        assert_eq!(b.state, PlaybackState::Failed);
        p.seek(0, &c).unwrap();
        p.play();
        c.store(true, Ordering::Relaxed);
        assert_eq!(p.poll(Duration::ZERO, &c).state, PlaybackState::Cancelled);
    }
    #[test]
    fn bounded_duplicate_time_burst_preserves_peaks() {
        for width in [1, 1023] {
            let mut p = player(format!(
                "t{}\n{}0{}\n",
                ",x".repeat(width),
                format!("0{}\n", ",0".repeat(width)).repeat(520),
                ",99".repeat(width)
            ));
            let mut count = 0;
            loop {
                let b = p.poll(Duration::ZERO, &AtomicBool::new(false));
                assert!(b.rows.len() <= ROW_LIMIT);
                assert!(
                    b.rows.len() * (size_of::<CsvRow>() + width * size_of::<Cell>())
                        <= PAYLOAD_LIMIT
                );
                for row in b.rows {
                    assert_eq!(row.index, count);
                    assert_eq!(
                        row.values[0],
                        Cell::Value(if count == 520 { 99. } else { 0. })
                    );
                    count += 1;
                }
                if b.state == PlaybackState::Completed {
                    break;
                }
                assert_eq!(b.wake_after, Some(Duration::ZERO));
            }
            assert_eq!(count, 521);
        }
    }
}
