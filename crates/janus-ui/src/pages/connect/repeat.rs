//! Session-owned repeat tool. Native dispatch is driven by timer deadlines.
use super::*;
use crate::Route;
use gpui_kit::component::input::NumberInput;

const INTERVAL_WIDTH: f32 = 104.;
fn interval(value: &str) -> Option<Duration> {
    let ms = value.parse::<u64>().ok()?;
    (10..=60_000)
        .contains(&ms)
        .then(|| Duration::from_millis(ms))
}

pub(super) struct Run {
    live: Option<Live>,
    due: Instant,
    every: Duration,
    text: String,
    epoch: u64,
    id: u64,
    route: usize,
    applied: String,
    hex: bool,
    encoding: TerminalEncoding,
    eol: usize,
    command: bool,
    qos: u8,
    retain: bool,
}

impl Run {
    pub(super) fn start(s: &Session, text: &str, value: &str, now: Instant) -> Option<Self> {
        s.validated_payload(s.epoch, text).ok()?;
        Self::schedule(s, text, value, now)
    }
    fn schedule(s: &Session, text: &str, value: &str, now: Instant) -> Option<Self> {
        let every = interval(value)?;
        Some(Self {
            live: None,
            due: now + every,
            every,
            text: text.into(),
            epoch: s.epoch,
            id: s.id,
            route: s.route,
            applied: s.applied.clone(),
            hex: s.send_hex,
            encoding: s.effective_encoding(),
            eol: s.eol,
            command: s.command,
            qos: s.publish_qos,
            retain: s.retain,
        })
    }
    pub(super) fn matches(&self, s: &Session, text: &str) -> bool {
        s.can_send()
            && self.id == s.id
            && self.epoch == s.epoch
            && self.text == text
            && self.route == s.route
            && self.applied == s.applied
            && self.hex == s.send_hex
            && (self.hex || self.encoding == s.effective_encoding())
            && self.eol == s.eol
            && self.command == s.command
            && self.qos == s.publish_qos
            && self.retain == s.retain
    }
    fn poll(&mut self, s: &mut Session, text: &str, now: Instant, stamp: u64) -> bool {
        if !self.matches(s, text) {
            return false;
        }
        if now < self.due {
            return true;
        }
        // Rebase after a stall: never replay missed ticks in a burst.
        self.due = now + self.every;
        if let Err(e) = s.send(self.epoch, &self.text, stamp) {
            s.error = e;
            return false;
        }
        !s.simulate_timeout
    }
}
use janus_services::{
    AppService, Direction, SendRequest, SessionKey, TransportEvent, TransportState,
};

#[cfg(test)]
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

struct Live {
    run_id: u64,
    _owner: std::sync::Arc<()>,
    submitted: u64,
    key: SessionKey,
    request: SendRequest,
    json: bool,
    pending: Option<(u64, Instant)>,
}

fn destination(
    s: &Session,
    topic: &str,
    text: &str,
) -> Result<(janus_services::Route, bool, bool), &'static str> {
    match (s.kind, &s.network) {
        ("uart", None) => Ok((janus_services::Route::Default, false, false)),
        (_, Some(link)) => {
            let (key, route, retain, json) =
                link.repeat_destination(s.kind, topic)
                    .ok_or(if s.kind == "mqtt" {
                        "发布主题不能为空或包含通配符"
                    } else {
                        "会话或发送目标未就绪"
                    })?;
            if key.session_id != s.id
                || key.epoch != s.epoch
                || (s.kind == "mqtt" && s.publish_qos != 0)
            {
                return Err("会话或发送目标未就绪");
            }
            if json && serde_json::from_str::<serde_json::Value>(text).is_err() {
                return Err("无效 JSON / Invalid JSON");
            }
            Ok((route, retain, json))
        }
        _ => Err("会话或发送目标未就绪"),
    }
}

