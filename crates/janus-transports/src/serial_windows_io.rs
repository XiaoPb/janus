//! Ordinary Windows UART: event-driven overlapped reads and bounded writes.
//! Write completion means Win32 accepted the bytes, not physical-line drain.
use super::SerialConfig;
use parking_lot::Mutex;
use std::{
    io,
    os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
    sync::Arc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::Communication::{
            COMMTIMEOUTS, DCB, EVENPARITY, GetCommState, NOPARITY, ODDPARITY, ONESTOPBIT,
            SetCommState, SetCommTimeouts, TWOSTOPBITS,
        },
        Foundation::{
            ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_MODE, OPEN_EXISTING, ReadFile, WriteFile,
        },
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Threading::{CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects},
        },
    },
    core::PCWSTR,
};

// The old driver write could continue after partial progress, then flush
// indefinitely. Allow bounded progress but keep the logical request below
// the service's 5s timeout. Cancellation still waits for terminal completion,
// which a faulty driver may delay. On failure a prefix may already have
// reached the device; callers must not automatically replay the request.
const WRITE_PROGRESS: Duration = Duration::from_millis(250);
const WRITE_TOTAL: Duration = Duration::from_secs(4);
const INFINITE_WAIT: u32 = u32::MAX;

fn native_error(error: windows::core::Error) -> io::Error {
    let code = error.code().0 as u32;
    if code & 0xffff0000 == 0x80070000 {
        io::Error::from_raw_os_error((code & 0xffff) as i32)
    } else {
        io::Error::other(error)
    }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn owned_event() -> io::Result<OwnedHandle> {
    // Default security makes this unnamed event non-inheritable.
    let h = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(native_error)?;
    Ok(unsafe { OwnedHandle::from_raw_handle(h.0) })
}

pub(super) struct Stop {
    event: OwnedHandle,
    stopped: Mutex<bool>,
}
impl Stop {
    pub(super) fn signal(&self) {
        let mut stopped = self.stopped.lock();
        *stopped = true;
        // Handle is owned through all in-flight calls and never replaced.
        let _ = unsafe { SetEvent(raw(&self.event)) };
    }
}

pub(super) struct Operation {
    // The owning COMPort sits beside this operation for its full lifetime.
    handle: usize,
    done: OwnedHandle,
    stop: Arc<Stop>,
}

impl Operation {
    fn transfer(
        &mut self,
        timeout: u32,
        submit: impl FnOnce(HANDLE, *mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> io::Result<usize> {
        let h = HANDLE(self.handle as *mut _);
        let mut mode = OVERLAPPED {
            hEvent: raw(&self.done),
            ..Default::default()
        };
        // Keep a raw pointer throughout: the kernel may update OVERLAPPED
        // concurrently while the request is pending; never borrow it shared.
        let mode = &raw mut mode;
        let mut count = 0;
        let stopped = self.stop.stopped.lock();
        if *stopped {
            return Err(io::ErrorKind::Interrupted.into());
        }
        unsafe { ResetEvent(raw(&self.done)) }.map_err(native_error)?;
        let submitted = submit(h, mode);
        drop(stopped);
        match submitted {
            Ok(()) => {
                unsafe { GetOverlappedResult(h, mode, &mut count, true) }.map_err(native_error)?;
                return Ok(count as usize);
            }
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {}
            Err(e) => return Err(native_error(e)),
        }
        // Once pending, 'mode' and the caller's buffer cannot leave this
        // frame until terminal completion, even after timeout/stop/failed wait.
        let status = unsafe {
            WaitForMultipleObjects(&[raw(&self.done), raw(&self.stop.event)], false, timeout)
        };
        if status == WAIT_OBJECT_0 {
            unsafe { GetOverlappedResult(h, mode, &mut count, true) }.map_err(native_error)?;
            return Ok(count as usize);
        }
        let error = if status == WAIT_TIMEOUT {
            io::ErrorKind::TimedOut.into()
        } else if status.0 == WAIT_OBJECT_0.0 + 1 {
            io::ErrorKind::Interrupted.into()
        } else {
            io::Error::last_os_error()
        };
        // ERROR_NOT_FOUND can mean the operation won the race; still reap
        // exact terminal completion before any storage is dropped/reused.
        let _ = unsafe { CancelIoEx(h, Some(mode)) };
        let completed = unsafe { GetOverlappedResult(h, mode, &mut count, true) };
        if completed.is_ok() {
            return Ok(count as usize);
        }
        Err(error)
    }

    pub(super) fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        let len = data.len();
        let n = self.transfer(INFINITE_WAIT, |h, mode| unsafe {
            ReadFile(h, Some(data), None, Some(mode))
        })?;
        if n > len {
            return Err(io::Error::other("invalid read count"));
        }
        Ok(n)
    }

    pub(super) fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        write_progress(data, Instant::now, |chunk, timeout| {
            self.transfer(timeout, |h, mode| unsafe {
                WriteFile(h, Some(chunk), None, Some(mode))
            })
        })
    }
}

fn write_progress(
    mut data: &[u8],
    now: impl Fn() -> Instant,
    mut transfer: impl FnMut(&[u8], u32) -> io::Result<usize>,
) -> io::Result<()> {
    let deadline = now() + WRITE_TOTAL;
    while !data.is_empty() {
        let left = deadline.saturating_duration_since(now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let chunk = &data[..data.len().min(u32::MAX as usize)];
        let wait_ms = left.min(WRITE_PROGRESS).as_millis().max(1) as u32;
        let n = transfer(chunk, wait_ms)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        if n > chunk.len() {
            return Err(io::Error::other("invalid write count"));
        }
        data = &data[n..];
    }
    Ok(())
}
pub(super) struct Pair {
    pub(super) write: (serialport::COMPort, Operation),
    pub(super) read: (serialport::COMPort, Operation),
    pub(super) stop: Arc<Stop>,
}

// DCB bitfields: CTS output gate, DSR output/input gates, XON/XOFF,
// and the two-bit RTS mode. DTR, fTXContinueOnXoff and unrelated fields
// are deliberately preserved except by the existing ordinary-open defaults.
use janus_core::SerialFlowControl;
const FLOW_MASK: u32 = 0x334c;
const RTS_MASK: u32 = 0x3000;
const RTS_ENABLE: u32 = 0x1000;
const RTS_HANDSHAKE: u32 = 0x2000;

/// Transform only the explicitly managed flow fields. Preserve manual RTS
/// in a live reconfiguration between non-hardware modes; leaving hardware
/// hands the line back in its deasserted manual state.
pub(crate) fn apply_flow(dcb: &mut DCB, mode: SerialFlowControl, preserve_manual_rts: bool) {
    let previous = dcb._bitfield & FLOW_MASK;
    let manual = if preserve_manual_rts
        && matches!(previous & RTS_MASK, 0 | RTS_ENABLE)
        && previous & 0x4 == 0
    {
        previous & RTS_MASK
    } else {
        0
    };
    dcb._bitfield = (dcb._bitfield & !FLOW_MASK)
        | match mode {
            SerialFlowControl::None => manual,
            SerialFlowControl::XonXoff => manual | 0x300,
            SerialFlowControl::RtsCts => RTS_HANDSHAKE | 0x4,
        };
    dcb.XonChar = 17;
    dcb.XoffChar = 19;
}

fn decode_flow(dcb: &DCB) -> io::Result<SerialFlowControl> {
    match dcb._bitfield & FLOW_MASK {
        0 | RTS_ENABLE => Ok(SerialFlowControl::None),
        0x300 | 0x1300 if (dcb.XonChar, dcb.XoffChar) == (17, 19) => Ok(SerialFlowControl::XonXoff),
        0x2004 => Ok(SerialFlowControl::RtsCts),
        _ => Err(io::Error::other(
            "unsupported or inconsistent serial flow control readback",
        )),
    }
}

fn same_dcb(a: &DCB, b: &DCB) -> bool {
    (
        a.BaudRate,
        a.ByteSize,
        a.Parity,
        a.StopBits,
        a._bitfield & 0x7fff,
    ) == (
        b.BaudRate,
        b.ByteSize,
        b.Parity,
        b.StopBits,
        b._bitfield & 0x7fff,
    ) && (
        a.XonChar,
        a.XoffChar,
        a.ErrorChar,
        a.EofChar,
        a.EvtChar,
        a.XonLim,
        a.XoffLim,
    ) == (
        b.XonChar,
        b.XoffChar,
        b.ErrorChar,
        b.EofChar,
        b.EvtChar,
        b.XonLim,
        b.XoffLim,
    )
}

fn read_dcb(handle: HANDLE) -> io::Result<DCB> {
    let mut dcb = DCB {
        DCBlength: std::mem::size_of::<DCB>() as u32,
        ..Default::default()
    };
    unsafe { GetCommState(handle, &mut dcb) }.map_err(native_error)?;
    Ok(dcb)
}

fn transact(
    old: DCB,
    desired: DCB,
    mut read: impl FnMut() -> io::Result<DCB>,
    mut write: impl FnMut(&DCB) -> io::Result<()>,
) -> Result<(), crate::TransportError> {
    if same_dcb(&old, &desired) {
        return Ok(());
    }
    let check = |actual: DCB, expected: &DCB| {
        if same_dcb(&actual, expected) {
            Ok(())
        } else {
            Err(io::Error::other("serial settings readback mismatch"))
        }
    };
    if let Err(error) = write(&desired)
        .and_then(|_| read())
        .and_then(|got| check(got, &desired))
    {
        if let Err(rollback) = write(&old)
            .and_then(|_| read())
            .and_then(|got| check(got, &old))
        {
            return Err(crate::TransportError::Operation(format!(
                "serial configuration failed: {error}; rollback failed: {rollback}"
            )));
        }
        return Err(crate::TransportError::InvalidConfiguration(
            error.to_string(),
        ));
    }
    Ok(())
}

fn remember_manual_lines(dcb: &mut DCB, rts: Option<bool>, dtr: Option<bool>) {
    // EscapeCommFunction doesn't guarantee that a subsequent GetCommState
    // describes the last requested output level. Keep known manual levels
    // across SetCommState and rollback; never override automatic modes.
    if matches!(dcb._bitfield & RTS_MASK, 0 | RTS_ENABLE)
        && dcb._bitfield & 4 == 0
        && let Some(level) = rts
    {
        dcb._bitfield = (dcb._bitfield & !RTS_MASK) | if level { RTS_ENABLE } else { 0 };
    }
    if matches!(dcb._bitfield & 0x30, 0 | 0x10)
        && let Some(level) = dtr
    {
        dcb._bitfield = (dcb._bitfield & !0x30) | if level { 0x10 } else { 0 };
    }
}

fn change_dcb(
    handle: HANDLE,
    manual_rts: Option<bool>,
    manual_dtr: Option<bool>,
    change: impl FnOnce(&mut DCB),
) -> Result<(), crate::TransportError> {
    let mut old = read_dcb(handle)
        .map_err(|err| crate::TransportError::InvalidConfiguration(err.to_string()))?;
    remember_manual_lines(&mut old, manual_rts, manual_dtr);
    let mut desired = old;
    change(&mut desired);
    transact(
        old,
        desired,
        || read_dcb(handle),
        |dcb| unsafe { SetCommState(handle, dcb) }.map_err(native_error),
    )
}

pub(crate) fn flow_mode(port: &serialport::COMPort) -> io::Result<SerialFlowControl> {
    decode_flow(&read_dcb(HANDLE(port.as_raw_handle()))?)
}

pub(crate) fn set_com_flow_with_lines(
    port: &serialport::COMPort,
    flow: SerialFlowControl,
    manual_rts: Option<bool>,
    manual_dtr: Option<bool>,
) -> Result<(), crate::TransportError> {
    change_dcb(
        HANDLE(port.as_raw_handle()),
        manual_rts,
        manual_dtr,
        |dcb| apply_flow(dcb, flow, true),
    )
}

/// The provenance is the same live, exclusively owned COMPort, whose owner
/// holds the writer lock for this entire call; never a reconstructed COM name.
pub(super) fn configure_raw_with_lines(
    raw: usize,
    cfg: &SerialConfig,
    manual_rts: Option<bool>,
    manual_dtr: Option<bool>,
) -> Result<(), crate::TransportError> {
    change_dcb(HANDLE(raw as *mut _), manual_rts, manual_dtr, |dcb| {
        apply_framing(dcb, cfg);
        dcb._bitfield = (dcb._bitfield | 1) & !2;
        if dcb.Parity != NOPARITY {
            dcb._bitfield |= 2;
        }
        apply_flow(dcb, cfg.flow_control, true);
    })
}

pub(crate) fn configure_com_port(
    port: &serialport::COMPort,
    cfg: &SerialConfig,
) -> Result<(), crate::TransportError> {
    configure_raw_with_lines(port.as_raw_handle() as usize, cfg, None, None)
}

pub(super) fn raw_flow_mode(raw: usize) -> io::Result<SerialFlowControl> {
    decode_flow(&read_dcb(HANDLE(raw as *mut _))?)
}

pub(crate) fn apply_framing(dcb: &mut DCB, cfg: &SerialConfig) {
    dcb.BaudRate = cfg.baud_rate;
    dcb.ByteSize = cfg.data_bits;
    dcb.Parity = match cfg.parity {
        janus_core::Parity::None => NOPARITY,
        janus_core::Parity::Even => EVENPARITY,
        janus_core::Parity::Odd => ODDPARITY,
    };
    dcb.StopBits = if cfg.stop_bits == 2 {
        TWOSTOPBITS
    } else {
        ONESTOPBIT
    };
}

fn default_framing(dcb: &mut DCB, cfg: &SerialConfig) {
    apply_framing(dcb, cfg);
    // Match serialport defaults: binary, no hardware/software flow, DTR/RTS
    // disabled (no extra modem line pulse), no strip-NUL/abort-on-error.
    dcb._bitfield = (dcb._bitfield & !0x7f7f) | 1 | (u32::from(dcb.Parity != NOPARITY) << 1);
    apply_flow(dcb, cfg.flow_control, false);
    dcb.ErrorChar = 0;
    dcb.EofChar = 26;
}

pub(super) fn open(cfg: &SerialConfig) -> io::Result<Pair> {
    if cfg.port_name.contains('\0') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let prefix = if cfg.port_name.starts_with('\\') {
        ""
    } else {
        r"\\.\"
    };
    let name = prefix
        .encode_utf16()
        .chain(cfg.port_name.encode_utf16())
        .chain([0])
        .collect::<Vec<_>>();
    let h = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .map_err(native_error)?;
    let writer = unsafe { OwnedHandle::from_raw_handle(h.0) };
    let mut dcb = DCB {
        DCBlength: std::mem::size_of::<DCB>() as u32,
        ..Default::default()
    };
    unsafe { GetCommState(raw(&writer), &mut dcb) }.map_err(native_error)?;
    default_framing(&mut dcb, cfg);
    unsafe { SetCommState(raw(&writer), &dcb) }.map_err(native_error)?;
    let mut applied = DCB {
        DCBlength: std::mem::size_of::<DCB>() as u32,
        ..Default::default()
    };
    unsafe { GetCommState(raw(&writer), &mut applied) }.map_err(native_error)?;
    if !same_dcb(&applied, &dcb) || decode_flow(&applied)? != cfg.flow_control {
        return Err(io::Error::other("serial settings readback mismatch"));
    }
    let timeouts = COMMTIMEOUTS {
        ReadIntervalTimeout: u32::MAX,
        ReadTotalTimeoutMultiplier: u32::MAX,
        // Win32 special mode: return queued bytes or wait for first byte.
        // Very long idle timeout, normally ended only by targeted stop.
        ReadTotalTimeoutConstant: u32::MAX - 1,
        WriteTotalTimeoutMultiplier: 0,
        WriteTotalTimeoutConstant: WRITE_PROGRESS.as_millis() as u32,
    };
    unsafe { SetCommTimeouts(raw(&writer), &timeouts) }.map_err(native_error)?;
    let reader =
        unsafe { BorrowedHandle::borrow_raw(writer.as_raw_handle()) }.try_clone_to_owned()?;
    let stop = Arc::new(Stop {
        event: owned_event()?,
        stopped: Mutex::new(false),
    });
    let wrap = |h: OwnedHandle| -> io::Result<_> {
        let operation = Operation {
            handle: h.as_raw_handle() as usize,
            done: owned_event()?,
            stop: stop.clone(),
        };
        // Supply serialport only with this exact owned handle for settings;
        // its synchronous read/write methods are not used for ordinary UART.
        let port = unsafe { serialport::COMPort::from_raw_handle(h.into_raw_handle()) };
        Ok((port, operation))
    };
    Ok(Pair {
        write: wrap(writer)?,
        read: wrap(reader)?,
        stop,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_before_submit_never_calls_kernel_io() {
        let stop = Arc::new(Stop {
            event: owned_event().unwrap(),
            stopped: Mutex::new(false),
        });
        let mut operation = Operation {
            handle: 0,
            done: owned_event().unwrap(),
            stop: stop.clone(),
        };
        stop.signal();
        let error = operation
            .transfer(10, |_, _| panic!("stopped I/O was submitted"))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn ordinary_open_framing_matches_existing_no_flow_or_modem_pulses() {
        let mut dcb = DCB {
            _bitfield: 0x7fff,
            ..Default::default()
        };
        let cfg = SerialConfig {
            baud_rate: 4800,
            data_bits: 7,
            stop_bits: 2,
            parity: janus_core::Parity::Even,
            ..SerialConfig::default()
        };
        default_framing(&mut dcb, &cfg);
        assert_eq!(
            (dcb.BaudRate, dcb.ByteSize, dcb.Parity, dcb.StopBits),
            (4800, 7, EVENPARITY, TWOSTOPBITS)
        );
        assert_eq!(dcb._bitfield, 0x83); // Preserve fTXContinueOnXoff as serialport does.
    }

    #[test]
    fn flow_masks_are_exact_and_manual_rts_is_not_hardware() {
        use janus_core::SerialFlowControl::*;
        for (mode, expected) in [(None, 0), (XonXoff, 0x300), (RtsCts, 0x2004)] {
            let mut dcb = DCB {
                _bitfield: 0x7fff,
                ..Default::default()
            };
            apply_flow(&mut dcb, mode, false);
            assert_eq!(dcb._bitfield & FLOW_MASK, expected);
            assert_eq!(dcb._bitfield & !FLOW_MASK, 0x7fff & !FLOW_MASK);
            assert_eq!(decode_flow(&dcb).unwrap(), mode);
            assert_eq!((dcb.XonChar, dcb.XoffChar), (17, 19));
        }
        // serialport's Hardware mapping uses RTS_ENABLE, not RTS_HANDSHAKE.
        let mut dcb = DCB {
            _bitfield: 0x1004,
            ..Default::default()
        };
        assert!(decode_flow(&dcb).is_err());
        dcb._bitfield = 0x1000;
        assert_eq!(decode_flow(&dcb).unwrap(), None);
        apply_flow(&mut dcb, XonXoff, true);
        assert_eq!(dcb._bitfield & FLOW_MASK, 0x1300);
        dcb.XonChar = 0;
        assert!(decode_flow(&dcb).is_err());
        dcb._bitfield = 0x2004;
        apply_flow(&mut dcb, None, true);
        assert_eq!(dcb._bitfield & FLOW_MASK, 0);
    }

    #[test]
    fn remembered_manual_lines_survive_configuration_and_leave_automatic_lines_alone() {
        let mut old = DCB {
            _bitfield: 1,
            ..Default::default()
        };
        remember_manual_lines(&mut old, Some(true), Some(true));
        assert_eq!(old._bitfield, 0x1011);
        let mut desired = old;
        apply_flow(&mut desired, SerialFlowControl::RtsCts, true);
        assert_eq!(desired._bitfield, 0x2015);
        remember_manual_lines(&mut desired, Some(false), None);
        assert_eq!(desired._bitfield, 0x2015);
    }

    #[test]
    fn transaction_rejects_mismatch_and_verifies_rollback() {
        use std::cell::{Cell, RefCell};
        let old = DCB {
            _bitfield: 0x1001,
            BaudRate: 9600,
            ..Default::default()
        };
        let desired = DCB {
            _bitfield: 0x2005,
            BaudRate: 115200,
            ..old
        };
        for bad_rollback in [false, true] {
            let live = Cell::new(old);
            let writes = RefCell::new(Vec::new());
            let result = transact(
                old,
                desired,
                || Ok(live.get()),
                |state| {
                    writes.borrow_mut().push(state._bitfield);
                    let mut applied = *state;
                    if writes.borrow().len() == 1 || bad_rollback {
                        applied._bitfield ^= 0x04;
                    }
                    live.set(applied);
                    Ok(())
                },
            );
            assert_eq!(*writes.borrow(), vec![desired._bitfield, old._bitfield]);
            assert!(matches!(
                (bad_rollback, result),
                (true, Err(crate::TransportError::Operation(_)))
                    | (false, Err(crate::TransportError::InvalidConfiguration(_)))
            ));
            if !bad_rollback {
                assert!(same_dcb(&old, &live.get()));
            }
        }
    }

    #[test]
    fn high_baud_driver_reject_or_clamp_rolls_back_without_false_success() {
        use std::cell::Cell;
        let old = DCB {
            BaudRate: 115_200,
            ..Default::default()
        };
        let desired = DCB {
            BaudRate: 12_000_000,
            ..old
        };
        for clamp in [false, true] {
            let live = Cell::new(old);
            let result = transact(
                old,
                desired,
                || Ok(live.get()),
                |state| {
                    if state.BaudRate == desired.BaudRate {
                        if !clamp {
                            return Err(io::Error::new(
                                io::ErrorKind::Unsupported,
                                "fixture rejects high baud",
                            ));
                        }
                        live.set(DCB {
                            BaudRate: 4_000_000,
                            ..*state
                        });
                    } else {
                        live.set(*state);
                    }
                    Ok(())
                },
            );
            assert!(matches!(
                result,
                Err(crate::TransportError::InvalidConfiguration(_))
            ));
            assert!(same_dcb(&old, &live.get()));
        }
        let live = Cell::new(old);
        transact(
            old,
            desired,
            || Ok(live.get()),
            |state| {
                live.set(*state);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(live.get().BaudRate, desired.BaudRate);
    }

    #[test]
    fn writes_resume_only_unwritten_tail_and_respect_progress_budget() {
        let start = Instant::now();
        let clock = std::cell::Cell::new(start);
        let mut count = 0;
        let err = write_progress(
            &[1, 2, 3, 4],
            || clock.get(),
            |chunk, timeout| {
                count += 1;
                if count == 1 {
                    assert_eq!((chunk, timeout), (&[1, 2, 3, 4][..], 250));
                    clock.set(start + WRITE_TOTAL - Duration::from_millis(35));
                    Ok(2)
                } else {
                    assert_eq!((chunk, timeout), (&[3, 4][..], 35));
                    clock.set(start + WRITE_TOTAL);
                    Ok(1)
                }
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert_eq!(count, 2);
        assert_eq!(
            write_progress(&[1], || start, |_, _| Ok(0))
                .unwrap_err()
                .kind(),
            io::ErrorKind::WriteZero
        );
    }
}
