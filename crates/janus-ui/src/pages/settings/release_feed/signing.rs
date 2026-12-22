//! Publisher checks for the release link. Does not download/install packages.
use super::{
    AdvertisedPackage, FeedError, MAX_ASSET_BYTES, PACKAGE_MATRIX, PackageTarget, Release,
    advertised_asset,
};
use minisign_verify::{PublicKey, Signature};
use semver::Version;

pub(super) const MAX_MANIFEST_BYTES: usize = 1024;
pub(super) const MAX_SIGNATURE_BYTES: usize = 2048;

pub(super) struct Candidate {
    pub(super) manifest: AdvertisedPackage,
    pub(super) signature: AdvertisedPackage,
    pub(super) packages: [AdvertisedPackage; 3],
}

fn target() -> Option<PackageTarget> {
    use PackageTarget::*;
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some(WindowsX64)
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(MacAppleSilicon)
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(Ubuntu2404X64)
    } else {
        None
    }
}

pub(super) fn candidate(
    release: &Release<serde_json::Value>,
    version: &Version,
) -> Option<Candidate> {
    candidate_for(release, version, target()?)
}

/// A capacity-only partial release may omit every Mac asset. Never hide a
/// broken Mac package or missing Win/Linux artifact behind an older release.
/// This is only availability selection; chosen release signatures are still verified.
pub(super) fn skip_unavailable_mac(
    release: &Release<serde_json::Value>,
    version: &Version,
) -> bool {
    skip_unavailable_mac_for(release, version, target())
}

fn skip_unavailable_mac_for(
    release: &Release<serde_json::Value>,
    version: &Version,
    target: Option<PackageTarget>,
) -> bool {
    if target != Some(PackageTarget::MacAppleSilicon) {
        return false;
    }
    let Some(assets) = release.assets.as_ref().and_then(|value| value.as_array()) else {
        return false;
    };
    // A recognized capacity-only release publishes exactly two sets of five
    // assets. Unknown extra files are not a reason to bypass verification.
    if assets.len() != 10 {
        return false;
    }
    let mac_stem = format!("janus-{version}-macos-aarch64");
    if assets.iter().any(|asset| {
        asset
            .get("name")
            .and_then(|name| name.as_str())
            .is_none_or(|name| name.starts_with(&mac_stem))
    }) {
        return false;
    }
    // A release with missing/malformed other platform metadata is not a
    // recognized complete two-platform publication.
    candidate_for(release, version, PackageTarget::WindowsX64).is_some()
        && candidate_for(release, version, PackageTarget::Ubuntu2404X64).is_some()
}

fn candidate_for(
    release: &Release<serde_json::Value>,
    version: &Version,
    target: PackageTarget,
) -> Option<Candidate> {
    if !version.build.is_empty() || release.tag_name != format!("v{version}") {
        return None;
    }
    let (_, platform, [portable, installer, alternate]) =
        PACKAGE_MATRIX.iter().find(|row| row.0 == target)?;
    let stem = format!("janus-{version}-{platform}");
    Some(Candidate {
        manifest: advertised_asset(
            release,
            &format!("{stem}-SHA256SUMS"),
            MAX_MANIFEST_BYTES as u64,
        )?,
        signature: advertised_asset(
            release,
            &format!("{stem}-SHA256SUMS.minisig"),
            MAX_SIGNATURE_BYTES as u64,
        )?,
        packages: [
            advertised_asset(release, &format!("{stem}{portable}"), MAX_ASSET_BYTES)?,
            advertised_asset(release, &format!("{stem}{installer}"), MAX_ASSET_BYTES)?,
            advertised_asset(release, &format!("{stem}{alternate}"), MAX_ASSET_BYTES)?,
        ],
    })
}

