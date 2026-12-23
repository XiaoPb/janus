//! Windows PnP driver diagnostics for the selected J-Link only.
//! Pure matching fixtures do not open the device or change the host driver.
use janus_core::diagnostic::{DriverDiagnostic, DriverStatus};

// Private enumeration metadata; never returned to the caller or logger.
#[derive(Clone)]
struct Node {
    devinst: u32,
    parent: Option<u32>,
    instance: String,
    service: Option<String>,
    manufacturer: Option<String>,
    status: Option<u32>,
    problem: Option<u32>,
    debug_interface: bool,
}
const DN_STARTED_MASK: u32 = 8;
const DN_HAS_PROBLEM_MASK: u32 = 1024;
const MISSING_DRIVER_CODE: u32 = 28;

fn usb_identity(instance: &str) -> Option<(u16, u16, Option<u8>, &str)> {
    let mut parts = instance.split('\\');
    if !parts.next()?.eq_ignore_ascii_case("USB") {
        return None;
    }
    let hardware = parts.next()?;
    let serial = parts.next()?;
    if parts.next().is_some() || serial.is_empty() {
        return None;
    }
    let mut ids = hardware.split('&');
    let vendor = ids.next()?.to_ascii_uppercase();
    let product = ids.next()?.to_ascii_uppercase();
    let vendor =
        u16::from_str_radix(vendor.strip_prefix("VID_").filter(|s| s.len() == 4)?, 16).ok()?;
    let product =
        u16::from_str_radix(product.strip_prefix("PID_").filter(|s| s.len() == 4)?, 16).ok()?;
    let interface = match ids.next() {
        Some(value) => Some(
            u8::from_str_radix(
                value
                    .to_ascii_uppercase()
                    .strip_prefix("MI_")
                    .filter(|s| s.len() == 2)?,
                16,
            )
            .ok()?,
        ),
        None => None,
    };
    if ids.next().is_some() {
        return None;
    }
    Some((vendor, product, interface, serial))
}

fn selected_node<'a>(
    nodes: &'a [Node],
    vendor: u16,
    product: u16,
    serial: Option<&str>,
    intf: Option<u8>,
) -> Option<&'a Node> {
    let Some(serial) = serial.filter(|s| !s.is_empty()) else {
        return None;
    };
    let mut roots = nodes.iter().filter(|n| {
        usb_identity(&n.instance).is_some_and(|(v, p, mi, s)| {
            v == vendor && p == product && mi.is_none() && s.eq_ignore_ascii_case(serial)
        })
    });
    let Some(root) = roots.next() else {
        return None;
    };
    if roots.next().is_some() {
        return None;
    }
    let children: Vec<_> = nodes
        .iter()
        .filter_map(|n| {
            let (v, p, mi, _) = usb_identity(&n.instance)?;
            if n.parent == Some(root.devinst) && v == vendor && p == product {
                Some((n, mi?))
            } else {
                None
            }
        })
        .collect();
    let composite = root
        .service
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("usbccgp"))
        || !children.is_empty();
    if composite {
        let mut candidates = children
            .iter()
            .filter(|(n, mi)| n.debug_interface && intf.is_none_or(|i| i == *mi));
        let Some((n, _)) = candidates.next() else {
            return None;
        };
        if candidates.next().is_some() {
            return None;
        }
        Some(*n)
    } else {
        if intf.is_some() {
            return None;
        }
        Some(root)
    }
}

