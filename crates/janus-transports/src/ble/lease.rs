//! Exclusive, route-addressed operations on the existing GATT worker.
use super::*;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default)]
struct State {
    address: String,
    channels: Vec<Channel>,
    indicates: Vec<Path>,
    limits: HashMap<Path, usize>,
    taps: HashMap<Path, channel::Sender<Vec<u8>>>,
    fault: Option<String>,
}

enum Request {
    Reconnect(Option<String>, mpsc::Sender<Result<()>>),
    Release,
}
pub(super) struct Port {
    commands: channel::Sender<Work>,
    #[cfg(windows)]
    read_reserved: Arc<AtomicBool>,
    notify_reserved: Arc<AtomicBool>,
    requests: channel::UnboundedSender<Request>,
    busy: AtomicBool,
    retired: AtomicBool,
    expected: AtomicBool,
    state: Mutex<State>,
}
impl Port {
    #[cfg(all(test, windows))]
    pub(super) fn has_pending_read(&self) -> bool {
        self.read_reserved.load(Ordering::Acquire)
    }

    pub(super) fn leased(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }
    pub(super) fn configure(
        &self,
        channels: &[Channel],
        limits: HashMap<Path, usize>,
        indicates: impl Fn(Path) -> bool,
    ) {
        let mut state = self.state.lock();
        state.channels = channels.to_vec();
        state.indicates = channels
            .iter()
            .map(|c| c.path)
            .filter(|p| indicates(*p))
            .collect();
        state.limits = limits;
    }
    pub(super) fn watching(&self, path: Path) -> bool {
        self.state
            .lock()
            .taps
            .get(&path)
            .is_some_and(|t| !t.is_closed())
    }
    pub(super) fn dispatch(&self, path: Path, bytes: &[u8]) -> Result<bool> {
        if !self.leased() {
            return Ok(false);
        }
        let mut state = self.state.lock();
        let Some(tap) = state.taps.get(&path) else {
            return Ok(false);
        };
        if let Err(channel::error::TrySendError::Full(_)) = tap.try_send(bytes.to_vec()) {
            let error = Error::Operation("BLE notification queue overflow".into());
            state.fault = Some(error.to_string());
            state.taps.clear();
            return Err(error);
        }
        Ok(true)
    }
}
// The catalog outlives the worker. Make every outstanding reader observe EOF
// even if the owning session remains in the device manager.
struct Shutdown<'a>(&'a Port);
impl Drop for Shutdown<'_> {
    fn drop(&mut self) {
        self.0.retired.store(true, Ordering::Release);
        self.0.state.lock().taps.clear();
    }
}
pub struct GattLease(Arc<Port>);

#[cfg(windows)]
const QUEUED: u8 = 0;
#[cfg(windows)]
const STARTED: u8 = 1;
#[cfg(windows)]
const ABANDONED: u8 = 2;

#[cfg(windows)]
pub(super) fn read_timeout() -> Error {
    Error::Operation("BLE read timeout".into())
}

/// Private result from one uncached Windows GATT read, not receive traffic.
/// Dropping the object prevents an operation which the actor has not started.
#[cfg(windows)]
pub struct PendingGattRead {
    port: std::sync::Weak<Port>,
    state: Arc<std::sync::atomic::AtomicU8>,
    reply: flume::Receiver<Result<Vec<u8>>>,
    deadline: Instant,
}
#[cfg(windows)]
impl PendingGattRead {
    pub fn try_result(&mut self) -> Result<Option<Vec<u8>>> {
        if self
            .port
            .upgrade()
            .is_none_or(|p| p.retired.load(Ordering::Acquire))
        {
            self.abandon();
            return Err(Error::NotOpen);
        }
        match self.reply.try_recv() {
            Ok(value) => value.map(Some),
            Err(flume::TryRecvError::Disconnected) => Err(Error::NotOpen),
            Err(flume::TryRecvError::Empty) if Instant::now() >= self.deadline => {
                self.abandon();
                Err(read_timeout())
            }
            Err(flume::TryRecvError::Empty) => Ok(None),
        }
    }
    fn abandon(&self) {
        let _ = self
            .state
            .compare_exchange(QUEUED, ABANDONED, Ordering::AcqRel, Ordering::Acquire);
    }
}
#[cfg(windows)]
impl Drop for PendingGattRead {
    fn drop(&mut self) {
        self.abandon();
    }
}

