//! Strict POSIX termios readback for the exact already-owned serial FD.
//! The serialport 4.10.1 getter's priority rules hide mixed or partial
//! modes, so reports/RTS decisions must use the native bit masks instead.
use super::port_flow;
use crate::TransportError;
use janus_core::SerialFlowControl;
use serialport::SerialPort;
use std::{
    io,
    mem::MaybeUninit,
    os::fd::{AsRawFd, RawFd},
};

fn decode_flow(
    input: libc::tcflag_t,
    control: libc::tcflag_t,
    start: libc::cc_t,
    stop: libc::cc_t,
) -> io::Result<SerialFlowControl> {
    let software = input & (libc::IXON | libc::IXOFF);
    // libc's Darwin CRTSCTS is the combination of its separate input and
    // output handshake flags (0x30000); requiring the full mask matters.
    let hardware = control & libc::CRTSCTS;
    match (software, hardware) {
        (0, 0) => Ok(SerialFlowControl::None),
        (s, 0)
            if s == libc::IXON | libc::IXOFF
                && input & libc::IXANY == 0
                && (start, stop) == (0x11, 0x13) =>
        {
            Ok(SerialFlowControl::XonXoff)
        }
        (0, h) if h == libc::CRTSCTS => Ok(SerialFlowControl::RtsCts),
        _ => Err(io::Error::other(
            "unsupported or inconsistent serial flow control readback",
        )),
    }
}

/// FD is borrowed from the live TTYPort whose owner holds it throughout this
/// read. tcgetattr operates on this descriptor only, not a path/reopened port.
pub(super) fn raw_flow_mode(fd: RawFd) -> io::Result<SerialFlowControl> {
    let mut termios = MaybeUninit::<libc::termios>::uninit();
    // SAFETY: the caller's live TTYPort owns the fd; tcgetattr initializes
    // this correctly sized local structure only when it returns success.
    if unsafe { libc::tcgetattr(fd, termios.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let termios = unsafe { termios.assume_init() };
    decode_flow(
        termios.c_iflag,
        termios.c_cflag,
        termios.c_cc[libc::VSTART],
        termios.c_cc[libc::VSTOP],
    )
}

pub(crate) fn unix_flow_mode(port: &serialport::TTYPort) -> io::Result<SerialFlowControl> {
    raw_flow_mode(port.as_raw_fd())
}

fn readback(actual: SerialFlowControl, desired: SerialFlowControl) -> io::Result<()> {
    if actual == desired {
        Ok(())
    } else {
        Err(io::Error::other("serial flow control readback mismatch"))
    }
}

pub(crate) fn set_unix_flow(
    port: &mut serialport::TTYPort,
    desired: SerialFlowControl,
) -> Result<(), TransportError> {
    // No overwrite of an unsupported pre-existing state: there is no safe
    // typed rollback for partial/mixed flow or non-standard control bytes.
    let old = unix_flow_mode(port).map_err(|err| TransportError::Operation(err.to_string()))?;
    if old == desired {
        return Ok(());
    }
    let apply = |port: &mut serialport::TTYPort, flow| {
        port.set_flow_control(port_flow(flow))
            .map_err(io::Error::other)?;
        readback(unix_flow_mode(port)?, flow)
    };
    if let Err(error) = apply(port, desired) {
        if let Err(rollback) = apply(port, old) {
            return Err(TransportError::Operation(format!(
                "serial flow configuration failed: {error}; rollback failed: {rollback}"
            )));
        }
        return Err(TransportError::InvalidConfiguration(error.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use SerialFlowControl::*;

    #[test]
    fn accepts_only_complete_mutually_exclusive_modes() {
        let both = libc::IXON | libc::IXOFF;
        let hw = libc::CRTSCTS;
        let decode = |i, c| decode_flow(i, c, 0x11, 0x13);
        assert_eq!(decode(0, 0).unwrap(), None);
        assert_eq!(decode(both, 0).unwrap(), XonXoff);
        assert_eq!(decode(0, hw).unwrap(), RtsCts);
        assert!(decode(libc::IXON, 0).is_err());
        assert!(decode(libc::IXOFF, 0).is_err());
        assert!(decode(both, hw).is_err());
        assert!(decode(both | libc::IXANY, 0).is_err());
        assert!(decode_flow(both, 0, 0x12, 0x13).is_err());
        assert!(decode_flow(both, 0, 0x11, 0x12).is_err());
        if hw.count_ones() > 1 {
            assert!(decode(0, hw & (hw - 1)).is_err());
        }
        assert_eq!(decode_flow(0, 0, 0, 0).unwrap(), None);
    }
}
