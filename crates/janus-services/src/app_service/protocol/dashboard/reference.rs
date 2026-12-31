//! Passive comparison of two live protocol streams. Never read from a paused
//! display, replay historical rows, or attach a command/recording consumer.
use super::{
    AppService, Group, History, ProtocolRecord, SessionKey, StreamBinding, TransportState, group,
};
pub use crate::factory::reference::{Limits, Status, Value};
use crate::{
    app_service::Connection,
    factory::reference::{Admission, Monitor, Reading},
};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Field {
    Signal(String),
    Algorithm(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    session: SessionKey,
    binding: StreamBinding,
    route: String,
    group: Group,
    field: Field,
}

impl Source {
    pub fn label(&self) -> String {
        let field = match &self.field {
            Field::Signal(name) => name.clone(),
            Field::Algorithm(index) => format!("algo[{index}]"),
        };
        match self.group {
            Group::Generic => field,
            Group::Gatt {
                service,
                characteristic,
            } => format!("{service:04X}/{characteristic:04X} · {field}"),
            Group::Gh { function, .. } => format!("F{function} · {field}"),
            Group::Rpc(Some(id)) => format!("RPC {id} · {field}"),
            Group::Rpc(None) => format!("RPC · {field}"),
        }
    }

    fn read(&self, row: &ProtocolRecord) -> Option<f64> {
        match &self.field {
            Field::Signal(key) => {
                let mut values = row.fields.iter().filter(|(k, _)| k == key);
                let value = values.next()?.1;
                values.next().is_none().then_some(value)
            }
            Field::Algorithm(i) => row.rpc.as_ref()?.algo.get(*i).copied().map(f64::from),
        }
    }

    fn history<'a>(&self, app: &'a AppService) -> Option<(&'a History, Instant)> {
        let id = self.binding.device_id;
        if app.session_key(id) != Some(self.session)
            || app.live_session(self.session)?.state != TransportState::Open
            || app.protocol_route(self.binding).ok()? != self.route
        {
            return None;
        }
        let Connection::Hardware { stream, .. } = app.connections.get(&id)? else {
            return None;
        };
        Some((&stream.history, stream.started))
    }
}

fn same_function(a: Group, b: Group) -> bool {
    match (a, b) {
        (Group::Gh { function: x, .. }, Group::Gh { function: y, .. }) => x == y,
        _ => a == b,
    }
}

/// Only observed numeric signals and algorithm outputs on the exact RX route.
pub fn sources(app: &AppService, binding: StreamBinding) -> Vec<Source> {
    let Some(session) = app.session_key(binding.device_id) else {
        return vec![];
    };
    let Ok(route) = app.protocol_route(binding) else {
        return vec![];
    };
    let Ok(history) = app.protocol_history(binding) else {
        return vec![];
    };
    if !app
        .live_session(session)
        .is_some_and(|s| s.state == TransportState::Open)
    {
        return vec![];
    }
    let mut seen = Vec::new();
    let mut result = Vec::new();
    for row in history
        .rows
        .iter()
        .rev()
        .filter(|r| super::route_matches(r, &route))
    {
        let group = group(row);
        if seen.iter().any(|&g| same_function(g, group)) {
            continue;
        }
        seen.push(group);
        let signals = row.fields.iter().map(|(key, _)| Field::Signal(key.clone()));
        let count = row.rpc.as_ref().map_or(0, |s| s.algo.len());
        for field in signals.chain((0..count).map(Field::Algorithm)) {
            result.push(Source {
                session,
                binding,
                route: route.clone(),
                group,
                field,
            });
            if result.len() == 1024 {
                return result;
            }
        }
    }
    result
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub unit: String,
    pub dut: Option<Reading>,
    pub reference: Option<Reading>,
    pub status: Status,
    pub delta: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    SameDevice,
    InvalidConfiguration,
    Unavailable,
}

struct Cursor {
    source: Source,
    seq: u64,
    errors: u64,
}

