#![cfg(feature = "ble-native")]

use janus_transports::ble::{NativeBle, ScanEnd, scan};
use std::{collections::HashMap, time::Duration};
use tokio::sync::oneshot;

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires Bluetooth hardware and nearby advertising devices; scan only"]
async fn native_scan_receives_advertisements() {
    let backend = tokio::time::timeout(Duration::from_secs(5), NativeBle::new())
        .await
        .expect("adapter initialization timed out")
        .expect("BLE adapter unavailable");
    let (_stop, rx) = oneshot::channel();
    let mut devices = HashMap::new();
    let mut events = 0u64;
    let end = scan(&backend, Duration::from_secs(10), rx, |ad| {
        events += 1;
        devices.insert(ad.id, (ad.name, ad.rssi));
    })
    .await
    .expect("native scan failed");
    let named = devices.values().filter(|(name, _)| name.is_some()).count();
    let with_rssi = devices.values().filter(|(_, rssi)| rssi.is_some()).count();
    println!(
        "BLE events={events} distinct_ids={} named={named} with_rssi={with_rssi}",
        devices.len()
    );
    assert_eq!(end, ScanEnd::TimedOut);
    assert!(
        !devices.is_empty(),
        "no advertisements observed in 10 seconds"
    );
}
