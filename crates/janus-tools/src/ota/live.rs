//! Synchronous entry points for the service's dedicated OTA worker. No UI locks.
use super::{Package, Protocol, goodix, smp};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::mpsc::Receiver;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpgradeOptions {
    pub force_confirm: bool,
    pub upgrade_only: bool,
    pub route: Option<String>,
    pub transfer_mode: Option<String>,
    pub bank_mode: Option<String>,
    pub target_address: Option<String>,
    pub run_immediately: Option<bool>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OtaChannel {
    DfuNotify,
    DfuWrite,
    DfuControl,
    FastCommand,
    FastData,
    Smp,
}
pub trait OtaLink: Send + Sync + 'static {
    fn write(
        &self,
        channel: OtaChannel,
        bytes: &[u8],
        response: Option<bool>,
    ) -> Result<(), String>;
    fn subscribe(&self, channel: OtaChannel) -> Result<Receiver<Vec<u8>>, String>;
    fn reconnect(&self, address: Option<String>) -> Result<(), String>;
    fn mtu(&self) -> u16;
    fn address(&self) -> String;
    fn supports(&self, channel: OtaChannel) -> bool;
    fn indicates(&self, channel: OtaChannel) -> bool;
    fn mark_expected_disconnect(&self) {}
}
pub type LiveProgress = Arc<dyn Fn(String, Option<(u64, u64)>) + Send + Sync>;

fn run<F: std::future::Future<Output = Result<T, goodix::error::DfuError>>, T>(
    cancel: Arc<AtomicBool>,
    future: F,
) -> Result<T, String> {
    tokio::runtime::Builder::new_current_thread().enable_time().build().map_err(|e|e.to_string())?.block_on(async {
 tokio::select! {
  result=future=>result.map_err(|e|e.to_string()),
  ()=async {while !cancel.load(Ordering::Acquire){tokio::time::sleep(std::time::Duration::from_millis(50)).await;}}=> Err("cancelled".into())
 }
 })
}

pub fn preflight(
    link: Arc<dyn OtaLink>,
    protocol: Protocol,
    cancel: Arc<AtomicBool>,
) -> Result<String, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("cancelled".into());
    }
    match protocol {
        Protocol::Smp => smp::preflight(link, cancel),
        Protocol::GoodixNormal => run(cancel.clone(), goodix::preflight(link, cancel)),
    }
}
pub fn upgrade(
    link: Arc<dyn OtaLink>,
    package: &Package,
    options: UpgradeOptions,
    cancel: Arc<AtomicBool>,
    progress: LiveProgress,
) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("cancelled".into());
    }
    let bytes = package.image.bytes();
    match package.info().protocol {
        Protocol::Smp => smp::upgrade(link, bytes, options, cancel, progress),
        Protocol::GoodixNormal => run(
            cancel.clone(),
            goodix::upgrade(link, bytes, options, cancel, progress),
        ),
    }
}