#[cfg(windows)]
pub(super) struct Read {
    pub(super) path: Path,
    pub(super) deadline: Instant,
    state: Arc<std::sync::atomic::AtomicU8>,
    reserved: Option<Arc<AtomicBool>>,
    reply: Option<flume::Sender<Result<Vec<u8>>>>,
}
#[cfg(windows)]
impl Read {
    pub(super) fn claim(&mut self) -> bool {
        if Instant::now() >= self.deadline {
            self.settle(Err(read_timeout()));
            return false;
        }
        self.state
            .compare_exchange(QUEUED, STARTED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub(super) fn settle(&mut self, result: Result<Vec<u8>>) {
        if let Some(reserved) = self.reserved.take() {
            reserved.store(false, Ordering::Release);
        }
        self.complete(result);
    }
    pub(super) fn complete(&mut self, result: Result<Vec<u8>>) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.try_send(result);
        }
    }
}
#[cfg(windows)]
impl Drop for Read {
    fn drop(&mut self) {
        self.settle(Err(Error::NotOpen));
    }
}

/// Owns one private secondary notification stream; dropping it cancels setup
/// or unsubscribes an active stream without altering the primary RX path.
pub struct PendingGattNotifications {
    port: std::sync::Weak<Port>,
    ready: Option<flume::Receiver<Result<()>>>,
    packets: flume::Receiver<Result<Vec<u8>>>,
    stop: Option<oneshot::Sender<()>>,
}

impl PendingGattNotifications {
    pub fn try_ready(&mut self) -> Result<bool> {
        if self
            .port
            .upgrade()
            .is_none_or(|port| port.retired.load(Ordering::Acquire))
        {
            return Err(Error::NotOpen);
        }
        let Some(ready) = self.ready.as_ref() else {
            return Ok(true);
        };
        match ready.try_recv() {
            Ok(value) => {
                value?;
                self.ready = None;
                Ok(true)
            }
            Err(flume::TryRecvError::Empty) => Ok(false),
            Err(flume::TryRecvError::Disconnected) => Err(Error::NotOpen),
        }
    }

    pub fn try_next(&mut self) -> Result<Option<Vec<u8>>> {
        if !self.try_ready()? {
            return Ok(None);
        }
        match self.packets.try_recv() {
            Ok(value) => value.map(Some),
            Err(flume::TryRecvError::Empty) => Ok(None),
            Err(flume::TryRecvError::Disconnected) => Err(Error::NotOpen),
        }
    }
}

impl Drop for PendingGattNotifications {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

pub(super) struct Notify {
    pub(super) path: Path,
    pub(super) deadline: Instant,
    pub(super) stop: oneshot::Receiver<()>,
    pub(super) ready: flume::Sender<Result<()>>,
    pub(super) packets: flume::Sender<Result<Vec<u8>>>,
    reserved: Arc<AtomicBool>,
}
impl Drop for Notify {
    fn drop(&mut self) {
        self.reserved.store(false, Ordering::SeqCst);
    }
}

/// Capability for one explicitly approved secondary path on this exact worker.
/// No open, discovery, path changes, or permission expansion on use.
pub struct GattNotifyPermit {
    port: std::sync::Weak<Port>,
    path: Path,
}
impl GattNotifyPermit {
    pub fn path(&self) -> Path {
        self.path
    }
    pub fn begin(&self, deadline: Instant) -> Result<PendingGattNotifications> {
        let port = self.port.upgrade().ok_or(Error::NotOpen)?;
        notify_start(port, self.path, deadline)
    }
}

fn notify_start(
    port: Arc<Port>,
    path: Path,
    deadline: Instant,
) -> Result<PendingGattNotifications> {
    let now = Instant::now();
    if deadline <= now || deadline.saturating_duration_since(now) > LIMIT {
        return Err(Error::InvalidConfiguration(
            "invalid BLE notification deadline".into(),
        ));
    }
    if port.retired.load(Ordering::Acquire) {
        return Err(Error::NotOpen);
    }
    port.notify_reserved
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map_err(|_| Error::Operation("GATT notifications busy".into()))?;
    let (ready_tx, ready) = flume::bounded(1);
    // The extra slot is reserved for the terminal overflow error.
    let (send, packets) = flume::bounded(65);
    let (stop, cancel) = oneshot::channel();
    let work = Notify {
        path,
        deadline,
        stop: cancel,
        ready: ready_tx,
        packets: send,
        reserved: port.notify_reserved.clone(),
    };
    if port.busy.load(Ordering::SeqCst) {
        return Err(Error::Operation("GATT busy".into()));
    }
    port.commands
        .try_send(Work::Notify(work))
        .map_err(|e| match e {
            channel::error::TrySendError::Full(_) => Error::QueueFull,
            _ => Error::NotOpen,
        })?;
    Ok(PendingGattNotifications {
        port: Arc::downgrade(&port),
        ready: Some(ready),
        packets,
        stop: Some(stop),
    })
}

impl Session {
    /// Discovered secondary notification paths for explicitly primary-only sessions.
    pub fn ble_secondary_notify_paths(&self) -> Vec<Path> {
        self.gatt
            .as_ref()
            .map(|catalog| catalog.lock().secondary_notify.clone())
            .unwrap_or_default()
    }