pub(super) fn verify(
    public_key: &str,
    packages: &[AdvertisedPackage; 3],
    manifest: &[u8],
    signature: &[u8],
) -> Result<(), FeedError> {
    let error = FeedError::UnverifiableRelease;
    if manifest.len() > MAX_MANIFEST_BYTES || signature.len() > MAX_SIGNATURE_BYTES {
        return Err(FeedError::TooLarge);
    }
    let key = PublicKey::from_base64(public_key).map_err(|_| error)?;
    let signature =
        Signature::decode(std::str::from_utf8(signature).map_err(|_| error)?).map_err(|_| error)?;
    // Verify the exact downloaded bytes before interpreting the manifest. Refuse legacy signatures.
    key.verify(manifest, &signature, false).map_err(|_| error)?;

    // Require the complete exact asset set, not just any plausible hash. This
    // binds signed data to this canonical release version and target, and
    // rejects duplicate or extra entries instead of relying on row order.
    let signed = std::str::from_utf8(manifest).map_err(|_| error)?;
    let mut rows: Vec<_> = signed.split_terminator('\n').collect();
    rows.sort_unstable();
    let mut expected = packages
        .each_ref()
        .map(|asset| format!("{}  {}", asset.sha256, asset.name));
    expected.sort_unstable();
    if rows != expected {
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::pages::settings::release_feed::{ASSET_ROOT, TAG_ROOT};
    use serde_json::json;

    const TAG: &str = "v1.1.0";
    const STEM: &str = "janus-1.1.0-windows-x86_64";
    // Generated and verified by Minisign 0.12 with a disposable test key.
    // The corresponding private key is not retained.
    pub(crate) const KEY: &str = "RWQHHts98br025W+0B3jeIXNkx4I92VVCnYLMggFTF2AcI6wTuAo+d3Q";
    const OTHER_KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    pub(crate) const SIGNATURE: &[u8] = b"untrusted comment: signature from minisign secret key\n\
RUQHHts98br026SS+PaQSERKPCs4XWW5itcar2P1YsEWVwvjrf8wgHCE/J6vxVq0wBAtYgerjp0iDK/qFTVrpE5dv9dcTnLpPAY=\n\
trusted comment: test fixture only\n\
8LjIh0iKacyJ1brIY9iYVrFNqdMOJRiVSkBl3AqSca42vmfvkMn8k+7Tm85yp/GLz5kOj1qio0Kx+tvOXYa+Dw==\n";

    pub(crate) fn manifest() -> Vec<u8> {
        [
            ("ab", "-portable.zip"),
            ("cd", "-setup.exe"),
            ("ef", ".msi"),
        ]
        .iter()
        .map(|(hash, suffix)| format!("{}  {STEM}{suffix}\n", hash.repeat(32)))
        .collect::<String>()
        .into_bytes()
    }

    fn asset(suffix: &str, id: usize, digest: &str, size: usize) -> serde_json::Value {
        let name = format!("{STEM}{suffix}");
        json!({
            "name": name, "state": "uploaded", "size": size, "id": id,
            "digest": format!("sha256:{}", digest.repeat(32)),
            "browser_download_url": format!("{ASSET_ROOT}{TAG}/{name}"),
        })
    }

    fn release() -> Release<serde_json::Value> {
        Release {
            tag_name: TAG.to_owned(),
            html_url: format!("{TAG_ROOT}{TAG}"),
            draft: false,
            prerelease: false,
            assets: Some(json!([
                asset("-portable.zip", 1, "ab", 8192),
                asset("-setup.exe", 2, "cd", 8192),
                asset(".msi", 3, "ef", 8192),
                asset("-SHA256SUMS", 4, "01", manifest().len()),
                asset("-SHA256SUMS.minisig", 5, "23", SIGNATURE.len()),
            ])),
        }
    }

    fn signed_candidate(release: &Release<serde_json::Value>) -> Option<Candidate> {
        candidate_for(
            release,
            &Version::parse("1.1.0").unwrap(),
            PackageTarget::WindowsX64,
        )
    }

    #[test]
    fn missing_mac_is_availability_only_and_partial_mac_fails_closed() {
        let version = Version::parse("1.1.0").unwrap();
        let mut release = release();
        let list = release.assets.as_mut().unwrap().as_array_mut().unwrap();
        for (i, suffix) in [
            "-portable.tar.gz",
            ".deb",
            ".AppImage",
            "-SHA256SUMS",
            "-SHA256SUMS.minisig",
        ]
        .iter()
        .enumerate()
        {
            let name = format!("janus-{version}-linux-x86_64{suffix}");
            list.push(json!({
                "name": name, "state": "uploaded", "size": 100, "id": i+10,
                "digest": format!("sha256:{}", "ab".repeat(32)),
                "browser_download_url": format!("{ASSET_ROOT}{TAG}/{name}"),
            }));
        }
        let mac = Some(PackageTarget::MacAppleSilicon);
        assert!(skip_unavailable_mac_for(&release, &version, mac));
        release
            .assets
            .as_mut()
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"unknown-mac-package.dmg"}));
        assert!(!skip_unavailable_mac_for(&release, &version, mac));
        release
            .assets
            .as_mut()
            .unwrap()
            .as_array_mut()
            .unwrap()
            .pop();
        assert!(!skip_unavailable_mac_for(
            &release,
            &version,
            Some(PackageTarget::WindowsX64)
        ));
        let mut broken = release.assets.take().unwrap();
        broken
            .as_array_mut()
            .unwrap()
            .push(json!({"name":format!("janus-{version}-macos-aarch64-SHA256SUMS")}));
        release.assets = Some(broken);
        assert!(!skip_unavailable_mac_for(&release, &version, mac));
        release
            .assets
            .as_mut()
            .unwrap()
            .as_array_mut()
            .unwrap()
            .pop();
        release
            .assets
            .as_mut()
            .unwrap()
            .as_array_mut()
            .unwrap()
            .pop();
        assert!(!skip_unavailable_mac_for(&release, &version, mac));
    }

    #[test]
    fn mac_selection_uses_only_latest_compatible_newer_release() {
        use super::super::{Channel, Check, select_entries};
        let entry = |version: &str, platforms: &[PackageTarget]| {
            let assets: Vec<_> = PACKAGE_MATRIX
                .iter()
                .filter(|row| platforms.contains(&row.0))
                .flat_map(|(_, platform, forms)| {
                    forms
                        .iter()
                        .copied()
                        .chain(["-SHA256SUMS", "-SHA256SUMS.minisig"])
                        .map(move |suffix| {
                            let name = format!("janus-{version}-{platform}{suffix}");
                            json!({
                                "name": name, "state": "uploaded", "size": 100,
                                "id": 1, "digest": format!("sha256:{}", "ab".repeat(32)),
                                "browser_download_url": format!("{ASSET_ROOT}v{version}/{name}"),
                            })
                        })
                })
                .enumerate()
                .map(|(i, mut asset)| {
                    asset["id"] = json!(i + 1);
                    asset
                })
                .collect();
            json!({"tag_name":format!("v{version}"),"html_url":format!("{TAG_ROOT}v{version}"),
                   "draft":false,"prerelease":false,"assets":assets})
        };
        let mac = PackageTarget::MacAppleSilicon;
        let partial = entry(
            "1.2.0",
            &[PackageTarget::WindowsX64, PackageTarget::Ubuntu2404X64],
        );
        let before = entry("1.1.0", &[mac]);
        let select = |entries: serde_json::Value, installed| {
            select_entries(
                &serde_json::to_vec(&entries).unwrap(),
                Channel::Stable,
                installed,
                Some(|r: &Release<serde_json::Value>, v: &Version| candidate_for(r, v, mac)),
                |r, v| !skip_unavailable_mac_for(r, v, Some(mac)),
            )
            .unwrap()
        };
        let (check, candidate) = select(json!([before, partial]), "1.0.0");
        assert!(matches!(check, Check::Available { tag, .. } if tag == "v1.1.0"));
        assert!(candidate.is_some());
        let (check, candidate) = select(json!([before, partial]), "1.1.0");
        assert_eq!(check, Check::Current);
        assert!(candidate.is_none());
        let (check, candidate) = select(json!([partial]), "1.1.0");
        assert_eq!(check, Check::Empty);
        assert!(candidate.is_none());

        let mut broken = partial.clone();
        broken["assets"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"janus-1.2.0-macos-aarch64.dmg"}));
        let (check, candidate) = select(json!([before, broken]), "1.0.0");
        assert!(matches!(check, Check::Available { tag, .. } if tag == "v1.2.0"));
        assert!(
            candidate.is_none(),
            "partial Mac must fail closed, not choose the older Mac build"
        );
        let (check, candidate) = select(json!([before, partial, partial]), "1.0.0");
        assert!(matches!(check, Check::Available { tag, .. } if tag == "v1.2.0"));
        assert!(candidate.is_none(), "duplicate newest tag must fail closed");
    }

    #[test]
    fn independent_cli_fixture_verifies_exact_signed_platform_manifest() {
        let candidate = signed_candidate(&release()).unwrap();
        assert_eq!(
            verify(KEY, &candidate.packages, &manifest(), SIGNATURE),
            Ok(())
        );
    }

    #[test]
    fn missing_wrong_key_and_tampering_never_opt_out_of_verification() {
        let candidate = signed_candidate(&release()).unwrap();
        let mut altered_manifest = manifest();
        altered_manifest[1] = b'0';
        let mut altered_signature = SIGNATURE.to_vec();
        let index = altered_signature.iter().position(|&c| c == b'\n').unwrap() + 20;
        altered_signature[index] = b'A';
        let data = manifest();
        for (key, manifest, signature) in [
            ("", data.as_slice(), SIGNATURE),
            (OTHER_KEY, data.as_slice(), SIGNATURE),
            (KEY, data.as_slice(), b"".as_slice()),
            (KEY, data.as_slice(), altered_signature.as_slice()),
            (KEY, altered_manifest.as_slice(), SIGNATURE),
        ] {
            assert_eq!(
                verify(key, &candidate.packages, manifest, signature),
                Err(FeedError::UnverifiableRelease)
            );
        }
    }

    #[test]
    fn signed_manifest_cannot_be_reused_for_a_different_asset_or_tag() {
        let mut candidate = signed_candidate(&release()).unwrap();
        for mutation in 0..3 {
            let altered = &mut candidate.packages[0];
            match mutation {
                0 => altered.sha256 = "ba".repeat(32),
                1 => {
                    altered.sha256 = "ab".repeat(32);
                    altered.name = altered.name.replace("1.1.0", "1.2.0");
                }
                _ => {
                    altered.name = format!("{STEM}-setup.exe");
                    altered.sha256 = "cd".repeat(32);
                }
            }
            assert_eq!(
                verify(KEY, &candidate.packages, &manifest(), SIGNATURE),
                Err(FeedError::UnverifiableRelease)
            );
        }
    }

    #[test]
    fn release_candidate_requires_exactly_one_copy_of_all_five_named_files() {
        for index in 0..5 {
            let mut r = release();
            r.assets
                .as_mut()
                .unwrap()
                .as_array_mut()
                .unwrap()
                .remove(index);
            assert!(signed_candidate(&r).is_none());
        }
        let mut r = release();
        r.assets
            .as_mut()
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(asset("-SHA256SUMS.minisig", 6, "23", SIGNATURE.len()));
        assert!(signed_candidate(&r).is_none());
    }
}
