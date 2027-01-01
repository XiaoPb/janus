//! One local, typed Modbus conversation per actual byte-stream connection.
//! No device ownership, transport calls, background retries or inferred TX.
use crate::{Boundary, Direction, RequestId, Route, SessionKey, TransportEvent};
use janus_core::diagnostic::{
    self, DiagnosticId, Domain, Incident, Operation as DiagnosticOperation, Reason, Severity,
};
#[cfg(test)]
use janus_protocols::modbus::ReadRequest;
use janus_protocols::modbus::{Mode, Operation, Reply, ReplyDecoder};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModbusPhase {
    Queued,
    Transmitted,
    Matched,
    Exception,
    TimedOut,
    Failed,
    Cancelled,
    ReconnectRequired,
}

#[derive(Clone, Debug)]
pub struct ModbusStatus {
    pub mode: Mode,
    pub request: Operation,
    pub request_id: Option<RequestId>,
    pub transaction_id: Option<u16>,
    pub phase: ModbusPhase,
    pub elapsed_ms: u64,
    pub reply: Option<Reply>,
    pub error: Option<String>,
    pub reconnect_required: bool,
}

struct Pending {
    diagnostic: Option<DiagnosticId>,
    started: Instant,
    deadline: Instant,
    gap: Duration,
    status: ModbusStatus,
    frame: Vec<u8>,
    decoder: ReplyDecoder,
    transmitted_at: Option<Instant>,
    fresh_claim: bool,
    read_projected: bool,
    matched_at: Option<Instant>,
}

impl Pending {
    fn live(&self) -> bool {
        matches!(
            self.status.phase,
            ModbusPhase::Queued | ModbusPhase::Transmitted
        )
    }

    fn elapsed(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.started)
            .as_millis()
            .min(u64::MAX.into()) as u64
    }

    fn report(&mut self, key: SessionKey, reason: Reason) {
        if self.diagnostic.is_some() {
            return;
        }
        let op = match self.status.request {
            Operation::Read(_) => DiagnosticOperation::Read,
            Operation::Write(_) => DiagnosticOperation::Write,
        };
        let mut incident =
            Incident::new(Domain::Modbus, op, reason, Severity::Error).with_session(key);
        if let Some(id) = self.status.request_id {
            incident = incident.with_request(id);
        }
        self.diagnostic = Some(diagnostic::report(incident));
    }
    fn finish(&mut self, phase: ModbusPhase, at: Instant, error: Option<String>) {
        self.status.phase = phase;
        self.status.elapsed_ms = self.elapsed(at);
        self.status.error = error;
    }
}

/// This value belongs exclusively to one actual SessionKey. Releasing a
/// healthy claim never resets the transaction ID or idle-time watermark.
#[derive(Default)]
pub(in crate::app_service) struct ModbusRuntime {
    key: Option<SessionKey>,
    last_activity: Option<Instant>,
    claim: Option<Mode>,
    tainted: bool,
    closing: Option<Instant>,
    next_tid: u16,
    pending: Option<Pending>,
}

impl ModbusRuntime {
    pub(in crate::app_service) fn initialize(&mut self, key: SessionKey, started: Instant) {
        if self.key.is_none() {
            self.key = Some(key);
            self.last_activity = Some(started);
        }
    }

    pub(in crate::app_service) fn claimed(&self) -> Option<Mode> {
        self.claim
    }

    pub(in crate::app_service) fn blocks_external(&self) -> bool {
        self.claim.is_some()
    }

    pub(in crate::app_service) fn can_release(&self) -> bool {
        self.closing.is_none() && !self.tainted && !self.pending.as_ref().is_some_and(Pending::live)
    }

    pub(in crate::app_service) fn release(&mut self) -> bool {
        if !self.can_release() {
            return false;
        }
        self.claim = None;
        self.pending = None;
        true
    }

