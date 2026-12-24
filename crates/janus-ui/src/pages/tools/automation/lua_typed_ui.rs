use super::{Wire, parse_body_hex};
use janus_automation_lua::TypedPurpose;
use janus_services::{
    AppEvent, AppEventKind, AppService, Boundary, BoundedRecvError, BoundedSubscription, Direction,
    EventFilter, ModbusReadFunction, ModbusReadRequest, ModbusReply, ModbusStatus, Packet,
    SessionKey, TransportEvent,
};
use serde_json::{Value, json};
use std::{collections::VecDeque, net::SocketAddr, num::NonZeroUsize, sync::Arc};

const MAX_DATAGRAM: usize = 65_507;
const PACKET_CAP: usize = 16;
const BYTE_CAP: usize = 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    #[test]
    fn typed_inputs_require_exact_local_numeric_profiles() {
        assert!(udp_profile("0.0.0.0:0", "").is_none());
        assert!(udp_profile("192.168.1.2:0", "").is_none());
        assert!(udp_profile("127.0.0.1:0", "8.8.8.8:53").is_none());
        assert!(udp_profile("127.0.0.1:0", "localhost:1").is_none());
        assert!(udp_profile("[::1]:0", "127.0.0.1:1").is_none());
        let receive = udp_profile("127.0.0.1:0", "").unwrap();
        assert!(receive.peer.is_none());
        let fixed = udp_profile("[::1]:0", "[::1]:42").unwrap();
        assert!(fixed.receive_from_peer_only);
        assert!(modbus_endpoint("8.8.8.8:502").is_none());
        assert!(modbus_endpoint("localhost:502").is_none());
        assert!(modbus_endpoint("127.0.0.1:0").is_none());
        assert_eq!(modbus_endpoint("127.0.0.1:502").unwrap().port(), 502);
    }
    #[test]
    fn typed_parser_rejects_raw_write_extra_fields_wrong_functions_and_accepts_zero() {
        assert!(Call::parse("udp_send", json!({"value_hex":"","peer":"127.0.0.1:1"})).is_err());
        assert!(
            matches!(Call::parse("udp_send",json!({"value_hex":""})),Ok(Call::UdpSend(b)) if b.is_empty())
        );
        assert!(Call::parse("udp_send", json!({"value_hex":"00".repeat(MAX_DATAGRAM+1)})).is_err());
        assert!(
            Call::parse(
                "modbus_read",
                json!({"unit":1,"function":5,"address":0,"quantity":1,"timeout_ms":100})
            )
            .is_err()
        );
        for fc in 1..=4 {
            assert!(matches!(
                Call::parse(
                    "modbus_read",
                    json!({"unit":1,"function":fc,"address":0,"quantity":1,"timeout_ms":100})
                ),
                Ok(Call::Modbus(..))
            ));
        }
        assert!(!Call::UdpSend(vec![]).allowed(TypedPurpose::UdpReceiveOnly));
        assert!(Call::UdpSend(vec![]).allowed(TypedPurpose::UdpFixedPeer));
    }
    #[test]
    fn udp_inbox_preserves_empty_datagram_and_source_and_latches_overflow() {
        let key = SessionKey {
            session_id: 9,
            epoch: 2,
        };
        let mut q = Inbox::default();
        let peer = "127.0.0.1:123".parse().unwrap();
        let packet = Packet {
            timestamp: Instant::now(),
            direction: Direction::Rx,
            route: Wire::UdpPeer(peer),
            boundary: Boundary::Datagram,
            payload: Arc::from([]),
            retain: false,
            mqtt_qos: None,
        };
        q.observe(key, key, Some(peer), &packet).unwrap();
        assert_eq!(
            q.take().unwrap(),
            Some(json!({"source":peer.to_string(),"value_hex":""}))
        );
        q.observe(key, SessionKey { epoch: 1, ..key }, Some(peer), &packet)
            .unwrap();
        q.observe(key, key, Some("127.0.0.1:124".parse().unwrap()), &packet)
            .unwrap();
        assert!(q.take().unwrap().is_none());
        for _ in 0..PACKET_CAP {
            q.observe(key, key, Some(peer), &packet).unwrap();
        }
        assert!(q.observe(key, key, Some(peer), &packet).is_err());
        assert_eq!(q.dropped, PACKET_CAP as u64 + 1);
        assert_eq!(q.take().unwrap_err(), "udp_receive_overflow");
    }
}