fn node_status(chosen: &Node) -> DriverDiagnostic {
    let status = match (chosen.status, chosen.problem, chosen.service.as_deref()) {
        (Some(status), Some(MISSING_DRIVER_CODE), _) if status & DN_HAS_PROBLEM_MASK != 0 => {
            DriverStatus::Missing
        }
        (Some(status), Some(0), Some(service))
            if status & DN_HAS_PROBLEM_MASK == 0 && status & DN_STARTED_MASK != 0 =>
        {
            if service.eq_ignore_ascii_case("WinUSB") {
                DriverStatus::Compatible
            } else if !service.is_empty() && !service.eq_ignore_ascii_case("usbccgp") {
                DriverStatus::Incompatible
            } else {
                DriverStatus::Unknown
            }
        }
        _ => DriverStatus::Unknown,
    };
    DriverDiagnostic {
        status,
        problem: chosen.problem,
        node_status: chosen.status,
    }
}

fn status_for_nodes(
    nodes: &[Node],
    vendor: u16,
    product: u16,
    serial: Option<&str>,
    intf: Option<u8>,
) -> DriverDiagnostic {
    selected_node(nodes, vendor, product, serial, intf)
        .map_or_else(|| DriverDiagnostic::new(DriverStatus::Unknown), node_status)
}

// SPDRP_MFG and SPDRP_SERVICE must both identify the exact installed SEGGER
// binding. The official V7.94i and V9.80 INF use Segger / jlink. No other
// incompatible third-party driver is eligible; never infer from VID alone.
fn vendor_binding_for_nodes(
    nodes: &[Node],
    vendor: u16,
    product: u16,
    serial: Option<&str>,
    intf: Option<u8>,
) -> Option<DriverDiagnostic> {
    if vendor != 0x1366 {
        return None;
    }
    let chosen = selected_node(nodes, vendor, product, serial, intf)?;
    // Reject duplicate records for the same devinst or the same composite
    // interface even if one record lacks a debug-compatible ID.
    let (_, _, selected_interface, _) = usb_identity(&chosen.instance)?;
    let matches = nodes
        .iter()
        .filter(|n| {
            n.devinst == chosen.devinst
                || (selected_interface.is_some()
                    && n.parent == chosen.parent
                    && usb_identity(&n.instance).is_some_and(|(v, p, iface, _)| {
                        v == vendor && p == product && iface == selected_interface
                    }))
        })
        .count();
    if matches != 1
        || !chosen
            .service
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("jlink"))
        || !chosen
            .manufacturer
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("Segger"))
    {
        return None;
    }
    let status = node_status(chosen);
    (status.status == DriverStatus::Incompatible).then_some(status)
}

/// Fresh selected-node PnP observation, no probe opening or driver changes.
/// A positive result is evidence of the known service/manufacturer binding,
/// not SDK permission, actual USB access, firmware safety or a probe claim.
#[cfg(windows)]
pub(super) fn query_vendor_binding(
    vendor: u16,
    product: u16,
    serial: Option<&str>,
    interface: Option<u8>,
) -> Option<DriverDiagnostic> {
    if serial.is_none_or(str::is_empty) || vendor != 0x1366 {
        return None;
    }
    vendor_binding_for_nodes(&windows_nodes()?, vendor, product, serial, interface)
}

#[cfg(windows)]
pub(super) fn query(
    vendor: u16,
    product: u16,
    serial: Option<&str>,
    interface: Option<u8>,
) -> DriverDiagnostic {
    if serial.is_none_or(str::is_empty) {
        return DriverDiagnostic::new(DriverStatus::Unknown);
    }
    windows_nodes().map_or_else(
        || DriverDiagnostic::new(DriverStatus::Unknown),
        |nodes| status_for_nodes(&nodes, vendor, product, serial, interface),
    )
}

