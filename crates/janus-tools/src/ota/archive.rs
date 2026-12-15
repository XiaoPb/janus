use super::{MAX_IMAGE, OtaError, Package, Protocol, build, safe_text};
use OtaError::{Ambiguous, Integrity, InvalidPackage as Invalid, TooLarge};
use std::{
    collections::HashSet,
    io::{Cursor, Read},
};
use zip::ZipArchive;

const MANIFEST: usize = 64 * 1024;
#[derive(serde::Deserialize)]
struct Manifest {
    #[serde(rename = "format-version")]
    format: Option<u32>,
    files: Vec<Entry>,
}
#[derive(serde::Deserialize)]
struct Entry {
    r#type: Option<String>,
    file: String,
    board: Option<String>,
    soc: Option<String>,
    size: Option<usize>,
    sha256: Option<String>,
    #[serde(rename = "version_MCUBOOT")]
    version: Option<String>,
}

// Reject ZIP64, multi-disk, excessive entry counts and duplicate central names
// before allowing zip's name-indexed map to collapse them. No disk extraction.
fn count(bytes: &[u8]) -> Result<usize, OtaError> {
    let pos = bytes.len().checked_sub(22).ok_or(Invalid)?;
    let offset = pos.saturating_sub(65535);
    let end = offset
        + bytes[offset..pos + 4]
            .windows(4)
            .rposition(|w| w == b"PK\x05\x06")
            .ok_or(Invalid)?;
    let half = |i| usize::from(u16::from_le_bytes([bytes[i], bytes[i + 1]]));
    let word =
        |i| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
    let n = half(end + 10);
    if n > 64 {
        return Err(TooLarge);
    }
    if n == 0
        || end + 22 + half(end + 20) != bytes.len()
        || word(end + 4) != 0
        || n != half(end + 8)
    {
        return Err(Invalid);
    }
    let mut at = word(end + 16);
    if at.checked_add(word(end + 12)) != Some(end) {
        return Err(Invalid);
    }
    for _ in 0..n {
        if at + 46 > end || &bytes[at..at + 4] != b"PK\x01\x02" || half(at + 8) & 1 != 0 {
            return Err(Invalid);
        }
        let len = half(at + 28);
        if len > 512 || at + 46 + len > end {
            return Err(Invalid);
        }
        let local = word(at + 42);
        if local >= end
            || local + 30 + len > end
            || &bytes[local..local + 4] != b"PK\x03\x04"
            || half(local + 26) != len
            || bytes[local + 30..local + 30 + len] != bytes[at + 46..at + 46 + len]
        {
            return Err(Invalid);
        }
        at += 46 + len + half(at + 30) + half(at + 32);
    }
    if at != end {
        return Err(Invalid);
    }
    Ok(n)
}

pub(super) fn open(protocol: Protocol, bytes: Vec<u8>) -> Result<Package, OtaError> {
    let n = count(&bytes)?;
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| Invalid)?;
    if zip.len() != n {
        return Err(Ambiguous);
    }
    let mut names = HashSet::new();
    let mut image = None;
    let mut manifest = None;
    let mut total = 0u64;
    for index in 0..n {
        let entry = zip.by_index(index).map_err(|_| Invalid)?;
        let name = entry.name().to_owned();
        let key = name.to_ascii_lowercase();
        if !safe_text(&name)
            || name.contains([':', '\\'])
            || name
                .trim_end_matches('/')
                .split('/')
                .any(|s| matches!(s, "" | "." | ".."))
            || entry.enclosed_name().is_none()
            || entry.is_symlink()
        {
            return Err(Invalid);
        }
        if !names.insert(key.clone()) {
            return Err(Ambiguous);
        }
        total = total.checked_add(entry.size()).ok_or(TooLarge)?;
        if total > 2 * MAX_IMAGE as u64 {
            return Err(TooLarge);
        }
        if entry.is_dir() {
            continue;
        }
        let is_manifest = key == "manifest.json";
        let limit = if is_manifest {
            MANIFEST
        } else if key.ends_with(".bin") {
            MAX_IMAGE
        } else {
            continue;
        };
        if entry.size() > limit as u64 {
            return Err(TooLarge);
        }
        let expected = entry.size() as usize;
        let mut data = Vec::new();
        entry
            .take(limit as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|_| Integrity)?;
        if data.len() > limit {
            return Err(TooLarge);
        }
        if data.len() != expected {
            return Err(Integrity);
        }
        if is_manifest {
            if protocol != Protocol::Smp {
                return Err(Ambiguous);
            }
            manifest = Some(serde_json::from_slice::<Manifest>(&data).map_err(|_| Invalid)?);
        } else if image.replace((name, data)).is_some() {
            return Err(Ambiguous);
        }
    }
    let (name, data) = image.ok_or(Invalid)?;
    let Some(manifest) = manifest else {
        return build(protocol, name, data, None, None);
    };
    if manifest.format.is_some_and(|v| v != 1) {
        return Err(Invalid);
    }
    // Ignore non-image metadata just as the legacy manifest reader did,
    // but never silently discard a second declared image or duplicate role.
    if manifest.files.iter().any(|entry| {
        entry.r#type.as_deref() != Some("application")
            && entry.file.to_ascii_lowercase().ends_with(".bin")
    }) {
        return Err(Ambiguous);
    }
    let mut apps = manifest
        .files
        .into_iter()
        .filter(|item| item.r#type.as_deref() == Some("application"));
    let app = apps.next().ok_or(Invalid)?;
    if apps.next().is_some() {
        return Err(Ambiguous);
    }
    if app.file != name || app.size.is_some_and(|size| size != data.len()) {
        return Err(Integrity);
    }
    let target = app.board.or(app.soc);
    if target.as_deref().is_some_and(|s| !safe_text(s)) {
        return Err(Invalid);
    }
    let package = build(protocol, name, data, target, app.sha256)?;
    if let Some(v) = app.version {
        let actual = package.info().version.as_deref().ok_or(Integrity)?;
        if v != actual && (actual.contains('+') || v != format!("{actual}+0")) {
            return Err(Integrity);
        }
    }
    Ok(package)
}