pub(super) fn modbus_endpoint(text: &str) -> Option<SocketAddr> {
    let addr: SocketAddr = text.parse().ok()?;
    (addr.port() != 0
        && janus_services::DialScope::Local.allows(addr.ip())
        && addr.ip().to_canonical() == addr.ip())
    .then_some(addr)
}
pub(super) fn udp_profile(bind: &str, peer: &str) -> Option<janus_services::UdpConfig> {
    let bind: SocketAddr = bind.parse().ok()?;
    let peer = if peer.is_empty() {
        None
    } else {
        Some(modbus_endpoint(peer)?)
    };
    if bind.ip().to_canonical() != bind.ip()
        || !janus_services::DialScope::Local.allows(bind.ip())
        || (peer.is_none() && !bind.ip().is_loopback())
    {
        return None;
    }
    let config = janus_services::UdpConfig {
        bind,
        peer,
        receive_from_peer_only: peer.is_some(),
    };
    config.validate().ok()?;
    Some(config)
}

pub(super) enum Call {
    UdpSend(Vec<u8>),
    UdpRead(u64),
    Modbus(ModbusReadRequest, u64),
    ModbusPrepare(janus_services::ModbusWriteRequest, u64),
    ModbusWriteStatus(u64),
    ModbusCancelWrite(u64),
    Status,
}
impl Call {
    pub(super) fn parse(op: &str, value: Value) -> Result<Self, String> {
        let map = value.as_object().ok_or("invalid_argument")?;
        let exact =
            |keys: &[&str]| map.len() == keys.len() && keys.iter().all(|k| map.contains_key(*k));
        let number = |k: &str| map.get(k).and_then(Value::as_u64).ok_or("invalid_argument");
        let timeout = || {
            number("timeout_ms").and_then(|x| {
                if x <= 600_000 {
                    Ok(x)
                } else {
                    Err("invalid_argument")
                }
            })
        };
        Ok(match op {
            "udp_send" if exact(&["value_hex"]) => {
                let data = parse_body_hex(map.get("value_hex"))?;
                if data.len() > MAX_DATAGRAM {
                    return Err("invalid_argument".into());
                }
                Self::UdpSend(data)
            }
            "udp_read" if exact(&["timeout_ms"]) => Self::UdpRead(timeout()?),
            "modbus_read" if exact(&["unit", "function", "address", "quantity", "timeout_ms"]) => {
                let function = match number("function")? {
                    1 => ModbusReadFunction::Coils,
                    2 => ModbusReadFunction::DiscreteInputs,
                    3 => ModbusReadFunction::HoldingRegisters,
                    4 => ModbusReadFunction::InputRegisters,
                    _ => return Err("invalid_argument".into()),
                };
                let req = ModbusReadRequest {
                    unit: u8::try_from(number("unit")?).map_err(|_| "invalid_argument")?,
                    function,
                    address: u16::try_from(number("address")?).map_err(|_| "invalid_argument")?,
                    quantity: u16::try_from(number("quantity")?).map_err(|_| "invalid_argument")?,
                };
                let ms = timeout()?;
                if ms == 0 {
                    return Err("invalid_argument".into());
                }
                Self::Modbus(req, ms)
            }
            "modbus_prepare_write"
                if exact(&["unit", "function", "address", "values", "timeout_ms"]) =>
            {
                use janus_services::ModbusWriteValues as V;
                let values = map
                    .get("values")
                    .and_then(Value::as_array)
                    .ok_or("invalid_argument")?;
                let bits = || {
                    values
                        .iter()
                        .map(|v| v.as_bool().ok_or("invalid_argument"))
                        .collect::<Result<Vec<_>, _>>()
                };
                let regs = || {
                    values
                        .iter()
                        .map(|v| {
                            v.as_u64()
                                .and_then(|n| u16::try_from(n).ok())
                                .ok_or("invalid_argument")
                        })
                        .collect::<Result<Vec<_>, _>>()
                };
                let data = match number("function")? {
                    5 if values.len() == 1 => V::SingleCoil(bits()?[0]),
                    6 if values.len() == 1 => V::SingleRegister(regs()?[0]),
                    15 if (1..=1968).contains(&values.len()) => V::MultipleCoils(bits()?),
                    16 if (1..=123).contains(&values.len()) => V::MultipleRegisters(regs()?),
                    _ => return Err("invalid_argument".into()),
                };
                let ms = timeout()?;
                if ms == 0 || ms > 60000 {
                    return Err("invalid_argument".into());
                }
                Self::ModbusPrepare(
                    janus_services::ModbusWriteRequest {
                        unit: u8::try_from(number("unit")?).map_err(|_| "invalid_argument")?,
                        address: u16::try_from(number("address")?)
                            .map_err(|_| "invalid_argument")?,
                        values: data,
                    },
                    ms,
                )
            }
            "modbus_write_status" if exact(&["ticket"]) && number("ticket")? > 0 => {
                Self::ModbusWriteStatus(number("ticket")?)
            }
            "modbus_cancel_write" if exact(&["ticket"]) && number("ticket")? > 0 => {
                Self::ModbusCancelWrite(number("ticket")?)
            }
            "status" if map.is_empty() => Self::Status,
            _ => return Err("invalid_argument".into()),
        })
    }
    pub(super) fn allowed(&self, purpose: TypedPurpose) -> bool {
        match self {
            Self::Status => true,
            Self::UdpSend(_) => purpose == TypedPurpose::UdpFixedPeer,
            Self::UdpRead(_) => matches!(
                purpose,
                TypedPurpose::UdpFixedPeer | TypedPurpose::UdpReceiveOnly
            ),
            Self::ModbusPrepare(..) | Self::ModbusWriteStatus(..) | Self::ModbusCancelWrite(..) => {
                matches!(
                    purpose,
                    TypedPurpose::ModbusTcpWrite | TypedPurpose::ModbusRtuWrite
                )
            }
            Self::Modbus(..) => matches!(
                purpose,
                TypedPurpose::ModbusTcpRead
                    | TypedPurpose::ModbusRtuRead
                    | TypedPurpose::ModbusTcpWrite
                    | TypedPurpose::ModbusRtuWrite
            ),
        }
    }
    pub(super) fn timeout(&self) -> u64 {
        match self {
            Self::UdpRead(ms) | Self::Modbus(_, ms) => *ms,
            Self::UdpSend(_) => 5000,
            Self::Status
            | Self::ModbusPrepare(..)
            | Self::ModbusWriteStatus(..)
            | Self::ModbusCancelWrite(..) => 1000,
        }
    }
}

