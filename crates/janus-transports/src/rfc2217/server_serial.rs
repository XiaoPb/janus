//! Native adapter. SerialPort is owned only by the worker for the active peer.
use super::{
    Command,
    server::{IO_TIMEOUT, SerialEndpoint},
};
use crate::serial::SerialConfig;
use serialport::{ClearBuffer, DataBits, FlowControl, Parity, SerialPort, StopBits};
use std::io::{self, Read, Write};

pub(super) fn open(config: &SerialConfig) -> io::Result<Box<dyn SerialEndpoint>> {
    let builder = serialport::new(&config.port_name, config.baud_rate)
        .data_bits(data_bits(config.data_bits).ok_or(io::ErrorKind::InvalidInput)?)
        .parity(match config.parity {
            janus_core::Parity::None => Parity::None,
            janus_core::Parity::Even => Parity::Even,
            janus_core::Parity::Odd => Parity::Odd,
        })
        .stop_bits(if config.stop_bits == 2 {
            StopBits::Two
        } else {
            StopBits::One
        })
        .timeout(IO_TIMEOUT);
    // Do not prescribe DTR level at open. Some drivers assert it on their own.
    let builder = builder.preserve_dtr_on_open();
    let port = builder.open()?;
    Ok(Box::new(Native {
        port,
        dtr: None,
        rts: None,
        brk: None,
    }))
}
struct Native {
    port: Box<dyn SerialPort>,
    dtr: Option<bool>,
    rts: Option<bool>,
    brk: Option<bool>,
}
fn data_bits(bits: u8) -> Option<DataBits> {
    Some(match bits {
        5 => DataBits::Five,
        6 => DataBits::Six,
        7 => DataBits::Seven,
        8 => DataBits::Eight,
        _ => return None,
    })
}
impl Read for Native {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.port.read(buf)
    }
}
impl Write for Native {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.port.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.port.flush()
    }
}
impl SerialEndpoint for Native {
    fn command(&mut self, request: Command) -> io::Result<Option<Command>> {
        use Command::*;
        Ok(Some(match request {
            Signature(v) if v.is_empty() => Signature(b"Janus".to_vec()),
            Signature(_) => return Ok(None),
            Baud(v) => {
                if v != 0 {
                    let _ = self.port.set_baud_rate(v);
                }
                Baud(self.port.baud_rate()?)
            }
            DataSize(v) => {
                if let Some(value) = data_bits(v) {
                    let _ = self.port.set_data_bits(value);
                }
                DataSize(match self.port.data_bits()? {
                    DataBits::Five => 5,
                    DataBits::Six => 6,
                    DataBits::Seven => 7,
                    DataBits::Eight => 8,
                })
            }
            Parity(v) => {
                if let Some(value) = match v {
                    1 => Some(serialport::Parity::None),
                    2 => Some(serialport::Parity::Odd),
                    3 => Some(serialport::Parity::Even),
                    _ => None,
                } {
                    let _ = self.port.set_parity(value);
                }
                Parity(match self.port.parity()? {
                    serialport::Parity::None => 1,
                    serialport::Parity::Odd => 2,
                    serialport::Parity::Even => 3,
                })
            }
            StopSize(v) => {
                if let Some(value) = match v {
                    1 => Some(StopBits::One),
                    2 => Some(StopBits::Two),
                    _ => None,
                } {
                    let _ = self.port.set_stop_bits(value);
                }
                StopSize(match self.port.stop_bits()? {
                    StopBits::One => 1,
                    StopBits::Two => 2,
                })
            }
            Control(v) => match self.control(v)? {
                Some(actual) => Control(actual),
                None => return Ok(None),
            },
            Purge(v) => {
                self.port.clear(match v {
                    1 => ClearBuffer::Input,
                    2 => ClearBuffer::Output,
                    3 => ClearBuffer::All,
                    _ => return Err(io::ErrorKind::InvalidInput.into()),
                })?;
                Purge(v)
            }
            ModemState(_) => ModemState(
                (u8::from(self.port.read_carrier_detect()?) << 7)
                    | (u8::from(self.port.read_ring_indicator()?) << 6)
                    | (u8::from(self.port.read_data_set_ready()?) << 5)
                    | (u8::from(self.port.read_clear_to_send()?) << 4),
            ),
            // Unsolicited notifications are not implemented: do not claim
            // a mask when no change stream has been enabled.
            LineMask(_) => LineMask(0),
            ModemMask(_) => ModemMask(0),
            _ => return Ok(None),
        }))
    }
}
impl Native {
    fn control(&mut self, value: u8) -> io::Result<Option<u8>> {
        Ok(match value {
            0..=3 | 13..=19 => {
                if let Some(flow) = flow_control_request(value)? {
                    let _ = self.port.set_flow_control(flow);
                }
                Some(match self.port.flow_control()? {
                    FlowControl::None => 1,
                    FlowControl::Software => 2,
                    FlowControl::Hardware => 3,
                })
            }
            4 => self.brk.map(|v| if v { 5 } else { 6 }),
            5 | 6 => {
                if value == 5 {
                    self.port.set_break()?;
                } else {
                    self.port.clear_break()?;
                }
                self.brk = Some(value == 5);
                Some(value)
            }
            7 => self.dtr.map(|v| if v { 8 } else { 9 }),
            8 | 9 => {
                self.port.write_data_terminal_ready(value == 8)?;
                self.dtr = Some(value == 8);
                Some(value)
            }
            10 => self.rts.map(|v| if v { 11 } else { 12 }),
            11 | 12 => {
                self.port.write_request_to_send(value == 11)?;
                self.rts = Some(value == 11);
                Some(value)
            }
            _ => None,
        })
    }
}

// serialport has a single shared flow setting, not independent direction or
// modem-signal flow options. Reject those instead of encoding shared state as
// though it were an independently applied setting. RFC 2217 has no error ACK.
fn flow_control_request(value: u8) -> io::Result<Option<FlowControl>> {
    match value {
        0 => Ok(None),
        1 => Ok(Some(FlowControl::None)),
        2 => Ok(Some(FlowControl::Software)),
        3 => Ok(Some(FlowControl::Hardware)),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Directional RFC 2217 flow control is unavailable",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_shared_flow_settings_can_be_applied_or_queried() {
        assert_eq!(flow_control_request(0).unwrap(), None);
        assert_eq!(flow_control_request(1).unwrap(), Some(FlowControl::None));
        assert_eq!(
            flow_control_request(2).unwrap(),
            Some(FlowControl::Software)
        );
        assert_eq!(
            flow_control_request(3).unwrap(),
            Some(FlowControl::Hardware)
        );
        for value in 13..=19 {
            assert_eq!(
                flow_control_request(value).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
        }
    }
}
