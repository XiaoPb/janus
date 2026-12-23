//! Local operator-only Modbus reads on existing exact byte-stream sessions.
//! The runtime is embedded in the ordinary transaction guard, not a new transport.
use super::*;
use crate::automation_plans::DeviceIdentity;
use crate::{SessionKey, TransportState};
use janus_protocols::modbus::{Mode, ReadRequest};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModbusTarget {
    pub key: SessionKey,
    pub mode: Mode,
    pub label: String,
    pub raw: bool,
    pub claimed: bool,
}

/// Minimum host-observed RTU frame gap, using the framing actually passed to
/// successful initial attachment. OS reads do not expose individual character
/// times. A software-flow-control channel is not binary transparent.
pub(super) fn serial_gap(params: &ConnectParams) -> Option<Duration> {
    if params.baud_rate == 0
        || params.data_bits != 8
        || !matches!(params.stop_bits, 1 | 2)
        || params.flow_control == janus_core::SerialFlowControl::XonXoff
    {
        return None;
    }
    if params.baud_rate > 19_200 {
        return Some(Duration::from_micros(1_750));
    }
    let bits = 1
        + u64::from(params.data_bits)
        + u64::from(params.parity != janus_core::Parity::None)
        + u64::from(params.stop_bits);
    Some(Duration::from_micros(
        (bits * 3_500_000).div_ceil(u64::from(params.baud_rate)),
    ))
}
fn unavailable() -> Error {
    Error::InvalidConfiguration(
        "Modbus requires an open ordinary TCP client or 8-bit binary-transparent UART".into(),
    )
}
fn busy() -> Error {
    Error::Operation(
        "Modbus requires an idle connection; reconnect if it has already been used".into(),
    )
}

