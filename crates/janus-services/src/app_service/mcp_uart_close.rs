//! Exact already-open UART close admission for explicitly approved local MCP.

use super::{AppService, Connection, ServiceMode};
use crate::{SessionKey, StreamBinding, TransportState, TransportType};
use janus_transports::session::{IdleCloseOutcome, IdleCloseWitness};
use std::time::{Duration, Instant};

const DECISION_TIME: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpUartCloseRefusal {
    Stale,
    Expired,
    Busy,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    binding: StreamBinding,
    key: SessionKey,
}

struct Prompt {
    target: Target,
    issued: Instant,
    until: Instant,
}

impl Prompt {
    fn accept(
        self,
        now: Instant,
        current: impl FnOnce(Target) -> Option<Target>,
    ) -> Result<Target, McpUartCloseRefusal> {
        if now < self.issued || now >= self.until {
            return Err(McpUartCloseRefusal::Expired);
        }
        if current(self.target) != Some(self.target) {
            return Err(McpUartCloseRefusal::Stale);
        }
        Ok(self.target)
    }
}

/// Non-cloneable local approval receipt, not a remote grant or serializable token.
pub struct McpUartCloseConsent {
    prompt: Prompt,
    witness: IdleCloseWitness,
}

impl AppService {
    pub fn mcp_uart_close_is_current(&self, binding: StreamBinding, key: SessionKey) -> bool {
        self.mode == ServiceMode::Hardware
            && binding.transport == TransportType::Serial
            && binding.device_id == key.session_id
            && self.stream_binding(binding.device_id).ok() == Some(binding)
            && self.session_key(binding.device_id) == Some(key)
            && self
                .live_session(key)
                .is_some_and(|session| session.state == TransportState::Open)
    }

    fn mcp_require_uart_idle(&self, target: Target) -> Result<(), McpUartCloseRefusal> {
        let id = target.binding.device_id;
        let Some(Connection::Hardware { stream, .. }) = self.connections.get(&id) else {
            return Err(McpUartCloseRefusal::Stale);
        };
        let tx = &stream.history.transactions;
        // Never stop, drain, revoke, or override an owner's work here. The
        // transport itself rechecks pending sends/reconfiguration atomically.
        if self.automation.active(target.key)
            || self
                .recordings
                .get(&id)
                .is_some_and(|writer| !writer.done())
            || self.require_idle_csv(id).is_err()
            || self.require_idle_protocol_operation(id).is_err()
            || tx.busy()
            || tx.check_external().is_err()
        {
            return Err(McpUartCloseRefusal::Busy);
        }
        Ok(())
    }

    /// Capture a prompt without changing the target. The trusted local UI is
    /// responsible for the active pairing, approval and current pipe liveness.
    pub fn request_mcp_uart_close(
        &self,
        binding: StreamBinding,
        key: SessionKey,
    ) -> Result<McpUartCloseConsent, McpUartCloseRefusal> {
        if !self.mcp_uart_close_is_current(binding, key) {
            return Err(McpUartCloseRefusal::Stale);
        }
        let target = Target { binding, key };
        self.mcp_require_uart_idle(target)?;
        let witness = self
            .devices
            .idle_close_witness(key)
            .ok_or(McpUartCloseRefusal::Unavailable)?;
        let issued = Instant::now();
        let until = issued
            .checked_add(DECISION_TIME)
            .ok_or(McpUartCloseRefusal::Expired)?;
        Ok(McpUartCloseConsent {
            prompt: Prompt {
                target,
                issued,
                until,
            },
            witness,
        })
    }

