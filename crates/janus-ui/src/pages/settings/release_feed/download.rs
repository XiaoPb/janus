use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
};

/// Order is deliberately shared with PACKAGE_MATRIX: portable, Setup, MSI.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Kind {
    Portable,
    Setup,
    Msi,
}

impl Kind {
    fn index(self) -> usize {
        match self {
            Self::Portable => 0,
            Self::Setup => 1,
            Self::Msi => 2,
        }
    }

    pub(crate) fn supports(self, version: &Version) -> bool {
        let Ok(current) = Version::parse(env!("CARGO_PKG_VERSION")) else {
            return false;
        };
        version.cmp_precedence(&current).is_gt()
            && (self != Self::Msi
                || (version.major, version.minor, version.patch)
                    > (current.major, current.minor, current.patch))
    }
}

/// Only a signed manifest can authorize the hash/filename pair. Metadata and
/// the manifest are kept with the download, and the old executable checks
/// them again when it runs as the independent update helper.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct VerifiedPackage {
    tag: String,
    kind: Kind,
    packages: [AdvertisedPackage; 3],
    manifest: Vec<u8>,
    signature: Vec<u8>,
}

impl VerifiedPackage {
    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }

    pub(crate) fn name(&self) -> &str {
        &self.packages[self.kind.index()].name
    }

    pub(crate) fn validate(&self) -> Result<(), FeedError> {
        self.validate_with(env!("JANUS_PINNED_UPDATE_KEY"), true)
    }

    pub(crate) fn validate_cleanup(&self) -> Result<(), FeedError> {
        self.validate_with(env!("JANUS_PINNED_UPDATE_KEY"), false)
    }

    fn validate_with(&self, key: &str, require_newer: bool) -> Result<(), FeedError> {
        let version = Version::parse(self.tag.strip_prefix('v').ok_or(FeedError::Invalid)?)
            .map_err(|_| FeedError::Invalid)?;
        if self.tag != format!("v{version}")
            || !version.build.is_empty()
            || (require_newer && !self.kind.supports(&version))
            || !cfg!(target_arch = "x86_64")
        {
            return Err(FeedError::Invalid);
        }
        let (_, platform, forms) = PACKAGE_MATRIX
            .iter()
            .find(|r| r.0 == PackageTarget::WindowsX64)
            .ok_or(FeedError::Invalid)?;
        for (asset, suffix) in self.packages.iter().zip(forms) {
            let name = format!("janus-{version}-{platform}{suffix}");
            if asset.name != name
                || asset.url != format!("{ASSET_ROOT}{}/{name}", self.tag)
                || !(1..=MAX_ASSET_BYTES).contains(&asset.bytes)
                || asset.sha256.len() != 64
                || !asset
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(FeedError::Invalid);
            }
        }
        signing::verify(key, &self.packages, &self.manifest, &self.signature)
    }

    /// Keep a read-only handle without write/delete sharing across validation
    /// and use. The installer is allowed to open the package for reading.
    pub(crate) fn open_checked(&self, dir: &Path) -> Result<File, FeedError> {
        self.validate()?;
        let asset = &self.packages[self.kind.index()];
        use std::os::windows::fs::MetadataExt;
        let path = dir.join(self.name());
        let meta = std::fs::symlink_metadata(&path).map_err(|_| FeedError::Local)?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            return Err(FeedError::Local);
        }
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ
            .open(path)
            .map_err(|_| FeedError::Local)?;
        verify_reader(&mut file, asset)?;
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(0))
            .map_err(|_| FeedError::Local)?;
        Ok(file)
    }
}

fn verify_reader(reader: &mut impl Read, asset: &AdvertisedPackage) -> Result<(), FeedError> {
    let mut count = 0u64;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|_| FeedError::Local)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > asset.bytes {
            return Err(FeedError::UnverifiableRelease);
        }
        hash.update(&buf[..n]);
    }
    if count != asset.bytes || format!("{:x}", hash.finalize()) != asset.sha256 {
        return Err(FeedError::UnverifiableRelease);
    }
    Ok(())
}

