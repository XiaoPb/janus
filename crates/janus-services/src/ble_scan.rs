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

/// A bounded, incremental scan result. Finished always carries the final
/// de-duplicated set so a slow receiver need not see every intermediate snapshot.
#[cfg(feature = "ble-native")]
#[derive(Debug)]
pub enum BleScanUpdate {
    Devices(Vec<ScanDevice>),
    Finished(Result<Vec<ScanDevice>, String>),
}

/// Stopping or dropping this handle releases the watcher. This never connects
/// to a peripheral, including when the scan finds a known device.
#[cfg(feature = "ble-native")]
pub struct BleScanCancel(tokio::sync::oneshot::Sender<()>);

#[cfg(feature = "ble-native")]
impl BleScanCancel {
    pub fn cancel(self) {
        let _ = self.0.send(());
    }
}

#[cfg(feature = "ble-native")]
pub fn scan_ble_stream(
    duration: Duration,
) -> Result<(flume::Receiver<BleScanUpdate>, BleScanCancel), String> {
    // At most one queued preview plus one reserved terminal slot.
    let (sender, receiver) = flume::bounded(2);
    let (cancel, stop) = tokio::sync::oneshot::channel();
    spawn_scan(move || {
        let result = native_scan(duration, stop, Some(&sender));
        // A final slot is reserved even if the UI has stopped polling.
        let _ = sender.try_send(BleScanUpdate::Finished(result));
    })?;
    Ok((receiver, BleScanCancel(cancel)))
}

/// Compatibility for acceptance tools that only want the final scan snapshot.
#[cfg(feature = "ble-native")]
pub fn scan_ble(
    duration: Duration,
) -> Result<flume::Receiver<Result<Vec<ScanDevice>, String>>, String> {
    let (sender, receiver) = flume::bounded(1);
    let (keep, stop) = tokio::sync::oneshot::channel();
    spawn_scan(move || {
        let result = native_scan(duration, stop, None);
        drop(keep);
        let _ = sender.send(result);
    })?;
    Ok(receiver)
}

#[cfg(feature = "ble-native")]
fn spawn_scan(run: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new()
        .name("janus-ble-scan".into())
        .spawn(run)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(feature = "ble-native")]
#[derive(Default)]
struct Observed {
    devices: HashMap<crate::ble::NativeDeviceId, ScanDevice>,
    dirty: bool,
}

#[cfg(feature = "ble-native")]
impl Observed {
    fn observe(&mut self, advertisement: crate::ble::Advertisement<crate::ble::NativeDeviceId>) {
        use std::collections::hash_map::Entry;
        const DEVICE_LIMIT: usize = 512;
        let admits = self.devices.len() < DEVICE_LIMIT;
        let id = advertisement.id;
        let entry = match self.devices.entry(id.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) if admits => {
                self.dirty = true;
                entry.insert(ScanDevice {
                    #[cfg(windows)]
                    mac: windows_remote_mac(&id.to_string()),
                    #[cfg(not(windows))]
                    mac: None,
                    native_id: id,
                    name: None,
                    rssi: None,
                })
            }
            Entry::Vacant(_) => return,
        };
        if let Some(name) = advertisement.name.filter(|name| !name.trim().is_empty())
            && entry.name.as_ref() != Some(&name)
        {
            entry.name = Some(name);
            self.dirty = true;
        }
        if let Some(rssi) = advertisement.rssi
            && entry.rssi != Some(rssi)
        {
            entry.rssi = Some(rssi);
            self.dirty = true;
        }
    }

    fn snapshot(&self) -> Vec<ScanDevice> {
        let mut rows = self.devices.values().cloned().collect::<Vec<_>>();
        rows.sort_by(|a, b| {
            b.rssi
                .cmp(&a.rssi)
                .then_with(|| a.mac.cmp(&b.mac))
                .then_with(|| a.native_id.to_string().cmp(&b.native_id.to_string()))
        });
        rows
    }
}

#[cfg(feature = "ble-native")]
async fn publish_while<T>(
    scan: impl std::future::Future<Output = T>,
    mut publish: impl FnMut(),
) -> T {
    let cadence = Duration::from_millis(125);
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + cadence, cadence);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::pin!(scan);
    loop {
        tokio::select! {
            biased;
            result = &mut scan => return result,
            _ = tick.tick() => publish(),
        }
    }
}

