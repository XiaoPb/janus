//! Wire-level OTA upload, independent of OS, BLE and filesystem.
//! Transferring bytes is NOT evidence of boot, activation, or device compatibility.
mod goodix;
mod simulator;
mod smp;

use sha2::{Digest, Sha256};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub const MAX_IMAGE: usize = 16 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Smp,
    GoodixNormal,
}

#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum OtaError {
    #[error("Cannot read firmware")]
    Io,
    #[error("Firmware exceeds limit")]
    TooLarge,
    #[error("Invalid package")]
    InvalidPackage,
    #[error("Ambiguous firmware")]
    Ambiguous,
    #[error("Invalid image")]
    InvalidImage,
    #[error("Integrity check failed")]
    Integrity,
    #[error("Cancelled")]
    Cancelled,
    #[error("Invalid OTA exchange")]
    Protocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub sent: usize,
    pub total: usize,
}

pub struct Image {
    data: Vec<u8>,
    digest: [u8; 32],
    protocol: Protocol,
    version: String,
    goodix: Option<goodix::Header>,
}

impl Image {
    pub fn parse(protocol: Protocol, data: Vec<u8>) -> Result<Self, OtaError> {
        if data.len() > MAX_IMAGE {
            return Err(OtaError::TooLarge);
        }
        let (version, goodix) = match protocol {
            Protocol::Smp => (smp::parse(&data)?, None),
            Protocol::GoodixNormal => {
                let header = goodix::parse(&data)?;
                (header.version.to_string(), Some(header))
            }
        };
        let digest = Sha256::digest(&data).into();
        Ok(Self {
            data,
            digest,
            protocol,
            version,
            goodix,
        })
    }
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }
    pub fn sha256(&self) -> String {
        use std::fmt::Write;
        self.digest
            .iter()
            .fold(String::with_capacity(64), |mut s, b| {
                let _ = write!(s, "{b:02x}");
                s
            })
    }
    pub fn version(&self) -> &str {
        &self.version
    }
    pub fn size(&self) -> usize {
        self.data.len()
    }

    /// Offline simulation uses only a memory peer.
    pub fn simulate(
        &self,
        cancel: &AtomicBool,
        progress: impl FnMut(Progress),
    ) -> Result<(), OtaError> {
        let mut peer = simulator::Peer::new(self.protocol);
        self.transfer(&mut peer, cancel, progress)?;
        peer.verify(self)
    }
    fn transfer(
        &self,
        wire: &mut dyn Exchange,
        cancel: &AtomicBool,
        mut progress: impl FnMut(Progress),
    ) -> Result<(), OtaError> {
        let mut session = Session {
            wire,
            cancel,
            progress: &mut progress,
            total: self.data.len(),
        };
        match &self.goodix {
            Some(header) => goodix::send(&mut session, header, &self.data),
            None => smp::send(&mut session, &self.data, &self.digest),
        }
    }
}

/// A future BLE adapter must assemble a complete response on the leased route
/// by this deadline and never retry a destructive exchange after a timeout.
trait Exchange {
    fn exchange(&mut self, request: &[u8], timeout: Duration) -> Result<Vec<u8>, OtaError>;
}
struct Session<'a> {
    wire: &'a mut dyn Exchange,
    cancel: &'a AtomicBool,
    progress: &'a mut dyn FnMut(Progress),
    total: usize,
}
impl Session<'_> {
    fn check(&self) -> Result<(), OtaError> {
        if self.cancel.load(Ordering::Acquire) {
            Err(OtaError::Cancelled)
        } else {
            Ok(())
        }
    }
    fn request(&mut self, request: &[u8]) -> Result<Vec<u8>, OtaError> {
        self.check()?;
        let reply = self.wire.exchange(request, Duration::from_secs(10))?;
        self.check()?;
        Ok(reply)
    }
    fn acknowledged(&mut self, sent: usize) -> Result<(), OtaError> {
        (self.progress)(Progress {
            sent,
            total: self.total,
        });
        self.check()
    }
}
#[cfg(test)]
mod tests;
