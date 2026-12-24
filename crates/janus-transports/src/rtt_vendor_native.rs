//! Installed-only SEGGER RTT adapter. No profile may be activated until vendor
//! permission, exact ABI, pre-open firmware, attach/close and dependency evidence
//! are approved. This module contains no user hardware identity or test path.
use super::rtt_vendor_contract as wire;
#[cfg(unix)]
use super::rtt_vendor_unix as discovery;
#[cfg(windows)]
use super::{rtt_vendor_discovery::windows_observation as discovery, windows_driver};
#[cfg(unix)]
use discovery::ProbeReservation;
#[cfg(unix)]
use libloading::os::unix::Library;
#[cfg(windows)]
use libloading::os::windows::Library;
use probe_rs::probe::list::Lister;
use std::{
    ffi::{CString, c_char, c_void},
    ptr,
    time::{Duration, Instant},
};
use wire::{Catalog, Channel, Config, Error, OpenRequest, Stage, Vendor};
type Query = unsafe extern "system" fn() -> i32;
type One = unsafe extern "system" fn(i32) -> i32;
type Cmd = unsafe extern "system" fn(*const c_char, *mut c_char, i32) -> i32;
type Open = unsafe extern "system" fn(*const c_void, *const c_void) -> *const c_char;
type Close = unsafe extern "system" fn();
type Control = unsafe extern "system" fn(i32, *mut c_void) -> i32;
type Rx = unsafe extern "system" fn(i32, *mut u8, i32) -> i32;
type Tx = unsafe extern "system" fn(i32, *const u8, i32) -> i32;
#[repr(C)]
struct Descriptor {
    index: i32,
    direction: u32,
    name: [u8; 32],
    capacity: u32,
    flags: u32,
}
/// Each instance belongs solely to one Worker process; no foreign function
/// pointer, arbitrary debug operation or raw memory accessor leaves this module.
pub(super) struct NativeVendor {
    // Drop order: remove code first, then the pinned DLL candidate.
    _lib: Library,
    _guard: discovery::PreparedCandidate,
    _reservation: ProbeReservation,
    exec: Cmd,
    select: unsafe extern "system" fn(u32) -> i32,
    open: Open,
    close: Close,
    firmware: unsafe extern "system" fn(*mut c_char, i32),
    embedded: unsafe extern "system" fn(*const c_char, *mut c_char, i32) -> i32,
    index: unsafe extern "system" fn(*const c_char) -> i32,
    tif: One,
    speed: unsafe extern "system" fn(i32),
    get_speed: Query,
    connected: Query,
    connect: Query,
    halted: Query,
    is_open: Query,
    control: Control,
    rx: Rx,
    tx: Tx,
    // A halt observation before verified target data and at stop must agree.
    was_halted: Option<bool>,
    runtime_version: u32,
}
#[cfg(windows)]
struct ProbeReservation(windows::Win32::Foundation::HANDLE);
#[cfg(windows)]
impl ProbeReservation {
    fn take(serial: u32) -> Result<Self, Error> {
        use sha2::{Digest, Sha256};
        use windows::{
            Win32::{
                Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0},
                System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
            },
            core::PCWSTR,
        };
        let name = format!(
            "Local\\Janus.RttVendor.{:x}",
            Sha256::digest(serial.to_le_bytes())
        );
        let wide = name.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        let mutex = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }
            .map_err(|_| Error::Unverified)?;
        let state = unsafe { WaitForSingleObject(mutex, 0) };
        if state != WAIT_OBJECT_0 {
            if state == WAIT_ABANDONED {
                let _ = unsafe { ReleaseMutex(mutex) };
            }
            let _ = unsafe { CloseHandle(mutex) };
            return Err(Error::Unverified);
        }
        Ok(Self(mutex))
    }
}
#[cfg(windows)]
impl Drop for ProbeReservation {
    fn drop(&mut self) {
        use windows::Win32::{Foundation::CloseHandle, System::Threading::ReleaseMutex};
        let _ = unsafe { ReleaseMutex(self.0) };
        let _ = unsafe { CloseHandle(self.0) };
    }
}
#[cfg(windows)]
fn reject_redirect() -> Result<(), Error> {
    use windows::{Win32::System::LibraryLoader::GetModuleHandleW, core::w};
    // The OS can redirect even an absolute LoadLibrary path using an exe.local
    // marker. Reject it (including access errors), and already-loaded names.
    let exe = std::env::current_exe().map_err(|_| Error::Unverified)?;
    let mut marker = exe.as_os_str().to_owned();
    marker.push(".local");
    match std::fs::symlink_metadata(std::path::PathBuf::from(marker)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(Error::Unverified),
    }
    match unsafe { GetModuleHandleW(w!("JLink_x64.dll")) } {
        Err(e) if e.code().0 == 0x8007007eu32 as i32 => Ok(()),
        _ => Err(Error::Unverified),
    }
}
fn same_probe(request: &OpenRequest, fixture: bool) -> bool {
    // Every equal numeric serial on USB must be unique, including leading-zero
    // representations. Never resolve a second device by global enumeration order.
    let probes = Lister::new().list_all();
    let mut matching = probes.iter().filter(|p| {
        p.vendor_id == 0x1366
            && p.probe_type() == "J-Link"
            && p.serial_number.as_ref().and_then(|s| s.parse::<u32>().ok())
                == Some(request.config.serial)
    });
    let Some(p) = matching.next() else {
        return false;
    };
    let exact = matching.next().is_none()
        && p.product_id == request.product
        && p.interface == request.interface
        && p.serial_number.as_deref() == Some(request.usb_serial.as_str());
    #[cfg(windows)]
    return exact
        && (windows_driver::query_vendor_binding(
            request.vendor,
            request.product,
            Some(&request.usb_serial),
            request.interface,
        )
        .is_some()
            || ((fixture || request.explicit)
                && windows_driver::query(
                    request.vendor,
                    request.product,
                    Some(&request.usb_serial),
                    request.interface,
                )
                .status
                    == janus_core::diagnostic::DriverStatus::Compatible));
    #[cfg(unix)]
    {
        let _ = fixture;
        exact && request.explicit
    }
}
fn status(f: Query) -> Result<bool, ()> {
    match unsafe { [f(), f(), f()] } {
        [0, 0, 0] => Ok(false),
        [1, 1, 1] => Ok(true),
        _ => Err(()),
    }
}
fn rc(value: i32) -> Result<(), ()> {
    if value < 0 { Err(()) } else { Ok(()) }
}
fn checked_command(call: Cmd, command: &[u8]) -> Result<(), ()> {
    let mut error = [0 as c_char; 1024];
    let actual = unsafe {
        call(
            command.as_ptr().cast(),
            error.as_mut_ptr(),
            error.len() as i32,
        )
    };
    if actual < 0 || error[0] != 0 {
        Err(())
    } else {
        Ok(())
    }
}
fn bounded_text(buf: &[c_char]) -> Result<String, ()> {
    let Some(n) = buf.iter().position(|x| *x == 0) else {
        return Err(());
    };
    let bytes = buf[..n].iter().map(|n| *n as u8).collect::<Vec<_>>();
    let txt = String::from_utf8(bytes).map_err(|_| ())?;
    if txt.is_empty() || txt.chars().any(char::is_control) {
        Err(())
    } else {
        Ok(txt)
    }
}
impl NativeVendor {
    pub(super) fn verified(request: &OpenRequest) -> Result<Self, Error> {
        Self::verified_impl(request, false)
    }
    #[cfg(test)]
    pub(super) fn verified_for_fixture(request: &OpenRequest) -> Result<Self, Error> {
        Self::verified_impl(request, true)
    }
    fn verified_impl(request: &OpenRequest, fixture: bool) -> Result<Self, Error> {
        // Windows requires an observed file version; Unix may have no
        // authoritative version metadata only in the exact official physical
        // JLink directory. Neither accepts a caller supplied library path.
        #[cfg(windows)]
        if request.expected_version.is_none() {
            return Err(Error::Unverified);
        }
        if !request.config.valid() || !same_probe(request, fixture) {
            return Err(Error::Unverified);
        }
        let reservation = ProbeReservation::take(request.config.serial)?;
        #[cfg(windows)]
        let guard = discovery::prepare_vendor_runtime()
            .0
            .map_err(|_| Error::CandidateChanged)?;
        #[cfg(windows)]
        if guard.runtime_version() != request.expected_version {
            return Err(Error::CandidateChanged);
        }
        #[cfg(unix)]
        let guard = discovery::prepare(Some(request.expected_digest))
            .map_err(|_| Error::CandidateChanged)?;
        #[cfg(unix)]
        if guard.runtime_version() != request.expected_version {
            return Err(Error::CandidateChanged);
        }
        #[cfg(windows)]
        guard.revalidate().map_err(|_| Error::CandidateChanged)?;
        #[cfg(unix)]
        guard
            .verify_mapped_identity(guard.path())
            .map_err(|_| Error::Unverified)?;
        let expected = request
            .expected_digest
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>();
        if !guard.sha256().eq_ignore_ascii_case(&expected)
            || guard.identity_key() != request.expected_file
        {
            return Err(Error::CandidateChanged);
        };
        // Actual Windows worker should restrict all later dynamic resolutions to
        // System32. The reviewed profile must prove the selected DLL works under
        // that restriction. Never search CWD/PATH or unsigned companion modules.
        #[cfg(windows)]
        let (lib, module) = {
            reject_redirect()?;
            use windows::Win32::System::LibraryLoader::{
                LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
            };
            unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .map_err(|_| Error::Unverified)?;
            let lib = unsafe { Library::load_with_flags(guard.path(), 0x800) }
                .map_err(|_| Error::LibraryLoad)?;
            let raw = lib.into_raw();
            let lib = unsafe { Library::from_raw(raw) };
            let mut name = [0u16; 32768];
            let n = unsafe {
                windows::Win32::System::LibraryLoader::GetModuleFileNameW(
                    Some(windows::Win32::Foundation::HMODULE(raw as *mut c_void)),
                    &mut name,
                )
            } as usize;
            if n == 0 || n >= name.len() {
                return Err(Error::Unverified);
            }
            use std::os::windows::ffi::OsStringExt;
            guard
                .verify_mapped_file(&std::path::PathBuf::from(std::ffi::OsString::from_wide(
                    &name[..n],
                )))
                .map_err(|_| Error::Unverified)?;
            (lib, windows::Win32::Foundation::HMODULE(raw as *mut c_void))
        };
        #[cfg(unix)]
        let lib = discovery::load(&guard)?;
        macro_rules! sym {
            ($name:literal,$ty:ty) => {{
                let symbol = *unsafe { lib.get::<$ty>(concat!($name, "\0").as_bytes()) }
                    .map_err(|_| Error::AbiSymbolMissing)?;
                #[cfg(unix)]
                discovery::verify_symbol(&guard, symbol as *const c_void)?;
                #[cfg(windows)]
                {
                    use windows::{
                        Win32::{
                            Foundation::HMODULE,
                            System::LibraryLoader::{
                                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
                            },
                        },
                        core::PCWSTR,
                    };
                    let mut actual = HMODULE::default();
                    unsafe {
                        GetModuleHandleExW(
                            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                                | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            PCWSTR(symbol as *const u16),
                            &mut actual,
                        )
                    }
                    .map_err(|_| Error::AbiSymbolOwner)?;
                    if actual != module {
                        return Err(Error::AbiSymbolOwner);
                    }
                }
                symbol
            }};
        }
        let version = sym!("JLINKARM_GetDLLVersion", Query);
        let mut vendor = Self {
            exec: sym!("JLINKARM_ExecCommand", Cmd),
            select: sym!(
                "JLINKARM_EMU_SelectByUSBSN",
                unsafe extern "system" fn(u32) -> i32
            ),
            open: sym!("JLINKARM_OpenEx", Open),
            close: sym!("JLINKARM_Close", Close),
            firmware: sym!(
                "JLINKARM_GetFirmwareString",
                unsafe extern "system" fn(*mut c_char, i32)
            ),
            embedded: sym!(
                "JLINKARM_GetEmbeddedFWString",
                unsafe extern "system" fn(*const c_char, *mut c_char, i32) -> i32
            ),
            index: sym!(
                "JLINKARM_DEVICE_GetIndex",
                unsafe extern "system" fn(*const c_char) -> i32
            ),
            tif: sym!("JLINKARM_TIF_Select", One),
            speed: sym!("JLINKARM_SetSpeed", unsafe extern "system" fn(i32)),
            get_speed: sym!("JLINKARM_GetSpeed", Query),
            connected: sym!("JLINKARM_IsConnected", Query),
            connect: sym!("JLINKARM_Connect", Query),
            halted: sym!("JLINKARM_IsHalted", Query),
            is_open: sym!("JLINKARM_IsOpen", Query),
            control: sym!("JLINK_RTTERMINAL_Control", Control),
            rx: sym!("JLINK_RTTERMINAL_Read", Rx),
            tx: sym!("JLINK_RTTERMINAL_Write", Tx),
            _lib: lib,
            _guard: guard,
            _reservation: reservation,
            was_halted: None,
            runtime_version: 0,
        };
        // Resolve all required same-image ABI symbols first. The version query
        // is the first actual vendor function; no probe has been opened or
        // selected. Revalidate the mapped identity/signature/digest once more.
        vendor
            ._guard
            .revalidate()
            .map_err(|_| Error::CandidateChanged)?;
        let actual =
            u32::try_from(unsafe { version() }).map_err(|_| Error::RuntimeVersionMismatch)?;
        if actual == 0
            || request
                .expected_version
                .is_some_and(|expected| expected != actual)
        {
            return Err(Error::RuntimeVersionMismatch);
        }
        #[cfg(unix)]
        if !discovery::valid_runtime_version(actual) {
            return Err(Error::RuntimeVersionMismatch);
        }
        vendor.runtime_version = actual;
        Ok(vendor)
    }
}
impl Vendor for NativeVendor {
    fn runtime_version(&self) -> u32 {
        self.runtime_version
    }
    fn action(&mut self, stage: Stage, c: &Config) -> Result<(), ()> {
        match stage {
            Stage::Resolve => self._guard.revalidate().map_err(|_| ()),
            Stage::DisableFirmwareUpgrade => checked_command(self.exec, b"DisableAutoUpdateFW\0"),
            Stage::ForceAttach => checked_command(self.exec, b"ForceAttachTarget=1\0"),
            Stage::InhibitRetries => checked_command(self.exec, b"InhibitConnectRetries=1\0"),
            Stage::DisableStopMode => checked_command(self.exec, b"SetAllowStopMode=0\0"),
            Stage::PreserveRunState => checked_command(self.exec, b"SetRestartOnClose=0\0"),
            Stage::SelectProbe => rc(unsafe { (self.select)(c.serial) }),
            Stage::OpenProbe => {
                if unsafe { (self.open)(ptr::null(), ptr::null()) }.is_null() {
                    Ok(())
                } else {
                    Err(())
                }
            }
            Stage::VerifyFirmware => {
                let mut actual = [0 as c_char; 1024];
                let mut expected = [0 as c_char; 1024];
                unsafe { (self.firmware)(actual.as_mut_ptr(), actual.len() as i32) };
                let text = bounded_text(&actual)?;
                let (prefix, _) = text.split_once("compiled").ok_or(())?;
                let prefix = CString::new(prefix).map_err(|_| ())?;
                rc(unsafe {
                    (self.embedded)(
                        prefix.as_ptr(),
                        expected.as_mut_ptr(),
                        expected.len() as i32,
                    )
                })?;
                // Mismatch is terminal; never request an update or confirm a dialog.
                if text == bounded_text(&expected)? {
                    Ok(())
                } else {
                    Err(())
                }
            }
            Stage::InterfaceAndRate => {
                rc(unsafe { (self.tif)(1) })?;
                unsafe { (self.speed)(c.speed_khz as i32) };
                Ok(())
            }
            Stage::SelectDevice => {
                let name = CString::new(c.device.as_str()).map_err(|_| ())?;
                rc(unsafe { (self.index)(name.as_ptr()) })?;
                let command = CString::new(format!("Device = {}", c.device)).map_err(|_| ())?;
                checked_command(self.exec, command.as_bytes_with_nul())
            }
            Stage::Connect => {
                if !status(self.connected)? {
                    rc(unsafe { (self.connect)() })?;
                }
                if !status(self.connected)? || unsafe { (self.get_speed)() } != c.speed_khz as i32 {
                    return Err(());
                };
                if status(self.halted)? {
                    return Err(());
                }
                self.was_halted = Some(false);
                Ok(())
            }
            Stage::SetAddress => {
                let command =
                    CString::new(format!("SetRTTAddr 0x{:08X}", c.address)).map_err(|_| ())?;
                checked_command(self.exec, command.as_bytes_with_nul())
            }
            Stage::StartRtt => rc(unsafe { (self.control)(0, ptr::null_mut()) }),
            Stage::StopRtt => {
                let stop = rc(unsafe { (self.control)(1, ptr::null_mut()) });
                let state = status(self.halted);
                stop?;
                if state.ok() == self.was_halted && self.was_halted.is_some() {
                    Ok(())
                } else {
                    Err(())
                }
            }
            Stage::CloseProbe => {
                unsafe { (self.close)() };
                if status(self.is_open) == Ok(false) {
                    Ok(())
                } else {
                    Err(())
                }
            }
            Stage::Catalog => Err(()),
        }
    }
    fn catalog(&mut self) -> Result<Catalog, i32> {
        let deadline = Instant::now() + Duration::from_secs(2);
        let (up, down) = loop {
            let mut a = 0i32;
            let mut b = 1i32;
            let u = unsafe { (self.control)(3, (&raw mut a).cast()) };
            let d = unsafe { (self.control)(3, (&raw mut b).cast()) };
            if u >= 0 && d >= 0 {
                break (u, d);
            };
            if (u < 0 && u != -2) || (d < 0 && d != -2) || Instant::now() >= deadline {
                return Err(u.min(d));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        if up as usize > wire::MAX_CATALOG_CHANNELS || down as usize > wire::MAX_CATALOG_CHANNELS {
            return Err(-1001);
        };
        let mut catalog = Catalog::default();
        for (direction, count) in [(0, up), (1, down)] {
            for number in 0..count {
                let mut item = Descriptor {
                    index: number,
                    direction,
                    name: [0; 32],
                    capacity: 0,
                    flags: 0,
                };
                let result = unsafe { (self.control)(2, (&raw mut item).cast()) };
                if result < 0 {
                    return Err(result);
                }
                if item.index != number || item.direction != direction {
                    return Err(-1001);
                }
                // A successfully returned zero-capacity descriptor is not
                // configured yet. Preserve all other actual channel numbers
                // without trying to read/consume or compact its index.
                if item.capacity == 0 {
                    continue;
                }
                let end = item.name.iter().position(|v| *v == 0).ok_or(-1001)?;
                let name = std::str::from_utf8(&item.name[..end])
                    .map_err(|_| -1001)?
                    .to_owned();
                if name.chars().any(char::is_control) {
                    return Err(-1001);
                };
                let channel = Channel {
                    number: number as u8,
                    name,
                    capacity: item.capacity,
                };
                if direction == 0 {
                    catalog.up.push(channel)
                } else {
                    catalog.down.push(channel)
                }
            }
        }
        Ok(catalog)
    }
    fn read(&mut self, channel: u8, buf: &mut [u8]) -> i32 {
        unsafe { (self.rx)(i32::from(channel), buf.as_mut_ptr(), buf.len() as i32) }
    }
    fn write(&mut self, channel: u8, buf: &[u8]) -> i32 {
        unsafe { (self.tx)(i32::from(channel), buf.as_ptr(), buf.len() as i32) }
    }
}