impl Run {
    fn start_live(
        s: &Session,
        text: &str,
        interval: &str,
        topic: &str,
        now: Instant,
        service: &mut AppService,
    ) -> Option<Self> {
        if !s.hardware {
            return None;
        }
        let key = service.session_key(s.id)?;
        if service.live_session(key)?.state != TransportState::Open
            || (s.kind != "uart" && s.epoch != key.epoch)
        {
            return None;
        }
        let (route, retain, json) = destination(s, topic, text).ok()?;
        let mut run = Self::schedule(s, text, interval, now)?;
        let mut request =
            SendRequest::bytes(s.validated_payload_for_topic(s.epoch, text, topic).ok()?);
        request.route = route;
        request.retain = retain;
        let run_id = service
            .automation_start(key, request.clone(), run.every, None, false, now)
            .ok()?;
        run.live = Some(Live {
            run_id,
            _owner: service.automation_quick_owner(key, run_id)?,
            submitted: 0,
            key,
            request,
            json,
            pending: None,
        });
        Some(run)
    }

    fn poll_live(
        &mut self,
        s: &mut Session,
        text: &str,
        topic: &str,
        service: &AppService,
    ) -> bool {
        if !self.matches(s, text) || !s.hardware {
            return false;
        }
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        if service
            .live_session(live.key)
            .is_none_or(|l| l.state != TransportState::Open)
            || destination(s, topic, text)
                .ok()
                .is_none_or(|(route, retain, json)| {
                    route != live.request.route
                        || retain != live.request.retain
                        || json != live.json
                })
        {
            return false;
        }
        let Some(snapshot) = service
            .automation_snapshot(live.key)
            .filter(|s| s.id == live.run_id)
        else {
            return false;
        };
        if snapshot.submitted > live.submitted {
            live.submitted = snapshot.submitted;
            s.remember_sent(&self.text);
        }
        live.pending = snapshot.pending;
        if snapshot.error.is_some() {
            s.error = "循环发送失败 / Repeat send failed";
        }
        snapshot.active()
    }

    fn observe(&mut self, key: SessionKey, event: &TransportEvent) -> bool {
        let Some(live) = self.live.as_mut().filter(|l| l.key == key) else {
            return true;
        };
        match event {
            TransportEvent::Data {
                packet,
                request_id: Some(id),
            } if packet.direction == Direction::Tx => {
                let Some((_, deadline)) = live.pending.filter(|(request, _)| request == id) else {
                    return true;
                };
                // The event pump may be delayed. Compare wire completion, not UI drain time.
                if packet.timestamp >= deadline {
                    return false;
                }
                live.pending = None;
                true
            }
            TransportEvent::SendFailed { request_id, .. } => !live
                .pending
                .is_some_and(|(request, _)| request == *request_id),
            TransportEvent::Error(_) | TransportEvent::Closing | TransportEvent::Closed { .. } => {
                false
            }
            _ => true,
        }
    }
}

pub(super) fn stop_for_mqtt_recovery(
    repeat: &mut Option<Run>,
    key: SessionKey,
    service: &mut AppService,
    now: Instant,
) {
    let Some(live) = repeat
        .as_ref()
        .and_then(|run| run.live.as_ref())
        .filter(|live| live.key == key)
    else {
        return;
    };
    // Cancel the exact service run while it still has its UI owner.
    service.automation_stop(key, live.run_id, now);
    *repeat = None;
}

impl DeviceWorkspace {
    /// Only a late completion of the exact pending write is distinct from
    /// generic transport SendFailed/Error notices. Stale owners never report.
    pub(crate) fn repeat_timeout_notice(
        &self,
        key: SessionKey,
        event: &TransportEvent,
    ) -> Option<(crate::operation_notice::NoticeScope, String)> {
        let TransportEvent::Data {
            packet,
            request_id: Some(id),
        } = event
        else {
            return None;
        };
        if packet.direction != Direction::Tx {
            return None;
        }
        let live = self
            .fields
            .get(&key.session_id)?
            .repeat
            .as_ref()?
            .live
            .as_ref()?;
        if live.key != key
            || !live
                .pending
                .is_some_and(|(request, deadline)| request == *id && packet.timestamp >= deadline)
        {
            return None;
        }
        let session = self.mock.sessions.get(&key.session_id)?;
        let route = Route::ALL
            .into_iter()
            .find(|route| route.key() == session.workspace_kind())?;
        Some((
            crate::operation_notice::NoticeScope::Tab(route, key.session_id),
            "循环发送超时 / Repeat send timed out".into(),
        ))
    }

