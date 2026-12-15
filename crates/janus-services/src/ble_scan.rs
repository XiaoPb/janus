//! Native BLE advertisement scanning for UI callers.

use std::{collections::HashMap, time::Duration};

/// A device observed in a native BLE scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanDevice {
    pub mac: Option<String>,
    native_id: crate::ble::NativeDeviceId,
    pub name: Option<String>,
    pub rssi: Option<i16>,
}

/// Scan in the background and deliver the de-duplicated devices once complete.
/// This only listens for advertisements; it never connects to a device.
#[cfg(feature = "ble-native")]
pub fn scan_ble(
    duration: Duration,
) -> Result<flume::Receiver<Result<Vec<ScanDevice>, String>>, String> {
    let (sender, receiver) = flume::bounded(1);
    std::thread::Builder::new()
        .name("janus-ble-scan".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .map_err(|error| error.to_string())
                .and_then(|runtime| {
                    runtime.block_on(async move {
                        let backend = tokio::time::timeout(
                            Duration::from_secs(5),
                            janus_transports::ble::NativeBle::new(),
                        )
                        .await
                        .map_err(|_| "BLE adapter initialization timed out".to_string())?
                        .map_err(|error| error.to_string())?;
                        let mut devices = HashMap::new();
                        let (_keep_scan_alive, stop) = tokio::sync::oneshot::channel();
                        janus_transports::ble::scan(&backend, duration, stop, |advertisement| {
                            let id = advertisement.id;
                            let entry = devices.entry(id.clone()).or_insert(ScanDevice {
                                #[cfg(windows)]
                                mac: windows_remote_mac(&id.to_string()),
                                #[cfg(not(windows))]
                                mac: None,
                                native_id: id,
                                name: None,
                                rssi: None,
                            });
                            if let Some(name) = advertisement.name.filter(|s| !s.trim().is_empty())
                            {
                                entry.name = Some(name);
                            }
                            if advertisement.rssi.is_some() {
                                entry.rssi = advertisement.rssi;
                            }
                        })
                        .await
                        .map_err(|error| error.to_string())?;
                        let mut devices: Vec<_> = devices.into_values().collect();
                        devices.sort_by(|a, b| b.rssi.cmp(&a.rssi).then_with(|| a.mac.cmp(&b.mac)));
                        Ok(devices)
                    })
                });
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    Ok(receiver)
}

#[cfg(test)]
#[test]
#[ignore = "requires Bluetooth and nearby advertisements"]
fn native_scan_through_service() {
    let devices = scan_ble(Duration::from_secs(10))
        .unwrap()
        .recv_timeout(Duration::from_secs(18))
        .unwrap()
        .unwrap();
    println!(
        "BLE service: {} devices, {} named, {} RSSI",
        devices.len(),
        devices.iter().filter(|d| d.name.is_some()).count(),
        devices.iter().filter(|d| d.rssi.is_some()).count()
    );
    assert!(!devices.is_empty());
}

const TARGET: &str = "GH3220_Nordic";
const RX: u128 = 0x00000003_0000_1000_8000_00805f9b34fb;
const TX: u128 = 0x00000004_0000_1000_8000_00805f9b34fb;
fn resolve(
    ch: &[crate::ble::Channel],
) -> Result<(crate::ble::Path, crate::ble::Path, bool), String> {
    let [rx] = ch
        .iter()
        .filter(|c| c.path.characteristic == RX && c.notify)
        .collect::<Vec<_>>()[..]
    else {
        return Err("Missing or ambiguous GH3220 Notify".into());
    };
    let [tx] = ch
        .iter()
        .filter(|c| {
            c.path.characteristic == TX
                && (c.write || c.write_without_response)
                && c.path.service == rx.path.service
        })
        .collect::<Vec<_>>()[..]
    else {
        return Err("Missing or ambiguous GH3220 Write".into());
    };
    Ok((rx.path, tx.path, !tx.write))
}
// Choose only a single compatible same-service path. Known GH UUIDs take
// precedence, but an ambiguous GH configuration must never fall through.
fn resolve_selected(
    ch: &[crate::ble::Channel],
) -> Result<(crate::ble::Path, crate::ble::Path, bool), String> {
    let mut pairs = ch.iter().filter(|r| r.notify).flat_map(|r| {
        ch.iter()
            .filter(move |w| {
                w.path.service == r.path.service && (w.write || w.write_without_response)
            })
            .map(move |w| (r.path, w.path, !w.write))
    });
    let mut known = pairs
        .clone()
        .filter(|(r, w, _)| r.characteristic == RX && w.characteristic == TX);
    if let Some(pair) = known.next() {
        return if known.next().is_none() {
            Ok(pair)
        } else {
            Err("Multiple GH Notify/Write pairs / 存在多组 GH 收发通道".into())
        };
    }
    let pair = pairs
        .next()
        .ok_or("No same-service Notify/Write pair / 未找到同一服务下的通知与写入通道")?;
    if pairs.next().is_some() {
        return Err("Multiple Notify/Write pairs / 存在多组收发通道，无法自动选择".into());
    }
    Ok(pair)
}

/// Resolves a unique target from the latest complete scan. Call open on a worker.
pub fn gh3220_target(devices: &[ScanDevice]) -> Option<ScanDevice> {
    let mut hits = devices.iter().filter(|d| d.name.as_deref() == Some(TARGET));
    let d = hits.next()?;
    hits.next().is_none().then(|| d.clone())
}
#[cfg(any(windows, test))]
fn require_idle<E>(status: Result<bool, E>) -> Result<(), String> {
    match status {
        Ok(false) => Ok(()),
        Ok(true) => Err("target busy".into()),
        Err(_) => Err("occupancy unavailable".into()),
    }
}

#[test]
fn smoke_occupancy_fails_closed_without_logging_backend_details() {
    assert_eq!(require_idle::<()>(Ok(false)), Ok(()));
    assert_eq!(require_idle::<()>(Ok(true)), Err("target busy".into()));
    assert_eq!(
        require_idle(Err("private error")),
        Err("occupancy unavailable".into())
    );
}

fn smoke_allowed(
    windows: bool,
    debug: bool,
    target: Option<&str>,
    args: impl Iterator<Item = String>,
) -> bool {
    if !windows || target != Some(TARGET) {
        return false;
    }
    let mut enabled = false;
    for arg in args {
        match arg.as_str() {
            "--smoke-gh3220" if !enabled => enabled = true,
            "--smoke-gh3220-plot" if debug && !enabled => enabled = true,
            "--smoke-gh3220" | "--smoke-gh3220-plot" => return false,
            _ => {}
        }
    }
    enabled
}

#[test]
fn smoke_flags_are_exclusive_and_plot_is_debug_only() {
    let allowed = |win, debug, target, args: &[&str]| {
        smoke_allowed(win, debug, target, args.iter().map(|a| a.to_string()))
    };
    let plot = "--smoke-gh3220-plot";
    let old = "--smoke-gh3220";
    assert!(allowed(true, true, Some(TARGET), &[plot]));
    assert!(allowed(true, false, Some(TARGET), &[old]));
    assert!(!allowed(true, false, Some(TARGET), &[plot]));
    assert!(!allowed(true, true, Some(TARGET), &[plot, old]));
    assert!(!allowed(true, true, Some(TARGET), &[old, plot]));
    assert!(!allowed(
        true,
        true,
        Some(TARGET),
        &["--smoke-gh3220-plot-extra"]
    ));
    assert!(!allowed(false, true, Some(TARGET), &[plot]));
    assert!(!allowed(true, true, None, &[plot]));
    assert!(!allowed(true, true, Some("GH3220"), &[plot]));
}

impl ScanDevice {
    pub fn open_gh3220(self) -> Result<crate::PreparedBle, String> {
        self.open_checked(false, true).map(|(ready, _, _, _)| ready)
    }

    /// Dedicated acceptance path: refuse a shared or indeterminate connection.
    pub fn open_gh3220_for_smoke(self) -> Result<crate::PreparedBle, String> {
        self.open_selected_for_smoke().map(|(ready, _, _, _)| ready)
    }

    pub fn same_device(&self, other: &Self) -> bool {
        self.native_id == other.native_id
    }

    pub fn open_selected(self) -> Result<(crate::PreparedBle, u128, u128, bool), String> {
        self.open_checked(false, false)
    }

    pub fn open_selected_for_smoke(self) -> Result<(crate::PreparedBle, u128, u128, bool), String> {
        if !smoke_allowed(
            cfg!(windows),
            cfg!(debug_assertions),
            std::env::var("JANUS_TEST_GH3220").ok().as_deref(),
            std::env::args().skip(1),
        ) {
            return Err("smoke gated".into());
        }
        self.open_checked(true, true)
    }

    fn open_checked(
        self,
        smoke: bool,
        gh_only: bool,
    ) -> Result<(crate::PreparedBle, u128, u128, bool), String> {
        if smoke && self.name.as_deref() != Some(TARGET) {
            return Err("Not GH3220_Nordic".into());
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(|e| e.to_string())?;
        let (backend, ch) = runtime.block_on(async {
            let b = crate::ble::NativeBle::new()
                .await
                .map_err(|e| e.to_string())?;
            if smoke {
                #[cfg(windows)]
                require_idle(b.has_connection(&self.native_id).await)?;
                #[cfg(not(windows))]
                return Err("occupancy unavailable".into());
            }
            let ch = crate::ble::discover(&b, &self.native_id)
                .await
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((b, ch))
        })?;
        let (rx, tx, without_response) = if gh_only {
            resolve(&ch)?
        } else {
            resolve_selected(&ch)?
        };
        crate::PreparedBle::open(
            backend,
            crate::ble::BleConfig {
                id: self.native_id,
                rx,
                tx,
                without_response,
            },
        )
        .map(|ready| {
            (
                ready,
                rx.characteristic,
                tx.characteristic,
                rx.characteristic == RX && tx.characteristic == TX,
            )
        })
        .map_err(|e| e.to_string())
    }
}
#[test]
fn native_routes_choose_by_capability_not_name() {
    use crate::ble::{Channel, Path};
    let rx = Channel {
        path: Path {
            service: 1,
            characteristic: 10,
        },
        notify: true,
        write: false,
        write_without_response: false,
    };
    let tx = Channel {
        path: Path {
            service: 1,
            characteristic: 11,
        },
        notify: false,
        write: false,
        write_without_response: true,
    };
    let gh_rx = Channel {
        path: Path {
            service: 2,
            characteristic: RX,
        },
        ..rx
    };
    let gh_tx = Channel {
        path: Path {
            service: 2,
            characteristic: TX,
        },
        write: true,
        ..tx
    };
    assert_eq!(
        resolve_selected(&[rx, tx]).unwrap(),
        (rx.path, tx.path, true)
    );
    assert_eq!(
        resolve_selected(&[rx, tx, gh_rx, gh_tx]).unwrap(),
        (gh_rx.path, gh_tx.path, false)
    );
    assert!(resolve_selected(&[rx, gh_tx]).is_err());
    assert!(resolve_selected(&[rx, tx, tx]).is_err());
    assert!(resolve_selected(&[gh_rx, gh_tx, gh_tx]).is_err());
    let both = Channel { write: true, ..rx };
    assert_eq!(
        resolve_selected(&[both]).unwrap(),
        (rx.path, rx.path, false)
    );
}
#[test]
fn reject_ambiguous_or_wrong_service() {
    use crate::ble::{Channel, Path};
    let rx = Channel {
        path: Path {
            service: 1,
            characteristic: RX,
        },
        notify: true,
        write: false,
        write_without_response: false,
    };
    let mut tx = Channel {
        path: Path {
            service: 1,
            characteristic: TX,
        },
        notify: false,
        write: false,
        write_without_response: true,
    };
    assert!(resolve(&[rx, tx]).unwrap().2);
    assert!(resolve(&[rx, rx, tx]).is_err());
    tx.path.service = 2;
    assert!(resolve(&[rx, tx]).is_err());
}

#[derive(Default)]
pub struct GhStats {
    decoder: janus_protocols::gh3220::Decoder,
    pub notifications: u64,
    pub frames: u64,
    pub data: u64,
    pub versions: u64,
    pub crc: u64,
}
impl std::fmt::Debug for GhStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "notify={} frames={} data={} fw_versions={} crc_errors={} bad_lengths={}",
            self.notifications,
            self.frames,
            self.data,
            self.versions,
            self.crc,
            self.decoder.bad_lengths
        )
    }
}
impl GhStats {
    pub fn observe(&mut self, payload: &[u8]) {
        use janus_protocols::gh3220::FrameKind;
        self.notifications += 1;
        for frame in self.decoder.push(payload) {
            self.frames += 1;
            match frame {
                FrameKind::Version { kind: 1, .. } => self.versions += 1,
                FrameKind::Data => self.data += 1,
                _ => {}
            }
        }
        self.crc = self.decoder.crc_errors;
    }
}