impl Cursor {
    fn attach(app: &AppService, source: Source) -> Option<Self> {
        let (history, _) = source.history(app)?;
        if !sources(app, source.binding).contains(&source) {
            return None;
        }
        Some(Self {
            source,
            seq: history.stats.records,
            errors: history.stats.errors,
        })
    }

    fn advance(
        &mut self,
        app: &AppService,
        clock: Clock,
        monitor: &mut Monitor<Source>,
    ) -> Option<()> {
        let (history, opened) = self.source.history(app)?;
        if history.stats.errors != self.errors || self.seq > history.stats.records {
            return None;
        }
        let first = history
            .rows
            .front()
            .map_or(history.stats.records, |r| r.seq - 1);
        let offset = usize::try_from(self.seq.checked_sub(first)?).ok()?;
        for row in history.rows.iter().skip(offset) {
            if row.seq != self.seq.checked_add(1)? {
                return None;
            }
            self.seq = row.seq;
            if !super::route_matches(row, &self.source.route)
                || !same_function(group(row), self.source.group)
            {
                continue;
            }
            if group(row) != self.source.group {
                return None;
            }
            // time_ms is relative to each transport, and rounded down. A
            // queued pre-clear packet can arrive after the sequence fence.
            let received = opened.checked_add(Duration::from_millis(row.time_ms))?;
            if received < clock.boundary {
                continue;
            }
            let elapsed = received.checked_duration_since(clock.origin)?;
            let admission = monitor.push(
                &self.source,
                monitor.generation(),
                row.seq,
                u64::try_from(elapsed.as_millis()).ok()?,
                self.source.read(row),
            );
            if admission != Admission::Accepted {
                return None;
            }
        }
        (self.seq == history.stats.records).then_some(())
    }
}

#[derive(Clone, Copy)]
struct Clock {
    origin: Instant,
    boundary: Instant,
}

pub struct Pair {
    dut: Cursor,
    reference: Cursor,
    monitor: Monitor<Source>,
    clock: Clock,
    retired: bool,
}

impl Pair {
    pub fn start(
        app: &AppService,
        dut: Source,
        reference: Source,
        dut_unit: &str,
        reference_unit: &str,
        limits: Limits,
    ) -> Result<Self, Error> {
        if dut.binding.device_id == reference.binding.device_id {
            return Err(Error::SameDevice);
        }
        let monitor = Monitor::new(
            dut.clone(),
            reference.clone(),
            dut_unit,
            reference_unit,
            limits,
            0,
        )
        .map_err(|_| Error::InvalidConfiguration)?;
        let now = Instant::now();
        Ok(Self {
            dut: Cursor::attach(app, dut).ok_or(Error::Unavailable)?,
            reference: Cursor::attach(app, reference).ok_or(Error::Unavailable)?,
            monitor,
            clock: Clock {
                origin: now,
                boundary: now,
            },
            retired: false,
        })
    }

    pub fn refresh(&mut self, app: &AppService) -> Result<Snapshot, Error> {
        self.refresh_at(app, Instant::now())
    }

    fn refresh_at(&mut self, app: &AppService, now: Instant) -> Result<Snapshot, Error> {
        if self.retired {
            return Err(Error::Unavailable);
        }
        self.retired = true;
        let unavailable = Error::Unavailable;
        self.dut
            .advance(app, self.clock, &mut self.monitor)
            .ok_or(unavailable)?;
        self.reference
            .advance(app, self.clock, &mut self.monitor)
            .ok_or(unavailable)?;
        let at = now
            .checked_duration_since(self.clock.origin)
            .ok_or(unavailable)?;
        let value = self
            .monitor
            .snapshot(at.as_millis() as u64)
            .map_err(|_| unavailable)?;
        self.retired = false;
        Ok(Snapshot {
            unit: value.unit.to_owned(),
            dut: value.dut,
            reference: value.reference,
            status: value.status,
            delta: value.delta,
        })
    }