    pub(crate) fn observe_repeat(&mut self, key: SessionKey, event: &TransportEvent) -> bool {
        let Some(f) = self.fields.get_mut(&key.session_id) else {
            return false;
        };
        if f.repeat
            .as_mut()
            .is_some_and(|run| !run.observe(key, event))
        {
            f.repeat = None;
            if let Some(s) = self.mock.sessions.get_mut(&key.session_id) {
                match event {
                    TransportEvent::Data { .. } => s.error = "循环发送超时 / Repeat send timed out",
                    TransportEvent::SendFailed { .. } | TransportEvent::Error(_)
                        if s.kind == "uart" =>
                    {
                        s.error = "循环发送失败 / Repeat send failed";
                    }
                    _ => {}
                }
            }
            return true;
        }
        false
    }
}

impl JanusApp {
    /// Hidden native Mock smoke: navigating away must not retarget or stop a run.
    pub(crate) fn smoke_repeat_navigation(&mut self, window: &mut Window, cx: &mut Cx<'_>) {
        self.goto(Route::Uart);
        assert!(self.devices_ui.smoke_open_session("uart", window, cx));
        let id = self.devices_ui.active_tab("uart").unwrap();
        let start = Instant::now();
        let fields = self.devices_ui.fields.get_mut(&id).unwrap();
        let session = &self.devices_ui.mock.sessions[&id];
        let before = session.tx;
        fields.draft.update(cx, |input, cx| {
            input.set_value("fixture", window, cx);
        });
        fields.repeat = Run::start(session, "fixture", "100", start);
        assert!(fields.repeat.is_some());
        self.devices_ui.select_tab("uart", None);
        self.goto(Route::Home);
        self.devices_ui
            .poll_repeats(start + Duration::from_millis(100), cx);
        assert!(self.devices_ui.mock.sessions[&id].tx > before);
        assert!(self.devices_ui.fields[&id].repeat.is_some());
        self.goto(Route::Uart);
        self.devices_ui.select_tab("uart", Some(id));
        let next = self.devices_ui.mock.sessions[&id].tx;
        self.devices_ui
            .poll_repeats(start + Duration::from_millis(200), cx);
        assert!(self.devices_ui.mock.sessions[&id].tx > next);
        self.devices_ui.fields.get_mut(&id).unwrap().repeat = None;
    }

    pub(super) fn live_repeat_action(
        &mut self,
        id: u64,
        epoch: u64,
        a: Action,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let kind = self.route.key();
        let ui = &mut self.devices_ui;
        if self.searching
            || ui.active_terminal_id(kind) != Some(id)
            || (kind == "uart" && self.live_tab != Some(id))
        {
            return;
        }
        let Some(s) = ui
            .mock
            .sessions
            .get(&id)
            .filter(|s| s.hardware && s.kind == kind && s.epoch == epoch && s.panel.is_none())
        else {
            return;
        };
        if !matches!(a, Action::StartRepeat) {
            if matches!(a, Action::Repeat | Action::StopRepeat)
                && let Some(live) = ui
                    .fields
                    .get(&id)
                    .and_then(|f| f.repeat.as_ref())
                    .and_then(|run| run.live.as_ref())
            {
                self.service
                    .automation_stop(live.key, live.run_id, Instant::now());
            }
            ui.action(id, epoch, a, w, cx);
            return;
        }
        let Some(f) = ui
            .fields
            .get_mut(&id)
            .filter(|f| f.repeat_open && f.repeat.is_none())
        else {
            return;
        };
        if f.draft.read(cx).is_composing() {
            return;
        }
        f.repeat = Run::start_live(
            s,
            &f.draft.read(cx).value(),
            &f.interval.read(cx).value(),
            &f.config.read(cx).value(),
            Instant::now(),
            &mut self.service,
        );
        f.repeat_open = f.repeat.is_none();
        if f.repeat.is_none() {
            self.report_operation_error(
                crate::operation_notice::NoticeScope::Window(w.window_handle()),
                if self.language == Language::English {
                    "Cannot start repeat send; check input and connection"
                } else {
                    "无法启动循环发送，请检查输入和连接"
                },
            );
        }
    }

