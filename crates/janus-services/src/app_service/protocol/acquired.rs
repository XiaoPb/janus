//! Passive projections for locally admitted one-shot read transactions.
//! Only a matched, already validated reply can originate a dashboard sample.
use super::*;
use janus_protocols::modbus::{Operation, ReadFunction, Reply};

pub(super) const MODBUS_READ_ROUTE: &str = "modbus/read/rx";

impl PlainStream {
    pub(in crate::app_service) fn ensure_modbus_read_feed(&mut self) {
        if self.modbus_read.is_none() {
            let mut sidecar = PlainStream::new(self.source, self.started);
            sidecar.boundary = self.boundary;
            sidecar.protocol = &binding::MODBUS_READ;
            self.modbus_read = Some(Box::new(sidecar));
        }
    }

    pub(in crate::app_service) fn project_modbus_read(
        &mut self,
        session: crate::SessionKey,
        event: &crate::TransportEvent,
    ) {
        let crate::TransportEvent::Data { packet, .. } = event else {
            return;
        };
        if packet.direction != Direction::Rx
            || packet.timestamp < self.boundary
            || packet.route != crate::Route::Default
            || packet.boundary != crate::Boundary::Stream
        {
            return;
        }
        let Some(feed) = self.modbus_read.as_mut() else {
            return;
        };
        let Some(status) = self
            .history
            .transactions
            .modbus
            .take_matched_read(session, packet.timestamp)
        else {
            return;
        };
        let Some(fields) = modbus_fields(&status) else {
            return;
        };
        let at = packet
            .timestamp
            .saturating_duration_since(feed.started)
            .as_millis() as u64;
        feed.history.observed(at);
        if let Some(sink) = &mut feed.history.csv
            && packet.timestamp >= sink.since
        {
            for (name, value) in &fields {
                sink.offer_numbers(at, name, *value);
            }
        }
        feed.history.record(MODBUS_READ_ROUTE, at, fields, vec![]);
    }
}

fn modbus_fields(status: &ModbusStatus) -> Option<Vec<(String, f64)>> {
    if status.phase != ModbusPhase::Matched || status.request_id.is_none_or(|id| id == 0) {
        return None;
    }
    let Operation::Read(request) = status.request else {
        return None;
    };
    let numbers: Vec<f64> = match (&status.reply, request.function) {
        (Some(Reply::Bits(values)), ReadFunction::Coils | ReadFunction::DiscreteInputs) => {
            values.iter().map(|v| u8::from(*v) as f64).collect()
        }
        (
            Some(Reply::Registers(values)),
            ReadFunction::HoldingRegisters | ReadFunction::InputRegisters,
        ) => values.iter().map(|v| f64::from(*v)).collect(),
        _ => return None,
    };
    if numbers.len() != usize::from(request.quantity) {
        return None;
    }
    numbers
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let address = request.address.checked_add(u16::try_from(i).ok()?)?;
            Some((
                format!(
                    "modbus.u{}.fc{:02x}.r{}",
                    request.unit,
                    request.function.code(),
                    address
                ),
                v,
            ))
        })
        .collect()
}

/// GH commands prove the requested start address and word count, but no
/// universal stride is guaranteed across devices: identify each response word
/// by the exact requested register and its zero-based index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RegisterRead {
    Gh3220 { addr: u16, count: u8 },
    Gh3036 { addr: u16, count: u8 },
}
impl RegisterRead {
    pub(super) fn fields(self, response: &[u8]) -> Option<Vec<(String, f64)>> {
        let (chip, addr, count, be) = match self {
            Self::Gh3220 { addr, count } => ("gh3220", addr, count, true),
            Self::Gh3036 { addr, count } => ("gh3036", addr, count, false),
        };
        if count == 0 || response.len() != usize::from(count) * 2 {
            return None;
        }
        Some(
            response
                .chunks_exact(2)
                .enumerate()
                .map(|(index, bytes)| {
                    let bytes = [bytes[0], bytes[1]];
                    let value = if be {
                        u16::from_be_bytes(bytes)
                    } else {
                        u16::from_le_bytes(bytes)
                    };
                    (format!("{chip}.reg.{addr:04x}.{index}"), f64::from(value))
                })
                .collect(),
        )
    }
}