    /// L2 must authorize the exact path and session epoch before admission.
    /// A single bounded private secondary stream is supported; this does
    /// not grant access to notifications on the primary or other UUIDs.
    pub fn begin_gatt_notifications(
        &self,
        path: Path,
        deadline: Instant,
    ) -> Result<PendingGattNotifications> {
        self.authorize_gatt_notifications(path)?.begin(deadline)
    }

    pub fn authorize_gatt_notifications(&self, path: Path) -> Result<GattNotifyPermit> {
        if crate::session::Transport::state(self) != crate::session::State::Open {
            return Err(Error::NotOpen);
        }
        let port = {
            let catalog = self.gatt.as_ref().ok_or(Error::Unsupported)?.lock();
            if !catalog.secondary_notify.contains(&path) {
                return Err(Error::Unsupported);
            }
            catalog.port.clone().ok_or(Error::NotOpen)?
        };
        Ok(GattNotifyPermit {
            port: Arc::downgrade(&port),
            path,
        })
    }
    /// Only unambiguous characteristics whose Windows backend advertises read.
    #[cfg(windows)]
    pub fn ble_readable_paths(&self) -> Vec<Path> {
        self.gatt
            .as_ref()
            .map(|catalog| catalog.lock().readable.clone())
            .unwrap_or_default()
    }