    pub fn clear(&mut self, app: &AppService) -> Result<(), Error> {
        self.clear_at(app, Instant::now())
    }

    fn clear_at(&mut self, app: &AppService, now: Instant) -> Result<(), Error> {
        self.refresh_at(app, now)?;
        let ms = now.duration_since(self.clock.origin).as_millis() as u64;
        self.monitor.clear(ms).map_err(|_| Error::Unavailable)?;
        self.clock.boundary = now;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        net::TcpListener,
        time::{Duration, Instant},
    };

    #[test]
    fn two_connections_use_host_time_and_retire_old_samples() {
        let mut app = AppService::new();
        let mut connect = || {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
            let (peer, _) = listener.accept().unwrap();
            let binding = app
                .bind_protocol(app.stream_binding(id).unwrap(), "wave-text", 1, None)
                .unwrap();
            (binding, peer)
        };
        let (a, mut left) = connect();
        std::thread::sleep(Duration::from_millis(120));
        let (b, mut right) = connect();
        let send = |app: &mut AppService, peer: &mut std::net::TcpStream, binding, bytes: &[u8]| {
            let before = app.protocol_summary(binding).unwrap().records;
            peer.write_all(bytes).unwrap();
            let until = Instant::now() + Duration::from_secs(3);
            while app.protocol_summary(binding).unwrap().records == before {
                app.pump();
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        send(&mut app, &mut left, a, b"x=1\n");
        send(&mut app, &mut right, b, b"x=2\n");
        let dut = sources(&app, a).pop().unwrap();
        let reference = sources(&app, b).pop().unwrap();
        let limits = Limits {
            max_pair_ms: 100,
            max_age_ms: 3000,
            reference_capacity: 32,
        };
        assert!(Pair::start(&app, dut.clone(), reference.clone(), "bpm", "ms", limits).is_err());
        assert!(Pair::start(&app, dut.clone(), dut.clone(), "bpm", "bpm", limits).is_err());
        let mut pair = Pair::start(&app, dut, reference, "bpm", "bpm", limits).unwrap();
        assert_eq!(pair.refresh(&app).unwrap().status, Status::NoDut);
        std::thread::sleep(Duration::from_millis(3));
        send(&mut app, &mut left, a, b"x=0\n");
        send(&mut app, &mut right, b, b"x=2\n");
        let snapshot = pair.refresh(&app).unwrap();
        assert_eq!(snapshot.delta, Some(-2.));
        assert_eq!(snapshot.unit, "bpm");
        assert_eq!(
            pair.refresh_at(&app, Instant::now() + Duration::from_secs(4))
                .unwrap()
                .status,
            Status::StaleDut
        );
        assert!(
            pair.clear_at(&app, Instant::now() + Duration::from_secs(5))
                .is_ok()
        );
        // Decoded after clear but stamped before that boundary.
        send(&mut app, &mut left, a, b"x=8\n");
        send(&mut app, &mut right, b, b"x=6\n");
        assert_eq!(
            pair.refresh_at(&app, Instant::now() + Duration::from_secs(5))
                .unwrap()
                .status,
            Status::NoDut
        );
        let mut pair = Pair::start(
            &app,
            sources(&app, a).pop().unwrap(),
            sources(&app, b).pop().unwrap(),
            "bpm",
            "bpm",
            limits,
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(3));
        send(&mut app, &mut left, a, b"y=7\n");
        send(&mut app, &mut right, b, b"x=7\n");
        assert_eq!(pair.refresh(&app).unwrap().status, Status::MissingDut);
        pair.clear(&app).unwrap();
        assert_eq!(pair.refresh(&app).unwrap().status, Status::NoDut);
        app.bind_protocol(b, "wave-text", 1, None).unwrap();
        assert!(pair.refresh(&app).is_err());
        assert!(pair.clear(&app).is_err());
    }
}