#[cfg(feature = "ble-native")]
fn native_scan(
    duration: Duration,
    mut stop: tokio::sync::oneshot::Receiver<()>,
    updates: Option<&flume::Sender<BleScanUpdate>>,
) -> Result<Vec<ScanDevice>, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|error| error.to_string())?
        .block_on(async move {
            let backend = tokio::select! {
                biased;
                _ = &mut stop => return Ok(Vec::new()),
                backend = tokio::time::timeout(
                    Duration::from_secs(5),
                    janus_transports::ble::NativeBle::new(),
                ) => backend
                    .map_err(|_| "BLE adapter initialization timed out".to_string())?
                    .map_err(|error| error.to_string())?,
            };
            let seen = std::cell::RefCell::new(Observed::default());
            let scan = janus_transports::ble::scan(&backend, duration, stop, |advertisement| {
                seen.borrow_mut().observe(advertisement)
            });
            if let Some(sender) = updates {
                publish_while(scan, || {
                    let mut seen = seen.borrow_mut();
                    if seen.dirty
                        && sender.is_empty()
                        && sender
                            .try_send(BleScanUpdate::Devices(seen.snapshot()))
                            .is_ok()
                    {
                        seen.dirty = false;
                    }
                })
                .await
            } else {
                scan.await
            }
            .map_err(|error| error.to_string())?;
            Ok(seen.into_inner().snapshot())
        })
}

#[cfg(all(test, feature = "ble-native"))]
#[tokio::test]
async fn update_is_published_before_scan_finishes() {
    let (seen, ready) = tokio::sync::oneshot::channel::<()>();
    let mut seen = Some(seen);
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let scan = publish_while(async { stopped.await.unwrap() }, || {
        if let Some(seen) = seen.take() {
            seen.send(()).unwrap();
        }
    });
    tokio::pin!(scan);
    tokio::time::timeout(Duration::from_secs(2), async {
        tokio::select! {
            _ = &mut scan => panic!("scan completed before the first incremental update"),
            result = ready => result.unwrap(),
        }
        stop.send(()).unwrap();
        scan.await;
    })
    .await
    .unwrap();
}

#[cfg(all(test, feature = "ble-native"))]
#[test]
#[ignore = "requires a local BLE adapter and nearby advertisements; scan only"]
fn native_scan_publishes_updates_before_the_deadline() {
    let start = std::time::Instant::now();
    let (updates, _cancel) = scan_ble_stream(Duration::from_secs(10)).unwrap();
    let mut first = None;
    let mut batches = 0;
    let (count, elapsed) = loop {
        let remaining = Duration::from_secs(18).saturating_sub(start.elapsed());
        match updates.recv_timeout(remaining).unwrap() {
            BleScanUpdate::Devices(rows) => {
                if !rows.is_empty() {
                    first.get_or_insert(start.elapsed());
                    batches += 1;
                }
            }
            BleScanUpdate::Finished(result) => break (result.unwrap().len(), start.elapsed()),
        }
    };
    println!(
        "BLE streaming: first={first:?}, batches={batches}, devices={count}, finished={elapsed:?}"
    );
    assert!(first.is_some_and(|first| first < elapsed && first < Duration::from_secs(10)));
    assert!(count > 0);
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

pub(crate) fn parse_characteristic(input: &str) -> Result<Option<u128>, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let raw = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .unwrap_or(raw);
    let invalid = "Invalid UUID / 请输入 4、8 或 32 位十六进制 UUID";
    if raw.len() == 36
        && !raw.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err(invalid.into());
    }
    if raw.len() != 36 && !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid.into());
    }
    let hex = raw.replace('-', "");
    let id = u128::from_str_radix(&hex, 16).map_err(|_| invalid)?;
    match hex.len() {
        4 | 8 => Ok(Some((id << 96) | 0x1000_8000_0080_5f9b_34fb)),
        32 => Ok(Some(id)),
        _ => Err(invalid.into()),
    }
}

