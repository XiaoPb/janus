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
    commands: channel::Sender<Write>,
    requests: channel::UnboundedSender<Request>,
    busy: AtomicBool,
    retired: AtomicBool,
    expected: AtomicBool,
    state: Mutex<State>,
}
impl Port {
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
impl Session {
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
        let port = self
            .gatt
            .as_ref()
            .and_then(|c| c.lock().port.clone())
            .ok_or(Error::NotOpen)?;
        if port.commands.is_closed() || port.retired.load(Ordering::Acquire) {
            return Err(Error::NotOpen);
        }
        port.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Operation("GATT busy".into()))?;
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
            .try_send(Write {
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
            })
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
    (tx, mut commands): (channel::Sender<Write>, channel::Receiver<Write>),
    mut cancel: oneshot::Receiver<()>,
    ready: &mut Option<mpsc::Sender<Result<()>>>,
    out: &Output,
) -> Result<()> {
    let (requests, mut control) = channel::unbounded_channel();
    let port = Arc::new(Port {
        commands: tx,
        requests,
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
            requests,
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
