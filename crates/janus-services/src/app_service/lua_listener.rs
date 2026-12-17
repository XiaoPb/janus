//! Explicit, run-owned TCP listeners. A Lua caller can name a frozen
//! host grant, but it cannot supply a bind address or select a raw session ID.
use super::{
    AppService, ServiceMode,
    network::{ListenerStartReason, LuaAcceptedSocket, LuaPreparedTcpPeer},
};
use crate::{SessionKey, automation::ExternalHost};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

type Outcome<T> = Result<T, &'static str>;
const INVALID: &str = "invalid TCP listener grant";
const UNAVAILABLE: &str = "TCP listener unavailable";
const CANCELLED: &str = "TCP listener run ended";
const TIMEOUT: &str = "TCP accept timeout";
const ACCEPT_FAILED: &str = "TCP accept failed";
const MAX_GRANTS: usize = 4;

struct Run {
    cancel: Arc<AtomicBool>,
    stopped: AtomicBool,
    deadline: Instant,
}

impl Run {
    fn active(&self) -> bool {
        !self.cancel.load(Ordering::Acquire)
            && !self.stopped.load(Ordering::Acquire)
            && Instant::now() < self.deadline
    }
}

#[derive(Default)]
pub(super) struct Leases {
    service: Arc<()>,
    listeners: HashMap<u64, Weak<Run>>,
}

impl AppService {
    /// Reap on the ordinary non-timer tick as well as transport dispatch:
    /// an idle listener has no transport wake notification of its own.
    pub(crate) fn reap_lua_tcp_listeners(&mut self) -> bool {
        let expired: Vec<_> = self
            .lua_tcp_leases
            .listeners
            .iter()
            .filter(|(_, owner)| !owner.upgrade().is_some_and(|run| run.active()))
            .map(|(id, _)| *id)
            .collect();
        for id in &expired {
            self.lua_tcp_leases.listeners.remove(id);
            let _ = self.stop_lua_tcp_listener(*id);
        }
        !expired.is_empty()
    }
}

/// A fully adopted TCP peer. The host bridge is already reserved on this exact
/// epoch and cannot be independently used with another device.
pub struct LuaTcpPeer {
    pub key: SessionKey,
    pub endpoint: SocketAddr,
    pub host: ExternalHost,
}

enum Grant {
    Frozen(SocketAddr),
    Listening(Listener),
    Spent,
}

struct Listener {
    id: u64,
    address: SocketAddr,
    accept: Option<Accept>,
}

struct Accept {
    deadline: Instant,
    prepared: Option<flume::Receiver<Outcome<LuaPreparedTcpPeer>>>,
}

/// Host-side authorization frozen for a single script run. The caller keeps
/// this object on the app side, not inside the script worker.
pub struct LuaTcpListeners {
    grants: HashMap<String, Grant>,
    run: Arc<Run>,
    service: Option<Arc<()>>,
}

fn concrete(addr: SocketAddr) -> bool {
    let ip = addr.ip().to_canonical();
    !(ip.is_unspecified() || ip.is_multicast() || ip == std::net::Ipv4Addr::BROADCAST)
}

fn bind_error(reason: ListenerStartReason) -> &'static str {
    match reason {
        ListenerStartReason::AddressInUse => "TCP listener address already in use",
        ListenerStartReason::AddressUnavailable => "TCP listener address unavailable",
        ListenerStartReason::PermissionDenied => "TCP listener permission denied",
        ListenerStartReason::Capacity => "TCP listener capacity reached",
        ListenerStartReason::InvalidAddress | ListenerStartReason::InvalidPort => INVALID,
        _ => UNAVAILABLE,
    }
}

