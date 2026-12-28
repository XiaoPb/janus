//! Explicit local archive for terminal engineering reports. This is not a
//! production release ledger: every record is engineering/simulation evidence,
//! even when all thresholds and cleanup were satisfied. No device or user
//! settings are accessed. Callers must use a private, caller-selected directory
//! and validate the report with the service's engineering CSV validator first.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const SCHEMA: u8 = 1;
/// Bound input and read amplification; current reports are much smaller.
/// Oversize evidence is rejected, never truncated.
pub const MAX_REPORT_BYTES: usize = 256 * 1024;
const MAX_RECORD_BYTES: usize = 2 * 1024 * 1024;
/// Explicitly bound one history enumeration. Larger directories fail loudly;
/// callers may organize immutable archives in separate directories.
pub const MAX_HISTORY_ENTRIES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// A software peer or other synthetic fixture. Never hardware evidence.
    Simulator,
    /// Engineering session; this does not assert actual hardware provenance.
    EngineeringUnverified,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recovery {
    Confirmed,
    Unknown,
    NotEntered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReportSource {
    #[serde(rename = "engineering_mpt")]
    Mpt,
    #[serde(rename = "engineering_rpc_mcu")]
    RpcMcu,
    #[serde(rename = "engineering_rpc_app")]
    RpcApp,
}

/// A separately allocated instance identifier prevents process-local run IDs
/// from colliding across restarts. Keep the same value for retries of one run.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArchiveInstance([u8; 16]);

impl ArchiveInstance {
    pub fn new() -> Result<Self, ArchiveError> {
        let mut value = [0; 16];
        getrandom::fill(&mut value).map_err(|_| ArchiveError::Entropy)?;
        Ok(Self(value))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveKey {
    pub instance: ArchiveInstance,
    pub run_id: u64,
}

impl ArchiveKey {
    pub fn id(self) -> String {
        format!("{}-{:016x}", hex(&self.instance.0), self.run_id)
    }

    fn filename(self) -> String {
        format!("run-{}.json", self.id())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveSummary {
    pub key: ArchiveKey,
    pub source: ReportSource,
    pub provenance: Provenance,
    pub started_unix_ms: u64,
    pub elapsed_ms: u64,
    pub recovery: Recovery,
    pub fault: Option<String>,
    pub cleanup_error: Option<String>,
    pub report_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivedReport {
    schema: u8,
    summary: ArchiveSummary,
    record_sha256: String,
    /// Keep original UTF-8 JSON bytes, including whitespace, exactly.
    report: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveOutcome {
    Created,
    AlreadyPresent,
}

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("archive identifier entropy unavailable")]
    Entropy,
    #[error("archive snapshot is incompatible or invalid")]
    InvalidReport,
    #[error("archive snapshot exceeds the size limit")]
    TooLarge,
    #[error("archive contains invalid or corrupted evidence")]
    Corrupt,
    #[error("an immutable archive entry already has different evidence")]
    Conflict,
    #[error("archive history exceeds the bounded enumeration limit")]
    HistoryLimit,
    #[error("archive location is not a regular local directory or file")]
    UnsafePath,
    #[error("archive I/O failed: {0}")]
    Io(#[from] io::Error),
}

#[derive(Deserialize)]
struct ReportMeta {
    schema: u8,
    source: ReportSource,
    run_id: u64,
    started_unix_ms: u64,
    elapsed_ms: u64,
    profile: ProfileMeta,
    rows: Vec<serde_json::Value>,
    recovery: Recovery,
    // Required keys, even when the serialized values are null.
    fault: serde_json::Value,
    cleanup_error: serde_json::Value,
}

#[derive(Deserialize)]
struct ProfileMeta {
    chip: super::profile::Chip,
    pathway: super::profile::Pathway,
    sha256: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Protect accidental changes to provenance and session identity as well as
/// the original report. This unkeyed checksum is not authentication.
fn record_digest(summary: &ArchiveSummary, report: &[u8]) -> Result<String, ArchiveError> {
    let encoded = serde_json::to_vec(summary).map_err(|_| ArchiveError::Corrupt)?;
    let mut hash = Sha256::new();
    hash.update(b"janus-factory-archive-v1\0");
    hash.update((encoded.len() as u64).to_be_bytes());
    hash.update(encoded);
    hash.update(report);
    Ok(hex(&hash.finalize()))
}

fn marker(value: serde_json::Value) -> Result<Option<String>, ArchiveError> {
    match value {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(s)
            if !s.is_empty()
                && s.len() <= 64
                && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') =>
        {
            Ok(Some(s))
        }
        _ => Err(ArchiveError::InvalidReport),
    }
}

fn summarize(
    instance: ArchiveInstance,
    provenance: Provenance,
    report: &[u8],
) -> Result<ArchiveSummary, ArchiveError> {
    if report.len() > MAX_REPORT_BYTES {
        return Err(ArchiveError::TooLarge);
    }
    let m: ReportMeta = serde_json::from_slice(report).map_err(|_| ArchiveError::InvalidReport)?;
    use super::profile::{Chip, Pathway};
    if m.schema != 1
        || m.run_id == 0
        || !matches!(
            (m.source, m.profile.chip, m.profile.pathway),
            (ReportSource::Mpt, Chip::Gh3220, Pathway::Mcu)
                | (ReportSource::RpcMcu, Chip::Gh3036, Pathway::Probe)
                | (ReportSource::RpcApp, Chip::Gh3036, Pathway::Probe)
        )
        || m.profile.sha256.len() != 64
        || !m.profile.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        || m.rows.len() > 6
    {
        return Err(ArchiveError::InvalidReport);
    }
    Ok(ArchiveSummary {
        key: ArchiveKey {
            instance,
            run_id: m.run_id,
        },
        source: m.source,
        provenance,
        started_unix_ms: m.started_unix_ms,
        elapsed_ms: m.elapsed_ms,
        recovery: m.recovery,
        fault: marker(m.fault)?,
        cleanup_error: marker(m.cleanup_error)?,
        report_sha256: hex(&Sha256::digest(report)),
    })
}

impl ArchivedReport {
    /// Does not authenticate a report or decide that it passed; all records,
    /// including those with confirmed cleanup, are non-production evidence.
    pub fn new(
        instance: ArchiveInstance,
        provenance: Provenance,
        report: &[u8],
    ) -> Result<Self, ArchiveError> {
        let summary = summarize(instance, provenance, report)?;
        let report = std::str::from_utf8(report)
            .map_err(|_| ArchiveError::InvalidReport)?
            .to_owned();
        let record_sha256 = record_digest(&summary, report.as_bytes())?;
        Ok(Self {
            schema: SCHEMA,
            summary,
            record_sha256,
            report,
        })
    }

    pub fn summary(&self) -> &ArchiveSummary {
        &self.summary
    }

    pub fn report(&self) -> &[u8] {
        self.report.as_bytes()
    }

    fn verify(&self) -> Result<(), ArchiveError> {
        if self.schema != SCHEMA
            || self.record_sha256 != record_digest(&self.summary, self.report())?
            || summarize(
                self.summary.key.instance,
                self.summary.provenance,
                self.report(),
            )
            .map_err(|_| ArchiveError::Corrupt)?
                != self.summary
        {
            return Err(ArchiveError::Corrupt);
        }
        Ok(())
    }
}

pub struct Archive {
    directory: PathBuf,
}

// Existing user-owned private directory is an explicit prerequisite. Do not
// follow a linked/reparse directory or entry; this is not a sandbox for
// hostile concurrent directory modifications.
fn reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0 || meta.file_type().is_symlink()
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

impl Archive {
    pub fn open(directory: &Path) -> Result<Self, ArchiveError> {
        if !directory.is_absolute() {
            return Err(ArchiveError::UnsafePath);
        }
        #[cfg(windows)]
        if !matches!(
            directory.components().next(),
            Some(std::path::Component::Prefix(prefix))
                if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))
        ) {
            return Err(ArchiveError::UnsafePath);
        }
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || reparse(&metadata) {
            return Err(ArchiveError::UnsafePath);
        }
        Ok(Self {
            directory: directory.canonicalize()?,
        })
    }

    fn check_directory(&self) -> Result<(), ArchiveError> {
        let meta = fs::symlink_metadata(&self.directory)?;
        if !meta.is_dir() || reparse(&meta) {
            return Err(ArchiveError::UnsafePath);
        }
        Ok(())
    }

    fn read_path(&self, path: &Path) -> Result<ArchivedReport, ArchiveError> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() || reparse(&meta) {
            return Err(ArchiveError::UnsafePath);
        }
        if meta.len() > MAX_RECORD_BYTES as u64 {
            return Err(ArchiveError::TooLarge);
        }
        let f = File::open(path)?;
        let mut bytes = Vec::new();
        f.take(MAX_RECORD_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(ArchiveError::TooLarge);
        }
        let record: ArchivedReport =
            serde_json::from_slice(&bytes).map_err(|_| ArchiveError::Corrupt)?;
        record.verify()?;
        if path.file_name().and_then(|v| v.to_str()) != Some(&record.summary.key.filename()) {
            return Err(ArchiveError::Corrupt);
        }
        Ok(record)
    }

    pub fn get(&self, key: ArchiveKey) -> Result<ArchivedReport, ArchiveError> {
        self.check_directory()?;
        self.read_path(&self.directory.join(key.filename()))
    }

    /// Commit one immutable snapshot, never append into an existing record.
    /// Atomic no-clobber publication, sync payload prior to publication.
    /// A same-run retry is idempotent; differing evidence fails closed.
    /// On Unix sync the directory after publication as well. Power-loss
    /// durability of directory changes on other systems is filesystem-specific.
    pub fn save(&self, record: &ArchivedReport) -> Result<SaveOutcome, ArchiveError> {
        record.verify()?;
        self.check_directory()?;
        let key = record.summary.key;
        match self.get(key) {
            Ok(existing) => {
                if existing != *record {
                    return Err(ArchiveError::Conflict);
                }
                #[cfg(unix)]
                File::open(&self.directory)?.sync_all()?;
                return Ok(SaveOutcome::AlreadyPresent);
            }
            Err(ArchiveError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let bytes = serde_json::to_vec(record).map_err(|_| ArchiveError::Corrupt)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(ArchiveError::TooLarge);
        }
        let mut draft = tempfile::NamedTempFile::new_in(&self.directory)?;
        draft.write_all(&bytes)?;
        draft.as_file().sync_all()?;
        let outcome = match draft.persist_noclobber(self.directory.join(key.filename())) {
            Ok(_) => SaveOutcome::Created,
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                if self.get(key)? != *record {
                    return Err(ArchiveError::Conflict);
                }
                SaveOutcome::AlreadyPresent
            }
            Err(e) => return Err(ArchiveError::Io(e.error)),
        };
        #[cfg(unix)]
        File::open(&self.directory)?.sync_all()?;
        Ok(outcome)
    }

    /// Synchronize a complete, regenerated daily projection in the selected
    /// private directory. Never change an existing header or row. A crashed
    /// partial write fails closed and can be exported to a different file.
    pub fn append_daily(&self, name: &str, csv: &[u8]) -> Result<(), ArchiveError> {
        self.check_directory()?;
        if !name.starts_with("factory_")
            || !name.ends_with(".csv")
            || name
                .chars()
                .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
        {
            return Err(ArchiveError::UnsafePath);
        }
        if !csv.ends_with(b"\r\n") || csv.len() > 8 * 1024 * 1024 {
            return Err(ArchiveError::InvalidReport);
        }
        let path = self.directory.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && !reparse(&meta) => {}
            Ok(_) => return Err(ArchiveError::UnsafePath),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut temp = tempfile::NamedTempFile::new_in(&self.directory)?;
                temp.write_all(csv)?;
                temp.as_file().sync_all()?;
                match temp.persist_noclobber(&path) {
                    Ok(_) => {
                        #[cfg(unix)]
                        File::open(&self.directory)?.sync_all()?;
                        return Ok(());
                    }
                    Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                        let meta = fs::symlink_metadata(&path)?;
                        if !meta.is_file() || reparse(&meta) {
                            return Err(ArchiveError::UnsafePath);
                        }
                    }
                    Err(e) => return Err(e.error.into()),
                }
            }
            Err(e) => return Err(e.into()),
        }
        let mut file = fs::OpenOptions::new().read(true).write(true).open(&path)?;
        file.try_lock().map_err(io::Error::from)?;
        let mut existing = Vec::new();
        (&mut file)
            .take(csv.len() as u64 + 1)
            .read_to_end(&mut existing)?;
        if !existing.ends_with(b"\r\n") || !csv.starts_with(&existing) {
            return Err(ArchiveError::Conflict);
        }
        if let Err(error) = file
            .write_all(&csv[existing.len()..])
            .and_then(|_| file.sync_all())
        {
            file.set_len(existing.len() as u64)?;
            file.sync_all()?;
            return Err(error.into());
        }
        Ok(())
    }

    /// Explicit bounded scan; validates each managed record before returning
    /// summary metadata. Temporary files and unrelated files are never read.
    /// Malformed managed entries are reported, not silently hidden.
    pub fn history(&self) -> Result<Vec<ArchiveSummary>, ArchiveError> {
        self.check_directory()?;
        let mut summaries = Vec::new();
        for (index, entry) in fs::read_dir(&self.directory)?.enumerate() {
            if index >= MAX_HISTORY_ENTRIES {
                return Err(ArchiveError::HistoryLimit);
            }
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with("run-") && name.ends_with(".json") {
                summaries.push(self.read_path(&entry.path())?.summary);
            }
        }
        summaries.sort_by_key(|r| (std::cmp::Reverse(r.started_unix_ms), r.key.filename()));
        Ok(summaries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn concurrent_daily_sync_never_duplicates_or_reorders_rows() {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open(dir.path()).unwrap();
        let name = "factory_gh3036_lab_2026-12-28_app.csv";
        let first = b"header\r\nfirst\r\n";
        let full = b"header\r\nfirst\r\nsecond\r\n";
        archive.append_daily(name, first).unwrap();
        std::thread::scope(|scope| {
            let writes = (0..4)
                .map(|_| scope.spawn(|| archive.append_daily(name, full)))
                .collect::<Vec<_>>();
            assert!(
                writes
                    .into_iter()
                    .map(|w| w.join().unwrap())
                    .any(|w| w.is_ok())
            );
        });
        assert_eq!(fs::read(dir.path().join(name)).unwrap(), full);
        assert!(archive.append_daily(name, first).is_err());
        assert!(
            archive
                .append_daily(name, b"header\r\nsecond\r\nfirst\r\n")
                .is_err()
        );
        assert_eq!(fs::read(dir.path().join(name)).unwrap(), full);
    }

    #[test]
    fn daily_publication_checks_prefix_lock_and_partial_rows() {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open(dir.path()).unwrap();
        let name = "factory_gh3220_bench_2026-12-28.csv";
        let path = dir.path().join(name);
        let first = b"header\r\nfirst\r\n";
        let second = b"header\r\nfirst\r\nsecond\r\n";
        assert!(archive.append_daily("../outside.csv", first).is_err());
        archive.append_daily(name, first).unwrap();
        let locked = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        locked.try_lock().unwrap();
        assert!(archive.append_daily(name, second).is_err());
        drop(locked);
        archive.append_daily(name, second).unwrap();
        archive.append_daily(name, second).unwrap();
        assert_eq!(fs::read(&path).unwrap(), second);
        for bad in [
            b"header\r\nfirst\r\nsec".as_slice(),
            b"header\r\nwrong\r\n",
            b"other\r\n",
        ] {
            fs::write(&path, bad).unwrap();
            assert!(archive.append_daily(name, second).is_err());
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
    }

    fn instance(n: u8) -> ArchiveInstance {
        ArchiveInstance([n; 16])
    }
    fn report(run: u64, timestamp: u64, recovery: &str) -> Vec<u8> {
        serde_json::to_vec_pretty(&json!({
            "schema": 1,
            "source": "engineering_mpt",
            "run_id": run,
            "started_unix_ms": timestamp,
            "elapsed_ms": 20,
            "profile": {
                "chip": "gh3220", "pathway": "mcu", "sha256": "a".repeat(64)
            },
            "rows": [],
            "fault": "cancelled",
            "cleanup_error": "disconnected",
            "recovery": recovery,
            "last_rejection": null
        }))
        .unwrap()
    }

    fn record(i: u8, run: u64, timestamp: u64, recovery: &str) -> ArchivedReport {
        ArchivedReport::new(
            instance(i),
            Provenance::Simulator,
            &report(run, timestamp, recovery),
        )
        .unwrap()
    }

    #[test]
    fn restart_preserves_exact_bytes_provenance_and_unconfirmed_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let snapshot = record(1, 1, 10, "unknown");
        let first = Archive::open(dir.path()).unwrap();
        assert_eq!(first.save(&snapshot).unwrap(), SaveOutcome::Created);
        // Simulated interrupted writer leaves an unpublished temporary file.
        fs::write(dir.path().join(".tmp-incomplete"), b"partial").unwrap();
        drop(first);
        let reopened = Archive::open(dir.path()).unwrap();
        let key = snapshot.summary().key;
        let stored = reopened.get(key).unwrap();
        assert_eq!(stored.report(), report(1, 10, "unknown"));
        assert_eq!(stored.summary().provenance, Provenance::Simulator);
        assert_eq!(stored.summary().recovery, Recovery::Unknown);
        assert_eq!(stored.summary().fault.as_deref(), Some("cancelled"));
        assert_eq!(
            stored.summary().cleanup_error.as_deref(),
            Some("disconnected")
        );
        assert_eq!(
            reopened.save(&snapshot).unwrap(),
            SaveOutcome::AlreadyPresent
        );
        assert_eq!(reopened.history().unwrap(), [snapshot.summary().clone()]);
        assert!(matches!(
            reopened.save(&record(1, 1, 10, "confirmed")),
            Err(ArchiveError::Conflict)
        ));
        // A different process/run namespace legitimately reuses the numeric ID.
        let later = record(2, 1, 15, "not_entered");
        assert_eq!(reopened.save(&later).unwrap(), SaveOutcome::Created);
        assert_eq!(
            reopened.history().unwrap(),
            [later.summary().clone(), snapshot.summary().clone()]
        );
    }

    #[test]
    fn concurrent_identical_or_conflicting_retries_have_one_winner() {
        use std::sync::{Arc, Barrier};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let a = record(1, 1, 1, "unknown");
        let b = record(1, 1, 1, "confirmed");
        let gate = Arc::new(Barrier::new(3));
        let results = std::thread::scope(|scope| {
            let workers = [&a, &a, &b].map(|snapshot| {
                let gate = gate.clone();
                scope.spawn(move || {
                    let archive = Archive::open(path).unwrap();
                    gate.wait();
                    archive.save(snapshot)
                })
            });
            workers.map(|worker| worker.join().unwrap())
        });
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Ok(SaveOutcome::Created)))
                .count(),
            1
        );
        let archive = Archive::open(path).unwrap();
        let actual = archive.get(a.summary().key).unwrap();
        assert_eq!(archive.history().unwrap().len(), 1);
        if actual == a {
            assert_eq!(
                results
                    .iter()
                    .filter(|r| matches!(r, Ok(SaveOutcome::AlreadyPresent)))
                    .count(),
                1
            );
            assert!(matches!(results[2], Err(ArchiveError::Conflict)));
        } else {
            assert_eq!(actual, b);
            assert!(matches!(results[0], Err(ArchiveError::Conflict)));
            assert!(matches!(results[1], Err(ArchiveError::Conflict)));
        }
    }

    #[test]
    fn changed_payload_or_provenance_is_not_accepted_as_history() {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open(dir.path()).unwrap();
        let snapshot = record(1, 1, 1, "unknown");
        archive.save(&snapshot).unwrap();
        let dest = dir.path().join(snapshot.summary().key.filename());
        let mut tampered = snapshot.clone();
        tampered.summary.provenance = Provenance::EngineeringUnverified;
        fs::write(&dest, serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert!(matches!(archive.history(), Err(ArchiveError::Corrupt)));
        assert!(matches!(
            archive.save(&snapshot),
            Err(ArchiveError::Corrupt)
        ));
        tampered = snapshot.clone();
        tampered.report = tampered.report.replace("cancelled", "threshold");
        fs::write(&dest, serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert!(matches!(
            archive.get(snapshot.summary().key),
            Err(ArchiveError::Corrupt)
        ));
    }

    #[test]
    fn rpc_record_retains_its_own_source_and_managed_filename_is_verified() {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open(dir.path()).unwrap();
        let mut json: serde_json::Value =
            serde_json::from_slice(&report(1, 1, "confirmed")).unwrap();
        json["source"] = "engineering_rpc_mcu".into();
        json["profile"]["chip"] = "gh3036".into();
        json["profile"]["pathway"] = "probe".into();
        let bytes = serde_json::to_vec(&json).unwrap();
        let snapshot =
            ArchivedReport::new(instance(9), Provenance::EngineeringUnverified, &bytes).unwrap();
        archive.save(&snapshot).unwrap();
        assert_eq!(archive.get(snapshot.summary().key).unwrap().report(), bytes);
        assert_eq!(archive.history().unwrap()[0].source, ReportSource::RpcMcu);
        let path = dir.path().join(snapshot.summary().key.filename());
        let renamed = dir
            .path()
            .join(record(9, 2, 2, "confirmed").summary().key.filename());
        fs::rename(path, &renamed).unwrap();
        assert!(matches!(archive.history(), Err(ArchiveError::Corrupt)));
        File::create(renamed)
            .unwrap()
            .set_len(MAX_RECORD_BYTES as u64 + 1)
            .unwrap();
        assert!(matches!(archive.history(), Err(ArchiveError::TooLarge)));
    }
    #[test]
    fn malformed_foreign_or_oversized_reports_fail_closed() {
        let valid: serde_json::Value = serde_json::from_slice(&report(1, 1, "unknown")).unwrap();
        for (field, value) in [
            ("schema", 2.into()),
            ("source", "production".into()),
            ("run_id", 0.into()),
            ("recovery", "other".into()),
            ("cleanup_error", "=formula".into()),
        ] {
            let mut altered = valid.clone();
            altered[field] = value;
            assert!(matches!(
                ArchivedReport::new(
                    instance(1),
                    Provenance::Simulator,
                    &serde_json::to_vec(&altered).unwrap()
                ),
                Err(ArchiveError::InvalidReport)
            ));
        }
        assert!(matches!(
            ArchivedReport::new(
                instance(1),
                Provenance::Simulator,
                &vec![b' '; MAX_REPORT_BYTES + 1]
            ),
            Err(ArchiveError::TooLarge)
        ));
    }
}