#[derive(Default)]
struct Inbox {
    entries: VecDeque<(SocketAddr, Arc<[u8]>)>,
    bytes: usize,
    dropped: u64,
}
impl Inbox {
    fn overflow(&mut self, external: u64) {
        self.dropped = self
            .dropped
            .saturating_add(self.entries.len() as u64)
            .saturating_add(external);
        self.entries.clear();
        self.bytes = 0;
    }
    fn observe(
        &mut self,
        key: SessionKey,
        actual: SessionKey,
        peer: Option<SocketAddr>,
        packet: &Packet,
    ) -> Result<(), String> {
        if key != actual
            || packet.direction != Direction::Rx
            || packet.boundary != Boundary::Datagram
        {
            return Ok(());
        }
        let Wire::UdpPeer(source) = packet.route else {
            return Ok(());
        };
        if peer.is_some_and(|p| p != source) || (peer.is_none() && !source.ip().is_loopback()) {
            return Ok(());
        }
        if self.dropped != 0
            || self.entries.len() >= PACKET_CAP
            || packet.payload.len() > MAX_DATAGRAM
            || packet.payload.len() > BYTE_CAP - self.bytes
        {
            self.overflow(1);
            return Err("udp_receive_overflow".into());
        }
        self.bytes += packet.payload.len();
        self.entries.push_back((source, packet.payload.clone()));
        Ok(())
    }
    fn take(&mut self) -> Result<Option<Value>, String> {
        if self.dropped != 0 {
            return Err("udp_receive_overflow".into());
        }
        Ok(self.entries.pop_front().map(|(source, bytes)| {
            self.bytes -= bytes.len();
            let mut value_hex = String::with_capacity(bytes.len() * 2);
            use std::fmt::Write as _;
            for byte in bytes.iter() {
                write!(value_hex, "{byte:02X}").expect("string");
            }
            json!({"source":source.to_string(),"value_hex":value_hex})
        }))
    }
}

