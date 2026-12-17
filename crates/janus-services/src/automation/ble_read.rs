//! Read a single already-authorized GATT characteristic without a notification,
//! receive counter or packet being produced by the read itself.
use super::*;
use crate::ble::{Path, PendingGattRead};

pub(super) type Reply = flume::Sender<Result<Vec<u8>, &'static str>>;

pub(super) struct Call {
    path: Path,
    deadline: Instant,
    reply: Reply,
    pending: Option<PendingGattRead>,
}

impl Call {
    pub(super) fn new(path: Path, deadline: Instant, reply: Reply) -> Self {
        Self {
            path,
            deadline,
            reply,
            pending: None,
        }
    }

    pub(super) fn owns_busy(
        &self,
        switch: Option<&Path>,
        app: &AppService,
        key: SessionKey,
    ) -> bool {
        self.pending.is_some()
            && switch == Some(&self.path)
            && app.lua_ble_read_ready(key, self.path)
    }

    /// False = retain pending for the next application tick. Never block or
    /// drain the subscription events to retrieve a direct read result.
    pub(super) fn poll(
        &mut self,
        permitted: Option<&Path>,
        app: &AppService,
        key: SessionKey,
    ) -> bool {
        if self.reply.is_disconnected() {
            return true;
        }
        if Instant::now() >= self.deadline {
            let _ = self.reply.try_send(Err("timeout"));
            return true;
        }
        if permitted != Some(&self.path) || !app.lua_ble_read_ready(key, self.path) {
            let _ = self.reply.try_send(Err("permission_denied"));
            return true;
        }
        if self.pending.is_none() {
            match app.lua_begin_ble_read(key, self.path, self.deadline) {
                Ok(ticket) => self.pending = Some(ticket),
                Err(e) => {
                    let _ = self.reply.try_send(Err(e));
                    return true;
                }
            }
        }
        match self.pending.as_mut().unwrap().try_result() {
            Ok(None) => false,
            Ok(Some(value)) => {
                let reply = if Instant::now() >= self.deadline {
                    Err("timeout")
                } else if !app.lua_ble_read_ready(key, self.path) {
                    Err("permission_denied")
                } else if value.len() > WINDOW {
                    Err("response_too_large")
                } else {
                    Ok(value)
                };
                let _ = self.reply.try_send(reply);
                true
            }
            Err(_) => {
                let result = if Instant::now() >= self.deadline {
                    "timeout"
                } else {
                    "read_failed"
                };
                let _ = self.reply.try_send(Err(result));
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_unpermitted_and_abandoned_calls_do_not_dispatch() {
        let app = AppService::new();
        let session = SessionKey {
            session_id: 1,
            epoch: 2,
        };
        let path = Path {
            service: 1,
            characteristic: 4,
        };
        let (reply, recv) = flume::bounded(1);
        let mut call = Call::new(path, Instant::now(), reply);
        assert!(call.poll(Some(&path), &app, session));
        assert_eq!(recv.try_recv(), Ok(Err("timeout")));
        let (reply, recv) = flume::bounded(1);
        let mut call = Call::new(path, Instant::now() + Duration::from_secs(1), reply);
        assert!(call.poll(Some(&path), &app, session));
        assert_eq!(recv.try_recv(), Ok(Err("permission_denied")));
        drop(recv);
        assert!(call.poll(Some(&path), &app, session));
    }

    #[test]
    fn host_uses_exact_enabled_read_path_or_refuses_before_enqueue() {
        let (_, mut host) = super::super::Bridge::new();
        let path = Path {
            service: 7,
            characteristic: 2,
        };
        assert_eq!(
            host.read_ble_characteristic(path, 100),
            Err("permission_denied".into())
        );
    }
}
