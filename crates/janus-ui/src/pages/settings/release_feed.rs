//! Bounded release discovery, signed checksum validation and verified package downloads.
#[cfg(windows)]
mod download;
mod signing;
use crate::windows_delivery::{self, Delivery};
#[cfg(windows)]
pub(crate) use download::{DownloadCancel, DownloadRoute, Kind, VerifiedPackage, download};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::{Request, Uri, body::Bytes};
use hyper_rustls::HttpsConnector;
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use semver::Version;
use serde::Deserialize;
use std::time::Duration;

const API: &str = "https://api.github.com/repos/XiaoPb/janus/releases?per_page=100";
const TAG_ROOT: &str = "https://github.com/XiaoPb/janus/releases/tag/";
const ASSET_ROOT: &str = "https://github.com/XiaoPb/janus/releases/download/";
const MAX_ASSET_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Channel {
    Stable,
    Rc,
    Nightly,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Check {
    Empty,
    Current,
    Available { tag: String, url: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FeedError {
    DisabledForDelivery,
    Network,
    Timeout,
    Http(u16),
    Invalid,
    TooLarge,
    UnverifiableRelease,
    #[cfg(windows)]
    Local,
    #[cfg(windows)]
    Cancelled,
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for FeedError {}

/// Blocking entry point; call on a background worker, not on the GPUI thread.
pub(crate) fn check(channel: Channel) -> Result<Check, FeedError> {
    check_for_delivery(windows_delivery::current(), channel)
}

fn check_for_delivery(delivery: Delivery, channel: Channel) -> Result<Check, FeedError> {
    if !delivery.github_checks() {
        return Err(FeedError::DisabledForDelivery);
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| FeedError::Network)?;
    let result =
        rt.block_on(async { tokio::time::timeout(Duration::from_secs(12), fetch(channel)).await });
    // A platform DNS lookup may outlive the deadline.
    rt.shutdown_background();
    result.map_err(|_| FeedError::Timeout)?
}

async fn fetch(channel: Channel) -> Result<Check, FeedError> {
    let client = client()?;
    let (check, _) = fetch_verified(&client, channel).await?;
    Ok(check)
}

fn client() -> Result<HttpsClient, FeedError> {
    let https = hyper_rustls::HttpsConnectorBuilder::new()
        .with_native_roots()
        .map_err(|_| FeedError::Network)?
        .https_only()
        .enable_http1()
        .build();
    Ok(Client::builder(TokioExecutor::new()).build(https))
}

struct VerifiedRelease {
    #[cfg_attr(not(windows), allow(dead_code))]
    candidate: signing::Candidate,
    #[cfg_attr(not(windows), allow(dead_code))]
    manifest: Bytes,
    #[cfg_attr(not(windows), allow(dead_code))]
    signature: Bytes,
}

async fn fetch_verified(
    client: &HttpsClient,
    channel: Channel,
) -> Result<(Check, Option<VerifiedRelease>), FeedError> {
    let feed = request(
        client,
        API.parse().map_err(|_| FeedError::Invalid)?,
        "application/vnd.github+json",
    )
    .await?;
    validate_status(feed.status().as_u16())?;
    let bytes = bounded_body(feed, MAX_BYTES).await?;
    let (check, candidate) = select_entries(
        &bytes,
        channel,
        env!("CARGO_PKG_VERSION"),
        Some(signing::candidate),
        |release, version| !signing::skip_unavailable_mac(release, version),
    )?;
    if matches!(check, Check::Available { .. }) {
        let candidate = candidate.ok_or(FeedError::UnverifiableRelease)?;
        let key = env!("JANUS_PINNED_UPDATE_KEY");
        if key.is_empty() {
            return Err(FeedError::UnverifiableRelease);
        }
        let (manifest, signature) = tokio::try_join!(
            fetch_release_document(client, &candidate.manifest, signing::MAX_MANIFEST_BYTES),
            fetch_release_document(client, &candidate.signature, signing::MAX_SIGNATURE_BYTES),
        )?;
        signing::verify(key, &candidate.packages, &manifest, &signature)?;
        return Ok((
            check,
            Some(VerifiedRelease {
                candidate,
                manifest,
                signature,
            }),
        ));
    }
    Ok((check, None))
}

type HttpsClient = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;

async fn request(
    client: &HttpsClient,
    uri: Uri,
    accept: &'static str,
) -> Result<hyper::Response<hyper::body::Incoming>, FeedError> {
    let req = Request::get(uri)
        .header("User-Agent", concat!("Janus/", env!("CARGO_PKG_VERSION")))
        .header("Accept", accept)
        .body(Empty::<Bytes>::new())
        .map_err(|_| FeedError::Invalid)?;
    client.request(req).await.map_err(|_| FeedError::Network)
}

async fn bounded_body(
    response: hyper::Response<hyper::body::Incoming>,
    max_bytes: usize,
) -> Result<Bytes, FeedError> {
    Ok(Limited::new(response.into_body(), max_bytes)
        .collect()
        .await
        .map_err(|e| {
            if e.is::<http_body_util::LengthLimitError>() {
                FeedError::TooLarge
            } else {
                FeedError::Network
            }
        })?
        .to_bytes())
}

fn redirect_target(location: &str) -> Result<Uri, FeedError> {
    let target: Uri = location.parse().map_err(|_| FeedError::Invalid)?;
    if target.scheme_str() != Some("https")
        || !matches!(
            target.authority().map(|authority| authority.as_str()),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
        || target.path() == "/"
    {
        return Err(FeedError::Invalid);
    }
    Ok(target)
}

// Only a user-selected prefix can change an asset's transport URL. Metadata,
// manifest and signature always use the canonical GitHub route.
#[cfg(windows)]
pub(super) const DOWNLOAD_ROUTES: [&str; 3] = [
    "https://www.gh-proxy.org/",
    "https://gh-proxy.com/",
    "https://hk.gh-proxy.org/",
];

#[cfg(windows)]
pub(super) fn normalize_route(raw: &str) -> Result<String, FeedError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(String::new());
    }
    if raw.len() > 256 || !raw.is_ascii() || raw.contains(['?', '#', '\\', '@', '%']) {
        return Err(FeedError::Invalid);
    }
    let uri: Uri = raw.parse().map_err(|_| FeedError::Invalid)?;
    let authority = uri.authority().ok_or(FeedError::Invalid)?;
    let host = authority.host();
    if uri.scheme_str() != Some("https")
        || authority.port().is_some_and(|port| port.as_u16() != 443)
        || !host.contains('.')
        || host.ends_with('.')
        || host.parse::<std::net::IpAddr>().is_ok()
        || host.split('.').any(|label| {
            label.is_empty()
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        || uri.path().contains("//")
        || uri.path().split('/').any(|part| {
            matches!(part, "." | "..")
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        })
    {
        return Err(FeedError::Invalid);
    }
    // No arbitrary target URLs, userinfo, query strings or fragments.
    Ok(format!("{}/", raw.trim_end_matches('/')))
}

#[cfg(windows)]
fn routed_asset_url(canonical: &str, raw: &str) -> Result<Uri, FeedError> {
    if !canonical.starts_with(ASSET_ROOT) {
        return Err(FeedError::Invalid);
    }
    let normalized = normalize_route(raw)?;
    let prefix = match normalized.as_str() {
        // This exact advertised alias serves HTML on some endpoints; its
        // documented no-www equivalent is the working asset endpoint.
        "https://www.gh-proxy.org/" => "https://gh-proxy.org/",
        other => other,
    };
    format!("{prefix}{canonical}")
        .parse()
        .map_err(|_| FeedError::Invalid)
}

async fn asset_response(
    client: &HttpsClient,
    document: &AdvertisedPackage,
) -> Result<hyper::Response<hyper::body::Incoming>, FeedError> {
    let url: Uri = document.url.parse().map_err(|_| FeedError::Invalid)?;
    asset_response_at(client, url).await
}

async fn asset_response_at(
    client: &HttpsClient,
    url: Uri,
) -> Result<hyper::Response<hyper::body::Incoming>, FeedError> {
    let mut response = request(client, url, "application/octet-stream").await?;
    // The canonical asset (or explicit user-selected route) was selected above. Follow at most one
    // redirect to GitHub's release CDN. Never use a system handler or send credentials.
    if matches!(response.status().as_u16(), 302 | 303 | 307 | 308) {
        let location = response
            .headers()
            .get(hyper::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or(FeedError::Invalid)?;
        let target = redirect_target(location)?;
        response = request(client, target, "application/octet-stream").await?;
    }
    validate_status(response.status().as_u16())?;
    Ok(response)
}

async fn fetch_release_document(
    client: &HttpsClient,
    document: &AdvertisedPackage,
    limit: usize,
) -> Result<Bytes, FeedError> {
    let response = asset_response(client, document).await?;
    let bytes = bounded_body(response, limit).await?;
    if u64::try_from(bytes.len()).ok() != Some(document.bytes) {
        return Err(FeedError::UnverifiableRelease);
    }
    Ok(bytes)
}

fn validate_status(status: u16) -> Result<(), FeedError> {
    if status == 200 {
        Ok(())
    } else {
        Err(FeedError::Http(status))
    }
}

#[derive(Deserialize)]
struct Release<A> {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
    assets: Option<A>,
}

/// Explicit supported targets; Linux is the packaged Ubuntu 24.04 target,
/// not a compatibility inference made from the current kernel or CPU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PackageTarget {
    WindowsX64,
    MacAppleSilicon,
    Ubuntu2404X64,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PackageForm {
    Portable,
    Installer,
}

type PackageMatrixRow = (PackageTarget, &'static str, [&'static str; 3]);
const PACKAGE_MATRIX: [PackageMatrixRow; 3] = [
    (
        PackageTarget::WindowsX64,
        "windows-x86_64",
        ["-portable.zip", "-setup.exe", ".msi"],
    ),
    (
        PackageTarget::MacAppleSilicon,
        "macos-aarch64",
        ["-portable.zip", ".pkg", ".dmg"],
    ),
    (
        PackageTarget::Ubuntu2404X64,
        "linux-x86_64",
        ["-portable.tar.gz", ".deb", ".AppImage"],
    ),
];

/// GitHub metadata only, not a publisher signature or verified package.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct AdvertisedPackage {
    id: u64,
    name: String,
    url: String,
    bytes: u64,
    sha256: String,
}

#[cfg(test)]
fn advertised_package(
    release: &Release<serde_json::Value>,
    version: &Version,
    target: PackageTarget,
    form: PackageForm,
) -> Option<AdvertisedPackage> {
    let (_, platform, forms) = PACKAGE_MATRIX.iter().find(|row| row.0 == target)?;
    let suffix = match form {
        PackageForm::Portable => forms[0],
        PackageForm::Installer => forms[1],
    };
    // Follow the packaging version grammar and exact canonical tag.
    if !version.build.is_empty() || release.tag_name != format!("v{version}") {
        return None;
    }
    let name = format!("janus-{version}-{platform}{suffix}");
    advertised_asset(release, &name, MAX_ASSET_BYTES)
}

fn advertised_asset(
    release: &Release<serde_json::Value>,
    name: &str,
    limit: u64,
) -> Option<AdvertisedPackage> {
    let url = format!("{ASSET_ROOT}{}/{name}", release.tag_name);
    let assets = release
        .assets
        .as_ref()?
        .as_array()
        .filter(|assets| assets.len() <= 32)?;
    let mut own = assets
        .iter()
        .filter(|row| row["name"].as_str() == Some(name));
    let row = own.next()?;
    let id = row["id"].as_u64().filter(|id| *id > 0)?;
    if own.next().is_some()
        || row["state"].as_str() != Some("uploaded")
        || row["browser_download_url"].as_str() != Some(&url)
        || assets
            .iter()
            .filter(|candidate| {
                candidate["id"].as_u64() == Some(id)
                    || candidate["browser_download_url"].as_str() == Some(&url)
            })
            .count()
            != 1
    {
        return None;
    }
    let bytes = row["size"].as_u64().filter(|n| (1..=limit).contains(n))?;
    let digest = row["digest"].as_str()?.strip_prefix("sha256:")?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    Some(AdvertisedPackage {
        id,
        name: name.to_owned(),
        url,
        bytes,
        sha256: digest.to_owned(),
    })
}

fn marker(pre: &str, name: &str) -> bool {
    pre.strip_prefix(name).is_some_and(|suffix| {
        suffix.starts_with(['.', '-']) || suffix.bytes().all(|b| b.is_ascii_digit())
    })
}

fn accepts(channel: Channel, version: &Version, prerelease: bool) -> bool {
    if version.pre.is_empty() {
        return !prerelease;
    }
    let pre = version.pre.as_str().to_ascii_lowercase();
    match channel {
        Channel::Stable => false,
        Channel::Rc => marker(&pre, "rc"),
        Channel::Nightly => marker(&pre, "rc") || marker(&pre, "nightly"),
    }
}

#[cfg(test)]
fn select(body: &[u8], channel: Channel, installed: &str) -> Result<Check, FeedError> {
    // Existing update discovery intentionally remains metadata-only.
    select_with_package(body, channel, installed, None).map(|(check, _)| check)
}

#[cfg(test)]
fn select_with_package(
    body: &[u8],
    channel: Channel,
    installed: &str,
    package: Option<(PackageTarget, PackageForm)>,
) -> Result<(Check, Option<AdvertisedPackage>), FeedError> {
    match package {
        Some((target, form)) => select_entries(
            body,
            channel,
            installed,
            Some(|release: &Release<serde_json::Value>, version: &Version| {
                advertised_package(release, version, target, form)
            }),
            |_, _| true,
        ),
        None => select_entries::<serde::de::IgnoredAny, AdvertisedPackage>(
            body,
            channel,
            installed,
            None::<fn(&Release<serde::de::IgnoredAny>, &Version) -> Option<AdvertisedPackage>>,
            |_, _| true,
        ),
    }
}

fn select_entries<A: serde::de::DeserializeOwned, T>(
    body: &[u8],
    channel: Channel,
    installed: &str,
    package: Option<impl FnOnce(&Release<A>, &Version) -> Option<T>>,
    eligible: impl Fn(&Release<A>, &Version) -> bool,
) -> Result<(Check, Option<T>), FeedError> {
    let current = Version::parse(installed).map_err(|_| FeedError::Invalid)?;
    let entries: Vec<Release<A>> = serde_json::from_slice(body).map_err(|_| FeedError::Invalid)?;
    if entries.len() > 100 {
        return Err(FeedError::TooLarge);
    }
    let mut best: Option<(Version, Release<A>)> = None;
    let mut seen_tags = std::collections::HashSet::new();
    let mut ambiguous_tags = std::collections::HashSet::new();
    if package.is_some() {
        for release in &entries {
            if !seen_tags.insert(release.tag_name.clone()) {
                ambiguous_tags.insert(release.tag_name.clone());
            }
        }
    }
    for release in entries {
        if release.draft {
            continue;
        }
        let tag = &release.tag_name;
        if tag.len() > 128 {
            continue;
        }
        let Ok(version) = Version::parse(tag.strip_prefix(['v', 'V']).unwrap_or(tag)) else {
            continue;
        };
        if !accepts(channel, &version, release.prerelease) {
            continue;
        }
        // Only a canonical URL for this exact repository and parsed SemVer tag is trusted.
        if release.html_url != format!("{TAG_ROOT}{tag}") {
            return Err(FeedError::Invalid);
        }
        // An ambiguous duplicate must never become a silent fallback.
        if !ambiguous_tags.contains(tag) && !eligible(&release, &version) {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(old, _)| version.cmp_precedence(old).is_gt())
        {
            best = Some((version, release));
        }
    }
    match best {
        None => Ok((Check::Empty, None)),
        Some((v, r)) if v.cmp_precedence(&current).is_gt() => {
            let asset = package
                .filter(|_| !ambiguous_tags.contains(&r.tag_name))
                .and_then(|lookup| lookup(&r, &v));
            Ok((
                Check::Available {
                    tag: r.tag_name,
                    url: r.html_url,
                },
                asset,
            ))
        }
        _ => Ok((Check::Current, None)),
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn only_explicit_https_routes_are_used_for_canonical_packages() {
        let canonical = format!("{ASSET_ROOT}v0.3.3/janus-0.3.3-windows-x86_64-portable.zip");
        assert_eq!(
            routed_asset_url(&canonical, "  ").unwrap().to_string(),
            canonical
        );
        assert_eq!(
            routed_asset_url(&canonical, DOWNLOAD_ROUTES[0])
                .unwrap()
                .to_string(),
            format!("https://gh-proxy.org/{canonical}")
        );
        for route in &DOWNLOAD_ROUTES[1..] {
            assert_eq!(
                routed_asset_url(&canonical, route).unwrap().to_string(),
                format!("{route}{canonical}")
            );
        }
        assert_eq!(
            normalize_route("  https://example.com/download  ").unwrap(),
            "https://example.com/download/"
        );
        assert_eq!(
            routed_asset_url(&canonical, "https://example.com/download")
                .unwrap()
                .to_string(),
            format!("https://example.com/download/{canonical}")
        );
        for invalid in [
            "http://example.com/",
            "https://user@example.com/",
            "https://example.com/?token=secret",
            "https://example.com/#fragment",
            "https://example.com:1234/",
            "https://127.0.0.1/",
            "https://localhost/",
            "https://example.com/a//b/",
            "https://example.com/a/../b",
            "https://example.com/%2e%2e/",
            "https://example.com/\\",
            "//example.com/",
            "https://[::1]/",
            "https://example.com/https://github.com/",
        ] {
            assert_eq!(
                normalize_route(invalid),
                Err(FeedError::Invalid),
                "{invalid}"
            );
        }
        assert_eq!(
            routed_asset_url(
                "https://api.github.com/repos/XiaoPb/janus/releases",
                DOWNLOAD_ROUTES[0]
            ),
            Err(FeedError::Invalid)
        );
        assert_eq!(
            redirect_target("https://a.different-proxy.example.com/file"),
            Err(FeedError::Invalid)
        );
    }

    #[test]
    fn managed_or_unidentified_delivery_cannot_reach_the_release_feed() {
        for delivery in [super::Delivery::Store, super::Delivery::Unknown] {
            assert_eq!(
                super::check_for_delivery(delivery, super::Channel::Stable),
                Err(super::FeedError::DisabledForDelivery)
            );
        }
    }

    use super::*;
    use serde_json::{Value, json};

    fn item(tag: &str) -> Value {
        json!({"tag_name":tag, "html_url":format!("{TAG_ROOT}{tag}"), "draft":false, "prerelease":tag.contains('-')})
    }
    fn run(items: Vec<Value>, ch: Channel) -> Result<Check, FeedError> {
        select(&serde_json::to_vec(&items).unwrap(), ch, "1.0.0")
    }

    #[test]
    fn channels_choose_highest_semver_not_api_order() {
        let mut draft = item("v8.0.0");
        draft["draft"] = json!(true);
        let entries = vec![
            item("v1.10.0"),
            item("v1.9.0"),
            item("v1.11.0-rc.10"),
            item("v1.11.0-rc.2"),
            item("v1.12.0-nightly.20261215"),
            item("v2.0.0-beta"),
            draft,
        ];
        for (ch, tag) in [
            (Channel::Stable, "v1.10.0"),
            (Channel::Rc, "v1.11.0-rc.10"),
            (Channel::Nightly, "v1.12.0-nightly.20261215"),
        ] {
            assert_eq!(
                run(entries.clone(), ch),
                Ok(Check::Available {
                    tag: tag.into(),
                    url: format!("{TAG_ROOT}{tag}")
                })
            );
        }
    }

    #[test]
    fn no_eligible_release_is_not_current() {
        assert_eq!(run(vec![], Channel::Stable), Ok(Check::Empty));
        let mut flagged = item("v2.0.0");
        flagged["prerelease"] = json!(true);
        assert_eq!(
            run(
                vec![flagged, item("latest"), item("1.2.0-rc.1")],
                Channel::Stable
            ),
            Ok(Check::Empty)
        );
        assert_eq!(
            run(vec![item("v1.0.0+rebuild"), item("0.9.9")], Channel::Stable),
            Ok(Check::Current)
        );
    }

    #[test]
    fn rejects_untrusted_or_mismatched_urls() {
        for bad in [
            "https://github.com.evil.invalid/XiaoPb/janus/releases/tag/v2.0.0",
            "https://github.com/XiaoPb/janus/releases/tag/v2.0.1",
            "file:///tmp/test",
        ] {
            let mut r = item("v2.0.0");
            r["html_url"] = json!(bad);
            assert_eq!(run(vec![r], Channel::Stable), Err(FeedError::Invalid));
        }
    }

    #[test]
    fn release_download_redirects_must_stay_on_the_exact_https_cdn() {
        assert!(redirect_target("https://release-assets.githubusercontent.com/object?q=1").is_ok());
        assert!(redirect_target("https://objects.githubusercontent.com/object").is_ok());
        for invalid in [
            "/relative",
            "https://release-assets.githubusercontent.com.evil.invalid/a",
            "https://release-assets.githubusercontent.com@evil.invalid/a",
            "https://release-assets.githubusercontent.com:443/a",
            "https://release-assets.githubusercontent.com/",
            "http://objects.githubusercontent.com/a",
            "https://api.github.com/a",
        ] {
            assert_eq!(redirect_target(invalid), Err(FeedError::Invalid));
        }
    }

    #[test]
    fn failures_do_not_report_current() {
        for status in [302, 403, 404, 429, 500] {
            assert_eq!(validate_status(status), Err(FeedError::Http(status)));
        }
        for body in ["{", "{}", "[{}]", "null"] {
            assert_eq!(
                select(body.as_bytes(), Channel::Stable, "1.0.0"),
                Err(FeedError::Invalid)
            );
        }
        assert_eq!(
            run(vec![item("v1.0.0"); 101], Channel::Stable),
            Err(FeedError::TooLarge)
        );
    }

    fn asset(tag: &str, name: &str, id: u64) -> Value {
        json!({
            "name":name, "state":"uploaded", "size":8192, "id":id,
            "digest":format!("sha256:{}", "ab".repeat(32)),
            "browser_download_url":format!("{ASSET_ROOT}{tag}/{name}"),
        })
    }

    fn package(
        items: Vec<Value>,
        ch: Channel,
        t: PackageTarget,
        f: PackageForm,
    ) -> (Check, Option<AdvertisedPackage>) {
        select_with_package(
            &serde_json::to_vec(&items).unwrap(),
            ch,
            "1.0.0",
            Some((t, f)),
        )
        .unwrap()
    }

    #[test]
    fn discovers_only_exact_platform_and_install_form() {
        use PackageForm::{Installer, Portable};
        use PackageTarget::*;
        for (t, f, suffix) in [
            (WindowsX64, Portable, "windows-x86_64-portable.zip"),
            (WindowsX64, Installer, "windows-x86_64-setup.exe"),
            (MacAppleSilicon, Portable, "macos-aarch64-portable.zip"),
            (MacAppleSilicon, Installer, "macos-aarch64.pkg"),
            (Ubuntu2404X64, Portable, "linux-x86_64-portable.tar.gz"),
            (Ubuntu2404X64, Installer, "linux-x86_64.deb"),
        ] {
            let mut release = item("v1.1.0");
            let name = format!("janus-1.1.0-{suffix}");
            release["assets"] = json!([asset("v1.1.0", &name, 7), asset("v1.1.0", "unrelated", 8)]);
            let (update, discovered) = package(vec![release], Channel::Stable, t, f);
            assert!(matches!(update, Check::Available { .. }));
            assert_eq!(
                discovered,
                Some(AdvertisedPackage {
                    id: 7,
                    url: format!("{ASSET_ROOT}v1.1.0/{name}"),
                    name,
                    bytes: 8192,
                    sha256: "ab".repeat(32),
                })
            );
        }
    }

    #[test]
    fn asset_failures_leave_metadata_link_and_do_not_fallback() {
        let good = asset("v1.2.0", "janus-1.2.0-windows-x86_64-setup.exe", 7);
        let mut changes = Vec::new();
        for (key, value) in [
            ("state", json!("open")),
            ("size", json!(0)),
            ("size", json!(MAX_ASSET_BYTES + 1)),
            ("digest", json!(null)),
            ("digest", json!("sha256:abc")),
            (
                "digest",
                json!(format!("sha256:{}", "ab".repeat(31) + "zz")),
            ),
            (
                "browser_download_url",
                json!("https://example.invalid/v1.2.0"),
            ),
            (
                "browser_download_url",
                json!(format!(
                    "{ASSET_ROOT}v1.1.0/janus-1.2.0-windows-x86_64-setup.exe"
                )),
            ),
            ("name", json!("janus-1.2.0-windows-aarch64-setup.exe")),
        ] {
            let mut invalid = good.clone();
            invalid[key] = value;
            changes.push(json!([invalid]));
        }
        let mut duplicate_url = good.clone();
        duplicate_url["name"] = json!("other");
        duplicate_url["id"] = json!(8);
        changes.extend([
            json!(null),
            json!({}),
            json!([]),
            json!([good.clone(), good.clone()]),
            json!([good, duplicate_url]),
        ]);
        let mut previous = item("v1.1.0");
        previous["assets"] = json!([asset("v1.1.0", "janus-1.1.0-windows-x86_64-setup.exe", 3)]);
        for assets in changes {
            let mut release = item("v1.2.0");
            release["assets"] = assets;
            let (check, p) = package(
                vec![release, previous.clone()],
                Channel::Stable,
                PackageTarget::WindowsX64,
                PackageForm::Installer,
            );
            assert_eq!(
                check,
                Check::Available {
                    tag: "v1.2.0".into(),
                    url: format!("{TAG_ROOT}v1.2.0")
                }
            );
            assert_eq!(p, None);
        }
    }

    #[test]
    fn package_cannot_cross_channel_version_or_tag() {
        let mut stable = item("v1.1.0");
        stable["assets"] = json!([asset(
            "v1.1.0",
            "janus-1.1.0-windows-x86_64-portable.zip",
            3
        )]);
        let mut nightly = item("v1.2.0-nightly.1");
        nightly["assets"] = json!([asset(
            "v1.2.0-nightly.1",
            "janus-1.2.0-nightly.1-windows-x86_64-portable.zip",
            5
        )]);
        let get = |entries, ch| {
            package(
                entries,
                ch,
                PackageTarget::WindowsX64,
                PackageForm::Portable,
            )
        };
        assert_eq!(
            get(vec![stable.clone(), nightly.clone()], Channel::Stable)
                .1
                .unwrap()
                .name,
            "janus-1.1.0-windows-x86_64-portable.zip"
        );
        assert_eq!(
            get(vec![stable, nightly], Channel::Nightly).1.unwrap().name,
            "janus-1.2.0-nightly.1-windows-x86_64-portable.zip"
        );
        let mut identical = item("v1.2.0");
        identical["assets"] = json!([asset(
            "v1.2.0",
            "janus-1.2.0-windows-x86_64-portable.zip",
            3
        )]);
        assert!(
            get(vec![identical.clone(), identical], Channel::Stable)
                .1
                .is_none()
        );
        let mut wrong = item("V1.2.0");
        wrong["assets"] = json!([asset(
            "V1.2.0",
            "janus-1.2.0-windows-x86_64-portable.zip",
            3
        )]);
        assert!(get(vec![wrong], Channel::Stable).1.is_none());
    }

    #[test]
    #[ignore = "opt-in public GitHub metadata request"]
    fn public_feed() {
        println!("{:?}", check(Channel::Stable).unwrap());
    }
}