pub(crate) fn download(
    channel: Channel,
    tag: &str,
    kind: Kind,
    route: &str,
    dir: &Path,
    report: impl Fn(u64, u64),
) -> Result<VerifiedPackage, FeedError> {
    if windows_delivery::current() != Delivery::Direct {
        return Err(FeedError::DisabledForDelivery);
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| FeedError::Network)?;
    let result = rt.block_on(async {
        let client = client()?;
        let (check, verified) =
            tokio::time::timeout(Duration::from_secs(30), fetch_verified(&client, channel))
                .await
                .map_err(|_| FeedError::Timeout)??;
        if !matches!(check, Check::Available { tag: ref found, .. } if found == tag) {
            return Err(FeedError::Invalid);
        }
        let verified = verified.ok_or(FeedError::UnverifiableRelease)?;
        let package = VerifiedPackage {
            tag: tag.to_owned(),
            kind,
            packages: verified.candidate.packages,
            manifest: verified.manifest.to_vec(),
            signature: verified.signature.to_vec(),
        };
        package.validate()?;
        let asset = &package.packages[kind.index()];
        report(0, asset.bytes);
        let path = dir.join(package.name());
        let partial = dir.join("download.part");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)
            .map_err(|_| FeedError::Local)?;
        let response = tokio::time::timeout(
            Duration::from_secs(30),
            asset_response_at(&client, routed_asset_url(&asset.url, route)?),
        )
        .await
        .map_err(|_| FeedError::Timeout)??;
        let mut body = response.into_body();
        let mut count = 0u64;
        let mut hash = Sha256::new();
        // Each frame must arrive within the idle deadline, and the complete
        // transfer has a bounded duration. Never hold the package in memory.
        tokio::time::timeout(Duration::from_secs(1800), async {
            while let Some(frame) = tokio::time::timeout(Duration::from_secs(30), body.frame())
                .await
                .map_err(|_| FeedError::Timeout)?
            {
                let frame = frame.map_err(|_| FeedError::Network)?;
                if let Ok(data) = frame.into_data() {
                    count += data.len() as u64;
                    if count > asset.bytes {
                        return Err(FeedError::UnverifiableRelease);
                    }
                    file.write_all(&data).map_err(|_| FeedError::Local)?;
                    hash.update(&data);
                    report(count, asset.bytes);
                }
            }
            Ok(())
        })
        .await
        .map_err(|_| FeedError::Timeout)??;
        if count != asset.bytes || format!("{:x}", hash.finalize()) != asset.sha256 {
            return Err(FeedError::UnverifiableRelease);
        }
        file.sync_all().map_err(|_| FeedError::Local)?;
        drop(file);
        std::fs::rename(partial, path).map_err(|_| FeedError::Local)?;
        // Verify the actual disk file as well as what passed the network hash.
        package.open_checked(dir)?;
        Ok(package)
    });
    rt.shutdown_background();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matching_bytes_and_hash_are_accepted() {
        let bytes = b"test installer";
        let package = AdvertisedPackage {
            id: 1,
            name: "fixture".into(),
            url: String::new(),
            bytes: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
        };
        assert!(verify_reader(&mut bytes.as_slice(), &package).is_ok());
        assert_eq!(
            verify_reader(&mut b"tampered file".as_slice(), &package),
            Err(FeedError::UnverifiableRelease)
        );
        assert_eq!(
            verify_reader(&mut b"test".as_slice(), &package),
            Err(FeedError::UnverifiableRelease)
        );
        assert_eq!(
            verify_reader(&mut b"test installer extra".as_slice(), &package),
            Err(FeedError::UnverifiableRelease)
        );
    }

    #[test]
    fn a_signed_platform_manifest_authorizes_only_the_exact_selected_kind() {
        use super::super::signing::tests as fixture;
        // Candidate constructed without touching a network or a secret key.
        let version = Version::parse("1.1.0").unwrap();
        let stem = "janus-1.1.0-windows-x86_64";
        let packages = ["-portable.zip", "-setup.exe", ".msi"].map(|suffix| {
            let name = format!("{stem}{suffix}");
            AdvertisedPackage {
                id: 1,
                url: format!("{ASSET_ROOT}v{version}/{name}"),
                name,
                bytes: 8192,
                sha256: match suffix {
                    "-portable.zip" => "ab",
                    "-setup.exe" => "cd",
                    _ => "ef",
                }
                .repeat(32),
            }
        });
        for (kind, suffix) in [
            (Kind::Portable, "-portable.zip"),
            (Kind::Setup, "-setup.exe"),
            (Kind::Msi, ".msi"),
        ] {
            let mut package = VerifiedPackage {
                tag: format!("v{version}"),
                kind,
                packages: packages.clone(),
                manifest: fixture::manifest(),
                signature: fixture::SIGNATURE.to_vec(),
            };
            package.validate_with(fixture::KEY, true).unwrap();
            assert_eq!(package.name(), format!("{stem}{suffix}"));
            package.packages[kind.index()].sha256 = "00".repeat(32);
            assert_eq!(
                package.validate_with(fixture::KEY, true),
                Err(FeedError::UnverifiableRelease)
            );
        }
    }

    #[test]
    fn msi_cannot_upgrade_to_a_same_numeric_version() {
        assert!(!Kind::Msi.supports(&Version::parse(env!("CARGO_PKG_VERSION")).unwrap()));
        assert!(!Kind::Portable.supports(&Version::parse("0.0.0").unwrap()));
        assert_ne!(Kind::Setup.index(), Kind::Msi.index());
    }
}