pub(super) struct TypedConnection {
    pub(super) key: SessionKey,
    pub(super) purpose: TypedPurpose,
    pub(super) local: Option<SocketAddr>,
    peer: Option<SocketAddr>,
    inbox: Inbox,
    events: Option<BoundedSubscription>,
}
impl TypedConnection {
    pub(super) fn new(
        app: &AppService,
        key: SessionKey,
        purpose: TypedPurpose,
        local: Option<SocketAddr>,
        peer: Option<SocketAddr>,
    ) -> Self {
        let events = local.map(|_| {
            app.event_bus().subscribe_bounded(
                EventFilter::device(key.session_id).event_kind(AppEventKind::Transport),
                NonZeroUsize::new(PACKET_CAP).unwrap(),
            )
        });
        Self {
            key,
            purpose,
            local,
            peer,
            inbox: Inbox::default(),
            events,
        }
    }
    pub(super) fn live(&self, app: &AppService) -> bool {
        app.live_session(self.key)
            .is_some_and(|s| s.state == janus_services::TransportState::Open)
    }
    /// Drain only bounded events, retain complete RX while awaiting our TX ACK.
    pub(super) fn drain(&mut self, request: Option<u64>) -> Result<Option<usize>, String> {
        let Some(events) = self.events.as_ref() else {
            return Err("permission_denied".into());
        };
        if self.inbox.dropped != 0 {
            return Err("udp_receive_overflow".into());
        }
        let mut confirmed = None;
        for _ in 0..PACKET_CAP {
            match events.try_recv() {
                Ok(AppEvent::Transport { session, event, .. }) if session == self.key => {
                    match event {
                        TransportEvent::Data { packet, request_id } => {
                            if packet.direction == Direction::Tx
                                && request.is_some()
                                && request_id == request
                                && packet.boundary == Boundary::Datagram
                                && matches!(packet.route,Wire::UdpPeer(p) if Some(p)==self.peer)
                            {
                                confirmed = Some(packet.payload.len());
                            } else {
                                self.inbox.observe(self.key, session, self.peer, &packet)?;
                            }
                        }
                        TransportEvent::SendFailed { request_id, .. }
                            if Some(request_id) == request =>
                        {
                            return Err("send_failed".into());
                        }
                        TransportEvent::Closed { .. }
                        | TransportEvent::Closing
                        | TransportEvent::Error(_) => return Err("disconnected".into()),
                        _ => (),
                    }
                }
                Ok(_) => (),
                Err(BoundedRecvError::Empty) => break,
                Err(BoundedRecvError::Closed) => return Err("disconnected".into()),
                Err(BoundedRecvError::Lagged { dropped }) => {
                    self.inbox.overflow(dropped);
                    return Err("udp_receive_overflow".into());
                }
            }
        }
        Ok(confirmed)
    }
    pub(super) fn read(&mut self) -> Result<Option<Value>, String> {
        self.drain(None)?;
        self.inbox.take()
    }
}