impl LuaTcpListeners {
    pub fn new(
        grants: Vec<(String, SocketAddr)>,
        cancel: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Outcome<Self> {
        if grants.len() > MAX_GRANTS {
            return Err(INVALID);
        }
        let run = Arc::new(Run {
            cancel,
            stopped: AtomicBool::new(false),
            deadline,
        });
        if !run.active() {
            return Err(CANCELLED);
        }
        let mut aliases = HashMap::with_capacity(grants.len());
        for (alias, addr) in grants {
            if alias.is_empty()
                || alias.len() > 64
                || alias.trim() != alias
                || alias.chars().any(char::is_control)
                || !concrete(addr)
                || aliases.insert(alias, Grant::Frozen(addr)).is_some()
            {
                return Err(INVALID);
            }
        }
        Ok(Self {
            grants: aliases,
            run,
            service: None,
        })
    }

    fn check_service(&self, app: &AppService) -> Outcome<()> {
        if app.mode != ServiceMode::Hardware
            || self
                .service
                .as_ref()
                .is_some_and(|id| !Arc::ptr_eq(id, &app.lua_tcp_leases.service))
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn check_active(&self, app: &AppService) -> Outcome<()> {
        self.check_service(app)?;
        if self.run.active() {
            Ok(())
        } else {
            Err(CANCELLED)
        }
    }

    fn check_owner(app: &AppService, run: &Arc<Run>, id: u64) -> Outcome<()> {
        if app
            .lua_tcp_leases
            .listeners
            .get(&id)
            .and_then(Weak::upgrade)
            .is_some_and(|current| Arc::ptr_eq(&current, run))
        {
            Ok(())
        } else {
            Err(UNAVAILABLE)
        }
    }

    fn listener(&mut self, app: &AppService, alias: &str) -> Outcome<&mut Listener> {
        self.check_service(app)?;
        let Some(Grant::Listening(listener)) = self.grants.get_mut(alias) else {
            return Err(UNAVAILABLE);
        };
        Self::check_owner(app, &self.run, listener.id)?;
        Ok(listener)
    }

    /// Start the exact pre-approved bind only. A saved port of zero is an
    /// explicit OS-assigned port grant, and the return value is the actual bind.
    pub fn listen(&mut self, app: &mut AppService, alias: &str) -> Outcome<SocketAddr> {
        self.check_active(app)?;
        let grant = self.grants.get_mut(alias).ok_or(INVALID)?;
        let addr = match grant {
            Grant::Listening(listener) => {
                Self::check_owner(app, &self.run, listener.id)?;
                return Ok(listener.address);
            }
            Grant::Frozen(addr) => *addr,
            Grant::Spent => return Err(UNAVAILABLE),
        };
        let bound = app.start_lua_tcp_listener(addr).map_err(bind_error)?;
        if !self.run.active() {
            let _ = app.stop_lua_tcp_listener(bound.id);
            return Err(CANCELLED);
        }
        self.service
            .get_or_insert_with(|| app.lua_tcp_leases.service.clone());
        app.lua_tcp_leases
            .listeners
            .insert(bound.id, Arc::downgrade(&self.run));
        *grant = Grant::Listening(Listener {
            id: bound.id,
            address: bound.endpoint,
            accept: None,
        });
        Ok(bound.endpoint)
    }

    /// Start one accept request. The originally authorized deadline cannot be
    /// extended by polling or repeating begin while it is pending.
    pub fn begin_accept(
        &mut self,
        app: &AppService,
        alias: &str,
        deadline: Instant,
    ) -> Outcome<()> {
        self.check_active(app)?;
        let deadline = deadline.min(self.run.deadline);
        if deadline <= Instant::now() {
            return Err(TIMEOUT);
        }
        let listener = self.listener(app, alias)?;
        if listener.accept.is_some() {
            return Err("TCP accept already pending");
        }
        listener.accept = Some(Accept {
            deadline,
            prepared: None,
        });
        Ok(())
    }

    /// Perform at most one nonblocking socket accept per call. Transport
    /// startup runs on an off-UI worker; a late handoff will never attach.
    pub fn poll_accept(
        &mut self,
        app: &mut AppService,
        alias: &str,
    ) -> Outcome<Option<LuaTcpPeer>> {
        self.check_service(app)?;
        if !self.run.active() {
            self.shutdown(app);
            return Err(CANCELLED);
        }
        let run = self.run.clone();
        let listener = self.listener(app, alias)?;
        let mut accept = listener.accept.take().ok_or("TCP accept not started")?;
        if Instant::now() >= accept.deadline {
            return Err(TIMEOUT);
        }
        let Some(rx) = &accept.prepared else {
            if let Some(socket) = app.accept_lua_tcp_socket(listener.id)? {
                accept.prepared = Some(prepare(socket, Arc::downgrade(&run), accept.deadline)?);
            }
            listener.accept = Some(accept);
            return Ok(None);
        };
        let ready = match rx.try_recv() {
            Ok(result) => result?,
            Err(flume::TryRecvError::Empty) => {
                listener.accept = Some(accept);
                return Ok(None);
            }
            Err(flume::TryRecvError::Disconnected) => return Err(ACCEPT_FAILED),
        };
        if !run.active() || Instant::now() >= accept.deadline {
            // Closing the prepared socket on the app side requests nonblocking
            // device shutdown but never produces a SessionKey.
            return Err(TIMEOUT);
        }
        let (peer, host) = app.attach_lua_tcp_peer(listener.id, ready)?;
        if !run.active() || Instant::now() >= accept.deadline {
            let _ = app.close_lua_tcp_peer(listener.id, peer.session);
            return Err(TIMEOUT);
        }
        Ok(Some(LuaTcpPeer {
            key: peer.session,
            endpoint: peer.endpoint,
            host,
        }))
    }

    /// Abandon a pending accept without stopping the listener or other peers.
    pub fn cancel_accept(&mut self, app: &AppService, alias: &str) -> Outcome<()> {
        self.listener(app, alias)?.accept.take();
        Ok(())
    }

    pub fn close_peer(
        &mut self,
        app: &mut AppService,
        alias: &str,
        key: SessionKey,
    ) -> Outcome<()> {
        let listener = self.listener(app, alias)?;
        app.close_lua_tcp_peer(listener.id, key)
    }

    pub fn close_listener(&mut self, app: &mut AppService, alias: &str) -> Outcome<()> {
        let listener = self.listener(app, alias)?;
        let id = listener.id;
        self.grants.insert(alias.to_owned(), Grant::Spent);
        app.lua_tcp_leases.listeners.remove(&id);
        app.stop_lua_tcp_listener(id).map_err(|_| UNAVAILABLE)
    }

    pub fn shutdown(&mut self, app: &mut AppService) {
        if self.check_service(app).is_err() {
            return;
        }
        self.run.stopped.store(true, Ordering::Release);
        self.grants.clear();
        app.reap_lua_tcp_listeners();
    }
}

fn prepare(
    socket: LuaAcceptedSocket,
    run: Weak<Run>,
    deadline: Instant,
) -> Outcome<flume::Receiver<Outcome<LuaPreparedTcpPeer>>> {
    let (tx, rx) = flume::bounded(0);
    let active = move || run.upgrade().is_some_and(|run| run.active()) && Instant::now() < deadline;
    thread::Builder::new()
        .name("janus-lua-tcp-accept".into())
        .spawn(move || {
            if !active() || tx.is_disconnected() {
                return;
            }
            let mut result = socket.prepare().map_err(|_| ACCEPT_FAILED);
            while active() {
                let wait = deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(20));
                match tx.send_timeout(result, wait) {
                    Err(flume::SendTimeoutError::Timeout(pending)) => result = pending,
                    _ => break,
                }
            }
        })
        .map_err(|_| ACCEPT_FAILED)?;
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppEventKind, EventFilter, TransportState};
    use std::{
        io::{self, Read, Write},
        net::{Ipv4Addr, TcpListener, TcpStream},
    };