    /// Admit a private read for the exact full UUID path. The L2 caller must
    /// perform its own session/epoch/run and read authorization first.
    #[cfg(windows)]
    pub fn begin_gatt_read(&self, path: Path, deadline: Instant) -> Result<PendingGattRead> {
        if self.is_ble_monitor() {
            return Err(Error::Unsupported);
        }
        let now = Instant::now();
        if deadline <= now || deadline.saturating_duration_since(now) > LIMIT {
            return Err(Error::InvalidConfiguration(
                "invalid BLE read deadline".into(),
            ));
        }
        if crate::session::Transport::state(self) != crate::session::State::Open {
            return Err(Error::NotOpen);
        }
        let port = {
            let catalog = self.gatt.as_ref().ok_or(Error::Unsupported)?.lock();
            if !catalog.readable.contains(&path) {
                return Err(Error::Unsupported);
            }
            catalog.port.clone().ok_or(Error::NotOpen)?
        };
        if port.retired.load(Ordering::Acquire) || port.commands.is_closed() {
            return Err(Error::NotOpen);
        }
        // Pair the reservation and conflicting lease checks in the same
        // sequentially consistent order, including on weakly ordered CPUs.
        port.read_reserved
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| Error::Operation("GATT read busy".into()))?;
        let (tx, rx) = flume::bounded(1);
        let state = Arc::new(std::sync::atomic::AtomicU8::new(QUEUED));
        let read = Read {
            path,
            deadline,
            state: state.clone(),
            reserved: Some(port.read_reserved.clone()),
            reply: Some(tx),
        };
        if port.busy.load(Ordering::SeqCst) {
            return Err(Error::Operation("GATT busy".into()));
        }
        port.commands
            .try_send(Work::Read(read))
            .map_err(|e| match e {
                channel::error::TrySendError::Full(_) => Error::QueueFull,
                _ => Error::NotOpen,
            })?;
        Ok(PendingGattRead {
            port: Arc::downgrade(&port),
            state,
            reply: rx,
            deadline,
        })
    }
    pub fn ble_address(&self) -> Option<String> {
        let port = self.gatt.as_ref()?.lock().port.clone()?;
        let address = port.state.lock().address.clone();
        (!address.is_empty()).then_some(address)
    }
    pub fn gatt_busy(&self) -> bool {
        self.gatt
            .as_ref()
            .and_then(|c| c.lock().port.clone())
            .is_none_or(|p| p.leased() || p.retired.load(Ordering::Acquire))
    }
    pub fn lease_gatt(&self) -> Result<GattLease> {
        if !self.can_send() {
            return Err(Error::Unsupported);
        }
        let port = self
            .gatt
            .as_ref()
            .and_then(|c| c.lock().port.clone())
            .ok_or(Error::NotOpen)?;
        if port.commands.is_closed() || port.retired.load(Ordering::Acquire) {
            return Err(Error::NotOpen);
        }
        port.busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| Error::Operation("GATT busy".into()))?;
        if port.notify_reserved.load(Ordering::SeqCst) {
            port.busy.store(false, Ordering::Release);
            return Err(Error::Operation("GATT notifications busy".into()));
        }
        #[cfg(windows)]
        if port.read_reserved.load(Ordering::SeqCst) {
            port.busy.store(false, Ordering::Release);
            return Err(Error::Operation("GATT read busy".into()));
        }
        Ok(GattLease(port))
    }
}
impl Drop for GattLease {
    fn drop(&mut self) {
        self.0.state.lock().taps.clear();
        self.0.expected.store(false, Ordering::Release);
        let _ = self.0.requests.send(Request::Release);
        self.0.busy.store(false, Ordering::Release);
    }
}
impl GattLease {
    pub fn expect_disconnect(&self) {
        self.0.expected.store(true, Ordering::Release);
    }
    pub fn fault(&self) -> Option<String> {
        self.0.state.lock().fault.clone()
    }
    pub fn address(&self) -> String {
        self.0.state.lock().address.clone()
    }
    pub fn channel(&self, path: Path) -> Option<Channel> {
        self.0
            .state
            .lock()
            .channels
            .iter()
            .find(|c| c.path == path)
            .copied()
    }
    pub fn indicates(&self, path: Path) -> bool {
        self.0.state.lock().indicates.contains(&path)
    }
    pub fn max_write_len(&self, path: Path) -> Option<usize> {
        self.0.state.lock().limits.get(&path).copied()
    }
    pub fn subscribe(&self, path: Path) -> Result<channel::Receiver<Vec<u8>>> {
        if !self.channel(path).is_some_and(|c| c.notify) {
            return Err(Error::Unsupported);
        }
        let (tx, rx) = channel::channel(512);
        self.0.state.lock().taps.insert(path, tx);
        Ok(rx)
    }
    /// Called from a protocol worker, never from the UI thread.
    pub fn write(&self, path: Path, data: &[u8], response: Option<bool>) -> Result<()> {
        let c = self.channel(path).ok_or(Error::Unsupported)?;
        let without = !response.unwrap_or(!c.write_without_response);
        if (without && !c.write_without_response) || (!without && !c.write) {
            return Err(Error::Unsupported);
        }
        let (ack, rx) = mpsc::channel();
        let permit = Arc::new(());
        self.0
            .commands
            .try_send(Work::Write(Write {
                explicit: Some(ExplicitWrite {
                    path,
                    without,
                    permit: Arc::downgrade(&permit),
                    deadline: Instant::now() + LIMIT,
                }),
                session: None,
                session_mode: None,
                bytes: data.to_vec(),
                ack: Some(ack),
            }))
            .map_err(|e| match e {
                channel::error::TrySendError::Full(_) => Error::QueueFull,
                _ => Error::NotOpen,
            })?;
        rx.recv_timeout(LIMIT + Duration::from_secs(1))
            .map_err(|_| Error::Operation("BLE write timeout".into()))?
    }
    pub fn reconnect(&self, address: Option<String>) -> Result<()> {
        let (ack, rx) = mpsc::channel();
        self.0
            .requests
            .send(Request::Reconnect(address, ack))
            .map_err(|_| Error::NotOpen)?;
        rx.recv_timeout(LIMIT * 6)
            .map_err(|_| Error::Operation("BLE reconnect timeout".into()))?
    }
}
async fn resolve<B: BleBackend>(backend: &B, id: &B::Id, address: Option<String>) -> Result<B::Id> {
    let Some(address) = address.filter(|a| !a.eq_ignore_ascii_case(&backend.address(id))) else {
        return Ok(id.clone());
    };
    let ads = backend.advertisements().await?;
    tokio::pin!(ads);
    while let Some(ad) = ads.next().await {
        if address.eq_ignore_ascii_case(&backend.address(&ad.id)) {
            return Ok(ad.id);
        }
    }
    Err(Error::NotOpen)
}
pub(super) async fn run<B: BleBackend>(
    backend: &B,
    mut cfg: BleConfig<B::Id>,
    (tx, mut commands): (channel::Sender<Work>, channel::Receiver<Work>),
    mut cancel: oneshot::Receiver<()>,
    ready: &mut Option<mpsc::Sender<Result<()>>>,
    out: &Output,
) -> Result<()> {
    let (requests, mut control) = channel::unbounded_channel();
    let port = Arc::new(Port {
        commands: tx,
        #[cfg(windows)]
        read_reserved: Arc::new(AtomicBool::new(false)),
        requests,
        notify_reserved: Arc::new(AtomicBool::new(false)),
        busy: AtomicBool::new(false),
        retired: AtomicBool::new(false),
        expected: AtomicBool::new(false),
        state: Mutex::new(State::default()),
    });
    let _shutdown = Shutdown(&port);
    let mut reopened = false;
    let mut pending: Option<mpsc::Sender<Result<()>>> = None;
    loop {
        port.state.lock().address = backend.address(&cfg.id);
        let opening = tokio::select! {
            _=&mut cancel=>return Ok(()),
            result=bounded(backend.connect(&cfg.id))=>result,
        };
        let mut conn = match opening {
            Ok(c) => c,
            Err(e) => {
                if let Some(ack) = pending.take() {
                    let _ = ack.send(Err(e.clone()));
                }
                return Err(e);
            }
        };
        let (mut result, mut request, closing) = {
            let signal = if reopened { &mut pending } else { &mut *ready };
            let active = serve(&mut conn, &cfg, &mut commands, signal, out, &port, reopened);
            tokio::pin!(active);
            loop {
                tokio::select! {
                    _=&mut cancel=>break (Ok(()),None,true),
                    result=&mut active=>break (result,None,false),
                    Some(cmd)=control.recv()=>match cmd{
                        Request::Release if reopened=>break (Ok(()),None,true),
                        Request::Release=>continue,
                        req=>break (Ok(()),Some(req),false),
                    },
                }
            }
        };

        port.retired.store(true, Ordering::Release);
        let closed = bounded(conn.disconnect()).await;
        if closing {
            return result.and(closed);
        }
        if let Some(ack) = pending.take() {
            if result.is_ok() {
                result = Err(Error::NotOpen);
            }
            let _ = ack.send(result.clone());
            return result;
        }
        if request.is_none()
            && port.leased()
            && port.expected.load(Ordering::Acquire)
            && port.state.lock().fault.is_none()
        {
            request = tokio::select! {
                _=&mut cancel=>None,
                req=control.recv()=>req,
                _=tokio::time::sleep(LIMIT*4)=>None,
            };
        }
        let Some(Request::Reconnect(address, ack)) = request else {
            return result.and(closed);
        };
        port.expected.store(false, Ordering::Release);
        pending = Some(ack);
        reopened = true;
        cfg.id = tokio::select! {
            _=&mut cancel=>return Err(Error::NotOpen),
            next=bounded(resolve(backend,&cfg.id,address))=>next?,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queued_writes_expire_with_their_waiter_or_deadline() {
        let token = Arc::new(());
        let mut write = ExplicitWrite {
            path: Path {
                service: 1,
                characteristic: 2,
            },
            without: true,
            deadline: Instant::now(),
            permit: Arc::downgrade(&token),
        };
        assert!(!write.active());
        write.deadline = Instant::now() + LIMIT;
        assert!(write.active());
        drop(token);
        assert!(!write.active());
    }
    #[test]
    fn overflow_fails_the_lease_instead_of_silently_dropping_an_ack() {
        let (commands, _) = channel::channel(1);
        let (requests, _) = channel::unbounded_channel();
        let port = Arc::new(Port {
            commands,
            #[cfg(windows)]
            read_reserved: Arc::new(AtomicBool::new(false)),
            requests,
            notify_reserved: Arc::new(AtomicBool::new(false)),
            busy: AtomicBool::new(true),
            retired: AtomicBool::new(false),
            expected: AtomicBool::new(false),
            state: Mutex::new(State::default()),
        });
        let path = Path {
            service: 1,
            characteristic: 2,
        };
        port.configure(
            &[Channel {
                path,
                notify: true,
                write: false,
                write_without_response: false,
            }],
            HashMap::new(),
            |_| false,
        );
        let lease = GattLease(port.clone());
        let mut receiver = lease.subscribe(path).unwrap();
        for _ in 0..receiver.capacity() {
            assert!(port.dispatch(path, &[1]).unwrap());
        }
        assert!(port.dispatch(path, &[2]).is_err());
        assert!(lease.fault().unwrap().contains("overflow"));
        assert!(receiver.is_closed());
        assert_eq!(receiver.try_recv(), Ok(vec![1]));
    }
}