pub(super) fn modbus_reply(status: ModbusStatus, id: u64) -> Result<Option<Value>, String> {
    use janus_services::ModbusPhase::*;
    if status.request_id != Some(id) {
        return Err("request_mismatch".into());
    }
    match status.phase {
        Queued | Transmitted => Ok(None),
        Matched | Exception => Ok(Some(match status.reply {
            Some(ModbusReply::Bits(values)) if status.phase == Matched => {
                json!({"kind":"bits","values":values})
            }
            Some(ModbusReply::Registers(values)) if status.phase == Matched => {
                json!({"kind":"registers","values":values})
            }
            Some(ModbusReply::Exception(code)) if status.phase == Exception => {
                json!({"kind":"exception","code":code})
            }
            _ => return Err("invalid_response".into()),
        })),
        TimedOut => Err("timeout".into()),
        Cancelled => Err("cancelled".into()),
        ReconnectRequired => Err("reconnect_required".into()),
        Failed => Err("modbus_failed".into()),
    }
}

/// Independent software-only integration of actual GPUI HostLink actor,
/// worker subprocess, Modbus simulator and UDP sockets. Opt in with the exact
/// separately built worker; no installed app, profile, or real device.
#[cfg(all(test, feature = "fixture-driver"))]
#[test]
#[ignore = "requires JANUS_TEST_LUA_WORKER and offscreen GPUI fixture"]
fn typed_worker_hostlink_udp_and_modbus_roundtrip() {
    std::thread::Builder::new()
        .name("lua-typed-gpui-fixture".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            gpui_kit::run_test(
                1,
                &[],
                0,
                &mut |dispatcher, _seed| {
                    let mut cx = gpui_kit::TestAppContext::build(
                        dispatcher.clone(),
                        Some("lua-typed-hostlink"),
                    );
                    let _entity_refcounts = cx.app.borrow().ref_counts_drop_handle();
                    // This opt-in integration intentionally crosses real OS threads
                    // (Lua worker IPC, live loopback, and the HostLink wake). GPUI
                    // requires parking to permit these nondeterministic wakes.
                    cx.update(|cx| cx.background_executor().allow_parking());
                    typed_fixture(&mut cx);
                    cx.run_until_parked();
                    cx.update(|cx| {
                        cx.background_executor().forbid_parking();
                        cx.quit();
                    });
                    cx.run_until_parked();
                    drop(cx);
                    dispatcher.drain_tasks();
                    drop(dispatcher);
                },
                None,
            );
        })
        .unwrap()
        .join()
        .unwrap();
}

