#![cfg(feature = "ble-native")]

use janus_transports::ble::{NativeBle, ScanEnd, scan};
use std::{collections::HashSet, time::Duration};
use tokio::sync::oneshot;

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires Bluetooth hardware and nearby advertising devices; scan only"]
async fn native_scan_receives_advertisements() {
    let backend = tokio::time::timeout(Duration::from_secs(5), NativeBle::new())
        .await
        .expect("adapter initialization timed out")
        .expect("BLE adapter unavailable");
    let (_stop, rx) = oneshot::channel();
    let mut devices = HashSet::new();
    let mut events = 0u64;
    let end = scan(&backend, Duration::from_secs(10), rx, |ad| {
        events += 1;
        devices.insert(ad.id);
    })
    .await
    .expect("native scan failed");
    println!("BLE events={events} distinct_ids={}", devices.len());
    assert_eq!(end, ScanEnd::TimedOut);
    assert!(
        !devices.is_empty(),
        "no advertisements observed in 10 seconds"
    );
}
