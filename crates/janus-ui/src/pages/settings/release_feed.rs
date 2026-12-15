//! Bounded, read-only release discovery. No credentials, redirects or executable downloads.
use http_body_util::{BodyExt, Empty, Limited};
use hyper::{Request, body::Bytes};
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use semver::Version;
use serde::Deserialize;
use std::time::Duration;

const API: &str = "https://api.github.com/repos/XiaoPb/janus/releases?per_page=100";
const TAG_ROOT: &str = "https://github.com/XiaoPb/janus/releases/tag/";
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
    Network,
    Timeout,
    Http(u16),
    Invalid,
    TooLarge,
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for FeedError {}

/// Blocking entry point; call on a background worker, not on the GPUI thread.
pub(crate) fn check(channel: Channel) -> Result<Check, FeedError> {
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
    let https = hyper_rustls::HttpsConnectorBuilder::new()
        .with_native_roots()
        .map_err(|_| FeedError::Network)?
        .https_only()
        .enable_http1()
        .build();
    let client = Client::builder(TokioExecutor::new()).build(https);
    let req = Request::get(API)
        .header("User-Agent", concat!("Janus/", env!("CARGO_PKG_VERSION")))
        .header("Accept", "application/vnd.github+json")
        .body(Empty::<Bytes>::new())
        .map_err(|_| FeedError::Invalid)?;
    let response = client.request(req).await.map_err(|_| FeedError::Network)?;
    validate_status(response.status().as_u16())?;
    let bytes = Limited::new(response.into_body(), MAX_BYTES)
        .collect()
        .await
        .map_err(|e| {
            if e.is::<http_body_util::LengthLimitError>() {
                FeedError::TooLarge
            } else {
                FeedError::Network
            }
        })?
        .to_bytes();
    select(&bytes, channel, env!("CARGO_PKG_VERSION"))
}

fn validate_status(status: u16) -> Result<(), FeedError> {
    if status == 200 {
        Ok(())
    } else {
        Err(FeedError::Http(status))
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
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

fn select(body: &[u8], channel: Channel, installed: &str) -> Result<Check, FeedError> {
    let current = Version::parse(installed).map_err(|_| FeedError::Invalid)?;
    let entries: Vec<Release> = serde_json::from_slice(body).map_err(|_| FeedError::Invalid)?;
    if entries.len() > 100 {
        return Err(FeedError::TooLarge);
    }
    let mut best: Option<(Version, Release)> = None;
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
        if best
            .as_ref()
            .is_none_or(|(old, _)| version.cmp_precedence(old).is_gt())
        {
            best = Some((version, release));
        }
    }
    match best {
        None => Ok(Check::Empty),
        Some((v, r)) if v.cmp_precedence(&current).is_gt() => Ok(Check::Available {
            tag: r.tag_name,
            url: r.html_url,
        }),
        _ => Ok(Check::Current),
    }
}

#[cfg(test)]
mod tests {
    use super::{Channel, Check, FeedError, TAG_ROOT, check, select, validate_status};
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

    #[test]
    #[ignore = "opt-in public GitHub metadata request"]
    fn public_feed() {
        println!("{:?}", check(Channel::Stable).unwrap());
    }
}
