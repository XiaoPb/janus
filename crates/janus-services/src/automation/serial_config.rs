//! Typed, port-preserving UART configuration for a granted script connection.
use crate::{ConnectParams, Parity, RequestId, SerialFlowControl};
use flume::Sender;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LuaSerialConfig {
    pub baud_rate: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
    pub flow_control: Option<SerialFlowControl>,
}

impl LuaSerialConfig {
    pub(super) fn validate(self) -> Result<(), &'static str> {
        if self.baud_rate == 0
            || !(5..=8).contains(&self.data_bits)
            || !(1..=2).contains(&self.stop_bits)
        {
            Err("invalid serial configuration")
        } else {
            Ok(())
        }
    }

    pub(super) fn on_port(self, port: &str) -> Result<ConnectParams, &'static str> {
        self.validate()?;
        Ok(ConnectParams {
            port_name: port.to_owned(),
            baud_rate: self.baud_rate,
            data_bits: self.data_bits,
            parity: self.parity,
            stop_bits: self.stop_bits,
            flow_control: self.flow_control.unwrap_or_default(),
        })
    }
}

pub(super) type Reply = Sender<Result<LuaSerialConfig, &'static str>>;

pub(super) enum Call {
    Queued(LuaSerialConfig, Reply),
    Pending {
        id: RequestId,
        cfg: LuaSerialConfig,
        reply: Reply,
        until: Instant,
    },
    Done,
}

impl Call {
    pub(super) fn pending(
        id: RequestId,
        cfg: LuaSerialConfig,
        reply: Reply,
        until: Instant,
    ) -> Self {
        Self::Pending {
            id,
            cfg,
            reply,
            until,
        }
    }

    pub(super) fn complete(
        &mut self,
        id: RequestId,
        ok: bool,
        now: Instant,
        cancelled: bool,
    ) -> bool {
        if !matches!(self, Self::Pending { id: expected, .. } if *expected == id) {
            return false;
        }
        let Self::Pending {
            cfg, reply, until, ..
        } = std::mem::replace(self, Self::Done)
        else {
            unreachable!()
        };
        let result = if cancelled {
            Err("cancelled")
        } else if now >= until {
            Err("timeout")
        } else if !ok {
            Err("rejected")
        } else {
            Ok(cfg)
        };
        let _ = reply.try_send(result);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn cfg() -> LuaSerialConfig {
        LuaSerialConfig {
            baud_rate: 460_800,
            data_bits: 7,
            parity: Parity::Even,
            stop_bits: 2,
            flow_control: None,
        }
    }

    #[test]
    fn settings_are_typed_and_keep_exact_host_port() {
        let p = cfg().on_port("fixture-origin").unwrap();
        assert_eq!(p.port_name, "fixture-origin");
        assert_eq!(
            (p.baud_rate, p.data_bits, p.parity, p.stop_bits),
            (460_800, 7, Parity::Even, 2)
        );
        assert_eq!(cfg().flow_control, None);
        for flow in [
            SerialFlowControl::None,
            SerialFlowControl::XonXoff,
            SerialFlowControl::RtsCts,
        ] {
            let config = LuaSerialConfig {
                flow_control: Some(flow),
                ..cfg()
            };
            assert_eq!(config.on_port("fixture-origin").unwrap().flow_control, flow);
        }
        for bad in [
            LuaSerialConfig {
                baud_rate: 0,
                ..cfg()
            },
            LuaSerialConfig {
                data_bits: 4,
                ..cfg()
            },
            LuaSerialConfig {
                data_bits: 9,
                ..cfg()
            },
            LuaSerialConfig {
                stop_bits: 0,
                ..cfg()
            },
            LuaSerialConfig {
                stop_bits: 3,
                ..cfg()
            },
        ] {
            assert!(bad.on_port("fixture-origin").is_err());
        }
    }

    #[test]
    fn ack_not_guessed_or_stale() {
        for mode in ["success", "timeout", "cancelled", "rejected"] {
            let (send, recv) = flume::bounded(1);
            let now = Instant::now();
            let mut call = Call::pending(7, cfg(), send, now + Duration::from_secs(1));
            assert!(!call.complete(8, true, now, false));
            assert!(recv.is_empty());
            assert!(call.complete(
                7,
                mode != "rejected",
                if mode == "timeout" {
                    now + Duration::from_secs(1)
                } else {
                    now
                },
                mode == "cancelled"
            ));
            assert!(!call.complete(7, true, now, false));
            let got = recv.try_recv().unwrap();
            assert_eq!(
                got,
                if mode == "success" {
                    Ok(cfg())
                } else {
                    Err(mode)
                }
            );
        }
    }

    #[test]
    fn external_host_without_exact_serial_grant_is_denied_before_enqueue() {
        let (_, mut host) = super::super::Bridge::new();
        assert_eq!(
            host.configure_serial(cfg()),
            Err("permission denied".into())
        );
    }
}
