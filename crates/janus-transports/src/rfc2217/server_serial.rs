//! Native adapter. SerialPort is owned only by the worker for the active peer.
use super::{
    Command,
    server::{IO_TIMEOUT, SerialEndpoint},
};
use crate::serial::SerialConfig;
#[cfg(windows)]
use crate::serial::windows_io;
use janus_core::SerialFlowControl;
use serialport::{ClearBuffer, DataBits, FlowControl, Parity, SerialPort, StopBits};
#[cfg(windows)]
type NativePort = serialport::COMPort;
#[cfg(not(windows))]
type NativePort = serialport::TTYPort;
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
    // serialport 4.10.1's Windows Hardware builder sets RTS_ENABLE rather
    // than RTS_HANDSHAKE. Keep the original no-flow open and apply the exact
    // requested mode once, below, to the same exclusively owned COM handle.
    #[cfg(not(windows))]
    let builder = builder.flow_control(match config.flow_control {
        SerialFlowControl::None => FlowControl::None,
        SerialFlowControl::XonXoff => FlowControl::Software,
        SerialFlowControl::RtsCts => FlowControl::Hardware,
    });
    // Do not prescribe DTR level at open. Some drivers assert it on their own.
    let builder = builder.preserve_dtr_on_open();
    #[cfg(windows)]
    let port = builder.open_native()?;
    #[cfg(not(windows))]
    let mut port = builder.open_native()?;
    #[cfg(not(windows))]
    crate::serial::set_unix_flow(&mut port, config.flow_control).map_err(io::Error::other)?;
    #[cfg(windows)]
    windows_io::configure_com_port(&port, config).map_err(io::Error::other)?;
    let native = Native {
        port,
        dtr: None,
        rts: None,
        brk: None,
        break_needs_clear: false,
        #[cfg(windows)]
        config: config.clone(),
    };
    if native.flow_mode()? != config.flow_control {
        return Err(io::Error::other("RFC 2217 initial flow readback mismatch"));
    }
    Ok(Box::new(native))
}
struct Native {
    port: NativePort,
    #[cfg(windows)]
    config: SerialConfig,
    break_needs_clear: bool,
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
                    #[cfg(windows)]
                    self.configure(|config| config.baud_rate = v)?;
                    #[cfg(not(windows))]
                    let _ = self.port.set_baud_rate(v);
                }
                Baud(self.port.baud_rate()?)
            }
            DataSize(v) => {
                if let Some(value) = data_bits(v) {
                    #[cfg(windows)]
                    self.configure(|config| config.data_bits = v)?;
                    #[cfg(not(windows))]
                    let _ = self.port.set_data_bits(value);
                    #[cfg(windows)]
                    let _ = value;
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
                    #[cfg(windows)]
                    self.configure(|config| {
                        config.parity = match value {
                            serialport::Parity::None => janus_core::Parity::None,
                            serialport::Parity::Odd => janus_core::Parity::Odd,
                            serialport::Parity::Even => janus_core::Parity::Even,
                        }
                    })?;
                    #[cfg(not(windows))]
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
                    #[cfg(windows)]
                    self.configure(|config| config.stop_bits = v)?;
                    #[cfg(not(windows))]
                    let _ = self.port.set_stop_bits(value);
                    #[cfg(windows)]
                    let _ = value;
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
            ModemState(_) => match self.modem_state()? {
                Some(value) => ModemState(value),
                None => return Ok(None),
            },
            LineMask(_) => LineMask(0),
            ModemMask(_) => return Ok(None), // server owns per-peer subscription
            _ => return Ok(None),
        }))
    }
    fn modem_state(&mut self) -> io::Result<Option<u8>> {
        // Some real or virtual serial endpoints do not expose all four
        // pins. An unavailable sample is not a confirmed all-low state.
        let sample = (|| -> serialport::Result<u8> {
            Ok((u8::from(self.port.read_carrier_detect()?) << 7)
                | (u8::from(self.port.read_ring_indicator()?) << 6)
                | (u8::from(self.port.read_data_set_ready()?) << 5)
                | (u8::from(self.port.read_clear_to_send()?) << 4))
        })();
        Ok(sample.ok())
    }
    fn cleanup(&mut self) -> io::Result<()> {
        if self.break_needs_clear {
            self.port.clear_break()?;
            self.break_needs_clear = false;
            self.brk = Some(false);
        }
        Ok(())
    }
}
impl Drop for Native {
    fn drop(&mut self) {
        // Fallback for unwinding; normal serve exit reports cleanup failures.
        let _ = self.cleanup();
    }
}
impl Native {
    #[cfg(windows)]
    fn configure(&mut self, update: impl FnOnce(&mut SerialConfig)) -> io::Result<()> {
        let mut config = self.config.clone();
        update(&mut config);
        match crate::serial::configure_com_port_with_lines(&self.port, &config, self.rts, self.dtr)
        {
            Ok(()) => self.config = config,
            // The native helper checked restoration; reply with actual old tuple.
            Err(crate::TransportError::InvalidConfiguration(_)) => {}
            Err(error) => return Err(io::Error::other(error)),
        }
        Ok(())
    }
    fn flow_mode(&self) -> io::Result<SerialFlowControl> {
        #[cfg(windows)]
        {
            windows_io::flow_mode(&self.port)
        }
        #[cfg(not(windows))]
        {
            crate::serial::unix_flow_mode(&self.port)
        }
    }
    fn change_flow(&mut self, flow: FlowControl) -> io::Result<()> {
        let desired = match flow {
            FlowControl::None => SerialFlowControl::None,
            FlowControl::Software => SerialFlowControl::XonXoff,
            FlowControl::Hardware => SerialFlowControl::RtsCts,
        };
        #[cfg(windows)]
        match windows_io::set_com_flow_with_lines(&self.port, desired, self.rts, self.dtr) {
            Ok(()) => self.config.flow_control = desired,
            Err(crate::TransportError::InvalidConfiguration(_)) => {}
            Err(error) => return Err(io::Error::other(error)),
        }
        #[cfg(not(windows))]
        match crate::serial::set_unix_flow(&mut self.port, desired) {
            Ok(()) | Err(crate::TransportError::InvalidConfiguration(_)) => {}
            Err(error) => return Err(io::Error::other(error)),
        }
        if self.flow_mode()? == SerialFlowControl::RtsCts {
            self.rts = None;
        }
        Ok(())
    }
    fn control(&mut self, value: u8) -> io::Result<Option<u8>> {
        Ok(match value {
            0..=3 | 13..=19 => {
                if let Some(flow) = flow_control_request(value)? {
                    self.change_flow(flow)?;
                }
                Some(match self.flow_mode()? {
                    SerialFlowControl::None => 1,
                    SerialFlowControl::XonXoff => 2,
                    SerialFlowControl::RtsCts => 3,
                })
            }
            4 => self.brk.map(|v| if v { 5 } else { 6 }),
            5 | 6 => {
                if value == 5 {
                    self.break_needs_clear = true;
                    self.port.set_break()?;
                } else {
                    self.port.clear_break()?;
                    self.break_needs_clear = false;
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
            10 if self.flow_mode()? == SerialFlowControl::RtsCts => None,
            10 => self.rts.map(|v| if v { 11 } else { 12 }),
            11 | 12 => {
                if self.flow_mode()? == SerialFlowControl::RtsCts {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "RTS is owned by hardware flow control",
                    ));
                }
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
