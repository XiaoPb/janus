//! A live Lua role may change only its one frozen RX topic on a transient,
//! run-owned MQTT session. Transport events settle the exact submitted request.
use super::*;
use flume::Sender;
use janus_transports::mqtt::MqttQos;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Subscribe(MqttQos),
    Unsubscribe,
}

pub(super) type Reply = Sender<Result<Option<MqttQos>, &'static str>>;
pub(super) struct Queued(pub Action, pub Instant, pub Reply);

struct Pending {
    call: Queued,
    id: u64,
    granted: Option<MqttQos>,
}

pub(super) struct MqttControl {
    pub topic: String,
    retire: Arc<AtomicBool>,
    pub subscribed: bool,
    queued: Option<Queued>,
    pending: Option<Pending>,
    pub poisoned: bool,
}

impl MqttControl {
    pub fn new(topic: String, retire: Arc<AtomicBool>) -> Self {
        Self {
            topic,
            retire,
            subscribed: true,
            queued: None,
            pending: None,
            poisoned: false,
        }
    }

    pub fn busy(&self) -> bool {
        self.queued.is_some() || self.pending.is_some()
    }

    pub fn queue(&mut self, call: Queued) {
        self.queued = Some(call);
    }

    pub fn drive(
        &mut self,
        app: &mut AppService,
        key: SessionKey,
        now: Instant,
        active: bool,
    ) -> Result<(), String> {
        if self.poisoned
            || self
                .pending
                .as_ref()
                .is_some_and(|p| now >= p.call.1 || !active)
        {
            self.poisoned = true;
            if let Some(p) = self.pending.take() {
                let _ = p.call.2.try_send(Err("timeout"));
            }
            let _ = app.request_disconnect(key);
            return Err("MQTT control could not be confirmed".into());
        }
        let Some(call) = self.queued.take() else {
            return Ok(());
        };
        if now >= call.1 {
            let _ = call.2.try_send(Err("timeout"));
            return Ok(());
        }
        if !active || call.2.is_disconnected() || !app.lua_mqtt_control_owned(key) {
            let _ = call.2.try_send(Err("permission_denied"));
            return Ok(());
        }
        let control = match call.0 {
            Action::Subscribe(qos) if !self.subscribed => {
                crate::Control::MqttSubscribe(self.topic.clone(), qos)
            }
            Action::Unsubscribe if self.subscribed => {
                crate::Control::Unsubscribe(self.topic.clone())
            }
            Action::Subscribe(_) => {
                let _ = call.2.try_send(Err("already_subscribed"));
                return Ok(());
            }
            Action::Unsubscribe => {
                let _ = call.2.try_send(Err("not_subscribed"));
                return Ok(());
            }
        };
        match app.execute(key, control) {
            Ok(id) => {
                self.pending = Some(Pending {
                    id,
                    call,
                    granted: None,
                })
            }
            Err(_) => {
                let _ = call.2.try_send(Err("subscription_unavailable"));
            }
        }
        Ok(())
    }

    pub fn granted(&mut self, id: u64, qos: MqttQos) {
        if let Some(p) = self.pending.as_mut().filter(|p| p.id == id)
            && (!matches!(p.call.0, Action::Subscribe(wanted) if qos <= wanted)
                || p.granted.replace(qos).is_some())
        {
            self.poisoned = true;
        }
    }

    /// True means the ordered UNSUBACK made any queued old packets obsolete.
    pub fn completed(
        &mut self,
        id: u64,
        result: &Result<(), janus_transports::TransportError>,
        now: Instant,
        active: bool,
    ) -> bool {
        if !self.pending.as_ref().is_some_and(|p| p.id == id) {
            return false;
        }
        let p = self.pending.take().expect("matching control");
        if self.poisoned || now >= p.call.1 || !active {
            self.poisoned = true;
            let _ = p.call.2.try_send(Err("timeout"));
            return false;
        }
        let mut clear = false;
        let result = if let Err(error) = result {
            if matches!(
                error,
                janus_transports::TransportError::Io(std::io::ErrorKind::PermissionDenied, _)
            ) && p.granted.is_none()
            {
                Err("subscription_rejected")
            } else {
                self.poisoned = true;
                Err("subscription_unconfirmed")
            }
        } else {
            match p.call.0 {
                Action::Subscribe(_) => match p.granted {
                    Some(qos) => {
                        self.subscribed = true;
                        Ok(Some(qos))
                    }
                    None => {
                        self.poisoned = true;
                        Err("missing_suback")
                    }
                },
                Action::Unsubscribe => {
                    self.subscribed = false;
                    clear = true;
                    Ok(None)
                }
            }
        };
        let _ = p.call.2.try_send(result);
        clear
    }
}

impl Drop for MqttControl {
    fn drop(&mut self) {
        if self.pending.is_some() || self.poisoned {
            self.retire.store(true, Ordering::Release);
        }
    }
}
