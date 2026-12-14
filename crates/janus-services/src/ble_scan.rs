//! Native BLE advertisement scanning for UI callers.

use std::{collections::HashMap, time::Duration};

/// A device observed in a native BLE scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanDevice {
    pub id: String,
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
                            let id = format!("{:?}", advertisement.id);
                            let entry = devices.entry(id.clone()).or_insert(ScanDevice {
                                id,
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
                        devices.sort_by(|a, b| b.rssi.cmp(&a.rssi).then_with(|| a.id.cmp(&b.id)));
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