    pub(crate) fn validate_live_repeats(&mut self, cx: &Cx<'_>) -> bool {
        let ui = &mut self.devices_ui;
        let mut changed = false;
        let mut notices = Vec::new();
        for (&id, f) in &mut ui.fields {
            let Some(run) = &mut f.repeat else { continue };
            // Navigation only changes what is displayed. A run remains bound to
            // its original session, epoch, target and payload.
            let valid = !f.draft.read(cx).is_composing()
                && ui.mock.sessions.get_mut(&id).is_some_and(|s| {
                    run.poll_live(
                        s,
                        &f.draft.read(cx).value(),
                        &f.config.read(cx).value(),
                        &self.service,
                    )
                });
            if !valid {
                // A terminal service failure without a transport event (e.g.
                // deadline) still needs one notice. Transport errors that
                // consumed the repeat earlier leave no Run to examine.
                if let Some(live) = &run.live
                    && self
                        .service
                        .automation_snapshot(live.key)
                        .is_some_and(|snapshot| {
                            snapshot.id == live.run_id && snapshot.error.is_some()
                        })
                    && let Some(session) = ui.mock.sessions.get(&id)
                    && let Some(route) = Route::ALL
                        .into_iter()
                        .find(|route| route.key() == session.workspace_kind())
                {
                    notices.push(crate::operation_notice::NoticeScope::Tab(route, id));
                }
                // Remove authority for exactly this service run, not merely
                // the UI owner. This wakes a Timer even if its next slot is far away.
                if let Some(live) = run.live.as_ref() {
                    self.service
                        .automation_stop(live.key, live.run_id, Instant::now());
                }
                f.repeat = None;
                changed = true;
            }
        }
        for scope in notices {
            self.report_operation_error(
                scope,
                if self.language == Language::English {
                    "Repeat send failed"
                } else {
                    "循环发送失败"
                },
            );
        }
        changed
    }
}

impl DeviceWorkspace {
    pub(super) fn poll_repeats(&mut self, now: Instant, cx: &Cx<'_>) -> bool {
        let mut changed = false;
        for (&id, f) in &mut self.fields {
            let Some(run) = &mut f.repeat else { continue };
            changed |= now >= run.due;
            if !self
                .mock
                .sessions
                .get_mut(&id)
                .is_some_and(|s| run.poll(s, &f.draft.read(cx).value(), now, self.mock.time))
            {
                f.repeat = None;
                changed = true;
            }
        }
        changed
    }
}