impl AppService {
    fn modbus_target(&self, key: SessionKey) -> Option<ModbusTarget> {
        if self.mode != ServiceMode::Hardware
            || self.session_key(key.session_id) != Some(key)
            || self.lua_owns_session(key)
        {
            return None;
        }
        let live = self.live_session(key)?;
        if live.state != TransportState::Open
            || live.capabilities.boundary != crate::Boundary::Stream
            || live.capabilities.tx != crate::Route::Default
            || live.capabilities.rx != crate::Route::Default
        {
            return None;
        }
        let Connection::Hardware { stream, .. } = self.connections.get(&key.session_id)? else {
            return None;
        };
        // Identity is admitted at actual outbound connect or serial attachment.
        // Incoming TCP peers, RFC2217, local echo, RTT, UDP and BLE do not have
        // an eligible matching identity; never infer from UI captions or ports.
        let (mode, label) = match (stream.source, self.automation_devices.get(&key.session_id)?) {
            ("tcp", DeviceIdentity::Tcp { endpoint }) => (Mode::Tcp, endpoint.clone()),
            ("serial", DeviceIdentity::Uart { port }) if stream.modbus_serial_gap.is_some() => {
                (Mode::Rtu, port.clone())
            }
            _ => return None,
        };
        Some(ModbusTarget {
            key,
            mode,
            label,
            raw: *stream.protocol == binding::RAW,
            claimed: stream.history.transactions.modbus.claimed().is_some(),
        })
    }
    pub fn modbus_targets(&self) -> Vec<ModbusTarget> {
        let mut result: Vec<_> = self
            .connections
            .keys()
            .filter_map(|id| {
                self.session_key(*id)
                    .and_then(|key| self.modbus_target(key))
            })
            .collect();
        result.sort_unstable_by_key(|v| (v.key.session_id, v.key.epoch));
        result
    }
    pub(super) fn modbus_claimed(&self, key: SessionKey) -> bool {
        self.session_key(key.session_id) == Some(key)
            && matches!(self.connections.get(&key.session_id),Some(Connection::Hardware{stream,..}) if stream.history.transactions.modbus.blocks_external())
    }
    fn settle_modbus_events(&mut self, key: SessionKey) {
        if self.session_key(key.session_id) == Some(key) {
            // Exact bounded waterline: do not skip a queued response when
            // claiming a session or expiring a request. Never dispatch a
            // different session or wait on IO from this local operation.
            for event in self.devices.drain_ready_snapshot(key.session_id) {
                self.handle_device_event(key.session_id, event);
            }
        }
    }
    /// Explicit UI switch only; no hidden profile mutation during a Read.
    pub fn modbus_use_raw(&mut self, key: SessionKey) -> Result<(), Error> {
        self.settle_modbus_events(key);
        let target = self.modbus_target(key).ok_or_else(unavailable)?;
        if target.raw {
            return Ok(());
        }
        if self.automation.active(key) || !self.devices.protocol_admission_idle(key, true) {
            return Err(busy());
        }
        self.unbind_protocol(self.stream_binding(key.session_id)?)?;
        Ok(())
    }
    /// Queue exactly one function 1-4 read on the selected already-open session.
    /// A fresh claim requires no earlier write admission, even a failed write.
    /// Success is queue admission only; use modbus_status for the device reply.
    pub fn modbus_read(
        &mut self,
        key: SessionKey,
        request: ReadRequest,
        timeout_ms: u64,
    ) -> Result<crate::RequestId, Error> {
        if !(1..=60_000).contains(&timeout_ms) {
            return Err(Error::InvalidConfiguration("Invalid Modbus timeout".into()));
        }
        self.settle_modbus_events(key);
        let target = self.modbus_target(key).ok_or_else(unavailable)?;
        request
            .validate(target.mode)
            .map_err(|e| Error::InvalidConfiguration(e.to_string()))?;
        if !target.raw {
            return Err(Error::InvalidConfiguration(
                "Switch to Raw before reading Modbus".into(),
            ));
        }
        if self.automation.active(key)
            || !self.devices.protocol_admission_idle(key, !target.claimed)
        {
            return Err(busy());
        }
        let binding = self.stream_binding(key.session_id)?;
        let now = Instant::now();
        let stream = self.checked_stream(binding)?;
        if !target.claimed && stream.history.transactions.busy() {
            return Err(busy());
        }
        let gap = match target.mode {
            Mode::Rtu => stream.modbus_serial_gap.ok_or_else(unavailable)?,
            Mode::Tcp => Duration::ZERO,
        };
        let runtime = &mut stream.history.transactions.modbus;
        runtime.initialize(key, stream.started);
        let bytes = runtime
            .prepare(
                key,
                target.mode,
                request,
                Duration::from_millis(timeout_ms),
                gap,
                now,
            )
            .map_err(|e| Error::Operation(e.into()))?;
        // This is the only deliberate bypass of ordinary raw-send admission:
        // the strictly typed frame was registered in its exclusive runtime.
        let queued = self
            .devices
            .send_request(key, crate::SendRequest::bytes(bytes));
        let runtime = &mut self.checked_stream(binding)?.history.transactions.modbus;
        match queued {
            Ok(id) if runtime.accepted(id) => Ok(id),
            Ok(_) => {
                // Do not unlock a potentially admitted unknown request.
                runtime.begin_local_disconnect(Instant::now());
                let _ = self.request_disconnect(key);
                Err(Error::Operation(
                    "Modbus request identity lost; reconnect".into(),
                ))
            }
            Err(e) => {
                runtime.enqueue_failed(Instant::now());
                Err(e)
            }
        }
    }
    pub fn modbus_status(&self, key: SessionKey) -> Option<ModbusStatus> {
        if self.session_key(key.session_id) != Some(key) {
            return None;
        }
        let Connection::Hardware { stream, .. } = self.connections.get(&key.session_id)? else {
            return None;
        };
        stream.history.transactions.modbus.status(Instant::now())
    }
    pub fn modbus_release(&mut self, key: SessionKey) -> Result<(), Error> {
        self.settle_modbus_events(key);
        let _ = self.modbus_target(key).ok_or_else(unavailable)?;
        let binding = self.stream_binding(key.session_id)?;
        let runtime = &mut self.checked_stream(binding)?.history.transactions.modbus;
        runtime.tick(Instant::now());
        if !runtime.release() {
            return Err(Error::Operation(
                "Modbus read pending or reconnect required".into(),
            ));
        }
        // Keep the existing raw binding. L0 remembers earlier write admission,
        // so a used released stream cannot be claimed again without reconnect.
        Ok(())
    }
    /// Called from the existing bounded UI heartbeat after ordinary dispatch.
    /// Only due exact sessions get one queue-watermark settlement; a timely
    /// response already in that FIFO cannot be discarded just due to UI delay.
    pub fn modbus_tick(&mut self, now: Instant) -> bool {
        let due: Vec<_> = self
            .connections
            .iter()
            .filter_map(|(&id, c)| {
                let Connection::Hardware { stream, .. } = c else {
                    return None;
                };
                stream
                    .history
                    .transactions
                    .modbus
                    .deadline_due(now)
                    .then(|| self.session_key(id))
                    .flatten()
            })
            .collect();
        let mut changed = false;
        for key in due {
            self.settle_modbus_events(key);
            if self.session_key(key.session_id) != Some(key) {
                continue;
            }
            if let Some(Connection::Hardware { stream, .. }) =
                self.connections.get_mut(&key.session_id)
            {
                let runtime = &mut stream.history.transactions.modbus;
                if runtime.deadline_due(now) {
                    runtime.tick(now);
                    changed = true;
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // An independent reliable software byte stream emulates the attached UART.
    // The serial identity is installed only by this private test fixture; no
    // real serialport, user preferences, or external endpoint is touched.
    #[test]
    fn rtu_service_claim_and_crc_with_software_byte_stream() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let io = janus_transports::TcpTransport::new(listener.local_addr().unwrap()).unwrap();
        let handle =
            crate::device_manager::DeviceHandle::open(crate::TransportSession::from(io)).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut app = AppService::new();
        let params = ConnectParams {
            port_name: "fixture-rtu-software-only".into(),
            baud_rate: 9600,
            stop_bits: 2,
            ..Default::default()
        };
        let key = app
            .attach_opened_serial(&params, handle, Instant::now() - Duration::from_millis(20))
            .unwrap();
        app.modbus_use_raw(key).unwrap();
        assert_eq!(app.modbus_targets()[0].mode, Mode::Rtu);
        let request = ReadRequest {
            unit: 1,
            function: janus_protocols::modbus::ReadFunction::HoldingRegisters,
            address: 5,
            quantity: 1,
        };
        let wait = |app: &mut AppService, phase: ModbusPhase| {
            let until = Instant::now() + Duration::from_secs(3);
            let wake = app.wakeups();
            loop {
                app.dispatch_ready();
                if app.modbus_status(key).is_some_and(|s| s.phase == phase) {
                    break;
                }
                assert!(Instant::now() < until, "{:?}", app.modbus_status(key));
                let _ = wake.recv_timeout(Duration::from_millis(10));
            }
        };
        app.modbus_read(key, request, 1000).unwrap();
        let mut wire = [0; 8];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(wire, [1, 3, 0, 5, 0, 1, 0x94, 0x0b]);
        wait(&mut app, ModbusPhase::Transmitted);
        assert!(app.execute(key, crate::Control::ReadSerialLines).is_err());
        assert!(
            app.execute(key, crate::Control::ConfigureSerial(params.clone()))
                .is_err()
        );
        assert!(app.send(key.session_id, b"raw").is_err());
        peer.write_all(&[1, 3, 2, 0x12]).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while app.live_session(key).unwrap().rx_bytes < 4 {
            app.dispatch_ready();
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        app.dispatch_ready();
        peer.write_all(&[0x34, 0xb5, 0x33]).unwrap();
        wait(&mut app, ModbusPhase::Matched);
        assert_eq!(
            app.modbus_status(key).unwrap().reply,
            Some(janus_protocols::modbus::Reply::Registers(vec![0x1234]))
        );
        // Deterministic gap math is verified below and in the fake-clock runtime;
        // here wait beyond it before intentionally injecting a bad CRC.
        std::thread::sleep(Duration::from_millis(10));
        app.modbus_read(key, request, 1000).unwrap();
        peer.read_exact(&mut wire).unwrap();
        wait(&mut app, ModbusPhase::Transmitted);
        peer.write_all(&[1, 3, 2, 0x12, 0x34, 0xb5, 0x32]).unwrap();
        wait(&mut app, ModbusPhase::Failed);
        let status = app.modbus_status(key).unwrap();
        assert!(status.reconnect_required && status.reply.is_none());
        assert!(app.modbus_read(key, request, 1000).is_err());
        assert!(app.modbus_release(key).is_err());
        app.request_disconnect(key).unwrap();
        assert!(app.modbus_read(key, request, 1000).is_err());
    }

    #[test]
    fn rtu_frame_gap_uses_confirmed_framing_and_high_speed_floor() {
        let base = ConnectParams {
            baud_rate: 9600,
            ..Default::default()
        };
        assert_eq!(serial_gap(&base), Some(Duration::from_micros(3646)));
        assert_eq!(
            serial_gap(&ConnectParams {
                parity: janus_core::Parity::Even,
                ..base.clone()
            }),
            Some(Duration::from_micros(4011))
        );
        assert_eq!(
            serial_gap(&ConnectParams {
                stop_bits: 2,
                ..base.clone()
            }),
            Some(Duration::from_micros(4011))
        );
        assert_eq!(
            serial_gap(&ConnectParams {
                baud_rate: 115200,
                ..base.clone()
            }),
            Some(Duration::from_micros(1750))
        );
        assert_eq!(
            serial_gap(&ConnectParams {
                data_bits: 7,
                ..base.clone()
            }),
            None
        );
        assert_eq!(
            serial_gap(&ConnectParams {
                flow_control: janus_core::SerialFlowControl::XonXoff,
                ..base.clone()
            }),
            None
        );
        assert_eq!(
            serial_gap(&ConnectParams {
                baud_rate: 0,
                ..base
            }),
            None
        );
    }
}