    const WAIT: Duration = Duration::from_secs(3);

    fn local() -> SocketAddr {
        (Ipv4Addr::LOCALHOST, 0).into()
    }

    fn approved(aliases: &[&str]) -> LuaTcpListeners {
        LuaTcpListeners::new(
            aliases
                .iter()
                .map(|name| (name.to_string(), local()))
                .collect(),
            Arc::new(AtomicBool::new(false)),
            Instant::now() + Duration::from_secs(10),
        )
        .unwrap()
    }

    fn eventually<T>(mut attempt: impl FnMut() -> Option<T>) -> T {
        let end = Instant::now() + WAIT;
        loop {
            if let Some(value) = attempt() {
                return value;
            }
            assert!(Instant::now() < end, "TCP listener fixture timed out");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn connect(addr: SocketAddr) -> TcpStream {
        let peer = TcpStream::connect_timeout(&addr, WAIT).unwrap();
        peer.set_read_timeout(Some(WAIT)).unwrap();
        peer.set_write_timeout(Some(WAIT)).unwrap();
        peer
    }

    fn accept(run: &mut LuaTcpListeners, app: &mut AppService, alias: &str) -> LuaTcpPeer {
        run.begin_accept(app, alias, Instant::now() + WAIT).unwrap();
        eventually(|| run.poll_accept(app, alias).unwrap())
    }

    fn read_exact_host(host: &mut ExternalHost, size: usize) -> Vec<u8> {
        let mut buf = Vec::new();
        while buf.len() < size {
            let chunk = host.read(size - buf.len(), 500).unwrap();
            assert!(!chunk.is_empty(), "accepted peer banner missing");
            buf.extend(chunk);
        }
        buf
    }

    #[test]
    fn frozen_bind_listener_scope_and_global_capacity() {
        let mut app = AppService::new();
        let mut denied = approved(&["not-opened"]);
        assert!(denied.listen(&mut app, "127.0.0.1:5555").is_err());
        assert!(app.lua_tcp_leases.listeners.is_empty());
        let occupied = TcpListener::bind(local()).unwrap();
        let endpoint = occupied.local_addr().unwrap();
        let mut exact = LuaTcpListeners::new(
            vec![("pinned".into(), endpoint)],
            Arc::new(AtomicBool::new(false)),
            Instant::now() + WAIT,
        )
        .unwrap();
        assert_eq!(
            exact.listen(&mut app, "pinned"),
            Err("TCP listener address already in use")
        );
        drop(occupied);
        assert_eq!(exact.listen(&mut app, "pinned"), Ok(endpoint));
        assert_eq!(exact.listen(&mut app, "pinned"), Ok(endpoint));
        let ids = &app.lua_tcp_leases.listeners;
        assert_eq!(ids.len(), 1);
        let owned = *ids.keys().next().unwrap();
        assert!(app.stop_tcp_listener(owned).is_err());
        assert!(app.poll_tcp_listener(owned).is_err());

        let mut another_service = AppService::new();
        assert!(exact.listen(&mut another_service, "pinned").is_err());
        assert!(
            exact
                .close_listener(&mut another_service, "pinned")
                .is_err()
        );
        let manual = app.start_tcp_listener(local()).unwrap();
        let mut more = approved(&["two", "three", "too-many"]);
        more.listen(&mut app, "two").unwrap();
        more.listen(&mut app, "three").unwrap();
        assert_eq!(
            more.listen(&mut app, "too-many"),
            Err("TCP listener capacity reached")
        );
        assert!(more.close_listener(&mut app, "pinned").is_err());
        more.shutdown(&mut app);
        exact.close_listener(&mut app, "pinned").unwrap();
        assert!(exact.listen(&mut app, "pinned").is_err());
        assert!(app.tcp_listener_status(manual.id).is_some());
        app.stop_tcp_listener(manual.id).unwrap();
    }

    #[test]
    fn exact_peers_keep_immediate_banner_and_stop_cascades_only_owned_rows() {
        let mut app = AppService::new();
        let manual = app.start_tcp_listener(local()).unwrap();
        let manual_client = connect(manual.endpoint);
        let manual_peer = eventually(|| app.poll_tcp_listener(manual.id).unwrap().pop());
        let mut run = approved(&["first", "other"]);
        let first_addr = run.listen(&mut app, "first").unwrap();
        let other_addr = run.listen(&mut app, "other").unwrap();

        let mut remote_a = connect(first_addr);
        remote_a.write_all(b"hello-A").unwrap();
        let a = accept(&mut run, &mut app, "first");
        let mut remote_b = connect(first_addr);
        remote_b.write_all(b"hello-B").unwrap();
        let b = accept(&mut run, &mut app, "first");
        let remote_other = connect(other_addr);
        let other = accept(&mut run, &mut app, "other");
        let (key_a, key_b, other_key) = (a.key, b.key, other.key);
        assert_eq!(a.endpoint, remote_a.local_addr().unwrap());
        assert_eq!(b.endpoint, remote_b.local_addr().unwrap());
        assert_ne!(key_a, key_b);
        assert!(app.live_device_identity(key_a).is_none());
        assert!(app.live_device_identity(key_b).is_none());
        assert!(run.close_peer(&mut app, "other", key_a).is_err());
        assert!(
            run.close_peer(&mut app, "first", manual_peer.session)
                .is_err()
        );
        let stale = SessionKey {
            epoch: key_a.epoch + 1,
            ..key_a
        };
        assert!(run.close_peer(&mut app, "first", stale).is_err());

        let script = thread::spawn(move || {
            let mut a = a.host;
            let mut b = b.host;
            assert_eq!(read_exact_host(&mut a, 7), b"hello-A");
            assert_eq!(read_exact_host(&mut b, 7), b"hello-B");
            assert!(a.read(8, 10).unwrap().is_empty());
            assert!(b.read(8, 10).unwrap().is_empty());
            assert!(a.send(b"to-A").is_ok());
            assert!(b.send(b"to-B").is_ok());
            a.finish(Ok(()));
            b.finish(Ok(()));
        });
        eventually(|| {
            app.pump();
            app.automation_tick_non_timers(Instant::now());
            script.is_finished().then_some(())
        });
        script.join().unwrap();
        let mut received = [0; 4];
        remote_a.read_exact(&mut received).unwrap();
        assert_eq!(&received, b"to-A");
        remote_b.read_exact(&mut received).unwrap();
        assert_eq!(&received, b"to-B");

        run.close_peer(&mut app, "first", key_a).unwrap();
        eventually(|| {
            app.pump();
            app.live_session(key_a).is_none().then_some(())
        });
        assert_eq!(app.live_session(key_b).unwrap().state, TransportState::Open);
        run.close_listener(&mut app, "first").unwrap();
        eventually(|| {
            app.pump();
            app.live_session(key_b).is_none().then_some(())
        });
        assert!(app.live_session(other_key).is_some());
        assert!(app.live_session(manual_peer.session).is_some());

        run.shutdown(&mut app);
        eventually(|| {
            app.pump();
            app.live_session(other_key).is_none().then_some(())
        });
        assert!(app.live_session(manual_peer.session).is_some());
        app.stop_tcp_listener(manual.id).unwrap();
        drop((other.host, manual_client, remote_other));
    }

    #[test]
    fn timeout_and_abandoned_preparation_do_not_adopt_a_peer() {
        let mut app = AppService::new();
        let mut run = approved(&["a"]);
        let addr = run.listen(&mut app, "a").unwrap();
        let events = app.subscribe(EventFilter::all().event_kind(AppEventKind::Connected));
        run.begin_accept(&app, "a", Instant::now() + WAIT).unwrap();
        assert!(run.begin_accept(&app, "a", Instant::now() + WAIT).is_err());
        let pending = run.listener(&app, "a").unwrap().accept.as_mut().unwrap();
        pending.deadline = Instant::now();
        assert!(matches!(run.poll_accept(&mut app, "a"), Err(TIMEOUT)));

        let mut unused = connect(addr);
        run.begin_accept(&app, "a", Instant::now() + WAIT).unwrap();
        // Accept has a socket but neither the app nor Lua has adopted the peer.
        assert!(run.poll_accept(&mut app, "a").unwrap().is_none());
        assert!(
            run.listener(&app, "a")
                .unwrap()
                .accept
                .as_ref()
                .unwrap()
                .prepared
                .is_some()
        );
        run.cancel_accept(&app, "a").unwrap();
        let mut byte = [0];
        let dismissed = unused.read(&mut byte);
        assert!(
            matches!(dismissed, Ok(0))
                || matches!(dismissed, Err(e) if e.kind() == io::ErrorKind::ConnectionReset)
        );
        app.pump();
        assert!(events.try_recv().is_err());

        let new_peer = connect(addr);
        let accepted = accept(&mut run, &mut app, "a");
        assert_eq!(accepted.endpoint, new_peer.local_addr().unwrap());
        run.shutdown(&mut app);
    }

    #[test]
    fn naturally_closed_peers_release_their_owned_handles_even_after_pruning() {
        let mut app = AppService::new();
        let mut run = approved(&["listener", "unrelated"]);
        let addr = run.listen(&mut app, "listener").unwrap();
        run.listen(&mut app, "unrelated").unwrap();
        let mut retired = None;
        for _ in 0..8 {
            let client = connect(addr);
            let peer = accept(&mut run, &mut app, "listener");
            if let Some(key) = retired.take() {
                // Accept pruned this retired endpoint from the live peer list.
                assert!(run.close_peer(&mut app, "unrelated", key).is_err());
                let stale_epoch = SessionKey {
                    epoch: key.epoch + 1,
                    ..key
                };
                assert!(run.close_peer(&mut app, "listener", stale_epoch).is_err());
                assert_eq!(run.close_peer(&mut app, "listener", key), Ok(()));
                assert_eq!(run.close_peer(&mut app, "listener", key), Ok(()));
                assert_eq!(
                    app.live_session(peer.key).unwrap().state,
                    TransportState::Open
                );
            }
            drop(client);
            eventually(|| {
                app.pump();
                app.live_session(peer.key).is_none().then_some(())
            });
            retired = Some(peer.key);
        }
        assert_eq!(
            run.close_peer(&mut app, "listener", retired.unwrap()),
            Ok(())
        );
        run.shutdown(&mut app);
    }

    #[test]
    fn peer_cap_does_not_adopt_a_ninth_socket_until_a_peer_retires() {
        let mut app = AppService::new();
        let mut run = approved(&["bounded"]);
        let addr = run.listen(&mut app, "bounded").unwrap();
        let mut eight = Vec::new();
        for _ in 0..super::super::network::TCP_LISTENER_MAX_PEERS {
            let client = connect(addr);
            let peer = accept(&mut run, &mut app, "bounded");
            assert_eq!(peer.endpoint, client.local_addr().unwrap());
            eight.push((client, peer));
        }
        let pending = connect(addr);
        run.begin_accept(&app, "bounded", Instant::now() + WAIT)
            .unwrap();
        assert!(matches!(
            run.poll_accept(&mut app, "bounded"),
            Err("TCP listener peer capacity reached")
        ));
        assert_eq!(
            app.tcp_listener_status(run.listener(&app, "bounded").unwrap().id)
                .unwrap()
                .peers
                .len(),
            eight.len()
        );
        let retired = eight[0].1.key;
        run.close_peer(&mut app, "bounded", retired).unwrap();
        eventually(|| {
            app.pump();
            app.live_session(retired).is_none().then_some(())
        });
        let admitted = accept(&mut run, &mut app, "bounded");
        assert_eq!(admitted.endpoint, pending.local_addr().unwrap());
        assert_ne!(retired, admitted.key);
        run.shutdown(&mut app);
    }

    #[test]
    fn cancelled_or_dropped_idle_listeners_reap_without_transport_wakeup() {
        let mut app = AppService::new();
        for drop_owner in [false, true] {
            let mut run = approved(&["idle"]);
            let addr = run.listen(&mut app, "idle").unwrap();
            let id = *app.lua_tcp_leases.listeners.keys().next().unwrap();
            if drop_owner {
                drop(run);
            } else {
                run.run.cancel.store(true, Ordering::Release);
            }
            assert!(app.automation_tick_non_timers(Instant::now()));
            assert!(app.tcp_listener_status(id).is_none());
            assert!(TcpListener::bind(addr).is_ok());
        }
    }
}