    /// One-shot local approval: only a successfully queued close counts as
    /// success. Ordinary disconnect events/tail draining are unchanged, and
    /// no hardware/peer shutdown or post-close state is certified by this API.
    pub fn approve_mcp_uart_close(
        &mut self,
        consent: McpUartCloseConsent,
    ) -> Result<(), McpUartCloseRefusal> {
        let target = consent.prompt.accept(Instant::now(), |target| {
            self.mcp_uart_close_is_current(target.binding, target.key)
                .then_some(target)
        })?;
        self.mcp_require_uart_idle(target)?;
        match self.devices.request_idle_close(target.key, consent.witness) {
            IdleCloseOutcome::Requested => Ok(()),
            IdleCloseOutcome::Busy => Err(McpUartCloseRefusal::Busy),
            IdleCloseOutcome::Stale => Err(McpUartCloseRefusal::Stale),
            IdleCloseOutcome::Unavailable => Err(McpUartCloseRefusal::Unavailable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Read,
        net::{TcpListener, TcpStream},
        thread,
    };

    fn owned_loopback() -> (AppService, StreamBinding, SessionKey, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut app = AppService::new();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let key = app.session_key(id).unwrap();
        let binding = app.stream_binding(id).unwrap();
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        (app, binding, key, peer)
    }

    #[test]
    fn mcp_uart_close_rejects_real_tcp_and_forged_serial_claim_without_side_effect() {
        let (app, binding, key, peer) = owned_loopback();
        assert!(!app.mcp_uart_close_is_current(binding, key));
        let claimed = StreamBinding {
            transport: TransportType::Serial,
            ..binding
        };
        assert!(matches!(
            app.request_mcp_uart_close(binding, key),
            Err(McpUartCloseRefusal::Stale)
        ));
        assert!(matches!(
            app.request_mcp_uart_close(claimed, key),
            Err(McpUartCloseRefusal::Stale)
        ));
        assert_eq!(app.live_session(key).unwrap().state, TransportState::Open);
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            (&peer).read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn mcp_uart_close_receipt_expires_and_never_retargets() {
        let (mut app, current, key, _peer) = owned_loopback();
        let binding = StreamBinding {
            transport: TransportType::Serial,
            ..current
        };
        let target = Target { binding, key };
        let issued = Instant::now();
        let prompt = || Prompt {
            target,
            issued,
            until: issued + DECISION_TIME,
        };
        let rebound = Target {
            binding: StreamBinding {
                generation: binding.generation + 1,
                ..binding
            },
            ..target
        };
        let restarted = Target {
            key: SessionKey {
                epoch: key.epoch + 1,
                ..key
            },
            ..target
        };
        for stale in [rebound, restarted] {
            assert!(matches!(
                prompt().accept(issued, |_| Some(stale)),
                Err(McpUartCloseRefusal::Stale)
            ));
        }
        assert!(prompt().accept(issued, Some).is_ok());
        assert!(matches!(
            prompt().accept(issued + DECISION_TIME, |_| panic!(
                "expired approval cannot inspect a target"
            )),
            Err(McpUartCloseRefusal::Expired)
        ));
        assert!(matches!(
            prompt().accept(issued - Duration::from_millis(1), |_| panic!(
                "invalid timestamp cannot inspect a target"
            )),
            Err(McpUartCloseRefusal::Expired)
        ));
        // Even with a trusted fixture witness for the true TCP worker, the
        // synthetic UART prompt cannot close it. This deliberately bypasses
        // minting only in the test to independently verify the second gate.
        let witness = app.devices.idle_close_witness(key).unwrap();
        let receipt = McpUartCloseConsent {
            prompt: prompt(),
            witness,
        };
        assert_eq!(
            app.approve_mcp_uart_close(receipt),
            Err(McpUartCloseRefusal::Stale)
        );
        assert_eq!(app.live_session(key).unwrap().state, TransportState::Open);
    }

    #[test]
    fn mcp_uart_close_busy_guard_refuses_manually_owned_repeat_even_between_sends() {
        let (mut app, binding, key, peer) = owned_loopback();
        let target = Target { binding, key };
        let now = Instant::now();
        assert_eq!(app.mcp_require_uart_idle(target), Ok(()));
        let id = app
            .automation_start(
                key,
                crate::SendRequest::bytes(*b"test-only"),
                Duration::from_secs(60),
                None,
                false,
                now,
            )
            .unwrap();
        let keep = app.automation_quick_owner(key, id).unwrap();
        assert_eq!(
            app.mcp_require_uart_idle(target),
            Err(McpUartCloseRefusal::Busy)
        );
        assert!(app.automation_pause(key, id, now));
        assert_eq!(
            app.mcp_require_uart_idle(target),
            Err(McpUartCloseRefusal::Busy)
        );
        assert!(app.automation.active(key));
        assert!(app.automation_stop(key, id, now));
        assert_eq!(app.mcp_require_uart_idle(target), Ok(()));
        drop(keep);
        assert_eq!(app.live_session(key).unwrap().state, TransportState::Open);
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            (&peer).read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn mcp_uart_close_busy_guard_respects_terminal_capture_and_protocol_transaction() {
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!(
            "janus-close-fixture-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&scratch).unwrap();
        let scratch = Scratch(scratch);
        let (mut app, binding, key, mut peer) = owned_loopback();
        let target = Target { binding, key };
        app.start_terminal_recording(binding.device_id, &scratch.0.join("owned"), true, false)
            .unwrap();
        assert_eq!(
            app.mcp_require_uart_idle(target),
            Err(McpUartCloseRefusal::Busy)
        );
        app.stop_recording(binding.device_id).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while app.mcp_require_uart_idle(target) == Err(McpUartCloseRefusal::Busy) {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(app.mcp_require_uart_idle(target), Ok(()));
        let binding = app.bind_protocol(binding, "gh-rpc", 1, None).unwrap();
        let ticket = app
            .prepare_gh_rpc(binding, &crate::GhRpcCommand::LinkStatus { kind: 0 })
            .unwrap();
        let mut wire = vec![0; ticket.bytes().len()];
        app.submit_typed(ticket).unwrap();
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(
            app.mcp_require_uart_idle(Target { binding, key }),
            Err(McpUartCloseRefusal::Busy)
        );
        assert_eq!(app.live_session(key).unwrap().state, TransportState::Open);
    }

    #[test]
    fn mcp_uart_close_dispatch_closes_exact_owned_manager_session_once() {
        // Owned loopback exercises DeviceManager pending/close plumbing only.
        // It is not UART and cannot pass the public consent admission.
        let (mut app, _, key, mut peer) = owned_loopback();
        let stale_key = SessionKey {
            epoch: key.epoch + 1,
            ..key
        };
        let receipt = app.devices.idle_close_witness(key).unwrap();
        assert_eq!(
            app.devices.request_idle_close(stale_key, receipt),
            IdleCloseOutcome::Stale
        );
        assert_eq!(app.live_session(key).unwrap().state, TransportState::Open);
        let receipt = app.devices.idle_close_witness(key).unwrap();
        let duplicate = app.devices.idle_close_witness(key).unwrap();
        assert_eq!(
            app.devices.request_idle_close(key, receipt),
            IdleCloseOutcome::Requested
        );
        assert_eq!(
            app.devices.request_idle_close(key, duplicate),
            IdleCloseOutcome::Stale
        );
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        drop(peer);
        // TCP's local reader can finish on its independent 2 s read timeout
        // after the peer has already received EOF; allow normal tail drain.
        let until = Instant::now() + Duration::from_secs(5);
        while app.live_session(key).is_some() {
            app.pump();
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(1));
        }
    }
}
