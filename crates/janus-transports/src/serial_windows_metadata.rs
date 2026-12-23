//! Present Windows Ports / Modem device metadata. Registry keys are read-only.
use std::collections::HashMap;
use windows::{
    Win32::{
        Devices::DeviceAndDriverInstallation::{
            DICS_FLAG_GLOBAL, DIGCF_PRESENT, DIREG_DEV, GUID_DEVCLASS_MODEM, GUID_DEVCLASS_PORTS,
            HDEVINFO, SETUP_DI_REGISTRY_PROPERTY, SP_DEVINFO_DATA, SPDRP_DEVICEDESC,
            SPDRP_FRIENDLYNAME, SPDRP_MFG, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
            SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW, SetupDiOpenDevRegKey,
        },
        Foundation::ERROR_SUCCESS,
        System::Registry::{KEY_QUERY_VALUE, RRF_RT_REG_SZ, RegGetValueW},
    },
    core::{Owned, PCWSTR, w},
};

struct Devices(HDEVINFO);
impl Drop for Devices {
    fn drop(&mut self) {
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn property(
    devices: HDEVINFO,
    dev: &SP_DEVINFO_DATA,
    key: SETUP_DI_REGISTRY_PROPERTY,
) -> Option<String> {
    let mut buffer = [0u8; 4096];
    let mut length = 0;
    unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            devices,
            dev,
            key,
            None,
            Some(&mut buffer),
            Some(&mut length),
        )
        .ok()?
    };
    let (words, remainder) = buffer.get(..length as usize)?.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let words = words
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|&v| v != 0)
        .collect::<Vec<_>>();
    decoded(&words)
}