    // Take only a validated read result once. Private sessions never call this.
    pub(in crate::app_service) fn take_matched_read(
        &mut self,
        key: SessionKey,
        received: Instant,
    ) -> Option<ModbusStatus> {
        if self.key != Some(key) {
            return None;
        }
        let p = self.pending.as_mut()?;
        if p.read_projected
            || p.matched_at != Some(received)
            || p.status.phase != ModbusPhase::Matched
            || self.closing.is_some()
            || !matches!(p.status.request, Operation::Read(_))
            || p.status.request_id.is_none()
        {
            return None;
        }
        p.read_projected = true;
        Some(p.status.clone())
    }

    pub(in crate::app_service) fn deadline_due(&self, now: Instant) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.live() && now >= p.deadline)
    }

    pub(in crate::app_service) fn ready_at(
        &self,
        mode: Mode,
        gap: Duration,
        now: Instant,
    ) -> Instant {
        if mode == Mode::Rtu {
            self.last_activity
                .unwrap_or(now)
                .checked_add(gap)
                .unwrap_or(now)
        } else {
            now
        }
    }

    #[cfg(test)]
    pub(in crate::app_service) fn prepare(
        &mut self,
        key: SessionKey,
        mode: Mode,
        request: ReadRequest,
        timeout: Duration,
        gap: Duration,
        now: Instant,
    ) -> Result<Vec<u8>, &'static str> {
        self.prepare_operation(key, mode, Operation::Read(request), timeout, gap, now)
    }

    /// The caller owns preview/confirm authorization for writes; this runtime
    /// only validates the already-admitted typed operation and its receipt.
    pub(in crate::app_service) fn prepare_operation(
        &mut self,
        key: SessionKey,
        mode: Mode,
        request: Operation,
        timeout: Duration,
        gap: Duration,
        now: Instant,
    ) -> Result<Vec<u8>, &'static str> {
        self.initialize(key, now);
        self.tick(now);
        if self.key != Some(key) || self.closing.is_some() {
            return Err("Modbus session is closed or stale");
        }
        if self.tainted {
            return Err("Reconnect required");
        }
        if self.pending.as_ref().is_some_and(Pending::live) {
            return Err("Modbus request is already pending");
        }
        if self.claim.is_some_and(|claimed| claimed != mode) {
            return Err("Release the active Modbus mode or reconnect");
        }
        if timeout.is_zero() || (mode == Mode::Rtu && gap.is_zero()) {
            return Err("Invalid Modbus timing");
        }
        if mode == Mode::Rtu && self.last_activity.unwrap_or(now).checked_add(gap).is_none() {
            return Err("Invalid Modbus timing");
        }
        if self.ready_at(mode, gap, now) > now {
            return Err("Wait for Modbus RTU frame interval");
        }
        request
            .validate(mode)
            .map_err(|_| "Invalid Modbus request")?;
        let deadline = now.checked_add(timeout).ok_or("Invalid Modbus timeout")?;
        let tid = if mode == Mode::Tcp {
            self.next_tid
                .checked_add(1)
                .ok_or("Modbus transaction IDs exhausted; reconnect")?
        } else {
            0
        };
        let frame = request
            .encode(mode, tid)
            .map_err(|_| "Invalid Modbus request")?;
        let decoder = ReplyDecoder::new_operation(mode, request.clone(), tid)
            .map_err(|_| "Invalid Modbus request")?;
        if mode == Mode::Tcp {
            self.next_tid = tid;
        }
        let fresh_claim = self.claim.is_none();
        self.claim = Some(mode);
        self.pending = Some(Pending {
            diagnostic: None,
            started: now,
            deadline,
            gap,
            status: ModbusStatus {
                mode,
                request,
                request_id: None,
                transaction_id: (mode == Mode::Tcp).then_some(tid),
                phase: ModbusPhase::Queued,
                elapsed_ms: 0,
                reply: None,
                error: None,
                reconnect_required: false,
            },
            frame: frame.clone(),
            decoder,
            transmitted_at: None,
            fresh_claim,
            read_projected: false,
            matched_at: None,
        });
        Ok(frame)
    }

    pub(in crate::app_service) fn accepted(&mut self, id: RequestId) -> bool {
        let Some(p) = self.pending.as_mut().filter(|p| p.live()) else {
            return false;
        };
        if p.status.request_id.is_some() || id == 0 {
            return false;
        }
        p.status.request_id = Some(id);
        true
    }

    /// Synchronous submit rejection only: no request ID and no synthetic TX.
    /// The ID counter is still monotonic even when the enqueue failed.
    pub(in crate::app_service) fn enqueue_failed(&mut self, now: Instant) {
        let Some(p) = self.pending.as_mut().filter(|p| p.live()) else {
            return;
        };
        if p.status.request_id.is_some() {
            return;
        }
        p.finish(
            ModbusPhase::Failed,
            now,
            Some("Modbus send was not queued".into()),
        );
        if let Some(key) = self.key {
            p.report(key, Reason::Failed);
        }
        if p.fresh_claim {
            self.claim = None;
        }
    }

    pub(in crate::app_service) fn status(&self, now: Instant) -> Option<ModbusStatus> {
        let p = self.pending.as_ref()?;
        let mut status = p.status.clone();
        if p.live() {
            let at = self.closing.map_or(now, |cutoff| now.min(cutoff));
            let expired = at >= p.deadline;
            status.elapsed_ms = p.elapsed(at.min(p.deadline));
            if expired {
                status.phase = ModbusPhase::TimedOut;
                status.error = Some("Modbus request timed out".into());
                status.reconnect_required = true;
            }
        }
        status.reconnect_required |= self.tainted;
        Some(status)
    }

    fn fail(
        &mut self,
        phase: ModbusPhase,
        now: Instant,
        error: impl Into<String>,
        reason: Option<Reason>,
    ) {
        if self.claim.is_none() {
            return;
        }
        self.tainted = true;
        if let Some(p) = &mut self.pending {
            // Do not replace the timeout/failure receipt with unrelated tail RX.
            if p.live() || !p.status.reconnect_required {
                p.finish(phase, now, Some(error.into()));
                if let (Some(key), Some(reason)) = (self.key, reason) {
                    p.report(key, reason);
                }
                p.status.reconnect_required = true;
            }
        }
    }

    pub(in crate::app_service) fn tick(&mut self, now: Instant) {
        let at = self.closing.map_or(now, |cutoff| cutoff.min(now));
        if let Some(p) = &self.pending {
            if p.live() && at >= p.deadline {
                let deadline = p.deadline;
                self.fail(
                    ModbusPhase::TimedOut,
                    deadline,
                    "Modbus request timed out",
                    Some(Reason::Timeout),
                );
            }
        }
    }

    pub(in crate::app_service) fn begin_local_disconnect(&mut self, now: Instant) {
        self.closing.get_or_insert(now);
    }

    pub(in crate::app_service) fn observe(
        &mut self,
        key: SessionKey,
        event: &TransportEvent,
        now: Instant,
    ) {
        self.initialize(key, now);
        if self.key != Some(key) {
            return;
        }
        match event {
            TransportEvent::Data { packet, request_id }
                if packet.route == Route::Default && packet.boundary == Boundary::Stream =>
            {
                let at = packet.timestamp;
                if self.closing.is_some_and(|cutoff| at > cutoff) {
                    return;
                }
                self.last_activity = Some(self.last_activity.map_or(at, |last| last.max(at)));
                if self.claim.is_none() {
                    return;
                }
                self.tick(at);
                if self.tainted {
                    return;
                }
                let Some(p) = self.pending.as_mut().filter(|p| p.live()) else {
                    self.fail(
                        ModbusPhase::ReconnectRequired,
                        at,
                        "Unexpected idle Modbus stream data",
                        Some(Reason::Mismatch),
                    );
                    return;
                };
                if at < p.started {
                    // A delayed delivery can reveal that the physical line
                    // was not idle for t3.5 before we admitted this request.
                    // Never accept a response under that invalid premise.
                    if p.status.mode == Mode::Rtu && p.started.duration_since(at) < p.gap {
                        let started = p.started;
                        self.fail(
                            ModbusPhase::Failed,
                            started,
                            "Modbus RTU frame interval was not idle",
                            Some(Reason::Conflict),
                        );
                    }
                    return;
                }
                match packet.direction {
                    Direction::Tx => {
                        if p.status.request_id.is_none()
                            || *request_id != p.status.request_id
                            || p.transmitted_at.is_some()
                            || packet.payload.as_ref() != p.frame.as_slice()
                        {
                            self.fail(
                                ModbusPhase::Failed,
                                at,
                                "Unexpected Modbus transmit acknowledgement",
                                Some(Reason::Mismatch),
                            );
                            return;
                        }
                        p.transmitted_at = Some(at);
                        p.status.phase = ModbusPhase::Transmitted;
                    }
                    Direction::Rx => {
                        if p.transmitted_at.is_none_or(|tx| at < tx) {
                            self.fail(
                                ModbusPhase::Failed,
                                at,
                                "Modbus receive preceded its transmit acknowledgement",
                                Some(Reason::Mismatch),
                            );
                            return;
                        }
                        match p.decoder.push(&packet.payload) {
                            Ok(None) => {}
                            Ok(Some(reply)) => {
                                let phase = if matches!(&reply, Reply::Exception(_)) {
                                    ModbusPhase::Exception
                                } else {
                                    ModbusPhase::Matched
                                };
                                p.status.reply = Some(reply);
                                p.finish(phase, at, None);
                                if phase == ModbusPhase::Matched {
                                    p.matched_at = Some(at);
                                }
                                if phase == ModbusPhase::Exception {
                                    p.report(key, Reason::ProtocolException);
                                }
                            }
                            Err(error) => {
                                self.fail(
                                    ModbusPhase::Failed,
                                    at,
                                    error.to_string(),
                                    Some(Reason::InvalidResponse),
                                );
                            }
                        }
                    }
                }
            }
            TransportEvent::SendFailed { request_id, error }
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.live() && p.status.request_id == Some(*request_id)) =>
            {
                self.tick(now);
                if !self.tainted {
                    self.fail(ModbusPhase::Failed, now, error.to_string(), None);
                }
            }
            TransportEvent::Closing | TransportEvent::Closed { .. } | TransportEvent::Error(_) => {
                self.tick(now);
                self.begin_local_disconnect(now);
                if self.pending.as_ref().is_some_and(Pending::live) {
                    let at = self.closing.unwrap_or(now);
                    self.fail(ModbusPhase::Cancelled, at, "Modbus connection ended", None);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use janus_protocols::modbus::ReadFunction;
    use std::sync::Arc;

    const KEY: SessionKey = SessionKey {
        session_id: 7,
        epoch: 4,
    };
    const STALE: SessionKey = SessionKey {
        session_id: 7,
        epoch: 3,
    };
    const TIMEOUT: Duration = Duration::from_millis(100);
    const GAP: Duration = Duration::from_millis(5);

    fn write() -> Operation {
        use janus_protocols::modbus::{WriteRequest, WriteValues};
        Operation::Write(WriteRequest {
            unit: 1,
            address: 0x1234,
            values: WriteValues::SingleRegister(0x9876),
        })
    }

    #[test]
    fn write_ack_requires_exact_session_ack_and_echo_in_both_modes() {
        use janus_protocols::modbus::WriteAck;
        let now = Instant::now();
        for mode in [Mode::Tcp, Mode::Rtu] {
            let mut r = ModbusRuntime::default();
            r.initialize(KEY, now);
            let start = now + GAP;
            let expected = write();
            let frame = r
                .prepare_operation(KEY, mode, expected.clone(), TIMEOUT, GAP, start)
                .unwrap();
            assert!(r.blocks_external());
            assert!(!r.can_release());
            assert!(r.accepted(11));
            r.observe(STALE, &event(start, Direction::Tx, Some(11), &frame), start);
            assert_eq!(r.status(start).unwrap().phase, ModbusPhase::Queued);
            r.observe(KEY, &event(start, Direction::Tx, Some(11), &frame), start);
            r.observe(STALE, &event(start, Direction::Rx, None, &frame), start);
            assert_eq!(r.status(start).unwrap().phase, ModbusPhase::Transmitted);
            r.observe(KEY, &event(start, Direction::Rx, None, &frame), start);
            let status = r.status(start).unwrap();
            assert_eq!(status.request, expected);
            assert_eq!(status.phase, ModbusPhase::Matched);
            assert_eq!(
                status.reply,
                Some(Reply::WriteAck(WriteAck {
                    function: 6,
                    address: 0x1234,
                    echo: 0x9876
                }))
            );
            assert!(r.can_release());
        }
    }

    #[test]
    fn write_wrong_echo_or_pre_ack_reply_is_uncertain_and_never_retries() {
        let now = Instant::now();
        for pre_ack in [false, true] {
            let mut r = ModbusRuntime::default();
            r.initialize(KEY, now);
            let frame = r
                .prepare_operation(KEY, Mode::Tcp, write(), TIMEOUT, GAP, now)
                .unwrap();
            assert!(r.accepted(11));
            let mut reply = frame.clone();
            if !pre_ack {
                r.observe(KEY, &event(now, Direction::Tx, Some(11), &frame), now);
                *reply.last_mut().unwrap() ^= 1;
            }
            r.observe(KEY, &event(now, Direction::Rx, None, &reply), now);
            let status = r.status(now).unwrap();
            assert_eq!(status.phase, ModbusPhase::Failed);
            assert!(status.reconnect_required);
            assert!(status.reply.is_none());
            assert!(r.blocks_external());
            assert!(!r.release());
            assert!(
                r.prepare_operation(KEY, Mode::Tcp, write(), TIMEOUT, GAP, now)
                    .is_err()
            );
        }
    }

    #[test]
    fn multiple_write_ack_validates_quantity_not_payload() {
        use janus_protocols::modbus::{WriteAck, WriteRequest, WriteValues};
        let now = Instant::now();
        for (function, values) in [
            (15, WriteValues::MultipleCoils(vec![true, false, true])),
            (
                16,
                WriteValues::MultipleRegisters(vec![0x1122, 0x3344, 0x5566]),
            ),
        ] {
            for quantity in [3, 2] {
                let mut r = ModbusRuntime::default();
                r.initialize(KEY, now);
                let request = Operation::Write(WriteRequest {
                    unit: 1,
                    address: 0x1234,
                    values: values.clone(),
                });
                let tx = r
                    .prepare_operation(KEY, Mode::Tcp, request, TIMEOUT, GAP, now)
                    .unwrap();
                assert!(r.accepted(11));
                r.observe(KEY, &event(now, Direction::Tx, Some(11), &tx), now);
                let rx = [0, 1, 0, 0, 0, 6, 1, function, 0x12, 0x34, 0, quantity];
                r.observe(KEY, &event(now, Direction::Rx, None, &rx), now);
                let status = r.status(now).unwrap();
                if quantity == 3 {
                    assert_eq!(status.phase, ModbusPhase::Matched);
                    assert_eq!(
                        status.reply,
                        Some(Reply::WriteAck(WriteAck {
                            function,
                            address: 0x1234,
                            echo: 3,
                        }))
                    );
                    assert!(r.can_release());
                } else {
                    assert_eq!(status.phase, ModbusPhase::Failed);
                    assert!(status.reconnect_required && status.reply.is_none());
                    assert!(!r.release());
                }
            }
        }
    }

    #[test]
    fn write_timeout_and_disconnect_never_admit_late_ack() {
        let now = Instant::now();
        for close in [false, true] {
            let mut r = ModbusRuntime::default();
            r.initialize(KEY, now);
            let frame = r
                .prepare_operation(KEY, Mode::Tcp, write(), TIMEOUT, GAP, now)
                .unwrap();
            assert!(r.accepted(11));
            r.observe(KEY, &event(now, Direction::Tx, Some(11), &frame), now);
            if close {
                r.begin_local_disconnect(now + GAP);
                r.observe(KEY, &TransportEvent::Closing, now + GAP);
            } else {
                r.tick(now + TIMEOUT);
            }
            let late = now + TIMEOUT + GAP;
            r.observe(KEY, &event(late, Direction::Rx, None, &frame), late);
            let status = r.status(late).unwrap();
            assert_eq!(
                status.phase,
                if close {
                    ModbusPhase::Cancelled
                } else {
                    ModbusPhase::TimedOut
                }
            );
            assert!(status.reconnect_required && status.reply.is_none());
            assert!(r.blocks_external());
            assert!(!r.release());
            assert!(
                r.prepare_operation(KEY, Mode::Tcp, write(), TIMEOUT, GAP, late)
                    .is_err()
            );
        }
    }

    #[test]
    fn write_tid_exhaustion_does_not_wrap_after_successful_read() {
        let now = Instant::now();
        let mut r = ModbusRuntime::default();
        r.initialize(KEY, now);
        r.next_tid = u16::MAX - 1;
        let frame = r
            .prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, now)
            .unwrap();
        assert_eq!(&frame[..2], &[255, 255]);
        r.accepted(11);
        r.observe(KEY, &event(now, Direction::Tx, Some(11), &frame), now);
        r.observe(
            KEY,
            &event(now, Direction::Rx, None, &tcp_reply(u16::MAX)),
            now,
        );
        assert!(r.release());
        assert!(
            r.prepare_operation(KEY, Mode::Tcp, write(), TIMEOUT, GAP, now)
                .is_err()
        );
        assert!(!r.blocks_external());
        assert!(r.status(now).is_none());
    }

    fn request() -> ReadRequest {
        ReadRequest {
            unit: 1,
            function: ReadFunction::HoldingRegisters,
            address: 0,
            quantity: 1,
        }
    }

    fn event(
        at: Instant,
        direction: Direction,
        id: Option<RequestId>,
        bytes: &[u8],
    ) -> TransportEvent {
        TransportEvent::Data {
            packet: crate::Packet {
                timestamp: at,
                direction,
                route: Route::Default,
                boundary: Boundary::Stream,
                payload: Arc::from(bytes),
                retain: false,
                mqtt_qos: None,
            },
            request_id: id,
        }
    }

    fn tcp_reply(tid: u16) -> Vec<u8> {
        let [hi, lo] = tid.to_be_bytes();
        vec![hi, lo, 0, 0, 0, 5, 1, 3, 2, 0x12, 0x34]
    }

    #[test]
    fn exact_epoch_ack_and_fragmented_reply_cannot_be_forged_by_stale_events() {
        let now = Instant::now();
        let mut r = ModbusRuntime::default();
        r.initialize(KEY, now);
        let frame = r
            .prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, now)
            .unwrap();
        assert_eq!(&frame[..2], &[0, 1]);
        assert!(r.blocks_external());
        assert!(!r.can_release());
        assert!(r.accepted(9));
        assert!(!r.accepted(10));
        r.observe(STALE, &event(now, Direction::Tx, Some(9), &frame), now);
        assert_eq!(r.status(now).unwrap().phase, ModbusPhase::Queued);
        r.observe(KEY, &event(now, Direction::Tx, Some(9), &frame), now);
        let reply = tcp_reply(1);
        r.observe(STALE, &event(now, Direction::Rx, None, &reply), now);
        // A future ID on a different epoch is ignored, but never on KEY.
        r.observe(STALE, &event(now, Direction::Rx, None, &tcp_reply(2)), now);
        r.observe(KEY, &event(now, Direction::Rx, None, &reply[..5]), now);
        assert_eq!(r.status(now).unwrap().phase, ModbusPhase::Transmitted);
        r.observe(KEY, &event(now, Direction::Rx, None, &reply[5..]), now);
        let status = r.status(now).unwrap();
        assert_eq!(status.phase, ModbusPhase::Matched);
        assert_eq!(status.reply, Some(Reply::Registers(vec![0x1234])));
        assert!(r.can_release());
        assert!(r.release());
        assert!(!r.blocks_external());
        let next = r
            .prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, now)
            .unwrap();
        assert_eq!(&next[..2], &[0, 2]);
    }

    #[test]
    fn timeout_reports_once_from_runtime_tick_not_status_poll() {
        let now = Instant::now();
        let mut r = ModbusRuntime::default();
        r.initialize(KEY, now);
        r.prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, now)
            .unwrap();
        r.accepted(7);
        assert_eq!(
            r.status(now + TIMEOUT).unwrap().phase,
            ModbusPhase::TimedOut
        );
        assert!(r.pending.as_ref().unwrap().diagnostic.is_none());
        r.tick(now + TIMEOUT);
        let id = r.pending.as_ref().unwrap().diagnostic.unwrap();
        r.tick(now + TIMEOUT + GAP);
        assert_eq!(r.pending.as_ref().unwrap().diagnostic, Some(id));
    }

    #[test]
    fn deadline_is_visible_without_tick_and_failure_keeps_claim() {
        let now = Instant::now();
        let mut r = ModbusRuntime::default();
        r.initialize(KEY, now);
        let frame = r
            .prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, now)
            .unwrap();
        r.accepted(5);
        r.observe(KEY, &event(now, Direction::Tx, Some(5), &frame), now);
        let end = now + TIMEOUT;
        let s = r.status(end).unwrap();
        assert_eq!(s.phase, ModbusPhase::TimedOut);
        assert!(s.reconnect_required);
        assert!(
            !r.prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, end)
                .is_ok()
        );
        assert!(!r.release());
        assert!(r.blocks_external());
        r.observe(KEY, &event(end, Direction::Rx, None, &tcp_reply(1)), end);
        assert_eq!(r.status(end).unwrap().phase, ModbusPhase::TimedOut);
    }

    #[test]
    fn unsubmitted_enqueue_failure_releases_only_new_claim_and_consumes_tid() {
        let now = Instant::now();
        let mut r = ModbusRuntime::default();
        r.initialize(KEY, now);
        r.prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, now)
            .unwrap();
        r.enqueue_failed(now);
        assert!(!r.blocks_external());
        let status = r.status(now).unwrap();
        assert_eq!(status.request_id, None);
        assert_eq!(status.phase, ModbusPhase::Failed);
        let frame = r
            .prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, now)
            .unwrap();
        assert_eq!(&frame[..2], &[0, 2]);
    }

    #[test]
    fn rtu_guard_uses_open_and_idle_rx_time_and_rejects_pre_ack_rx() {
        let now = Instant::now();
        let mut r = ModbusRuntime::default();
        r.initialize(KEY, now);
        assert!(
            r.prepare(KEY, Mode::Rtu, request(), TIMEOUT, GAP, now)
                .is_err()
        );
        let rx = now + GAP;
        r.observe(KEY, &event(rx, Direction::Rx, None, b"old"), rx);
        assert_eq!(r.ready_at(Mode::Rtu, GAP, rx), rx + GAP);
        assert!(
            r.prepare(KEY, Mode::Rtu, request(), TIMEOUT, GAP, rx)
                .is_err()
        );
        let start = rx + GAP;
        r.prepare(KEY, Mode::Rtu, request(), TIMEOUT, GAP, start)
            .unwrap();
        r.accepted(1);
        r.observe(KEY, &event(start, Direction::Rx, None, b"early"), start);
        assert_eq!(r.status(start).unwrap().phase, ModbusPhase::Failed);
        assert!(r.status(start).unwrap().reconnect_required);
        assert!(
            r.prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, start)
                .is_err()
        );
        assert!(!r.release());
    }

    #[test]
    fn delayed_pre_admission_rx_invalidates_rtu_silence() {
        let now = Instant::now();
        let mut r = ModbusRuntime::default();
        r.initialize(KEY, now);
        let start = now + GAP * 2;
        let frame = r
            .prepare(KEY, Mode::Rtu, request(), TIMEOUT, GAP, start)
            .unwrap();
        assert!(r.accepted(8));
        r.observe(
            KEY,
            &event(
                start - Duration::from_millis(1),
                Direction::Rx,
                None,
                b"old",
            ),
            start,
        );
        r.observe(KEY, &event(start, Direction::Tx, Some(8), &frame), start);
        assert_eq!(r.status(start).unwrap().phase, ModbusPhase::Failed);
        assert!(r.status(start).unwrap().reconnect_required);
    }

    #[test]
    fn exception_is_healthy_but_malformed_or_unexpected_idle_bytes_taint() {
        let now = Instant::now();
        for invalid in [false, true] {
            let mut r = ModbusRuntime::default();
            r.initialize(KEY, now);
            let frame = r
                .prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, now)
                .unwrap();
            r.accepted(1);
            r.observe(KEY, &event(now, Direction::Tx, Some(1), &frame), now);
            let response = if invalid {
                vec![0, 1, 0, 1, 0, 3, 1, 0x83, 2]
            } else {
                vec![0, 1, 0, 0, 0, 3, 1, 0x83, 2]
            };
            r.observe(KEY, &event(now, Direction::Rx, None, &response), now);
            if invalid {
                assert_eq!(r.status(now).unwrap().phase, ModbusPhase::Failed);
                assert!(!r.release());
            } else {
                assert_eq!(r.status(now).unwrap().phase, ModbusPhase::Exception);
                assert_eq!(r.status(now).unwrap().reply, Some(Reply::Exception(2)));
                assert!(r.can_release());
                r.observe(
                    KEY,
                    &event(now + GAP, Direction::Rx, None, b"tail"),
                    now + GAP,
                );
                assert_eq!(
                    r.status(now + GAP).unwrap().phase,
                    ModbusPhase::ReconnectRequired
                );
                assert!(!r.release());
            }
            assert!(r.blocks_external());
        }
    }

    #[test]
    fn transaction_id_exhaustion_does_not_wrap_or_admit_stale_session() {
        let now = Instant::now();
        let mut r = ModbusRuntime::default();
        r.initialize(KEY, now);
        r.next_tid = u16::MAX;
        assert!(
            r.prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, now)
                .is_err()
        );
        assert!(!r.blocks_external());
        assert!(
            r.prepare(STALE, Mode::Tcp, request(), TIMEOUT, GAP, now)
                .is_err()
        );
        assert!(r.status(now).is_none());
    }

    #[test]
    fn local_disconnect_accepts_only_prior_packet_timestamps() {
        let now = Instant::now();
        let mut r = ModbusRuntime::default();
        r.initialize(KEY, now);
        let frame = r
            .prepare(KEY, Mode::Tcp, request(), TIMEOUT, GAP, now)
            .unwrap();
        r.accepted(1);
        r.observe(KEY, &event(now, Direction::Tx, Some(1), &frame), now);
        let cutoff = now + GAP;
        r.begin_local_disconnect(cutoff);
        r.observe(
            KEY,
            &event(cutoff + GAP, Direction::Rx, None, &tcp_reply(1)),
            cutoff + GAP,
        );
        assert_eq!(
            r.status(cutoff + GAP).unwrap().phase,
            ModbusPhase::Transmitted
        );
        r.observe(
            KEY,
            &event(
                now + Duration::from_millis(1),
                Direction::Rx,
                None,
                &tcp_reply(1),
            ),
            cutoff + GAP,
        );
        assert_eq!(r.status(cutoff + GAP).unwrap().phase, ModbusPhase::Matched);
        assert!(!r.release());
    }
}