pub(super) fn controls(
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> Option<Div> {
    let bar = line().flex_shrink_0().px(px(space::SM));
    if let Some(run) = &f.repeat {
        let label = if en { "Repeating" } else { "循环发送中" };
        return Some(
            bar.child(text(
                format!("{label} · {} ms", run.every.as_millis()),
                t.accent,
            ))
            .child(
                crate::ui::regular_button(action(
                    s,
                    Action::StopRepeat,
                    if en { "Stop" } else { "停止" },
                    false,
                    cx,
                ))
                .with_variant(ButtonVariant::Primary),
            ),
        );
    }
    if !f.repeat_open {
        return None;
    }
    let label = if en {
        "Interval (ms)"
    } else {
        "循环间隔 (ms)"
    };
    let valid = interval(&f.interval.read(cx).value()).is_some();
    let draft = f.draft.read(cx).value();
    let err = if s.hardware {
        let topic = f.config.read(cx).value();
        s.validated_payload_for_topic(s.epoch, &draft, &topic)
            .and_then(|_| destination(s, &topic, &draft).map(drop))
            .err()
    } else {
        s.validated_payload(s.epoch, &draft).err()
    };
    let mut row = bar
        .child(text(label, t.ink))
        .child(
            div().w(px(INTERVAL_WIDTH)).child(
                Styled::h(
                    crate::ui::input_surface(NumberInput::new(&f.interval)),
                    px(control::FORM),
                )
                .accessibility_label(label)
                .stepper(false),
            ),
        )
        .child(text(
            "10–60000 ms",
            if valid { t.ink_muted } else { t.danger },
        ))
        .child(
            crate::ui::regular_button(action(
                s,
                Action::StartRepeat,
                if en { "Start" } else { "开始" },
                !valid || err.is_some(),
                cx,
            ))
            .with_variant(ButtonVariant::Primary),
        );
    if let Some(e) = err {
        row = row.child(text(tr(en, e), t.warn))
    }
    Some(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tx_completion_deadline_uses_packet_time_even_when_ui_drains_late() {
        let key = SessionKey {
            session_id: 2,
            epoch: 3,
        };
        let now = Instant::now();
        let deadline = now - Duration::from_millis(10);
        let session = Session::new(2, "uart", 0);
        let mut run = Run::start(&session, "ok", "100", now).unwrap();
        run.live = Some(Live {
            key,
            run_id: 1,
            _owner: std::sync::Arc::new(()),
            submitted: 0,
            request: SendRequest::bytes(b"ok".to_vec()),
            json: false,
            pending: Some((7, deadline)),
        });
        let tx = |id, timestamp| TransportEvent::Data {
            packet: janus_services::Packet {
                route: janus_services::Route::Default,
                direction: Direction::Tx,
                timestamp,
                boundary: janus_services::Boundary::Stream,
                payload: b"ok".to_vec().into(),
                mqtt_qos: None,
                retain: false,
            },
            request_id: Some(id),
        };
        assert!(run.observe(key, &tx(8, now)));
        assert!(!run.observe(key, &tx(7, now)));
        assert!(!run.observe(key, &tx(7, deadline)));
        assert_eq!(run.live.as_ref().unwrap().pending, Some((7, deadline)));
        assert!(run.observe(key, &tx(7, deadline - Duration::from_millis(1))));
        assert!(run.live.as_ref().unwrap().pending.is_none());
    }

    #[test]
    fn mqtt_recovery_cancels_exact_quick_run_before_releasing_owner() {
        use std::net::{Ipv4Addr, TcpListener};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut service = AppService::new();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (_peer, _) = listener.accept().unwrap();
        let key = service.session_key(id).unwrap();
        let mut s = Session::new(id, "tcp", 0);
        s.hardware = true;
        s.epoch = key.epoch;
        s.network = Some(network::Link::new(key, "loopback".into()));
        let now = Instant::now();
        let mut run = Run::start_live(&s, "fixture", "100", "", now, &mut service);
        assert!(run.is_some());
        let stale_key = SessionKey {
            epoch: key.epoch + 1,
            ..key
        };
        stop_for_mqtt_recovery(&mut run, stale_key, &mut service, now);
        assert!(run.is_some());
        assert!(service.automation_snapshot(key).unwrap().active());
        stop_for_mqtt_recovery(&mut run, key, &mut service, now);
        assert!(run.is_none());
        assert!(!service.automation_snapshot(key).unwrap().active());
        service.automation_tick(now + Duration::from_secs(1));
        assert_eq!(service.automation_snapshot(key).unwrap().submitted, 0);
    }

    #[test]
    fn real_tcp_repeat_waits_for_its_own_tx_and_never_bursts_after_stalls() {
        use std::{
            io::Read,
            net::{Ipv4Addr, TcpListener},
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut service = AppService::new();
        let events = service.subscribe(janus_services::EventFilter::all());
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let key = service.session_key(id).unwrap();
        let mut session = Session::new(id, "tcp", 0);
        session.hardware = true;
        session.epoch = key.epoch;
        session.network = Some(network::Link::new(key, "loopback".into()));
        session.send_hex = true;
        let start = Instant::now();
        let mut run = Run::start_live(&session, "41 c", "100", "", start, &mut service).unwrap();
        let now = start + Duration::from_secs(3);
        service.automation_tick(now);
        assert!(run.poll_live(&mut session, "41 c", "", &service));
        let mut bytes = [0; 2];
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [0x04, 0x1c]);
        let first = run.live.as_ref().unwrap().pending.unwrap();
        let later = now + Duration::from_secs(1);
        service.automation_tick(later);
        assert!(run.poll_live(&mut session, "41 c", "", &service));
        assert_eq!(run.live.as_ref().unwrap().pending, Some(first));
        let deadline = Instant::now() + Duration::from_secs(3);
        while run.live.as_ref().unwrap().pending.is_some() {
            service.pump();
            for event in events.try_iter() {
                if let janus_services::AppEvent::Transport { session, event, .. } = event {
                    assert!(run.observe(
                        SessionKey {
                            epoch: key.epoch + 1,
                            ..session
                        },
                        &event
                    ));
                    assert_eq!(run.live.as_ref().unwrap().pending, Some(first));
                    assert!(run.observe(session, &event));
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        service.automation_tick(later);
        assert!(run.poll_live(&mut session, "41 c", "", &service));
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [0x04, 0x1c]);
        assert_eq!(session.history.len(), 1);
        service.automation_tick(later + WRITE_TIMEOUT);
        assert!(!run.poll_live(&mut session, "41 c", "", &service));
        assert!(!session.error.is_empty());
        assert!(!run.poll_live(&mut session, "42 00", "", &service));
        session.epoch += 1;
        assert!(!run.poll_live(&mut session, "41 c", "", &service));
    }
    #[test]
    fn guarded_repeat_deadlines_and_history() {
        let now = Instant::now();
        for (kind, target) in [
            ("uart", 0),
            ("ble", 0),
            ("ble", 3),
            ("tcp", 0),
            ("tcp", 1),
            ("mqtt", 0),
        ] {
            let mut s = Session::new(1, kind, target);
            if s.native_ble() || s.listener() {
                assert!(Run::start(&s, "41", "100", now).is_none());
                s.route = 1;
            }
            let before = s.tx;
            let mut run = Run::start(&s, "41", "100", now).unwrap();
            assert!(run.poll(&mut s, "41", now, 0));
            assert_eq!(s.tx, before);
            let later = now + Duration::from_secs(2);
            assert!(run.poll(&mut s, "41", later, 2000));
            let delta = s.tx - before;
            assert!(delta > 0);
            assert!(run.poll(&mut s, "41", later, 2000));
            assert_eq!(s.tx, before + delta);
            assert!(run.poll(&mut s, "41", later + Duration::from_millis(100), 2100));
            assert_eq!(s.history.len(), 1);
            assert!(!run.poll(&mut s, "42", later + Duration::from_secs(1), 3000));
            assert_eq!(s.tx, before + 2 * delta);
            s.disconnect();
            assert!(!run.matches(&s, "41"));
            s.reconnect();
            assert!(!run.matches(&s, "41"));
        }
    }
    #[test]
    fn no_empty_invalid_or_retargeted_repeat() {
        let now = Instant::now();
        for bad in ["", "0", "-1", "9", "60001", "1e3", "10.5"] {
            assert!(interval(bad).is_none());
        }
        for good in [10, 15, 125, 60_000] {
            assert_eq!(
                interval(&good.to_string()),
                Some(Duration::from_millis(good))
            );
        }
        let mut a = Session::new(1, "uart", 0);
        assert!(Run::start(&a, "", "1000", now).is_none());
        a.send_hex = true;
        assert!(Run::start(&a, "a", "1000", now).is_some());
        assert!(Run::start(&a, "z", "1000", now).is_none());
        let run = Run::start(&a, "ab", "60000", now).unwrap();
        let mut b = Session::new(2, "uart", 0);
        b.send_hex = true;
        assert!(!run.matches(&b, "ab"));
        a.route += 1;
        assert!(!run.matches(&a, "ab"));
    }
}