fn decoded(words: &[u16]) -> Option<String> {
    let s = String::from_utf16_lossy(words);
    let value = s.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn port_name(devices: HDEVINFO, dev: &SP_DEVINFO_DATA) -> Option<String> {
    let key = unsafe {
        Owned::new(
            SetupDiOpenDevRegKey(
                devices,
                dev,
                DICS_FLAG_GLOBAL.0,
                0,
                DIREG_DEV,
                KEY_QUERY_VALUE.0,
            )
            .ok()?,
        )
    };
    let mut buffer = [0u16; 256];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    let status = unsafe {
        RegGetValueW(
            *key,
            PCWSTR::null(),
            w!("PortName"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = buffer.iter().position(|&v| v == 0).unwrap_or(buffer.len());
    decoded(&buffer[..end])
}

pub(crate) type PortMetadata = (Option<String>, Option<String>);

pub(crate) fn present() -> HashMap<String, PortMetadata> {
    let mut result = HashMap::new();
    for class in [GUID_DEVCLASS_PORTS, GUID_DEVCLASS_MODEM] {
        let Ok(devices) =
            (unsafe { SetupDiGetClassDevsW(Some(&class), PCWSTR::null(), None, DIGCF_PRESENT) })
        else {
            continue;
        };
        let devices = Devices(devices);
        for index in 0.. {
            let mut dev = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if unsafe { SetupDiEnumDeviceInfo(devices.0, index, &mut dev) }.is_err() {
                break;
            }
            let Some(name) = port_name(devices.0, &dev) else {
                continue;
            };
            let mfg = property(devices.0, &dev, SPDRP_MFG);
            let product = property(devices.0, &dev, SPDRP_FRIENDLYNAME)
                .or_else(|| property(devices.0, &dev, SPDRP_DEVICEDESC));
            result
                .entry(name.to_ascii_uppercase())
                .or_insert((mfg, product));
        }
    }
    result
}

#[cfg(feature = "mcp-serial-identity")]
pub(super) mod mcp_serial_identity {
    use super::*;
    use std::{
        ffi::c_void,
        mem::{offset_of, size_of},
        sync::atomic::{AtomicU64, Ordering},
    };
    use windows::{
        Win32::{
            Devices::{
                DeviceAndDriverInstallation::{
                    CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0,
                    CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
                    CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS,
                    DIGCF_DEVICEINTERFACE, HCMNOTIFICATION, SP_DEVICE_INTERFACE_DATA,
                    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SPINT_ACTIVE, SPINT_REMOVED,
                    SetupDiEnumDeviceInterfaces, SetupDiGetDeviceInstanceIdW,
                    SetupDiGetDeviceInterfaceDetailW, SetupDiGetDeviceInterfacePropertyW,
                },
                Properties::{DEVPROP_TYPE_STRING, DEVPROPTYPE},
                SerialCommunication::DEVPKEY_DeviceInterface_Serial_PortName,
            },
            Foundation::{
                ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_KEY_DOES_NOT_EXIST,
                ERROR_NO_MORE_ITEMS, ERROR_NOT_FOUND, SPAPI_E_KEY_DOES_NOT_EXIST,
            },
        },
        core::{GUID, HRESULT},
    };

    #[cfg(feature = "mcp-serial-unconfigured-open")]
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    #[cfg(feature = "mcp-serial-unconfigured-open")]
    use windows::Win32::{
        Devices::Communication::{DCB, GetCommState},
        Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE},
        Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE, OPEN_EXISTING},
    };

    #[cfg(feature = "mcp-serial-configured-handoff")]
    use crate::serial::{
        READ_TIMEOUT, SerialConfig, SerialTransport, WindowsSerialCleanupWitness,
        WindowsSerialLease,
    };
    #[cfg(feature = "mcp-serial-configured-handoff")]
    use std::{
        os::windows::io::{BorrowedHandle, IntoRawHandle},
        sync::Arc,
        time::Instant,
    };
    #[cfg(feature = "mcp-serial-configured-handoff")]
    use windows::Win32::Devices::Communication::{
        COMMTIMEOUTS, EVENPARITY, GetCommTimeouts, NOPARITY, ODDPARITY, ONESTOPBIT, SetCommState,
        SetCommTimeouts, TWOSTOPBITS,
    };

    // Microsoft: GUID_DEVINTERFACE_COMPORT is the device-interface class,
    // not the Ports setup class. SetupDiGetDeviceInterfaceDetailW returns the
    // opaque path attached to the same SP_DEVINFO_DATA (never a DOS alias).
    // https://learn.microsoft.com/windows-hardware/drivers/install/guid-devinterface-comport
    // https://learn.microsoft.com/windows/win32/api/setupapi/nf-setupapi-setupdigetdeviceinterfacedetailw
    const COM_INTERFACE: GUID = GUID::from_u128(0x86e0d1e0_8089_11d0_9ce4_08003e301f73);
    const MAX_ROWS: u32 = 512;
    const MAX_DETAIL_BYTES: usize = 8192;
    const MAX_TEXT_WORDS: usize = 512;
    static PNP_EPOCH: AtomicU64 = AtomicU64::new(1);

    #[non_exhaustive]
    #[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
    pub enum WindowsSerialIdentityError {
        #[error("not a canonical COM selection")]
        InvalidSelection,
        #[error("no matching present serial interface")]
        Missing,
        #[error("serial interface association is ambiguous")]
        Ambiguous,
        #[error("serial interface metadata unavailable")]
        Unavailable,
        #[cfg(feature = "mcp-serial-unconfigured-open")]
        #[error("exclusive communications handle unavailable")]
        HandleUnavailable,
        #[cfg(feature = "mcp-serial-configured-handoff")]
        #[error("serial configuration failed or could not be verified")]
        ConfigurationFailed,
        #[error("serial interface observation is stale")]
        Stale,
    }

    #[cfg(feature = "mcp-serial-unconfigured-open")]
    use WindowsSerialIdentityError::HandleUnavailable;
    use WindowsSerialIdentityError::{Ambiguous, InvalidSelection, Missing, Stale, Unavailable};
    type Result<T> = std::result::Result<T, WindowsSerialIdentityError>;

    #[derive(Clone)]
    struct Interface {
        registry_port: Option<String>,
        interface_port: Option<String>,
        path: Vec<u16>,
        instance: Vec<u16>,
    }

    #[derive(PartialEq, Eq)]
    struct Identity {
        port: String,
        path: Vec<u16>,
        instance: Vec<u16>,
    }

    struct Snapshot {
        identity: Identity,
        epoch: u64,
    }

    trait Provider {
        fn epoch(&self) -> u64;
        fn scan(&self) -> Result<Vec<Interface>>;
    }

    fn canonical_com(name: &str) -> Option<String> {
        // No trim, DOS prefix, leading zero, colon, path, or Unicode aliases.
        if !(4..=13).contains(&name.len()) || !name.is_ascii() {
            return None;
        }
        let (prefix, digits) = name.split_at(3);
        if !prefix.eq_ignore_ascii_case("COM")
            || digits.starts_with('0')
            || !digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        digits.parse::<u32>().ok()?;
        Some(name.to_ascii_uppercase())
    }

    fn observe(provider: &impl Provider, selected: &str) -> Result<Snapshot> {
        let port = canonical_com(selected).ok_or(InvalidSelection)?;
        let epoch = provider.epoch();
        if epoch == u64::MAX {
            return Err(Stale);
        }
        let rows = provider.scan()?;
        if epoch != provider.epoch() {
            return Err(Stale);
        }
        let mut found = None;
        for row in rows {
            let registry = row.registry_port.as_deref().and_then(canonical_com);
            let published = row.interface_port.as_deref().and_then(canonical_com);
            let registry_matches = registry.as_ref() == Some(&port);
            let interface_matches = published.as_ref() == Some(&port);
            if registry_matches || interface_matches {
                // Device-interface publication may omit this newer property.
                // When supplied, it must agree with the same devnode's COM.
                if found.is_some()
                    || !registry_matches
                    || (row.interface_port.is_some() && !interface_matches)
                {
                    return Err(Ambiguous);
                }
                found = Some(Identity {
                    port: port.clone(),
                    path: row.path,
                    instance: row.instance,
                });
            }
        }
        let identity = found.ok_or(Missing)?;
        if epoch != provider.epoch() {
            return Err(Stale);
        }
        Ok(Snapshot { identity, epoch })
    }

    impl Snapshot {
        fn current(&self, provider: &impl Provider) -> bool {
            provider.epoch() == self.epoch
                && observe(provider, &self.identity.port)
                    .is_ok_and(|seen| self.epoch == seen.epoch && self.identity == seen.identity)
        }
    }

    /// Opaque local proof of one present OS interface, not a hardware serial
    /// number guarantee. Never send its fields to an external client. The
    /// guard conservatively invalidates any COM interface notification.
    pub struct WindowsSerialIdentity {
        snapshot: Snapshot,
        _notification: Notification,
    }

    impl WindowsSerialIdentity {
        pub(in crate::serial) fn capture(selected: &str) -> Result<Self> {
            if canonical_com(selected).is_none() {
                return Err(InvalidSelection);
            }
            // Register before observing the current list, per CfgMgr guidance.
            // https://learn.microsoft.com/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_register_notification
            let notification = Notification::register()?;
            let snapshot = observe(&NativeProvider, selected)?;
            Ok(Self {
                snapshot,
                _notification: notification,
            })
        }

        pub fn is_current(&self) -> bool {
            self.snapshot.current(&NativeProvider)
        }
    }

    /// Private acquisition result. Holds the exclusively opened handle and
    /// the exact observation; offers no raw handle, configuration or I/O.
    /// Driver behavior on Open itself is not under the caller's control.
    #[cfg(feature = "mcp-serial-unconfigured-open")]
    pub struct WindowsUnconfiguredSerial {
        // Drop the handle before releasing its watcher.
        _handle: OwnedHandle,
        identity: WindowsSerialIdentity,
    }

    #[cfg(feature = "mcp-serial-unconfigured-open")]
    impl WindowsUnconfiguredSerial {
        /// Check only the OS association, not the live health or physical
        /// identity of the device behind the owned handle.
        pub fn identity_is_current(&self) -> bool {
            self.identity.is_current()
        }
    }

    #[cfg(feature = "mcp-serial-unconfigured-open")]
    impl WindowsSerialIdentity {
        /// Consume the original witness to acquire an unconfigured port.
        /// Only the already approved local owner may call this. No name,
        /// caller path, retry, fallback, DCB write, or serial traffic.
        pub fn acquire_unconfigured(self) -> Result<WindowsUnconfiguredSerial> {
            self.acquire_unconfigured_if(|| true)
        }

        /// Same owned acquisition, guarded by a caller's local approval.
        /// The gate must include the caller's deadline (rechecked after any
        /// long approval/liveness operation). It is rechecked after metadata
        /// calls, before dispatching Open/probe, and before returning ownership.
        /// A synchronous driver call already dispatched cannot be cancelled.
        pub fn acquire_unconfigured_if(
            self,
            current_local_approval: impl Fn() -> bool,
        ) -> Result<WindowsUnconfiguredSerial> {
            let handle = acquire(
                &self.snapshot,
                &NativeProvider,
                &NativeOpen,
                current_local_approval,
            )?;
            Ok(WindowsUnconfiguredSerial {
                _handle: handle,
                identity: self,
            })
        }
    }

    #[cfg(feature = "mcp-serial-unconfigured-open")]
    trait UnconfiguredBackend {
        type Handle;
        fn open(&self, path: &[u16]) -> Result<Self::Handle>;
        fn check_communications(&self, handle: &Self::Handle) -> Result<()>;
    }

    #[cfg(feature = "mcp-serial-unconfigured-open")]
    fn acquire<B: UnconfiguredBackend>(
        snapshot: &Snapshot,
        provider: &impl Provider,
        backend: &B,
        current_local_approval: impl Fn() -> bool,
    ) -> Result<B::Handle> {
        let guard = || {
            if current_local_approval()
                && snapshot.current(provider)
                && current_local_approval()
                && provider.epoch() == snapshot.epoch
            {
                Ok(())
            } else {
                Err(Stale)
            }
        };
        guard()?;
        // SetupAPI path retained exactly, with only one C terminator added.
        let path = snapshot
            .identity
            .path
            .iter()
            .copied()
            .chain([0])
            .collect::<Vec<_>>();
        if checked_text(&path)?.len() + 1 != path.len() {
            return Err(Unavailable);
        }
        if !current_local_approval() || provider.epoch() != snapshot.epoch {
            return Err(Stale);
        }
        let handle = backend.open(&path)?;
        guard()?;
        backend.check_communications(&handle)?;
        guard()?;
        Ok(handle)
    }

    #[cfg(feature = "mcp-serial-unconfigured-open")]
    struct NativeOpen;

    #[cfg(feature = "mcp-serial-unconfigured-open")]
    impl UnconfiguredBackend for NativeOpen {
        type Handle = OwnedHandle;

        fn open(&self, path: &[u16]) -> Result<OwnedHandle> {
            // The open operation can initialize driver defaults. No Janus
            // driver settings or data are sent even if later checks fail.
            // https://learn.microsoft.com/windows/win32/devio/communications-resource-handles
            // SAFETY: path is the checked terminated SetupAPI interface;
            // exclusive, open-existing, synchronous, null (noninherit) attrs.
            let handle = unsafe {
                CreateFileW(
                    PCWSTR(path.as_ptr()),
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_MODE(0),
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            }
            .map_err(|_| HandleUnavailable)?;
            // SAFETY: CreateFileW succeeded, transferring sole handle ownership.
            Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
        }

        fn check_communications(&self, handle: &OwnedHandle) -> Result<()> {
            // Read-only proof of communications capability, not physical
            // identity. Identity is rechecked separately against SetupAPI.
            let mut dcb = DCB {
                DCBlength: size_of::<DCB>() as u32,
                ..Default::default()
            };
            // SAFETY: live owned handle and writable sized DCB. Read only.
            unsafe { GetCommState(HANDLE(handle.as_raw_handle()), &mut dcb) }
                .map_err(|_| HandleUnavailable)
        }
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    use WindowsSerialIdentityError::ConfigurationFailed;

    /// Sealed result: retains the same owner-bound watcher and serial handle.
    /// This stage has no accessors for the handle, I/O, or runtime registration.
    #[cfg(feature = "mcp-serial-configured-handoff")]
    pub struct WindowsConfiguredSerial {
        handle: OwnedHandle,
        identity: WindowsSerialIdentity,
        config: SerialConfig,
        deadline: Instant,
    }

    /// Owner-thread authority for one provisional transport. It retains the
    /// original !Send PnP witness, never the driver's serial handle.
    #[cfg(feature = "mcp-serial-configured-handoff")]
    pub struct WindowsSerialHandoffOwner {
        identity: WindowsSerialIdentity,
        deadline: Instant,
        lease: Arc<WindowsSerialLease>,
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    impl WindowsSerialHandoffOwner {
        /// Call only after the exact privately staged driver reports Open.
        /// Before this CAS the driver cannot consume RX, transmit, or configure.
        /// On error/drop the staged driver releases its own handles only.
        pub fn adopt(self, current_local_approval: impl Fn() -> bool) -> Result<()> {
            let active = || approval_active(self.deadline, Instant::now, &current_local_approval);
            if active() && self.identity.is_current() && active() && self.lease.adopt() {
                Ok(())
            } else {
                Err(Stale)
            }
        }
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    impl Drop for WindowsSerialHandoffOwner {
        fn drop(&mut self) {
            self.lease.revoke();
        }
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    impl WindowsConfiguredSerial {
        pub fn identity_is_current(&self) -> bool {
            self.identity.is_current()
        }
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    impl WindowsConfiguredSerial {
        /// Transfer only the owned exact interface handle and frozen framing.
        /// The prospective driver can display the frozen port name, but has no
        /// resolver or mutable approval callback, and cannot reopen by name.
        pub fn prepare_handoff(
            self,
            deadline: Instant,
            current_local_approval: impl Fn() -> bool,
        ) -> Result<(
            SerialTransport,
            WindowsSerialHandoffOwner,
            WindowsSerialCleanupWitness,
        )> {
            use serialport::SerialPort;
            let Self {
                handle,
                identity,
                config,
                deadline: previous_deadline,
            } = self;
            let deadline = deadline.min(previous_deadline);
            let active = || approval_active(deadline, Instant::now, &current_local_approval);
            let guard = || {
                if active() && identity.is_current() && active() {
                    Ok(())
                } else {
                    Err(Stale)
                }
            };
            guard()?;
            // SAFETY: exclusive owned Win32 communications handle verified by
            // previous stages. FromRawHandle transfers it unchanged, but its
            // internal timeout cache starts at 100ms. Explicitly reapply the
            // already approved timeout once on this SAME handle to sync cache.
            // No DCB, line control or data operation dispatches during transfer.
            let mut port =
                unsafe { serialport::COMPort::from_raw_handle(handle.into_raw_handle()) };
            guard()?;
            port.set_timeout(READ_TIMEOUT)
                .map_err(|_| ConfigurationFailed)?;
            guard()?;
            let raw = HANDLE(port.as_raw_handle());
            let mut timeouts = COMMTIMEOUTS::default();
            // SAFETY: exact owned communications handle still held by COMPort;
            // GetCommTimeouts writes into a valid local structure, no new open.
            unsafe { GetCommTimeouts(raw, &mut timeouts) }.map_err(|_| ConfigurationFailed)?;
            if timeouts != guarded_timeouts() {
                return Err(ConfigurationFailed);
            }
            guard()?;
            // Do not use COMPort::try_clone: pinned serialport's Win32
            // implementation creates an inheritable handle. BorrowedHandle's
            // audited Windows std implementation duplicates with inherit=false
            // and DUPLICATE_SAME_ACCESS, without any inheritable interval.
            // SAFETY: this exact COMPort stays owned here through duplication.
            let original = unsafe { BorrowedHandle::borrow_raw(port.as_raw_handle()) };
            let read_owned = original
                .try_clone_to_owned()
                .map_err(|_| HandleUnavailable)?;
            guard()?;
            // SAFETY: ownership of the exact non-inheritable duplicate transfers.
            // Its cache defaults to 100ms; this receive-only handle's Read impl
            // uses ReadFile directly and the existing kernel timeouts.
            // Do not reset any settings or timeouts on this duplicate.
            let reader =
                unsafe { serialport::COMPort::from_raw_handle(read_owned.into_raw_handle()) };
            let (transport, lease, cleanup) =
                SerialTransport::verified_once(config, port, reader, deadline);
            Ok((
                transport,
                WindowsSerialHandoffOwner {
                    identity,
                    deadline,
                    lease,
                },
                cleanup,
            ))
        }
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    impl WindowsUnconfiguredSerial {
        /// Consume the owned handle and a frozen locally approved configuration.
        /// The owner supplies its exact current approval predicate and deadline;
        /// they are not obtained from a remote request. The predicate is checked
        /// again after each synchronous check; driver calls cannot be forced
        /// to return by the deadline. Failure drops the handle without rollback.
        pub fn configure_approved(
            self,
            approved: SerialConfig,
            deadline: Instant,
            approval_current: impl Fn() -> bool,
        ) -> Result<WindowsConfiguredSerial> {
            if !config_matches_port(&approved, &self.identity.snapshot.identity.port) {
                return Err(InvalidSelection);
            }
            let Self {
                _handle: handle,
                identity,
            } = self;
            let active = || approval_active(deadline, Instant::now, &approval_current);
            let handle = configure(handle, &NativeOpen, &approved, || {
                active() && identity.is_current() && active()
            })?;
            Ok(WindowsConfiguredSerial {
                handle,
                identity,
                config: approved,
                deadline,
            })
        }
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    fn approval_active(
        deadline: Instant,
        now: impl Fn() -> Instant,
        approval_current: impl Fn() -> bool,
    ) -> bool {
        now() < deadline && approval_current() && now() < deadline
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    fn config_matches_port(config: &SerialConfig, exact_port: &str) -> bool {
        config.port_name == exact_port && config.validate().is_ok()
            // Windows DCB rejects two stop bits in combination with 5 data bits.
            && !(config.data_bits == 5 && config.stop_bits == 2)
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    trait ConfigureBackend {
        type Handle;
        fn read_dcb(&self, h: &Self::Handle) -> Result<DCB>;
        fn write_dcb(&self, h: &Self::Handle, dcb: &DCB) -> Result<()>;
        fn write_timeouts(&self, h: &Self::Handle, t: &COMMTIMEOUTS) -> Result<()>;
        fn read_timeouts(&self, h: &Self::Handle) -> Result<COMMTIMEOUTS>;
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    fn configure<B: ConfigureBackend>(
        handle: B::Handle,
        backend: &B,
        config: &SerialConfig,
        current: impl Fn() -> bool,
    ) -> Result<B::Handle> {
        let guard = || if current() { Ok(()) } else { Err(Stale) };
        guard()?;
        let mut desired = backend.read_dcb(&handle)?;
        desired.BaudRate = config.baud_rate;
        desired.ByteSize = config.data_bits;
        desired.Parity = match config.parity {
            janus_core::Parity::None => NOPARITY,
            janus_core::Parity::Even => EVENPARITY,
            janus_core::Parity::Odd => ODDPARITY,
        };
        desired.StopBits = if config.stop_bits == 1 {
            ONESTOPBIT
        } else {
            TWOSTOPBITS
        };
        // fBinary must be set; fParity tracks our explicit parity selection.
        // The frozen approved flow mode controls CTS/RTS and XON/XOFF;
        // preserve unrelated fields and DTR, and an inherited manual RTS mode.
        desired._bitfield = (desired._bitfield | 1) & !2;
        if desired.Parity != NOPARITY {
            desired._bitfield |= 2;
        }
        crate::serial::windows_io::apply_flow(&mut desired, config.flow_control, true);
        guard()?;
        backend.write_dcb(&handle, &desired)?;
        guard()?;
        let got = backend.read_dcb(&handle)?;
        if (
            got.BaudRate,
            got.ByteSize,
            got.Parity,
            got.StopBits,
            got._bitfield & 0x7fff,
            got.XonChar,
            got.XoffChar,
        ) != (
            desired.BaudRate,
            desired.ByteSize,
            desired.Parity,
            desired.StopBits,
            desired._bitfield & 0x7fff,
            desired.XonChar,
            desired.XoffChar,
        ) {
            return Err(ConfigurationFailed);
        }
        let timeouts = guarded_timeouts();
        guard()?;
        backend.write_timeouts(&handle, &timeouts)?;
        guard()?;
        if backend.read_timeouts(&handle)? != timeouts {
            return Err(ConfigurationFailed);
        }
        guard()?;
        Ok(handle)
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    fn guarded_timeouts() -> COMMTIMEOUTS {
        let read_write_ms = READ_TIMEOUT.as_millis() as u32;
        // Matches the existing synchronous serialport Windows timeout policy.
        COMMTIMEOUTS {
            ReadIntervalTimeout: u32::MAX,
            ReadTotalTimeoutMultiplier: u32::MAX,
            ReadTotalTimeoutConstant: read_write_ms,
            WriteTotalTimeoutMultiplier: 0,
            WriteTotalTimeoutConstant: read_write_ms,
        }
    }

    #[cfg(feature = "mcp-serial-configured-handoff")]
    impl ConfigureBackend for NativeOpen {
        type Handle = OwnedHandle;

        fn read_dcb(&self, h: &OwnedHandle) -> Result<DCB> {
            let mut dcb = DCB {
                DCBlength: size_of::<DCB>() as u32,
                ..Default::default()
            };
            // SAFETY: same live owned handle and correctly sized writable DCB.
            unsafe { GetCommState(HANDLE(h.as_raw_handle()), &mut dcb) }
                .map_err(|_| ConfigurationFailed)?;
            Ok(dcb)
        }

        fn write_dcb(&self, h: &OwnedHandle, dcb: &DCB) -> Result<()> {
            // SAFETY: same live owned handle and initialized DCB from GetCommState.
            // SetCommState may affect hardware/driver state even without data I/O.
            // https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-setcommstate
            unsafe { SetCommState(HANDLE(h.as_raw_handle()), dcb) }.map_err(|_| ConfigurationFailed)
        }

        fn write_timeouts(&self, h: &OwnedHandle, t: &COMMTIMEOUTS) -> Result<()> {
            // SAFETY: same live owned handle and initialized timeout structure.
            unsafe { SetCommTimeouts(HANDLE(h.as_raw_handle()), t) }
                .map_err(|_| ConfigurationFailed)
        }

        fn read_timeouts(&self, h: &OwnedHandle) -> Result<COMMTIMEOUTS> {
            let mut t = COMMTIMEOUTS::default();
            // SAFETY: same live owned handle and writable timeout structure.
            unsafe { GetCommTimeouts(HANDLE(h.as_raw_handle()), &mut t) }
                .map_err(|_| ConfigurationFailed)?;
            Ok(t)
        }
    }

    #[cfg(all(test, feature = "mcp-serial-configured-handoff"))]
    mod configure_tests {
        use super::*;
        use std::{
            cell::{Cell, RefCell},
            rc::Rc,
        };

        struct FakeHandle(Rc<Cell<u32>>);
        impl Drop for FakeHandle {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        struct Fake {
            calls: RefCell<Vec<&'static str>>,
            expected: *const Cell<u32>,
            dcb: Cell<DCB>,
            timeouts: Cell<COMMTIMEOUTS>,
            fail: Option<&'static str>,
        }
        impl Fake {
            fn call(&self, name: &'static str, h: &FakeHandle) -> Result<()> {
                assert_eq!(self.expected, Rc::as_ptr(&h.0));
                self.calls.borrow_mut().push(name);
                if self.fail == Some(name) {
                    Err(ConfigurationFailed)
                } else {
                    Ok(())
                }
            }
        }
        impl ConfigureBackend for Fake {
            type Handle = FakeHandle;
            fn read_dcb(&self, h: &FakeHandle) -> Result<DCB> {
                self.call("read", h)?;
                let mut dcb = self.dcb.get();
                if self.fail == Some("mismatch") && self.calls.borrow().len() > 1 {
                    dcb.BaudRate = 1;
                }
                if self.fail == Some("flow mismatch") && self.calls.borrow().len() > 1 {
                    dcb._bitfield ^= 4;
                }
                Ok(dcb)
            }
            fn write_dcb(&self, h: &FakeHandle, dcb: &DCB) -> Result<()> {
                self.call("write", h)?;
                self.dcb.set(*dcb);
                Ok(())
            }
            fn write_timeouts(&self, h: &FakeHandle, t: &COMMTIMEOUTS) -> Result<()> {
                self.call("timeout", h)?;
                self.timeouts.set(*t);
                Ok(())
            }
            fn read_timeouts(&self, h: &FakeHandle) -> Result<COMMTIMEOUTS> {
                self.call("check timeout", h)?;
                let mut data = self.timeouts.get();
                if self.fail == Some("timeout mismatch") {
                    data.ReadTotalTimeoutConstant += 1;
                }
                Ok(data)
            }
        }
        #[::core::prelude::v1::test]
        fn configured_serial_rejects_approval_crossing_deadline() {
            let before = Instant::now();
            let deadline = before + std::time::Duration::from_secs(1);
            let clock = Cell::new(before);
            assert!(!approval_active(
                deadline,
                || clock.get(),
                || {
                    clock.set(deadline);
                    true
                }
            ));
            assert!(!approval_active(
                deadline,
                || clock.get(),
                || { panic!("already expired must not call approval") }
            ));
            clock.set(before);
            assert!(approval_active(deadline, || clock.get(), || true));
            assert!(!approval_active(deadline, || clock.get(), || false));
        }

        #[::core::prelude::v1::test]
        fn configured_serial_rejects_wrong_port_and_invalid_framing() {
            let mut cfg = SerialConfig::default();
            assert!(config_matches_port(&cfg, "COM1"));
            assert!(!config_matches_port(&cfg, "COM2"));
            cfg.port_name = "com1".to_owned();
            assert!(!config_matches_port(&cfg, "COM1"));
            cfg.port_name = "COM1".to_owned();
            cfg.baud_rate = 0;
            assert!(!config_matches_port(&cfg, "COM1"));
            cfg.baud_rate = 9600;
            cfg.data_bits = 5;
            cfg.stop_bits = 2;
            assert!(!config_matches_port(&cfg, "COM1"));
        }

        #[::core::prelude::v1::test]
        fn configured_serial_applies_nondefault_framing_without_adding_flow_or_line_toggles() {
            let drops = Rc::new(Cell::new(0));
            let backend = Fake {
                calls: RefCell::new(vec![]),
                expected: Rc::as_ptr(&drops),
                dcb: Cell::new(DCB {
                    _bitfield: 0x1234,
                    ..Default::default()
                }),
                timeouts: Cell::new(COMMTIMEOUTS::default()),
                fail: None,
            };
            let config = SerialConfig {
                baud_rate: 9600,
                data_bits: 7,
                stop_bits: 2,
                parity: janus_core::Parity::Odd,
                ..SerialConfig::default()
            };
            assert!(config_matches_port(&config, "COM1"));
            let h = configure(FakeHandle(drops.clone()), &backend, &config, || true).unwrap();
            let dcb = backend.dcb.get();
            assert_eq!(
                (
                    dcb.BaudRate,
                    dcb.ByteSize,
                    dcb.Parity,
                    dcb.StopBits,
                    dcb._bitfield
                ),
                (9600, 7, ODDPARITY, TWOSTOPBITS, 0x33)
            );
            drop(h);
            assert_eq!(drops.get(), 1);
        }

        #[::core::prelude::v1::test]
        fn configured_serial_same_handle_calls_guards_and_cleanup() {
            for (fail, stale_after, expected) in [
                (
                    None,
                    usize::MAX,
                    &["read", "write", "read", "timeout", "check timeout"][..],
                ),
                (None, 0, &[][..]),
                (None, 1, &["read"][..]),
                (None, 2, &["read", "write"][..]),
                (None, 4, &["read", "write", "read", "timeout"][..]),
                (
                    None,
                    5,
                    &["read", "write", "read", "timeout", "check timeout"][..],
                ),
                (Some("write"), usize::MAX, &["read", "write"][..]),
                (Some("mismatch"), usize::MAX, &["read", "write", "read"][..]),
                (
                    Some("flow mismatch"),
                    usize::MAX,
                    &["read", "write", "read"][..],
                ),
                (
                    Some("timeout"),
                    usize::MAX,
                    &["read", "write", "read", "timeout"][..],
                ),
                (
                    Some("timeout mismatch"),
                    usize::MAX,
                    &["read", "write", "read", "timeout", "check timeout"][..],
                ),
            ] {
                let drops = Rc::new(Cell::new(0));
                let backend = Fake {
                    calls: RefCell::new(vec![]),
                    expected: Rc::as_ptr(&drops),
                    dcb: Cell::new(DCB {
                        _bitfield: 0x1234,
                        ..Default::default()
                    }),
                    timeouts: Cell::new(COMMTIMEOUTS::default()),
                    fail,
                };
                let out = configure(
                    FakeHandle(drops.clone()),
                    &backend,
                    &SerialConfig::default(),
                    || backend.calls.borrow().len() < stale_after,
                );
                assert_eq!(*backend.calls.borrow(), expected);
                if fail.is_none() && stale_after == usize::MAX {
                    assert!(out.is_ok());
                    assert_eq!(drops.get(), 0);
                    let applied = backend.dcb.get()._bitfield;
                    assert_eq!(applied, 0x31);
                    // Seed 0x1234 mixes CTS gating, manual RTS enable and
                    // input software flow. Explicit None clears all managed
                    // flow bits, but does not touch unrelated/DTR bits.
                    assert_eq!(applied & 0x334c, 0);
                    assert_eq!(applied & !0x334f, 0x1234 & !0x334f);
                    assert_eq!(applied & 0x30, 0x1234 & 0x30);
                    assert_eq!(backend.timeouts.get().ReadTotalTimeoutConstant, 50);
                } else {
                    assert_eq!(
                        out.as_ref().err().copied(),
                        Some(if fail.is_some() {
                            ConfigurationFailed
                        } else {
                            Stale
                        })
                    );
                }
                drop(out);
                assert_eq!(drops.get(), 1);
            }
        }
    }

    struct Notification(HCMNOTIFICATION);

    impl Notification {
        fn register() -> Result<Self> {
            let filter = CM_NOTIFY_FILTER {
                cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
                FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
                u: CM_NOTIFY_FILTER_0 {
                    DeviceInterface: CM_NOTIFY_FILTER_0_0 {
                        ClassGuid: COM_INTERFACE,
                    },
                },
                ..Default::default()
            };
            let mut handle = HCMNOTIFICATION::default();
            // SAFETY: fully initialized filter, no caller context, static
            // callback and a valid writable notification output.
            let status =
                unsafe { CM_Register_Notification(&filter, None, Some(notified), &mut handle) };
            if status != CR_SUCCESS || handle.0.is_null() {
                return Err(Unavailable);
            }
            Ok(Self(handle))
        }
    }

    impl Drop for Notification {
        fn drop(&mut self) {
            // SAFETY: this guard owns exactly one CfgMgr registration; never
            // unregister from its callback. Static context cannot dangle.
            if unsafe { CM_Unregister_Notification(self.0) } != CR_SUCCESS {
                PNP_EPOCH.store(u64::MAX, Ordering::Release);
            }
        }
    }

    unsafe extern "system" fn notified(
        _: HCMNOTIFICATION,
        _: *const c_void,
        _: CM_NOTIFY_ACTION,
        _: *const CM_NOTIFY_EVENT_DATA,
        _: u32,
    ) -> u32 {
        let _ = PNP_EPOCH.try_update(Ordering::AcqRel, Ordering::Acquire, |epoch| {
            epoch.checked_add(1)
        });
        ERROR_SUCCESS.0
    }

    struct NativeProvider;

    impl Provider for NativeProvider {
        fn epoch(&self) -> u64 {
            PNP_EPOCH.load(Ordering::Acquire)
        }

        fn scan(&self) -> Result<Vec<Interface>> {
            // SAFETY: null enumerator/owner, address of static COM class GUID.
            let devs = unsafe {
                SetupDiGetClassDevsW(
                    Some(&COM_INTERFACE),
                    PCWSTR::null(),
                    None,
                    DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
                )
            }
            .map(Devices)
            .map_err(|_| Unavailable)?;
            let mut rows = Vec::new();
            for index in 0..=MAX_ROWS {
                let mut interface = SP_DEVICE_INTERFACE_DATA {
                    cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                    ..Default::default()
                };
                // SAFETY: live devinfo handle, matching class and valid output.
                match unsafe {
                    SetupDiEnumDeviceInterfaces(devs.0, None, &COM_INTERFACE, index, &mut interface)
                } {
                    Ok(()) if index < MAX_ROWS => {}
                    Err(error) if error.code() == ERROR_NO_MORE_ITEMS.to_hresult() => {
                        return Ok(rows);
                    }
                    _ => return Err(Unavailable),
                }
                if interface.InterfaceClassGuid != COM_INTERFACE
                    || interface.Flags & SPINT_ACTIVE == 0
                    || interface.Flags & SPINT_REMOVED != 0
                {
                    return Err(Unavailable);
                }
                let (path, device) = detail(devs.0, &interface)?;
                rows.push(Interface {
                    registry_port: registry_claim(devs.0, &device)?,
                    interface_port: interface_claim(devs.0, &interface)?,
                    path,
                    instance: instance(devs.0, &device)?,
                });
            }
            Err(Unavailable)
        }
    }

    fn detail(
        devs: HDEVINFO,
        interface: &SP_DEVICE_INTERFACE_DATA,
    ) -> Result<(Vec<u16>, SP_DEVINFO_DATA)> {
        type Detail = SP_DEVICE_INTERFACE_DETAIL_DATA_W;
        let offset = offset_of!(Detail, DevicePath);
        let mut size = 0;
        // SAFETY: per SetupAPI's size query, null detail buffer, zero length,
        // valid interface and writable required-size out pointer.
        let query = unsafe {
            SetupDiGetDeviceInterfaceDetailW(devs, interface, None, 0, Some(&mut size), None)
        };
        if !matches!(query, Err(error) if error.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult())
            || !(size_of::<Detail>().max(offset + size_of::<u16>())..=MAX_DETAIL_BYTES)
                .contains(&(size as usize))
            || !size.is_multiple_of(2)
        {
            return Err(Unavailable);
        }
        // Allocate zeroed, aligned backing including the variable UTF-16 tail.
        // The binding's C layout gives the x86/x64 native cbSize respectively.
        let mut data = vec![0u64; (size as usize).div_ceil(size_of::<u64>())];
        let buffer = data.as_mut_ptr().cast::<Detail>();
        // SAFETY: valid aligned allocation of checked size, write only cbSize.
        unsafe {
            std::ptr::addr_of_mut!((*buffer).cbSize).write_unaligned(size_of::<Detail>() as u32)
        };
        let mut device = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        let mut returned = 0;
        // SAFETY: detail and devinfo outputs stay live for the synchronous call.
        unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                devs,
                interface,
                Some(buffer),
                size,
                Some(&mut returned),
                Some(&mut device),
            )
        }
        .map_err(|_| Unavailable)?;
        if returned != size {
            return Err(Unavailable);
        }
        // SAFETY: the UTF-16 tail lies within the zeroed allocation, aligned
        // to u16 at the C field offset, and contains exactly the stated range.
        let words = unsafe {
            std::slice::from_raw_parts(
                data.as_ptr().cast::<u8>().add(offset).cast::<u16>(),
                (size as usize - offset) / 2,
            )
        };
        Ok((checked_text(words)?.to_vec(), device))
    }

    fn instance(devs: HDEVINFO, device: &SP_DEVINFO_DATA) -> Result<Vec<u16>> {
        let mut words = [0u16; MAX_TEXT_WORDS];
        let mut used = 0;
        // SAFETY: this devinfo entry came from the same live SetupAPI set.
        unsafe { SetupDiGetDeviceInstanceIdW(devs, device, Some(&mut words), Some(&mut used)) }
            .map_err(|_| Unavailable)?;
        Ok(checked_text(words.get(..used as usize).ok_or(Unavailable)?)?.to_vec())
    }

    fn absent(error: HRESULT) -> bool {
        error == ERROR_FILE_NOT_FOUND.to_hresult()
            || error == ERROR_NOT_FOUND.to_hresult()
            || error == ERROR_KEY_DOES_NOT_EXIST.to_hresult()
            || error == SPAPI_E_KEY_DOES_NOT_EXIST
    }

    fn registry_claim(devs: HDEVINFO, device: &SP_DEVINFO_DATA) -> Result<Option<String>> {
        // SAFETY: read-only key from same associated devnode; owned closes it.
        let handle = match unsafe {
            SetupDiOpenDevRegKey(
                devs,
                device,
                DICS_FLAG_GLOBAL.0,
                0,
                DIREG_DEV,
                KEY_QUERY_VALUE.0,
            )
        } {
            Ok(key) => unsafe { Owned::new(key) },
            Err(error) if absent(error.code()) => return Ok(None),
            Err(_) => return Err(Unavailable),
        };
        let mut words = [0u16; MAX_TEXT_WORDS];
        let mut bytes = size_of::<[u16; MAX_TEXT_WORDS]>() as u32;
        // SAFETY: buffer exactly matches byte count; RRF limits to REG_SZ.
        let e = unsafe {
            RegGetValueW(
                *handle,
                PCWSTR::null(),
                w!("PortName"),
                RRF_RT_REG_SZ,
                None,
                Some(words.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if e == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if e != ERROR_SUCCESS || !bytes.is_multiple_of(2) {
            return Err(Unavailable);
        }
        let words = words.get(..bytes as usize / 2).ok_or(Unavailable)?;
        Ok(Some(String::from_utf16_lossy(checked_text(words)?)))
    }

    fn interface_claim(
        devs: HDEVINFO,
        interface: &SP_DEVICE_INTERFACE_DATA,
    ) -> Result<Option<String>> {
        let mut bytes = [0u8; MAX_TEXT_WORDS * 2];
        let mut used = 0;
        let mut kind = DEVPROPTYPE::default();
        // SAFETY: matching SetupAPI interface and property key; valid outputs.
        match unsafe {
            SetupDiGetDeviceInterfacePropertyW(
                devs,
                interface,
                &DEVPKEY_DeviceInterface_Serial_PortName,
                &mut kind,
                Some(&mut bytes),
                Some(&mut used),
                0,
            )
        } {
            Ok(()) if kind == DEVPROP_TYPE_STRING && used.is_multiple_of(2) => {}
            Err(error) if absent(error.code()) => return Ok(None),
            _ => return Err(Unavailable),
        }
        let mut words = [0u16; MAX_TEXT_WORDS];
        let used = used as usize;
        let bytes = bytes.get(..used).ok_or(Unavailable)?;
        for (word, [a, b]) in words.iter_mut().zip(bytes.as_chunks::<2>().0) {
            *word = u16::from_le_bytes([*a, *b]);
        }
        Ok(Some(String::from_utf16_lossy(checked_text(
            &words[..used / 2],
        )?)))
    }

    fn checked_text(words: &[u16]) -> Result<&[u16]> {
        let end = words
            .iter()
            .position(|&word| word == 0)
            .ok_or(Unavailable)?;
        let prefix = &words[..end];
        if prefix.is_empty()
            || words[end..].iter().any(|&word| word != 0)
            || char::decode_utf16(prefix.iter().copied())
                .any(|ch| ch.is_err() || ch.is_ok_and(char::is_control))
        {
            return Err(Unavailable);
        }
        Ok(prefix)
    }

    #[cfg(all(test, feature = "mcp-serial-unconfigured-open"))]
    mod acquire_tests {
        use super::*;
        use std::{
            cell::{Cell, RefCell},
            rc::Rc,
        };

        struct FakePortMap {
            epoch: Rc<Cell<u64>>,
            rows: Vec<Interface>,
            scan_revokes: Cell<bool>,
            approval_current: Cell<bool>,
        }

        impl Provider for FakePortMap {
            fn epoch(&self) -> u64 {
                self.epoch.get()
            }
            fn scan(&self) -> Result<Vec<Interface>> {
                if self.scan_revokes.get() {
                    self.approval_current.set(false);
                }
                Ok(self.rows.clone())
            }
        }

        #[derive(Clone, Copy)]
        enum Change {
            None,
            Open,
            OpenFails,
            Verify,
            VerifyFails,
        }

        struct FakeHandle {
            trace: Rc<RefCell<Vec<&'static str>>>,
        }

        impl Drop for FakeHandle {
            fn drop(&mut self) {
                self.trace.borrow_mut().push("close");
            }
        }

        struct FakeOpen {
            epoch: Rc<Cell<u64>>,
            trace: Rc<RefCell<Vec<&'static str>>>,
            path: RefCell<Vec<u16>>,
            change: Change,
        }

        impl UnconfiguredBackend for FakeOpen {
            type Handle = FakeHandle;

            fn open(&self, path: &[u16]) -> Result<Self::Handle> {
                self.trace.borrow_mut().push("open");
                self.path.replace(path.to_vec());
                if matches!(self.change, Change::OpenFails) {
                    return Err(HandleUnavailable);
                }
                if matches!(self.change, Change::Open) {
                    self.epoch.set(2);
                }
                Ok(FakeHandle {
                    trace: self.trace.clone(),
                })
            }

            fn check_communications(&self, handle: &Self::Handle) -> Result<()> {
                assert!(Rc::ptr_eq(&self.trace, &handle.trace));
                self.trace.borrow_mut().push("check");
                if matches!(self.change, Change::Verify) {
                    self.epoch.set(2);
                }
                if matches!(self.change, Change::VerifyFails) {
                    return Err(HandleUnavailable);
                }
                Ok(())
            }
        }

        fn fake(change: Change) -> (FakePortMap, FakeOpen) {
            let epoch = Rc::new(Cell::new(1));
            let source = FakePortMap {
                epoch: epoch.clone(),
                scan_revokes: Cell::new(false),
                approval_current: Cell::new(true),
                rows: vec![Interface {
                    registry_port: Some("COM9".into()),
                    interface_port: Some("COM9".into()),
                    path: "device-interface-not-the-DOS-alias"
                        .encode_utf16()
                        .collect(),
                    instance: "test-only".encode_utf16().collect(),
                }],
            };
            let open = FakeOpen {
                epoch,
                change,
                trace: Rc::new(RefCell::new(Vec::new())),
                path: RefCell::new(Vec::new()),
            };
            (source, open)
        }

        #[test]
        fn mcp_serial_acquire_fake_stale_before_open_has_no_effect() {
            let (source, backend) = fake(Change::None);
            let old = observe(&source, "COM9").unwrap();
            source.epoch.set(2);
            assert!(matches!(
                acquire(&old, &source, &backend, || true),
                Err(Stale)
            ));
            assert!(backend.trace.borrow().is_empty());
        }

        #[test]
        fn mcp_serial_acquire_fake_revoked_in_metadata_scan_never_dispatches_open() {
            let (source, backend) = fake(Change::None);
            let old = observe(&source, "COM9").unwrap();
            source.scan_revokes.set(true);
            assert!(matches!(
                acquire(&old, &source, &backend, || source.approval_current.get()),
                Err(Stale),
            ));
            assert!(backend.trace.borrow().is_empty());
        }

        #[test]
        fn mcp_serial_acquire_fake_revoke_after_dispatch_releases_without_handoff() {
            for (until, expected) in [
                (0, &["open", "close"][..]),
                (1, &["open", "check", "close"][..]),
            ] {
                let (source, backend) = fake(Change::None);
                let old = observe(&source, "COM9").unwrap();
                assert!(matches!(
                    acquire(&old, &source, &backend, || backend.trace.borrow().len()
                        <= until),
                    Err(Stale),
                ));
                assert_eq!(*backend.trace.borrow(), expected);
            }
        }

        #[test]
        fn mcp_serial_acquire_fake_uses_only_exact_path_and_owns_one_handle() {
            let (source, backend) = fake(Change::None);
            let old = observe(&source, "COM9").unwrap();
            let handle = acquire(&old, &source, &backend, || true).unwrap();
            let expected = "device-interface-not-the-DOS-alias"
                .encode_utf16()
                .chain([0])
                .collect::<Vec<_>>();
            assert_eq!(*backend.path.borrow(), expected);
            assert_eq!(*backend.trace.borrow(), ["open", "check"]);
            drop(handle);
            assert_eq!(*backend.trace.borrow(), ["open", "check", "close"]);
        }

        #[test]
        fn mcp_serial_acquire_fake_does_not_retry_or_open_malformed_path() {
            let (mut source, backend) = fake(Change::OpenFails);
            let old = observe(&source, "COM9").unwrap();
            assert!(matches!(
                acquire(&old, &source, &backend, || true),
                Err(HandleUnavailable)
            ));
            assert_eq!(*backend.trace.borrow(), ["open"]);
            source.rows[0].path.extend([0, 65]);
            let malformed = observe(&source, "COM9").unwrap();
            backend.trace.borrow_mut().clear();
            assert!(matches!(
                acquire(&malformed, &source, &backend, || true),
                Err(Unavailable)
            ));
            assert!(backend.trace.borrow().is_empty());
        }

        #[test]
        fn mcp_serial_acquire_fake_closes_once_on_postcheck_failure() {
            for (change, fail, stages) in [
                (Change::Open, Stale, &["open", "close"][..]),
                (Change::Verify, Stale, &["open", "check", "close"][..]),
                (
                    Change::VerifyFails,
                    HandleUnavailable,
                    &["open", "check", "close"][..],
                ),
            ] {
                let (source, backend) = fake(change);
                let old = observe(&source, "COM9").unwrap();
                assert!(
                    matches!(acquire(&old, &source, &backend, || true), Err(error) if error == fail)
                );
                assert_eq!(*backend.trace.borrow(), stages);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::cell::Cell;

        struct Fake {
            before: u64,
            after: u64,
            scanned: Cell<bool>,
            rows: Result<Vec<Interface>>,
        }

        impl Provider for Fake {
            fn epoch(&self) -> u64 {
                if self.scanned.get() {
                    self.after
                } else {
                    self.before
                }
            }

            fn scan(&self) -> Result<Vec<Interface>> {
                self.scanned.set(true);
                self.rows.clone()
            }
        }

        fn fake(rows: Vec<Interface>) -> Fake {
            Fake {
                before: 8,
                after: 8,
                scanned: Cell::new(false),
                rows: Ok(rows),
            }
        }

        fn row(port: Option<&str>, interface_port: Option<&str>, identity: &str) -> Interface {
            Interface {
                registry_port: port.map(str::to_owned),
                interface_port: interface_port.map(str::to_owned),
                path: format!("interface-{identity}").encode_utf16().collect(),
                instance: format!("instance-{identity}").encode_utf16().collect(),
            }
        }

        #[test]
        fn mcp_serial_identity_fake_only_selects_the_exact_known_com() {
            let provider = fake(vec![
                row(Some("COM30"), None, "ignored"),
                row(Some("COM3"), Some("Com3"), "wanted"),
            ]);
            let selected = observe(&provider, "com3").unwrap();
            assert_eq!(
                selected.identity.instance,
                "instance-wanted".encode_utf16().collect::<Vec<_>>()
            );
            for invalid in [
                "",
                "COM0",
                "COM03",
                "COM-3",
                "COM3 ",
                "COM4294967296",
                "tty3",
                "COM3:",
            ] {
                let never = fake(Vec::new());
                assert!(matches!(
                    observe(&never, invalid),
                    Err(WindowsSerialIdentityError::InvalidSelection)
                ));
                assert!(!never.scanned.get());
            }
        }

        #[test]
        fn mcp_serial_identity_fake_rejects_duplicates_conflicts_and_partial_scans() {
            let actual = row(Some("COM9"), None, "one");
            assert!(matches!(
                observe(&fake(vec![actual.clone(), actual.clone()]), "COM9"),
                Err(WindowsSerialIdentityError::Ambiguous)
            ));
            assert!(matches!(
                observe(
                    &fake(vec![row(Some("COM9"), Some("COM10"), "conflict")]),
                    "COM9"
                ),
                Err(WindowsSerialIdentityError::Ambiguous)
            ));
            assert!(matches!(
                observe(&fake(vec![row(None, Some("COM9"), "unproven")]), "COM9"),
                Err(WindowsSerialIdentityError::Ambiguous)
            ));
            let partial = Fake {
                rows: Err(WindowsSerialIdentityError::Unavailable),
                ..fake(vec![actual])
            };
            assert!(matches!(
                observe(&partial, "COM9"),
                Err(WindowsSerialIdentityError::Unavailable)
            ));
        }

        #[test]
        fn mcp_serial_identity_fake_validates_bounded_kernel_text_and_epoch_exhaustion() {
            assert_eq!(checked_text(&[65, 0, 0]).unwrap(), &[65]);
            for malformed in [
                &[][..],
                &[0],
                &[65],
                &[65, 0, 66, 0],
                &[0xd800, 0],
                &[10, 0],
            ] {
                assert!(matches!(checked_text(malformed), Err(Unavailable)));
            }
            let exhausted = Fake {
                before: u64::MAX,
                after: u64::MAX,
                ..fake(vec![row(Some("COM9"), None, "ignored")])
            };
            assert!(matches!(observe(&exhausted, "COM9"), Err(Stale)));
            assert!(!exhausted.scanned.get());
        }

        #[test]
        fn mcp_serial_identity_fake_rejects_replacement_and_notification_aba() {
            let original = row(Some("COM9"), None, "before");
            let old = observe(&fake(vec![original.clone()]), "COM9").unwrap();
            assert!(old.current(&fake(vec![original.clone()])));
            assert!(!old.current(&fake(vec![row(Some("COM9"), None, "replacement")])));
            assert!(!old.current(&fake(vec![row(Some("COM10"), None, "before")])));
            let raced = Fake {
                after: 9,
                ..fake(vec![original.clone()])
            };
            assert!(matches!(
                observe(&raced, "COM9"),
                Err(WindowsSerialIdentityError::Stale)
            ));
            let aba = Fake {
                before: 10,
                after: 10,
                ..fake(vec![original])
            };
            assert!(!old.current(&aba));
        }
    }
}