#[cfg(all(test, feature = "fixture-driver"))]
fn typed_fixture(cx: &mut gpui_kit::TestAppContext) {
    use super::{JanusApp, Live, open_ui};
    use gpui_kit::{AppContext as _, Context, Entity, IntoElement, Render, Styled, Window, div};
    use janus_automation_lua::{Device, Options, run};
    use janus_services::SendRequest;
    use janus_services::{
        EventFilter, ModbusSimulatorConfig, ModbusSimulatorTable, ModbusSimulatorValue, ServiceMode,
    };
    use std::net::{Ipv4Addr, TcpListener, UdpSocket};
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, Instant},
    };
    struct Probe {
        owner: Entity<JanusApp>,
    }
    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }
    let worker = std::path::PathBuf::from(
        std::env::var_os("JANUS_TEST_LUA_WORKER").expect("build exact worker first"),
    );
    let mut simulator = AppService::with_mode(ServiceMode::Hardware);
    let modbus_addr = simulator
        .modbus_simulator_start(ModbusSimulatorConfig {
            allow_writes: true,
            ..Default::default()
        })
        .unwrap()
        .endpoint;
    simulator
        .modbus_simulator_set_local(
            ModbusSimulatorTable::HoldingRegisters,
            0,
            ModbusSimulatorValue::Register(0x1234),
        )
        .unwrap();
    simulator
        .modbus_simulator_set_local(
            ModbusSimulatorTable::Coils,
            0,
            ModbusSimulatorValue::Bit(true),
        )
        .unwrap();
    let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let udp_addr = udp.local_addr().unwrap();
    udp.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    let udp_peer = std::thread::spawn(move || {
        let mut buf = [0; 64];
        let (n, source) = udp.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], &[0, 255, 0x55]);
        assert_eq!(udp.send_to(&[], source).unwrap(), 0);
        assert_eq!(udp.send_to(&[255, 0], source).unwrap(), 2);
        let (n, source2) = udp.recv_from(&mut buf).unwrap();
        assert_eq!(n, 0);
        assert_eq!(source2, source);
        source
    });
    let primary_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let primary_addr = primary_listener.local_addr().unwrap();
    let ready = janus_services::NetworkTarget::Tcp(primary_addr)
        .open()
        .unwrap();
    let (_primary_peer, _) = primary_listener.accept().unwrap();

    cx.update(|cx| gpui_kit::init(cx));
    let (probe, visual) = cx.add_window_view(|w, cx| Probe {
        owner: cx.new(|cx| {
            JanusApp::new(
                w,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        }),
    });
    let owner = visual.update(|_, cx| probe.read(cx).owner.clone());
    let modbus_alias = format!("modbus_tcp:{modbus_addr}");
    let write_alias = format!("modbus_tcp_write:{modbus_addr}");
    let udp_alias = "udp:configured".to_owned();
    let options = Options {
        read: false,
        write: false,
        timeout_ms: 8000,
        transport: "tcp".into(),
        devices: vec![Device {
            id: "current".into(),
            name: "fixture-primary".into(),
            transport: "tcp".into(),
            read: false,
            write: false,
        }],
        modbus_simulator: true,
        connect_aliases: vec![modbus_alias.clone(), write_alias.clone(), udp_alias.clone()],
        typed_aliases: [
            (modbus_alias.clone(), TypedPurpose::ModbusTcpRead),
            (write_alias.clone(), TypedPurpose::ModbusTcpWrite),
            (udp_alias.clone(), TypedPurpose::UdpFixedPeer),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    let script = format!(
        r#"
        local m = assert(janus.modbus.connect("{modbus_alias}"))
        local u = assert(janus.udp.open("{udp_alias}"))
        assert(m:send("not allowed") == nil)
        local registers = assert(m:modbus_read(1,3,0,1,1500))
        assert(registers.kind == "registers" and registers.values[1] == 4660)
        local bits = assert(m:modbus_read(1,1,0,1,1500))
        assert(bits.kind == "bits" and bits.values[1] == true)
        assert(not m:modbus_prepare_write(1,6,0,{{99}}))
        local w=assert(janus.modbus.connect("{write_alias}"))
        assert(not w:send("raw"))
        local ticket=assert(w:modbus_prepare_write(1,6,0,{{4321}},1500))
        for i=1,500 do
            local st=assert(w:modbus_write_status(ticket))
            if st.phase=="matched" then break end
            assert(st.phase=="pending" or st.phase=="submitted")
            janus.sleep(5)
        end
        assert(w:modbus_write_status(ticket).phase=="matched")
        local s=janus.modbus.simulator
        local endpoint=assert(s.start(1,16))
        assert(s.status()==endpoint)
        assert(s.set_local("holding_registers",3,65535))
        assert(s.page("holding_registers",3,1)[1]==65535)
        -- Intentionally leave simulator running; run shutdown must retire it.
        janus.result("owned_endpoint",endpoint)
        assert(u:udp_send(janus.from_hex("00FF55")) == 3)
        local a = assert(u:udp_read(1500))
        assert(a.source == "{udp_addr}" and #a.bytes == 0)
        local b = assert(u:udp_read(1500))
        assert(b.source == "{udp_addr}" and b.bytes == janus.from_hex("FF00"))
        assert(u:udp_send("") == 0)
        janus.finish(true,"typed_roundtrip")
    "#
    );
    let cancel = Arc::new(AtomicBool::new(false));
    let (mut host, primary_key) = visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            app.service = AppService::new();
            app.events = app.service.subscribe(EventFilter::all());
            let key = app.service.attach_network(ready).unwrap();
            let primary = app
                .service
                .automation_external_batch(
                    vec![(key, SendRequest::bytes(Vec::new()), Wire::Default)],
                    Instant::now(),
                )
                .unwrap()
                .remove(0);
            let control = open_ui::start(
                vec![
                    open_ui::Grant {
                        candidate: open_ui::Candidate::ModbusTcp(modbus_addr),
                        read: true,
                        write: false,
                    },
                    open_ui::Grant {
                        candidate: open_ui::Candidate::ModbusTcpWrite(modbus_addr),
                        read: true,
                        write: false,
                    },
                    open_ui::Grant {
                        candidate: open_ui::Candidate::ModbusSimulator,
                        read: true,
                        write: false,
                    },
                    open_ui::Grant {
                        candidate: open_ui::Candidate::Udp(janus_services::UdpConfig {
                            bind: "127.0.0.1:0".parse().unwrap(),
                            peer: Some(udp_addr),
                            receive_from_peer_only: true,
                        }),
                        read: true,
                        write: false,
                    },
                ],
                cancel.clone(),
                Instant::now() + Duration::from_secs(8),
                None,
                cx,
            )
            .unwrap();
            (
                Live {
                    primary,
                    primary_read: false,
                    primary_write: false,
                    primary_tx: Wire::Default,
                    ble_services: Default::default(),
                    control,
                    listeners: Default::default(),
                    others: Default::default(),
                    typed: Default::default(),
                },
                key,
            )
        })
    });
    let thread_cancel = cancel.clone();
    let task = std::thread::spawn(move || {
        let result = run(&worker, &script, &options, &thread_cancel, &mut host);
        host.finish(result.as_ref().map(|_| ()).map_err(Clone::clone));
        result
    });
    let until = Instant::now() + Duration::from_secs(12);
    let mut approved = false;
    while !task.is_finished() {
        visual.update(|_, cx| {
            owner.update(cx, |app, _| {
                app.service.pump();
                app.service.automation_tick(Instant::now());
                let pending = app.service.modbus_remote_pending_writes();
                if !pending.is_empty() {
                    assert!(!approved);
                    assert_eq!(pending.len(), 1);
                    assert_eq!(
                        pending[0].request.values,
                        janus_services::ModbusWriteValues::SingleRegister(4321)
                    );
                    assert_eq!(pending[0].request.address, 0);
                    assert_eq!(pending[0].request.unit, 1);
                    assert_eq!(
                        simulator
                            .modbus_simulator_page(ModbusSimulatorTable::HoldingRegisters, 0, 1)
                            .unwrap(),
                        vec![ModbusSimulatorValue::Register(0x1234)]
                    );
                    app.service
                        .modbus_confirm_remote_write(pending[0].id)
                        .unwrap();
                    approved = true; // local operator fixture, not a Lua-callable path
                }
            })
        });
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_millis(5));
        if Instant::now() >= until {
            cancel.store(true, Ordering::Release);
            panic!("worker + typed HostLink fixture timed out");
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let report = task.join().unwrap().unwrap();
    assert_eq!(report.results["code"], "typed_roundtrip");
    assert!(approved);
    let owned_endpoint: SocketAddr = report.results["owned_endpoint"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        simulator
            .modbus_simulator_page(ModbusSimulatorTable::HoldingRegisters, 0, 1)
            .unwrap(),
        vec![ModbusSimulatorValue::Register(4321)]
    );

    // The worker has joined and dropped HostLink. Await *observed* cleanup
    // while parking is still allowed: simulator peer gone and UDP port reusable.
    let udp_source = udp_peer.join().unwrap();
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_millis(5));
        visual.update(|_, cx| {
            owner.update(cx, |app, _| {
                app.service.pump();
                app.service.automation_tick(Instant::now());
            })
        });
        let active = simulator
            .modbus_simulator_status()
            .unwrap()
            .stats
            .active_clients;
        let retired =
            visual.update(|_, cx| owner.read(cx).service.modbus_simulator_status().is_none());
        if active == 0
            && UdpSocket::bind(udp_source).is_ok()
            && retired
            && TcpListener::bind(owned_endpoint).is_ok()
        {
            break;
        }
        assert!(
            Instant::now() < until,
            "typed HostLink cleanup did not settle"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        simulator.modbus_simulator_status().unwrap().stats.requests,
        3
    );
    // The primary context is independent and must not have been closed by
    // typed cleanup. Retire our own local fixture explicitly before teardown.
    visual.update(|_, cx| {
        owner.update(cx, |app, _| {
            assert!(app.service.is_connected(primary_key.session_id));
            app.service.disconnect(primary_key.session_id).unwrap();
            app.service.pump();
        })
    });
    visual.run_until_parked();
    simulator.modbus_simulator_stop().unwrap();
}