/// Only variants admitted by the acquisition-specific submit method. Raw
/// operator, factory and private API reads do not populate these fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AcquiredRead {
    Register(RegisterRead),
    Gh3220Link,
    Gh3220Opened,
    Gh3220Version { kind: u8 },
    Gh3036Link { kind: u8 },
    Gh3036Version { kind: u8 },
}
impl AcquiredRead {
    pub(super) fn projection(
        self,
        response: &[u8],
    ) -> Option<(Vec<(String, f64)>, Vec<(String, String)>)> {
        match self {
            Self::Register(read) => Some((read.fields(response)?, vec![])),
            Self::Gh3220Link if matches!(response, [0]) => {
                Some((vec![("gh3220.link_check.code".into(), 0.0)], vec![]))
            }
            Self::Gh3220Opened => {
                let [_, a, b, c, d] = response else {
                    return None;
                };
                Some((
                    vec![(
                        "gh3220.opened_func.mask".into(),
                        f64::from(u32::from_be_bytes([*a, *b, *c, *d])),
                    )],
                    vec![],
                ))
            }
            Self::Gh3220Version { kind } if (1..=255).contains(&response.len()) => Some((
                vec![],
                vec![(format!("gh3220.version.{kind}"), version_text(response))],
            )),
            Self::Gh3036Link { kind } if matches!(response, [0 | 1]) => Some((
                vec![(
                    format!("gh3036.link_status.{kind}.code"),
                    f64::from(response[0]),
                )],
                vec![],
            )),
            Self::Gh3036Version { kind } if (1..=150).contains(&response.len()) => {
                let version = version_text(response);
                Some((vec![], vec![(format!("gh3036.version.{kind}"), version)]))
            }
            _ => None,
        }
    }
}

fn version_text(response: &[u8]) -> String {
    std::str::from_utf8(response)
        .ok()
        .map(|s| s.trim_end_matches('\0'))
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .map(str::to_string)
        .unwrap_or_else(|| {
            response
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use janus_protocols::modbus::{Mode, ReadRequest};
    #[test]
    fn matched_read_fields_are_exact_and_reject_unrelated_shapes() {
        let mut status = ModbusStatus {
            mode: Mode::Tcp,
            request: Operation::Read(ReadRequest {
                unit: 7,
                function: ReadFunction::HoldingRegisters,
                address: 31,
                quantity: 2,
            }),
            request_id: Some(1),
            transaction_id: Some(1),
            phase: ModbusPhase::Matched,
            elapsed_ms: 1,
            reply: Some(Reply::Registers(vec![65535, 0])),
            error: None,
            reconnect_required: false,
        };
        assert_eq!(
            modbus_fields(&status).unwrap(),
            vec![
                ("modbus.u7.fc03.r31".into(), 65535.0),
                ("modbus.u7.fc03.r32".into(), 0.0)
            ]
        );
        status.phase = ModbusPhase::Exception;
        assert!(modbus_fields(&status).is_none());
        status.phase = ModbusPhase::Matched;
        status.reply = Some(Reply::Bits(vec![true, false]));
        assert!(modbus_fields(&status).is_none());
        status.request = Operation::Read(ReadRequest {
            unit: 8,
            function: ReadFunction::Coils,
            address: 31,
            quantity: 2,
        });
        assert_eq!(
            modbus_fields(&status).unwrap(),
            vec![
                ("modbus.u8.fc01.r31".into(), 1.0),
                ("modbus.u8.fc01.r32".into(), 0.0)
            ]
        );
        status.request_id = None;
        assert!(modbus_fields(&status).is_none());
    }
    #[test]
    fn register_projection_respects_gh_word_byte_order_and_count() {
        assert_eq!(
            RegisterRead::Gh3220 {
                addr: 0x1234,
                count: 2
            }
            .fields(&[0xab, 0xcd, 0x00, 0x00])
            .unwrap(),
            vec![
                ("gh3220.reg.1234.0".into(), 43981.0),
                ("gh3220.reg.1234.1".into(), 0.0)
            ]
        );
        assert_eq!(
            RegisterRead::Gh3036 {
                addr: 0x1234,
                count: 2
            }
            .fields(&[0xcd, 0xab, 0x00, 0x00])
            .unwrap(),
            vec![
                ("gh3036.reg.1234.0".into(), 43981.0),
                ("gh3036.reg.1234.1".into(), 0.0)
            ]
        );
        assert!(
            RegisterRead::Gh3036 {
                addr: 0x1234,
                count: 2
            }
            .fields(&[0, 0])
            .is_none()
        );
    }
}