// Only the raw terminal may preselect a visible route without a unique
// inference. No write is submitted by discovery or by this choice.
fn terminal_default(
    ch: &[crate::ble::Channel],
) -> Result<(crate::ble::Path, crate::ble::Path, bool), String> {
    let mut sorted = ch.to_vec();
    sorted.sort_by_key(|c| (c.path.service, c.path.characteristic));
    let unique = sorted
        .chunk_by(|a, b| a.path == b.path)
        .filter_map(|g| match g {
            [only] => Some(*only),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut fallback = None;
    let mut same = None;
    for rx in unique.iter().filter(|c| c.notify) {
        for tx in unique
            .iter()
            .filter(|c| c.write || c.write_without_response)
        {
            let pair = (rx.path, tx.path, !tx.write);
            if rx.path.service == tx.path.service {
                if rx.path.characteristic == RX && tx.path.characteristic == TX {
                    return Ok(pair);
                }
                same.get_or_insert(pair);
            }
            fallback.get_or_insert(pair);
        }
    }
    same.or(fallback)
        .ok_or_else(|| "No unambiguous GATT endpoints / 无可用收发特征".into())
}

#[derive(Debug, PartialEq, Eq)]
enum TerminalAutoPlan {
    Raw(crate::ble::Path, crate::ble::Path, bool),
    Standard {
        notify: Vec<crate::ble::Path>,
        read: Vec<crate::ble::Path>,
    },
}

fn terminal_auto_plan(
    channels: &[crate::ble::Channel],
    monitor: &[crate::ble::MonitorChannel],
) -> Result<TerminalAutoPlan, String> {
    let standard = |path: crate::ble::Path| {
        janus_protocols::ble_gatt::characteristic_info(path.service, path.characteristic).is_some()
    };
    // GAP (0x1800) and GATT (0x1801) are Bluetooth infrastructure, not
    // application command channels. A peripheral with Service Changed and
    // Client Supported Features otherwise looks like a raw Notify/Write pair.
    // In particular Windows owns these operations and can deny access.
    // This only affects automatic selection, not explicitly chosen routes.
    let infrastructure = |service: u128| {
        service == 0x0000180000001000800000805f9b34fb
            || service == 0x0000180100001000800000805f9b34fb
    };
    // Recognized standard routes do not become the default custom RX/TX.
    let custom: Vec<_> = channels
        .iter()
        .copied()
        .filter(|c| !standard(c.path) && !infrastructure(c.path.service))
        .collect();
    match terminal_default(&custom) {
        Ok((rx, tx, no_response)) => Ok(TerminalAutoPlan::Raw(rx, tx, no_response)),
        Err(original) => {
            let mut notify = Vec::new();
            let mut read = Vec::new();
            for route in monitor.iter().filter(|c| standard(c.path)) {
                if route.notify {
                    notify.push(route.path);
                }
                if route.read {
                    read.push(route.path);
                }
            }
            if notify.is_empty() && read.is_empty() {
                Err(original)
            } else {
                Ok(TerminalAutoPlan::Standard { notify, read })
            }
        }
    }
}

#[test]
fn terminal_auto_prefers_raw_and_falls_back_only_to_exact_standard_routes() {
    use crate::ble::{Channel, MonitorChannel, Path};
    let sig = |short: u16| ((short as u128) << 96) | 0x0000000000001000800000805f9b34fb;
    let hr = Path {
        service: sig(0x180d),
        characteristic: sig(0x2a37),
    };
    let bas = Path {
        service: sig(0x180f),
        characteristic: sig(0x2a19),
    };
    let fake_hr = Path {
        service: 123,
        characteristic: hr.characteristic,
    };
    let raw_rx = Path {
        service: 123,
        characteristic: 1,
    };
    let raw_tx = Path {
        service: 123,
        characteristic: 2,
    };
    let notify = |path| Channel {
        path,
        notify: true,
        write: false,
        write_without_response: false,
    };
    let tx = Channel {
        path: raw_tx,
        notify: false,
        write: true,
        write_without_response: false,
    };
    let monitor = [
        MonitorChannel {
            path: hr,
            notify: true,
            read: false,
        },
        MonitorChannel {
            path: bas,
            notify: false,
            read: true,
        },
        MonitorChannel {
            path: fake_hr,
            notify: true,
            read: true,
        },
    ];
    assert_eq!(
        terminal_auto_plan(&[notify(hr), notify(raw_rx), tx], &monitor).unwrap(),
        TerminalAutoPlan::Raw(raw_rx, raw_tx, false)
    );
    assert_eq!(
        terminal_auto_plan(&[notify(hr), tx], &monitor).unwrap(),
        TerminalAutoPlan::Standard {
            notify: vec![hr],
            read: vec![bas]
        }
    );
    // Zephyr with GATT caching enabled advertises this infrastructure pair.
    let changed = Path {
        service: sig(0x1801),
        characteristic: sig(0x2a05),
    };
    let features = Channel {
        path: Path {
            service: sig(0x1801),
            characteristic: sig(0x2b29),
        },
        notify: false,
        write: true,
        write_without_response: false,
    };
    assert_eq!(
        terminal_auto_plan(&[notify(hr), notify(changed), features], &monitor).unwrap(),
        TerminalAutoPlan::Standard {
            notify: vec![hr],
            read: vec![bas]
        }
    );
    assert!(terminal_auto_plan(&[notify(changed), features], &[]).is_err());
    assert!(terminal_auto_plan(&[tx], &monitor[2..]).is_err());
    assert!(
        configured_pair(
            &[notify(hr), tx],
            (Some(raw_rx.characteristic), Some(raw_tx.characteristic))
        )
        .is_err()
    );
}

fn configured_pair(
    ch: &[crate::ble::Channel],
    requested: (Option<u128>, Option<u128>),
) -> Result<(crate::ble::Path, crate::ble::Path, bool), String> {
    if requested == (None, None) {
        return resolve_selected(ch);
    }
    let (rx, tx) = requested;
    // Explicit UUIDs identify independent paths. Never guess a service
    // when more than one compatible endpoint matches either UUID.
    let explicit = rx.is_some() && tx.is_some();
    let mut pairs = ch
        .iter()
        .filter(|r| r.notify && rx.is_none_or(|v| v == r.path.characteristic))
        .flat_map(|r| {
            ch.iter()
                .filter(move |w| {
                    (explicit || w.path.service == r.path.service)
                        && (w.write || w.write_without_response)
                        && tx.is_none_or(|v| v == w.path.characteristic)
                })
                .map(move |w| (r.path, w.path, !w.write))
        });
    let pair = pairs
        .next()
        .ok_or("No matching Notify/Write pair / 指定 UUID 未匹配可用的收发特征")?;
    if pairs.next().is_some() {
        return Err("Ambiguous UUID pair / 收发特征不唯一，请检查 UUID".into());
    }
    Ok(pair)
}

#[test]
fn configured_uuids_parse_and_normalize() {
    for raw in [
        "0003",
        "0x00000003",
        "00000003-0000-1000-8000-00805F9B34FB",
        "0000000300001000800000805f9b34fb",
    ] {
        assert_eq!(parse_characteristic(raw), Ok(Some(RX)));
    }
    assert_eq!(parse_characteristic(" "), Ok(None));
    for bad in [
        "0x",
        "123",
        "12-34",
        "00000003-0000-1000-8000-00805F9B34FZ",
        "+001",
    ] {
        assert!(parse_characteristic(bad).is_err());
    }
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
    /// Inspect a recently scanned native device without subscribing, writing,
    /// pairing, or returning its platform identity. The caller holds a Janus
    /// reservation, and ambiguous OS ownership fails closed.
    pub fn inspect_mcp_channels(&self) -> Result<Vec<crate::ble::Channel>, String> {
        #[cfg(not(windows))]
        return Err("BLE occupancy checks are unavailable".into());
        #[cfg(windows)]
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(|error| error.to_string())?
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(10), async {
                    let backend = crate::ble::NativeBle::new()
                        .await
                        .map_err(|e| e.to_string())?;
                    require_idle(backend.has_connection(&self.native_id).await)?;
                    crate::ble::discover(&backend, &self.native_id)
                        .await
                        .map_err(|e| e.to_string())
                })
                .await
                .map_err(|_| "BLE discovery timed out".to_owned())?
            })
    }

    /// User-selected device discovery only: exact known SIG values, with
    /// explicitly reported read/notify capabilities; no characteristic reads.
    pub fn discover_standard_gatt(&self) -> Result<Vec<crate::ble::MonitorChannel>, String> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?
            .block_on(async {
                let backend = crate::ble::NativeBle::new()
                    .await
                    .map_err(|e| e.to_string())?;
                let entries = crate::ble::discover_monitor(&backend, &self.native_id)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(entries
                    .into_iter()
                    .filter(|c| {
                        (c.read || c.notify)
                            && janus_protocols::ble_gatt::characteristic_info(
                                c.path.service,
                                c.path.characteristic,
                            )
                            .is_some()
                    })
                    .collect())
            })
    }

    /// Open only the explicitly selected routes. Nothing is automatically read.
    /// The transport revalidates discovery on this exact connection.
    pub fn open_standard_gatt(
        self,
        notify: Vec<crate::ble::Path>,
        read: Vec<crate::ble::Path>,
    ) -> Result<crate::PreparedBle, String> {
        if notify.iter().chain(read.iter()).any(|p| {
            janus_protocols::ble_gatt::characteristic_info(p.service, p.characteristic).is_none()
        }) {
            return Err("Unsupported standard GATT value".into());
        }
        let backend = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?
            .block_on(crate::ble::NativeBle::new())
            .map_err(|e| e.to_string())?;
        crate::PreparedBle::open_monitor(
            backend,
            crate::ble::BleMonitorConfig {
                id: self.native_id,
                notify,
                read,
            },
        )
        .map_err(|e| e.to_string())
    }

    pub fn open_gh3220(self) -> Result<crate::PreparedBle, String> {
        self.open_checked(false, true, None)
            .map(|(ready, _, _, _)| ready)
    }

    /// Dedicated acceptance path: refuse a shared or indeterminate connection.
    pub fn open_gh3220_for_smoke(self) -> Result<crate::PreparedBle, String> {
        self.open_selected_for_smoke().map(|(ready, _, _, _)| ready)
    }

    pub fn same_device(&self, other: &Self) -> bool {
        self.native_id == other.native_id
    }

    pub fn open_selected(self) -> Result<(crate::PreparedBle, u128, u128, bool), String> {
        self.open_checked(false, false, None)
    }

    /// Empty fields retain automatic discovery. Explicit choices never fall
    /// back to an unrelated route, including the preferred GH pair.
    pub fn open_with_characteristics(
        self,
        notify: &str,
        write: &str,
    ) -> Result<(crate::PreparedBle, u128, u128, bool), String> {
        let rx = parse_characteristic(notify).map_err(|msg| format!("Notify: {msg}"))?;
        let tx = parse_characteristic(write).map_err(|msg| format!("Write: {msg}"))?;
        self.open_checked(false, false, Some((rx, tx)))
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
        self.open_checked(true, true, None)
    }

    fn open_checked(
        self,
        smoke: bool,
        gh_only: bool,
        requested: Option<(Option<u128>, Option<u128>)>,
    ) -> Result<(crate::PreparedBle, u128, u128, bool), String> {
        self.open_scoped(smoke, gh_only, requested, None)
    }

    /// The script receives neither the native identifier nor the unselected
    /// notifications. Re-check the grant between discovery and actual open.
    pub(crate) fn prepare_lua(
        self,
        requested: (Option<u128>, Option<u128>),
        active: &dyn Fn() -> bool,
    ) -> Result<crate::PreparedBle, String> {
        self.open_scoped(false, false, Some(requested), Some(active))
            .map(|(ready, _, _, _)| ready)
    }

    fn open_scoped(
        self,
        smoke: bool,
        gh_only: bool,
        requested: Option<(Option<u128>, Option<u128>)>,
        lua_active: Option<&dyn Fn() -> bool>,
    ) -> Result<(crate::PreparedBle, u128, u128, bool), String> {
        if smoke && self.name.as_deref() != Some(TARGET) {
            return Err("Not GH3220_Nordic".into());
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(|e| e.to_string())?;
        let (backend, ch, monitor) = runtime.block_on(async {
            let b = crate::ble::NativeBle::new()
                .await
                .map_err(|e| e.to_string())?;
            if smoke || lua_active.is_some() {
                #[cfg(windows)]
                require_idle(b.has_connection(&self.native_id).await)?;
                #[cfg(not(windows))]
                return Err("occupancy unavailable".into());
            }
            if lua_active.is_some_and(|active| !active()) {
                return Err("expired".into());
            }
            let (ch, monitor) = crate::ble::discover_capabilities(&b, &self.native_id)
                .await
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((b, ch, monitor))
        })?;
        if lua_active.is_some_and(|active| !active()) {
            return Err("expired".into());
        }
        let (rx, tx, without_response) = if gh_only {
            resolve(&ch)?
        } else {
            match requested {
                Some((None, None)) if lua_active.is_none() => {
                    match terminal_auto_plan(&ch, &monitor)? {
                        TerminalAutoPlan::Raw(rx, tx, without_response) => {
                            (rx, tx, without_response)
                        }
                        TerminalAutoPlan::Standard { notify, read } => {
                            return crate::PreparedBle::open_monitor_scoped(
                                backend,
                                crate::ble::BleMonitorConfig {
                                    id: self.native_id,
                                    notify,
                                    read,
                                },
                                true,
                            )
                            .map(|ready| (ready, 0, 0, false))
                            .map_err(|e| e.to_string());
                        }
                    }
                }
                Some(explicit) => configured_pair(&ch, explicit)?,
                None => resolve_selected(&ch)?,
            }
        };
        crate::PreparedBle::with_scope(
            backend,
            crate::ble::BleConfig {
                id: self.native_id,
                rx,
                tx,
                without_response,
            },
            gh_only || lua_active.is_some(),
        )
        .map(|ready| {
            (
                ready,
                rx.characteristic,
                tx.characteristic,
                rx.service == tx.service && rx.characteristic == RX && tx.characteristic == TX,
            )
        })
        .map_err(|e| e.to_string())
    }
}
#[test]
fn raw_terminal_choices_are_stable_and_do_not_relax_protocol_inference() {
    use crate::ble::{Channel, Path};
    let endpoint = |service, characteristic, notify| Channel {
        path: Path {
            service,
            characteristic,
        },
        notify,
        write: !notify,
        write_without_response: false,
    };
    let a = endpoint(1, 1, true);
    let b = endpoint(2, 4, true);
    let c = endpoint(2, 6, false);
    let d = endpoint(2, 5, false);
    let mix = [c, b, a, d];
    assert_eq!(terminal_default(&mix).unwrap(), (b.path, d.path, false));
    assert_eq!(
        terminal_default(&[d, a, b, c]).unwrap(),
        (b.path, d.path, false)
    );
    assert_eq!(terminal_default(&[a, c]).unwrap(), (a.path, c.path, false));
    assert_eq!(
        terminal_default(&[b, c, d, d]).unwrap(),
        (b.path, c.path, false)
    );
    assert!(terminal_default(&[a, a, c]).is_err());
    assert!(configured_pair(&mix, (None, None)).is_err());
    assert!(configured_pair(&mix, (Some(4), None)).is_err());
    let gh_rx = endpoint(9, RX, true);
    let gh_tx = endpoint(9, TX, false);
    assert_eq!(
        terminal_default(&[a, b, c, d, gh_tx, gh_rx]).unwrap(),
        (gh_rx.path, gh_tx.path, false)
    );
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
    let mix = [rx, tx, gh_rx, gh_tx];
    assert_eq!(
        configured_pair(&mix, (None, None)).unwrap(),
        (gh_rx.path, gh_tx.path, false)
    );
    for choice in [(Some(10), Some(11)), (Some(10), None), (None, Some(11))] {
        assert_eq!(
            configured_pair(&mix, choice).unwrap(),
            (rx.path, tx.path, true)
        );
    }
    assert_eq!(
        configured_pair(&mix, (Some(10), Some(TX))).unwrap(),
        (rx.path, gh_tx.path, false)
    );
    assert!(configured_pair(&[rx, gh_tx], (Some(10), None)).is_err());
    let duplicate = Channel {
        path: Path {
            service: 2,
            ..rx.path
        },
        ..rx
    };
    assert!(configured_pair(&[rx, duplicate, tx], (Some(10), Some(11))).is_err());
    for wrong in [(Some(11), Some(10)), (None, Some(999))] {
        assert!(configured_pair(&mix, wrong).is_err());
    }
    assert!(configured_pair(&[rx, tx, tx], (Some(10), Some(11))).is_err());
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