pub(super) fn simulator_call(
    app: &mut janus_services::AppService,
    owner: &mut Option<janus_services::ModbusSimulatorOwner>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    deadline: std::time::Instant,
    op: &str,
    params: Value,
) -> Result<Value, String> {
    use janus_services::{
        ModbusSimulatorConfig as C, ModbusSimulatorTable as T, ModbusSimulatorValue as V,
    };
    let m = params.as_object().ok_or("invalid_argument")?;
    let number = |key: &str| m.get(key).and_then(Value::as_u64).ok_or("invalid_argument");
    let table = || match m.get("table").and_then(Value::as_str) {
        Some("coils") => Ok(T::Coils),
        Some("discrete_inputs") => Ok(T::DiscreteInputs),
        Some("holding_registers") => Ok(T::HoldingRegisters),
        Some("input_registers") => Ok(T::InputRegisters),
        _ => Err("invalid_argument"),
    };
    let address = || u16::try_from(number("address")?).map_err(|_| "invalid_argument");
    let err = |_: janus_services::Error| "simulator_operation_failed".to_owned();
    if op == "simulator_start" && m.len() == 2 {
        if owner.is_some() {
            return Err("busy".into());
        }
        let lease = janus_services::ModbusSimulatorOwner::new(cancel, deadline);
        let config = C {
            unit_id: u8::try_from(number("unit")?).map_err(|_| "invalid_argument")?,
            table_size: u16::try_from(number("size")?).map_err(|_| "invalid_argument")?,
            ..C::default()
        };
        let status = app
            .owned_modbus_simulator_start(&lease, config)
            .map_err(err)?;
        *owner = Some(lease);
        return Ok(Value::String(status.endpoint.to_string()));
    }
    let lease = owner.as_ref().ok_or("permission_denied")?;
    match op {
        "simulator_status" if m.is_empty() => Ok(Value::String(
            app.owned_modbus_simulator_status(lease)
                .map_err(err)?
                .endpoint
                .to_string(),
        )),
        "simulator_page" if m.len() == 3 => {
            let values = app
                .owned_modbus_simulator_page(
                    lease,
                    table()?,
                    address()?,
                    u16::try_from(number("count")?).map_err(|_| "invalid_argument")?,
                )
                .map_err(err)?;
            Ok(Value::Array(
                values
                    .into_iter()
                    .map(|v| match v {
                        V::Bit(b) => Value::Bool(b),
                        V::Register(n) => Value::from(n),
                    })
                    .collect(),
            ))
        }
        "simulator_set_local" if m.len() == 3 => {
            let t = table()?;
            let val = m.get("value").ok_or("invalid_argument")?;
            let value = if matches!(t, T::Coils | T::DiscreteInputs) {
                V::Bit(val.as_bool().ok_or("invalid_argument")?)
            } else {
                V::Register(
                    u16::try_from(val.as_u64().ok_or("invalid_argument")?)
                        .map_err(|_| "invalid_argument")?,
                )
            };
            app.owned_modbus_simulator_set_local(lease, t, address()?, value)
                .map_err(err)?;
            Ok(Value::Bool(true))
        }
        "simulator_stop" if m.is_empty() => {
            app.owned_modbus_simulator_stop(lease).map_err(err)?;
            owner.take();
            Ok(Value::Bool(true))
        }
        _ => Err("invalid_argument".into()),
    }
}
