//! Explicit BLE operations only. Run synchronous Transport methods on an L2
//! worker, not on a UI thread. A scan never connects; discovery does.
use super::{DataPacket, Subscribers, Transport, TransportError as Error, TransportEvent};
use crate::{
    driver,
    session::{Boundary, Capabilities, RequestId, Route, SendRequest, Session},
};
use futures_util::{Stream, StreamExt};
use janus_core::Direction;
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc as channel, oneshot},
    time::timeout,
};
mod lease;
mod monitor;
mod native;
pub use bluest::DeviceId as NativeDeviceId;
#[cfg(windows)]
pub use lease::PendingGattRead;
use lease::Port;
pub use lease::{GattLease, GattNotifyPermit, PendingGattNotifications};
pub use monitor::{
    BleMonitorConfig, BleMonitorTransport, MonitorChannel, discover_capabilities, discover_monitor,
};
pub use native::NativeBle;

type Result<T> = std::result::Result<T, Error>;
const LIMIT: Duration = Duration::from_secs(15);
/// Maximum deadline accepted by a private Windows GATT characteristic read.
#[cfg(windows)]
pub const GATT_READ_TIMEOUT: Duration = LIMIT;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advertisement<I> {
    pub id: I,
    pub name: Option<String>,
    pub rssi: Option<i16>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Path {
    pub service: u128,
    pub characteristic: u128,
}
impl Path {
    pub fn from_route(route: &Route) -> Option<Self> {
        match *route {
            Route::Gatt {
                service,
                characteristic,
            } => Some(Self {
                service,
                characteristic,
            }),
            _ => None,
        }
    }
}
impl From<Path> for Route {
    fn from(path: Path) -> Self {
        Route::Gatt {
            service: path.service,
            characteristic: path.characteristic,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Channel {
    pub path: Path,
    pub notify: bool,
    pub write: bool,
    pub write_without_response: bool,
}
/// Explicit per-write mode on a discovered, exact GATT path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// Request an ATT write response. Does not imply device command execution.
    WithResponse,
    /// Submit without an ATT response; remote receipt is not confirmed.
    WithoutResponse,
}
impl WriteMode {
    pub(crate) fn supports(self, c: &Channel) -> bool {
        match self {
            Self::WithResponse => c.write,
            Self::WithoutResponse => c.write_without_response,
        }
    }
}
#[derive(Default, Clone)]
pub(crate) struct Catalog {
    pub channels: Vec<Channel>,
    #[cfg(windows)]
    readable: Vec<Path>,
    port: Option<std::sync::Arc<Port>>,
    pub unavailable: Vec<Path>,
    secondary_notify: Vec<Path>,
    pub(crate) standard_readable: Vec<Path>,
    pub(crate) standard_enabled: bool,
}
pub(crate) type SharedCatalog = std::sync::Arc<parking_lot::Mutex<Catalog>>;
impl Catalog {
    fn fail(&mut self, path: Path) {
        if let Some(c) = self
            .channels
            .iter_mut()
            .find(|c| c.path == path && c.notify)
        {
            c.notify = false;
            self.unavailable.push(path);
        }
    }
}
#[derive(Clone)]
pub struct BleConfig<I> {
    pub id: I,
    pub rx: Path,
    pub tx: Path,
    pub without_response: bool,
}
#[allow(async_fn_in_trait)]
pub trait BleBackend: Send + Sync + 'static {
    type Id: Clone + Send + 'static;
    type Connection: Gatt;
    fn address(&self, _id: &Self::Id) -> String {
        String::new()
    }
    async fn advertisements(&self) -> Result<impl Stream<Item = Advertisement<Self::Id>> + '_>;
    async fn connect(&self, id: &Self::Id) -> Result<Self::Connection>;
}
#[allow(async_fn_in_trait)]
pub trait Gatt {
    fn readable(&self, _path: Path) -> bool {
        false
    }
    async fn read(&self, _path: Path) -> Result<Vec<u8>> {
        Err(Error::Unsupported)
    }
    /// Wait for the underlying link to close (independent of subscriptions).
    async fn monitor_disconnected(&self) -> Result<()> {
        std::future::pending().await
    }
    fn indicates(&self, _path: Path) -> bool {
        false
    }
    async fn max_write_len(&self, _path: Path) -> Result<usize> {
        Ok(20)
    }
    async fn discover(&mut self) -> Result<Vec<Channel>>;
    /// Dropping this stream must revoke the notification subscription.
    async fn subscribe(&self, rx: Path) -> Result<impl Stream<Item = Result<Vec<u8>>> + '_>;
    async fn write(&self, tx: Path, data: &[u8], without_response: bool) -> Result<()>;
    async fn disconnect(self) -> Result<()>;
}
#[derive(Debug, PartialEq, Eq)]
pub enum ScanEnd {
    Cancelled,
    TimedOut,
    Ended,
}
/// Cancellation includes adapter initialization. A dropped sender cancels too.
/// Repeated advertisements update RSSI; consumers key by opaque device id.
pub async fn scan<B: BleBackend>(
    backend: &B,
    limit: Duration,
    stop: oneshot::Receiver<()>,
    mut found: impl FnMut(Advertisement<B::Id>),
) -> Result<ScanEnd> {
    tokio::select! {
        biased;
        _=stop=>Ok(ScanEnd::Cancelled),
        _=tokio::time::sleep(limit)=>Ok(ScanEnd::TimedOut),
        result=async {
            let stream=backend.advertisements().await?;
            tokio::pin!(stream);
            while let Some(ad)=stream.next().await {
                found(ad);
                tokio::task::yield_now().await;
            }
            Ok(ScanEnd::Ended)
        }=>result,
    }
}
async fn bounded<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    timeout(LIMIT, future)
        .await
        .map_err(|_| Error::Operation("BLE timeout".into()))?
}
pub async fn discover<B: BleBackend>(backend: &B, id: &B::Id) -> Result<Vec<Channel>> {
    let mut conn = bounded(backend.connect(id)).await?;
    let channels = bounded(conn.discover()).await;
    let closed = bounded(conn.disconnect()).await;
    let channels = channels?;
    closed?;
    Ok(channels)
}
fn validate<I>(channels: &[Channel], cfg: &BleConfig<I>) -> Result<()> {
    for path in [cfg.rx, cfg.tx] {
        let mut matches = channels.iter().filter(|c| c.path == path);
        let Some(c) = matches.next() else {
            return Err(Error::InvalidConfiguration(
                "missing GATT characteristic".into(),
            ));
        };
        let writable = if cfg.without_response {
            c.write_without_response
        } else {
            c.write
        };
        if matches.next().is_some()
            || (path == cfg.rx && !c.notify)
            || (path == cfg.tx && !writable)
        {
            return Err(Error::InvalidConfiguration(
                "ambiguous or incompatible GATT characteristic".into(),
            ));
        }
    }
    Ok(())
}

// Keep draining notifications while a write is pending. Downstream Subscribers
// still uses unbounded queues; bounding those requires a shared loss policy.
// The caller retains the sole strong token until the acknowledgement deadline.
// Late dequeues must never submit an expired write to a later connection.
struct ExplicitWrite {
    path: Path,
    without: bool,
    deadline: Instant,
    permit: std::sync::Weak<()>,
}
impl ExplicitWrite {
    fn active(&self) -> bool {
        self.permit.strong_count() != 0 && Instant::now() < self.deadline
    }
}
struct Write {
    explicit: Option<ExplicitWrite>,
    session_mode: Option<WriteMode>,
    session: Option<(flume::Sender<driver::Notice>, RequestId, SendRequest)>,
    bytes: Vec<u8>,
    ack: Option<mpsc::Sender<Result<()>>>,
}
impl Write {
    fn complete(&mut self, result: Result<()>) {
        if let Some((tx, id, request)) = self.session.take() {
            let _ = tx.send(driver::Notice::Written(id, request, result.clone()));
        }
        if let Some(tx) = self.ack.take() {
            let _ = tx.send(result);
        }
    }
}
impl Drop for Write {
    fn drop(&mut self) {
        self.complete(Err(Error::NotOpen));
    }
}
enum Work {
    Write(Write),
    StandardRead(RequestId, Path),
    Notify(lease::Notify),
    #[cfg(windows)]
    Read(lease::Read),
}
impl Work {
    fn into_write(self) -> Write {
        match self {
            Self::Write(write) => write,
            Self::StandardRead(..) => unreachable!("failed enqueue was a write"),
            Self::Notify(_) => unreachable!("failed enqueue was a write"),
            #[cfg(windows)]
            Self::Read(_) => unreachable!("failed enqueue was a write"),
        }
    }
}
struct Worker {
    cancel: Option<oneshot::Sender<()>>,
    commands: channel::Sender<Work>,
    task: thread::JoinHandle<Result<()>>,
}
#[derive(Clone, Default)]
struct Output {
    catalog: SharedCatalog,
    primary_only: bool,
    standard: Vec<Path>,
    rx: std::sync::Arc<std::sync::atomic::AtomicU64>,
    tx: std::sync::Arc<std::sync::atomic::AtomicU64>,
    packets: Subscribers<DataPacket>,
    events: Subscribers<TransportEvent>,
    session: Option<flume::Sender<driver::Notice>>,
}
impl Output {
    fn packet(&self, direction: Direction, path: Path, payload: Vec<u8>) {
        match direction {
            Direction::Rx => &self.rx,
            Direction::Tx => &self.tx,
        }
        .fetch_add(payload.len() as u64, std::sync::atomic::Ordering::Relaxed);
        if direction == Direction::Rx
            && let Some(sender) = &self.session
        {
            let _ = sender.send(driver::Notice::GattRx(path, payload.clone()));
        }
        self.packets.publish(&DataPacket {
            timestamp: Instant::now(),
            direction,
            payload,
        });
    }
}
fn report_optional_read(error: &Error) {
    use janus_core::diagnostic::{self as d, Domain, Operation, Severity};
    let mut incident = error.diagnostic(Domain::Ble, Operation::Read);
    incident.severity = Severity::Warn;
    d::report(incident);
}
async fn serve<C: Gatt, I>(
    conn: &mut C,
    cfg: &BleConfig<I>,
    commands: &mut channel::Receiver<Work>,
    ready: &mut Option<mpsc::Sender<Result<()>>>,
    out: &Output,
    port: &std::sync::Arc<Port>,
    reopened: bool,
) -> Result<()> {
    let mut discovered = bounded(conn.discover()).await?;
    if !reopened {
        validate(&discovered, cfg)?;
    }
    discovered.sort_by_key(|c| (c.path.service, c.path.characteristic));
    let mut catalog = Catalog {
        port: Some(port.clone()),
        ..Catalog::default()
    };
    for group in discovered.chunk_by(|a, b| a.path == b.path) {
        if let [single] = group {
            catalog.channels.push(*single);
            #[cfg(windows)]
            if conn.readable(single.path) {
                catalog.readable.push(single.path);
            }
        } else if group.iter().any(|c| c.notify) {
            catalog.unavailable.push(group[0].path);
        }
    }
    if out.primary_only && !reopened {
        catalog.secondary_notify = catalog
            .channels
            .iter()
            .filter(|c| c.notify && c.path != cfg.rx)
            .map(|c| c.path)
            .collect();
    }
    // All subscriptions share a single opening budget. A failed optional
    // subscription remains visible as unavailable, never as active.
    let deadline = tokio::time::Instant::now() + LIMIT;
    let mut rx = futures_util::stream::SelectAll::new();
    let paths = std::iter::once(cfg.rx)
        .filter(|_| !reopened)
        .chain(
            catalog
                .channels
                .iter()
                .filter(|c| c.notify && (reopened || c.path != cfg.rx))
                .map(|c| c.path),
        )
        .collect::<Vec<_>>();
    for path in paths {
        if path != cfg.rx
            && (out.primary_only
                || out.session.is_none()
                || tokio::time::Instant::now() >= deadline)
        {
            catalog.fail(path);
            continue;
        }
        let sub = tokio::time::timeout_at(deadline, conn.subscribe(path))
            .await
            .map_err(|_| Error::Operation("BLE subscription timeout".into()))
            .and_then(|r| r);
        match sub {
            Ok(stream) => {
                let stream =
                    futures_util::stream::unfold(Some(Box::pin(stream)), move |next| async move {
                        let mut stream = next?;
                        let item = stream.next().await;
                        let next = matches!(item, Some(Ok(_))).then_some(stream);
                        Some(((path, item), next))
                    });
                rx.push(Box::pin(stream));
            }
            Err(e) if !reopened && path == cfg.rx => return Err(e),
            Err(_) => catalog.fail(path),
        }
    }
    let mut limits = std::collections::HashMap::new();
    let query_until = deadline.min(tokio::time::Instant::now() + Duration::from_millis(250));
    for c in &catalog.channels {
        if c.write || c.write_without_response {
            let len = if tokio::time::Instant::now() < query_until {
                tokio::time::timeout_at(query_until, conn.max_write_len(c.path))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or(20)
            } else {
                20
            };
            limits.insert(c.path, len);
        }
    }
    catalog.standard_enabled = !out.primary_only && !reopened && !out.standard.is_empty();
    if catalog.standard_enabled {
        catalog.standard_readable = catalog
            .channels
            .iter()
            .filter(|c| out.standard.contains(&c.path) && conn.readable(c.path))
            .map(|c| c.path)
            .collect();
    }
    let initial_reads = catalog.standard_readable.clone();
    port.configure(&catalog.channels, limits, |p| conn.indicates(p));
    *out.catalog.lock() = catalog;
    if !reopened {
        out.events.publish(&TransportEvent::Open);
    }
    ready
        .take()
        .unwrap()
        .send(Ok(()))
        .map_err(|_| Error::NotOpen)?;
    // Preserve a single write future across all incoming notifications.
    // Dropping this future cancels the pending acknowledgement exactly once.
    let (notify_tx, mut notify_rx) = channel::channel(1);
    let mut secondary = futures_util::stream::FuturesUnordered::new();
    let writer = async {
        // Initial reads are finite and share the ordered native I/O lane; RX notifications continue polling.
        let initial_deadline = tokio::time::Instant::now() + LIMIT;
        for path in initial_reads {
            if port.leased() {
                break;
            }
            let result = tokio::time::timeout_at(initial_deadline, conn.read(path))
                .await
                .map_err(|_| {
                    Error::Operation("BLE initial read did not settle; reconnect the device".into())
                })?;
            match result {
                Ok(bytes) if bytes.len() <= 512 => out.packet(Direction::Rx, path, bytes),
                Ok(_) => {
                    report_optional_read(&Error::Operation("GATT value exceeds 512 bytes".into()))
                }
                Err(e) => report_optional_read(&e),
            }
            if tokio::time::Instant::now() >= initial_deadline {
                break;
            }
        }
        while let Some(work) = commands.recv().await {
            let mut req = match work {
                Work::Write(write) => write,
                Work::StandardRead(id, path) => {
                    let result = if reopened
                        || port.leased()
                        || !out.catalog.lock().standard_readable.contains(&path)
                    {
                        Err(Error::Unsupported)
                    } else {
                        match timeout(LIMIT, conn.read(path)).await {
                            Ok(result) => result.and_then(|bytes| {
                                if bytes.len() > 512 {
                                    return Err(Error::Operation(
                                        "GATT value exceeds 512 bytes".into(),
                                    ));
                                }
                                out.packet(Direction::Rx, path, bytes);
                                Ok(())
                            }),
                            Err(_) => {
                                let error = Error::Operation(
                                    "BLE read did not settle; reconnect the device".into(),
                                );
                                if let Some(sender) = &out.session {
                                    let _ = sender.send(driver::Notice::ReadCompleted(
                                        id,
                                        Err(error.clone()),
                                    ));
                                }
                                return Err(error);
                            }
                        }
                    };
                    if let Some(sender) = &out.session {
                        let _ = sender.send(driver::Notice::ReadCompleted(id, result));
                    }
                    continue;
                }
                Work::Notify(mut notify) => {
                    if reopened
                        || port.leased()
                        || !out.catalog.lock().secondary_notify.contains(&notify.path)
                    {
                        let _ = notify.ready.try_send(Err(Error::Unsupported));
                        continue;
                    }
                    if Instant::now() >= notify.deadline {
                        let _ = notify
                            .ready
                            .try_send(Err(Error::Operation("BLE notification timeout".into())));
                        continue;
                    }
                    if !matches!(
                        notify.stop.try_recv(),
                        Err(oneshot::error::TryRecvError::Empty)
                    ) {
                        continue;
                    }
                    let timeout = || Error::Operation("BLE notification timeout".into());
                    let native_limit = tokio::time::Instant::now() + LIMIT;
                    let setup = conn.subscribe(notify.path);
                    tokio::pin!(setup);
                    let sub = tokio::select! {
                        biased;
                        _ = &mut notify.stop => None,
                        _ = tokio::time::sleep_until(notify.deadline.into()) => {
                            let _ = notify.ready.try_send(Err(timeout()));
                            None
                        }
                        result = &mut setup => Some(result),
                    };
                    let stream = match sub {
                        Some(Ok(stream)) if Instant::now() < notify.deadline => stream,
                        Some(Ok(_)) => {
                            let _ = notify.ready.try_send(Err(timeout()));
                            continue;
                        }
                        Some(Err(err)) => {
                            let _ = notify.ready.try_send(Err(err));
                            continue;
                        }
                        None => {
                            // If the native operation was submitted, let it finish
                            // so its stream guard can revoke the CCCD subscription.
                            if tokio::time::timeout_at(native_limit, &mut setup)
                                .await
                                .is_err()
                            {
                                return Err(Error::Operation(
                                    "BLE notification setup did not settle; reconnect the device"
                                        .into(),
                                ));
                            }
                            continue;
                        }
                    };
                    // The subscription is established in the ordered writer.
                    // Poll its independent RX stream in the actor, not in the writer.
                    let task = async move {
                        if notify.ready.try_send(Ok(())).is_err() {
                            return;
                        }
                        tokio::pin!(stream);
                        loop {
                            tokio::select! {
                                biased;
                                _ = &mut notify.stop => break,
                                item = stream.next() => match item {
                                    Some(Ok(_)) if notify.packets.len() >= 64 => {
                                        let _ = notify.packets.try_send(Err(Error::Operation("BLE notification queue overflow".into())));
                                        break;
                                    }
                                    Some(Ok(bytes)) if bytes.len() <= 512 => {
                                        if notify.packets.try_send(Ok(bytes)).is_err() { break; }
                                    }
                                    Some(Ok(_)) => {
                                        let _ = notify.packets.try_send(Err(Error::Operation("BLE notification exceeds 512 bytes".into())));
                                        break;
                                    }
                                    Some(Err(err)) => { let _ = notify.packets.try_send(Err(err)); break; }
                                    None => break,
                                }
                            }
                        }
                    };
                    // Reservation guarantees at most one queued/active stream.
                    if notify_tx.try_send(task).is_err() {
                        return Err(Error::QueueFull);
                    }
                    continue;
                }
                #[cfg(windows)]
                Work::Read(mut read) => {
                    let exact = discovered.iter().filter(|c| c.path == read.path).count() == 1
                        && conn.readable(read.path);
                    if reopened || port.leased() || !exact {
                        read.settle(Err(Error::Unsupported));
                    } else if read.claim() {
                        // Do not issue a second native operation merely because
                        // the caller timed out. Keep polling this exact WinRT
                        // future with RX notifications until it settles.
                        let native_limit = tokio::time::Instant::now() + LIMIT;
                        let started = conn.read(read.path);
                        tokio::pin!(started);
                        let outcome = tokio::select! {
                            biased;
                            result=&mut started=>Some(result),
                            _=tokio::time::sleep_until(read.deadline.into())=>None,
                        };
                        match outcome {
                            Some(result) => read.settle(if Instant::now() >= read.deadline {
                                Err(lease::read_timeout())
                            } else {
                                result.and_then(|bytes| {
                                    if bytes.len() <= 512 {
                                        Ok(bytes)
                                    } else {
                                        Err(Error::Operation("GATT value exceeds 512 bytes".into()))
                                    }
                                })
                            }),
                            None => {
                                read.complete(Err(lease::read_timeout()));
                                if tokio::time::timeout_at(native_limit, &mut started)
                                    .await
                                    .is_err()
                                {
                                    return Err(Error::Operation(
                                        "BLE read did not settle; reconnect the device".into(),
                                    ));
                                }
                            }
                        }
                    }
                    tokio::task::yield_now().await;
                    continue;
                }
            };
            let (path, without_response) = if let Some(explicit) = &req.explicit {
                if !explicit.active() {
                    req.complete(Err(Error::NotOpen));
                    continue;
                }
                (explicit.path, explicit.without)
            } else {
                if reopened || port.leased() {
                    req.complete(Err(Error::Operation("GATT busy".into())));
                    continue;
                }
                let path = req
                    .session
                    .as_ref()
                    .and_then(|(_, _, r)| Path::from_route(&r.route))
                    .unwrap_or(cfg.tx);
                let without_response = if let Some(mode) = req.session_mode {
                    let exact = req
                        .session
                        .as_ref()
                        .and_then(|(_, _, r)| Path::from_route(&r.route));
                    let mut matches = discovered.iter().filter(|c| c.path == path);
                    if exact != Some(path)
                        || !matches.next().is_some_and(|c| mode.supports(c))
                        || matches.next().is_some()
                    {
                        req.complete(Err(Error::Unsupported));
                        continue;
                    }
                    mode == WriteMode::WithoutResponse
                } else if path == cfg.tx {
                    cfg.without_response
                } else if let Some(c) = discovered
                    .iter()
                    .find(|c| c.path == path && (c.write || c.write_without_response))
                {
                    !c.write
                } else {
                    req.complete(Err(Error::Unsupported));
                    continue;
                };
                (path, without_response)
            };
            let write = conn.write(path, &req.bytes, without_response);
            let result = if let Some(explicit) = &req.explicit {
                tokio::time::timeout_at(explicit.deadline.into(), write)
                    .await
                    .unwrap_or_else(|_| Err(Error::Operation("BLE write timeout".into())))
            } else {
                bounded(write).await
            };
            if result.is_ok() && req.explicit.is_none() {
                out.packet(Direction::Tx, path, std::mem::take(&mut req.bytes));
            }
            req.complete(result.clone());
            result?;
            tokio::task::yield_now().await;
        }
        Ok(())
    };
    tokio::pin!(writer);

    loop {
        tokio::select! {
            biased;

            result = &mut writer => return result,
            Some(task) = notify_rx.recv() => secondary.push(task),
            _ = secondary.next(), if !secondary.is_empty() => {},
            packet = rx.next() => {
                let (path,item)=packet.ok_or_else(||Error::Operation("BLE disconnected".into()))?;
                match item {
                    Some(Ok(bytes))=>{if !port.dispatch(path,&bytes)? && !reopened {out.packet(Direction::Rx,path,bytes)}},
                    _ if path!=cfg.rx && !port.watching(path) =>out.catalog.lock().fail(path),
                    Some(Err(e))=>return Err(e),
                    None=>return Err(Error::Operation("BLE disconnected".into())),
                }
            }
        }
    }
}
pub struct BleTransport<B: BleBackend = NativeBle> {
    backend: std::sync::Arc<B>,
    cfg: BleConfig<B::Id>,
    worker: Option<Worker>,
    out: Output,
}
impl<B: BleBackend> BleTransport<B> {
    pub fn with_standard_gatt(mut self, routes: Vec<Path>) -> Self {
        self.out.standard = routes;
        self
    }
    pub fn primary_only(mut self) -> Self {
        self.out.primary_only = true;
        self
    }
    pub fn stats(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        (self.out.rx.load(Relaxed), self.out.tx.load(Relaxed))
    }
    /// Request cancellation without joining. Keep draining until Disconnected.
    pub fn request_close(&mut self) {
        if let Some(cancel) = self.worker.as_mut().and_then(|w| w.cancel.take()) {
            let _ = cancel.send(());
        }
    }
    /// Shutdown-only escape hatch: cancel and leave the bounded GATT cleanup
    /// to its existing worker. No join or teardown result; use close for both.
    pub fn abandon(mut self) {
        self.request_close();
        drop(self.worker.take());
    }

    pub fn new(backend: B, cfg: BleConfig<B::Id>) -> Self {
        Self {
            backend: std::sync::Arc::new(backend),
            cfg,
            worker: None,
            out: Output::default(),
        }
    }
}
impl<B: BleBackend> BleTransport<B> {
    /// Queue a write without blocking the caller. At most one write is active
    /// and one queued. Closing cancels outstanding acknowledgements; a native
    /// write already submitted to the OS cannot be recalled.
    pub fn begin_send(&self, data: &[u8]) -> Result<mpsc::Receiver<Result<()>>> {
        let w = self
            .worker
            .as_ref()
            .filter(|w| w.cancel.is_some())
            .ok_or(Error::NotOpen)?;
        let (tx, rx) = mpsc::channel();
        w.commands
            .try_send(Work::Write(Write {
                explicit: None,
                session_mode: None,
                bytes: data.to_vec(),
                ack: Some(tx),
                session: None,
            }))
            .map_err(|e| match e {
                channel::error::TrySendError::Full(_) => {
                    Error::Operation("BLE write queue full".into())
                }
                channel::error::TrySendError::Closed(_) => Error::NotOpen,
            })?;
        Ok(rx)
    }
}
impl<B: BleBackend> Transport for BleTransport<B> {
    fn open(&mut self) -> Result<()> {
        if let Some(w) = &self.worker {
            if !w.task.is_finished() {
                return Err(Error::AlreadyOpen);
            }
            let _ = self.close();
        }
        let (commands, rx) = channel::channel(1);
        let (cancel, stop) = oneshot::channel();
        let (tx, ready) = mpsc::channel();
        let backend = self.backend.clone();
        let queue = commands.clone();
        let cfg = self.cfg.clone();
        let out = self.out.clone();
        let task = thread::Builder::new()
            .name("janus-ble".into())
            .spawn(move || {
                let mut signal = Some(tx);
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| Error::OpenFailed(e.to_string()))
                    .and_then(|rt| {
                        rt.block_on(lease::run(
                            &*backend,
                            cfg,
                            (queue, rx),
                            stop,
                            &mut signal,
                            &out,
                        ))
                    });
                if let Some(tx) = signal {
                    let _ = tx.send(result.clone());
                } else {
                    if let Err(e) = &result {
                        out.events.publish(&TransportEvent::Error(e.clone()));
                    }
                    out.events.publish(&TransportEvent::Disconnected {
                        reason: result
                            .as_ref()
                            .err()
                            .map(ToString::to_string)
                            .unwrap_or_else(|| "closed".into()),
                    });
                    if let Some(sender) = &out.session {
                        let _ = sender.send(driver::Notice::End(result.clone()));
                    }
                }
                result
            })
            .map_err(|e| Error::OpenFailed(e.to_string()))?;
        self.worker = Some(Worker {
            commands,
            task,
            cancel: Some(cancel),
        });
        let result = ready
            .recv()
            .unwrap_or_else(|_| Err(Error::OpenFailed("BLE worker exited".into())));
        if result.is_err() {
            let _ = self.close();
        }
        result
    }
    fn send(&mut self, data: &[u8]) -> Result<()> {
        let rx = self.begin_send(data)?;
        rx.recv().map_err(|_| Error::NotOpen)?
    }
    fn close(&mut self) -> Result<()> {
        if let Some(Worker {
            commands,
            task,
            cancel,
        }) = self.worker.take()
        {
            if let Some(cancel) = cancel {
                let _ = cancel.send(());
            }
            drop(commands);
            task.join()
                .map_err(|_| Error::Operation("BLE worker panicked".into()))??;
        }
        Ok(())
    }
    fn subscribe(&self) -> mpsc::Receiver<DataPacket> {
        self.out.packets.subscribe()
    }
    fn subscribe_events(&self) -> mpsc::Receiver<TransportEvent> {
        self.out.events.subscribe()
    }
}
impl<B: BleBackend> Drop for BleTransport<B> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl<B: BleBackend> From<BleTransport<B>> for Session {
    fn from(mut transport: BleTransport<B>) -> Self {
        let rx = Route::Gatt {
            service: transport.cfg.rx.service,
            characteristic: transport.cfg.rx.characteristic,
        };
        let tx = Route::Gatt {
            service: transport.cfg.tx.service,
            characteristic: transport.cfg.tx.characteristic,
        };
        let catalog = transport.out.catalog.clone();
        let mut session = Session::new(
            Capabilities {
                boundary: Boundary::Notification,
                rx: rx.clone(),
                tx,
                topics: false,
            },
            move |commands, out| {
                let (notice_tx, notice_rx) = driver::notice_channel();
                transport.out.session = Some(notice_tx);
                transport.open()?;
                out.opened();
                driver::run_with(
                    &mut transport,
                    commands,
                    notice_rx,
                    out,
                    rx.clone(),
                    |t, id, request, out, intent| {
                        let worker = t.worker.as_ref().ok_or(Error::NotOpen)?;
                        if t.out
                            .catalog
                            .lock()
                            .port
                            .as_ref()
                            .is_some_and(|p| p.leased())
                        {
                            out.sent(id, request, Err(Error::Operation("GATT busy".into())));
                            return Ok(());
                        }
                        let write = Write {
                            explicit: None,
                            session_mode: match intent {
                                driver::WriteIntent::Default => None,
                                driver::WriteIntent::Gatt(mode) => Some(mode),
                            },
                            bytes: request.payload.to_vec(),
                            ack: None,
                            session: Some((t.out.session.as_ref().unwrap().clone(), id, request)),
                        };
                        if let Err(e) = worker.commands.try_send(Work::Write(write)) {
                            let (write, error) = match e {
                                channel::error::TrySendError::Full(w) => (w, Error::QueueFull),
                                channel::error::TrySendError::Closed(w) => (w, Error::NotOpen),
                            };
                            let mut write = write.into_write();
                            let (_, id, request) = write.session.take().unwrap();
                            out.sent(id, request, Err(error));
                        }
                        Ok(())
                    },
                    |t, id, path, out| {
                        let result = t.worker.as_ref().ok_or(Error::NotOpen).and_then(|w| {
                            w.commands
                                .try_send(Work::StandardRead(id, path))
                                .map_err(|e| match e {
                                    channel::error::TrySendError::Full(_) => Error::QueueFull,
                                    channel::error::TrySendError::Closed(_) => Error::NotOpen,
                                })
                        });
                        if let Err(error) = result {
                            out.completed(id, Err(error));
                        }
                    },
                )
            },
        );
        session.gatt = Some(catalog);
        session
    }
}

#[cfg(test)]
mod tests;
