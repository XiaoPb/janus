//! OTA: resolve and freeze a bounded package once, then use only that
//! snapshot. Metadata and an upload digest are not proof of authenticity.
use janus_protocols::ota::{Image, MAX_IMAGE};
pub use janus_protocols::ota::{OtaError, Progress, Protocol};
use std::{
    fs::File,
    io::Read,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};
mod archive;
mod live;
pub use live::*;
// Retain the original driver API and constants for comparison with ComBridge.
#[allow(dead_code, unused_imports)]
mod goodix;
mod smp;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageInfo {
    pub protocol: Protocol,
    pub name: String,
    pub size: usize,
    pub sha256: String,
    pub details: Vec<(String, String)>,
    pub dual_bank_address: Option<String>,
    pub load_address: Option<String>,
    pub target: Option<String>,
    pub version: Option<String>,
}
#[derive(Clone)]
pub struct Package {
    image: Arc<Image>,
    info: PackageInfo,
}
impl std::fmt::Debug for Package {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Package")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}
impl Package {
    pub fn info(&self) -> &PackageInfo {
        &self.info
    }
}

pub fn inspect(protocol: Protocol, path: &Path) -> Result<Package, OtaError> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(OtaError::InvalidPackage)?;
    if !safe_text(name) {
        return Err(OtaError::InvalidPackage);
    }
    let lower = name.to_ascii_lowercase();
    let limit = if lower.ends_with(".zip") {
        2 * MAX_IMAGE
    } else if protocol == Protocol::GoodixNormal && lower.ends_with(".bin") {
        MAX_IMAGE
    } else {
        return Err(OtaError::InvalidPackage);
    };
    if !path.is_file() {
        return Err(OtaError::Io);
    }
    let file = File::open(path).map_err(|_| OtaError::Io)?;
    let meta = file.metadata().map_err(|_| OtaError::Io)?;
    if !meta.is_file() {
        return Err(OtaError::Io);
    }
    if meta.len() > limit as u64 {
        return Err(OtaError::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OtaError::Io)?;
    if bytes.len() > limit {
        return Err(OtaError::TooLarge);
    }
    if bytes.len() as u64 != meta.len() {
        return Err(OtaError::Integrity);
    }
    if lower.ends_with(".zip") {
        archive::open(protocol, bytes)
    } else {
        build(protocol, name.to_owned(), bytes, None, None)
    }
}
fn safe_text(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 512
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn build(
    protocol: Protocol,
    name: String,
    bytes: Vec<u8>,
    target: Option<String>,
    expected: Option<String>,
) -> Result<Package, OtaError> {
    let image = Arc::new(Image::parse(protocol, bytes)?);
    let sha256 = image.sha256();
    if expected.is_some_and(|hash| !hash.eq_ignore_ascii_case(&sha256)) {
        return Err(OtaError::Integrity);
    }
    let mut info = PackageInfo {
        details: Vec::new(),
        dual_bank_address: None,
        load_address: None,
        protocol,
        name,
        size: image.size(),
        sha256,
        target,
        version: Some(image.version().to_owned()),
    };
    if protocol == Protocol::GoodixNormal {
        goodix::metadata(image.bytes(), &mut info)?;
    }
    Ok(Package { image, info })
}
pub fn simulate(
    package: &Package,
    cancel: &AtomicBool,
    progress: impl FnMut(Progress),
) -> Result<(), OtaError> {
    package.image.simulate(cancel, progress)
}
