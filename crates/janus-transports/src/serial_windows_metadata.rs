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