// bluest Windows DeviceId::Display returns the WinRT BluetoothLEDevice.DeviceId.
// Recognize only the complete adapter-peer pair, never a suffix of arbitrary text.
#[cfg(any(windows, test))]
fn windows_remote_mac(id: &str) -> Option<String> {
    fn octets(s: &str) -> Option<[u8; 6]> {
        let mut out = [0; 6];
        let mut parts = s.split(':');
        for b in &mut out {
            let x = parts.next()?;
            if x.len() != 2 || !x.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            *b = u8::from_str_radix(x, 16).ok()?;
        }
        parts.next().is_none().then_some(out)
    }
    let (adapter, peer) = id
        .strip_prefix("BluetoothLE#BluetoothLE")?
        .split_once('-')?;
    let local = octets(adapter)?;
    let remote = octets(peer)?;
    if remote == local || remote == [0; 6] || remote == [255; 6] {
        return None;
    }
    Some(peer.to_ascii_uppercase())
}
#[test]
fn display_only_windows_peer() {
    let prefix = "BluetoothLE#BluetoothLE02:11:22:33:44:55-";
    assert_eq!(
        windows_remote_mac(&format!("{prefix}02:00:ab:cd:ef:01")).as_deref(),
        Some("02:00:AB:CD:EF:01")
    );
    for invalid in [
        "",
        "00:00:00:00:00:00",
        "FF:FF:FF:FF:FF:FF",
        "02:11:22:33:44:55",
        "010203040506",
        "02:11:22:33:44:5Z",
        "01:02:03:04:05:06:07",
    ] {
        assert_eq!(windows_remote_mac(&format!("{prefix}{invalid}")), None);
    }
    assert_eq!(windows_remote_mac("DeviceId(01:02:03:04:05:06)"), None);
}