#[cfg(windows)]
fn windows_nodes() -> Option<Vec<Node>> {
    use windows::{
        Win32::{
            Devices::DeviceAndDriverInstallation::*,
            Foundation::ERROR_NO_MORE_ITEMS,
            System::Registry::{REG_MULTI_SZ, REG_SZ},
        },
        core::{HRESULT, w},
    };
    struct DeviceSet(HDEVINFO);
    impl Drop for DeviceSet {
        fn drop(&mut self) {
            let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
        }
    }
    // Fixed bounded buffers; a truncated/invalid property is unknown, not a match.
    fn property(
        set: HDEVINFO,
        device: &SP_DEVINFO_DATA,
        key: SETUP_DI_REGISTRY_PROPERTY,
        expected_type: u32,
    ) -> Option<Vec<String>> {
        let mut buffer = [0u8; 4096];
        let mut length = 0;
        let mut kind = 0;
        unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                set,
                device,
                key,
                Some(&mut kind),
                Some(&mut buffer),
                Some(&mut length),
            )
            .ok()?;
        }
        if kind != expected_type {
            return None;
        }
        let (words, tail) = buffer.get(..length as usize)?.as_chunks::<2>();
        if !tail.is_empty() {
            return None;
        }
        let words: Vec<u16> = words.iter().map(|v| u16::from_le_bytes(*v)).collect();
        if words.last() != Some(&0) {
            return None;
        }
        let mut out = Vec::new();
        for item in words.split(|v| *v == 0) {
            if item.is_empty() {
                break;
            }
            out.push(String::from_utf16(item).ok()?);
        }
        Some(out)
    }
    let set = DeviceSet(unsafe {
        SetupDiGetClassDevsW(None, w!("USB"), None, DIGCF_PRESENT | DIGCF_ALLCLASSES).ok()?
    });
    let mut nodes = Vec::new();
    for index in 0..16_384 {
        let mut device = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        match unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut device) } {
            Ok(()) => {}
            Err(e) if e.code() == HRESULT::from_win32(ERROR_NO_MORE_ITEMS.0) => return Some(nodes),
            Err(_) => return None,
        }
        let mut instance = [0u16; 1024];
        let mut used = 0;
        // Fail closed on the enumeration gap: an omitted node could make the
        // otherwise matching identity ambiguous.
        unsafe {
            SetupDiGetDeviceInstanceIdW(set.0, &device, Some(&mut instance), Some(&mut used))
                .ok()?;
        }
        let words = instance.get(..used as usize)?;
        if words.last() != Some(&0) {
            return None;
        }
        let instance = String::from_utf16(&words[..words.len() - 1]).ok()?;
        if usb_identity(&instance).is_none() {
            continue;
        }
        let mut parent = 0;
        let parent = (unsafe { CM_Get_Parent(&mut parent, device.DevInst, 0) } == CR_SUCCESS)
            .then_some(parent);
        let mut status = CM_DEVNODE_STATUS_FLAGS(0);
        let mut problem = CM_PROB(0);
        let known = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, device.DevInst, 0) }
            == CR_SUCCESS;
        let service =
            property(set.0, &device, SPDRP_SERVICE, REG_SZ.0).and_then(|v| v.into_iter().next());
        let manufacturer = property(set.0, &device, SPDRP_MFG, REG_SZ.0)
            .and_then(|mut v| (v.len() == 1).then(|| v.remove(0)));
        let debug_interface = property(set.0, &device, SPDRP_COMPATIBLEIDS, REG_MULTI_SZ.0)
            .is_some_and(|v| {
                v.iter()
                    .any(|id| id.eq_ignore_ascii_case("USB\\Class_FF&SubClass_FF&Prot_FF"))
            });
        nodes.push(Node {
            devinst: device.DevInst,
            parent,
            instance,
            service,
            manufacturer,
            status: known.then_some(status.0),
            problem: known.then_some(problem.0),
            debug_interface,
        });
    }
    None // enumeration limit reached; cannot establish uniqueness
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(
        devinst: u32,
        parent: Option<u32>,
        instance: &str,
        service: Option<&str>,
        started: bool,
        problem: Option<u32>,
        ff: bool,
    ) -> Node {
        Node {
            devinst,
            parent,
            instance: instance.into(),
            service: service.map(str::to_owned),
            manufacturer: None,
            status: problem.map(|p| {
                (if started { DN_STARTED_MASK } else { 0 })
                    | (if p != 0 { DN_HAS_PROBLEM_MASK } else { 0 })
            }),
            problem,
            debug_interface: ff,
        }
    }
    fn parent(service: Option<&str>, started: bool, problem: Option<u32>) -> Node {
        node(
            1,
            None,
            "USB\\VID_1366&PID_0101\\12345",
            service,
            started,
            problem,
            false,
        )
    }
    fn selected(nodes: &[Node], serial: Option<&str>, intf: Option<u8>) -> DriverStatus {
        status_for_nodes(nodes, 0x1366, 0x0101, serial, intf).status
    }
    #[test]
    fn exact_noncomposite_driver_status() {
        assert_eq!(
            selected(&[parent(None, false, Some(28))], Some("12345"), None),
            DriverStatus::Missing
        );
        assert_eq!(
            selected(&[parent(Some("JLink"), true, Some(0))], Some("12345"), None),
            DriverStatus::Incompatible
        );
        assert_eq!(
            selected(
                &[parent(Some("winusb"), true, Some(0))],
                Some("12345"),
                None
            ),
            DriverStatus::Compatible
        );
        assert_eq!(
            selected(
                &[parent(Some("WinUSB"), true, Some(10))],
                Some("12345"),
                None
            ),
            DriverStatus::Unknown
        );
        assert_eq!(
            selected(
                &[parent(Some("WinUSB"), false, Some(0))],
                Some("12345"),
                None
            ),
            DriverStatus::Unknown
        );
        assert_eq!(
            selected(&[parent(None, false, None)], Some("12345"), None),
            DriverStatus::Unknown
        );
    }
    #[test]
    fn exact_parent_and_serial_required() {
        let ready = parent(Some("WinUSB"), true, Some(0));
        let unlike = node(
            2,
            None,
            "USB\\VID_1366&PID_0101\\OTHER",
            None,
            false,
            Some(28),
            false,
        );
        assert_eq!(
            selected(&[ready.clone(), unlike], Some("12345"), None),
            DriverStatus::Compatible
        );
        assert_eq!(
            selected(&[ready.clone()], Some("1234"), None),
            DriverStatus::Unknown
        );
        assert_eq!(
            selected(&[ready.clone()], None, None),
            DriverStatus::Unknown
        );
        assert_eq!(
            selected(&[ready.clone(), ready.clone()], Some("12345"), None),
            DriverStatus::Unknown
        );
        assert_eq!(
            selected(&[ready], Some("12345"), Some(0)),
            DriverStatus::Unknown
        );
    }
    #[test]
    fn composite_uses_only_exact_debug_child() {
        let root = parent(Some("usbccgp"), true, Some(0));
        let serial = node(
            2,
            Some(1),
            "USB\\VID_1366&PID_0101&MI_01\\x",
            Some("usbser"),
            true,
            Some(0),
            false,
        );
        let debug = node(
            3,
            Some(1),
            "USB\\VID_1366&PID_0101&MI_02\\x",
            None,
            false,
            Some(28),
            true,
        );
        let unrelated = node(
            4,
            Some(99),
            "USB\\VID_1366&PID_0101&MI_02\\other",
            Some("WinUSB"),
            true,
            Some(0),
            true,
        );
        let nodes = [root.clone(), serial.clone(), debug.clone(), unrelated];
        assert_eq!(selected(&nodes, Some("12345"), None), DriverStatus::Missing);
        assert_eq!(
            selected(&nodes, Some("12345"), Some(2)),
            DriverStatus::Missing
        );
        assert_eq!(
            selected(&nodes, Some("12345"), Some(1)),
            DriverStatus::Unknown
        );
        assert_eq!(
            selected(&[root.clone(), serial], Some("12345"), None),
            DriverStatus::Unknown
        );
        let second = node(
            5,
            Some(1),
            "USB\\VID_1366&PID_0101&MI_03\\x",
            Some("WinUSB"),
            true,
            Some(0),
            true,
        );
        assert_eq!(
            selected(&[root, debug, second], Some("12345"), None),
            DriverStatus::Unknown
        );
    }
    fn segger(mut n: Node) -> Node {
        n.manufacturer = Some("sEgGeR".into());
        n
    }
    fn binding(nodes: &[Node], serial: Option<&str>, intf: Option<u8>) -> Option<DriverDiagnostic> {
        vendor_binding_for_nodes(nodes, 0x1366, 0x0101, serial, intf)
    }
    #[test]
    fn vendor_binding_requires_exact_healthy_service_and_manufacturer() {
        let good = segger(parent(Some("JLiNk"), true, Some(0)));
        let observed = binding(&[good.clone()], Some("12345"), None).unwrap();
        assert_eq!(observed.status, DriverStatus::Incompatible);
        assert_eq!(observed.problem, Some(0));
        for wrong in [
            parent(Some("jlink"), true, Some(0)),
            Node {
                manufacturer: Some("Other".into()),
                ..good.clone()
            },
            Node {
                service: Some("OtherDriver".into()),
                ..good.clone()
            },
            Node {
                service: Some("WinUSB".into()),
                ..good.clone()
            },
            Node {
                service: Some("jlink-other".into()),
                ..good.clone()
            },
            segger(parent(Some("jlink"), false, Some(0))),
            segger(parent(Some("jlink"), true, Some(10))),
            segger(parent(Some("jlink"), false, None)),
        ] {
            assert!(binding(&[wrong], Some("12345"), None).is_none());
        }
        assert!(binding(&[good.clone()], Some("1234"), None).is_none());
        assert!(binding(&[good.clone()], None, None).is_none());
        assert!(binding(&[good.clone()], Some("12345"), Some(0)).is_none());
        assert!(binding(&[good.clone(), good], Some("12345"), None).is_none());
    }
    #[test]
    fn vendor_binding_uses_selected_debug_child_and_rejects_ambiguous_nodes() {
        let root = parent(Some("usbccgp"), true, Some(0));
        let debug = segger(node(
            2,
            Some(1),
            "USB\\VID_1366&PID_0101&MI_02\\x",
            Some("jlink"),
            true,
            Some(0),
            true,
        ));
        let serial = node(
            3,
            Some(1),
            "USB\\VID_1366&PID_0101&MI_01\\x",
            Some("usbser"),
            true,
            Some(0),
            false,
        );
        assert!(
            binding(
                &[root.clone(), debug.clone(), serial.clone()],
                Some("12345"),
                Some(2)
            )
            .is_some()
        );
        assert!(
            binding(
                &[root.clone(), debug.clone(), serial.clone()],
                Some("12345"),
                None
            )
            .is_some()
        );
        assert!(
            binding(
                &[root.clone(), debug.clone(), serial],
                Some("12345"),
                Some(1)
            )
            .is_none()
        );
        let duplicate = Node {
            devinst: 4,
            debug_interface: false,
            ..debug.clone()
        };
        assert!(
            binding(
                &[root.clone(), debug.clone(), duplicate],
                Some("12345"),
                Some(2)
            )
            .is_none()
        );
        let second = segger(node(
            4,
            Some(1),
            "USB\\VID_1366&PID_0101&MI_03\\x",
            Some("jlink"),
            true,
            Some(0),
            true,
        ));
        assert!(binding(&[root.clone(), debug.clone(), second], Some("12345"), None).is_none());
        assert!(
            binding(
                &[
                    root.clone(),
                    Node {
                        parent: Some(99),
                        ..debug.clone()
                    }
                ],
                Some("12345"),
                Some(2)
            )
            .is_none()
        );
        let unknown = Node {
            manufacturer: None,
            ..debug
        };
        assert!(binding(&[root, unknown], Some("12345"), Some(2)).is_none());
    }
}
