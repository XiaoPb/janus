//! Explicit engineering archives for finished jobs.
use super::engineering_csv::DailyCsv;
use super::*;
use crate::factory::archive::{
    Archive, ArchiveError, ArchiveInstance, ArchiveSummary, ArchivedReport, Provenance, SaveOutcome,
};
use std::path::Path;

fn validate(record: &ArchivedReport) -> Result<(), ArchiveError> {
    FactoryTask::engineering_csv(record.report())
        .map(|_| ())
        .ok_or(ArchiveError::InvalidReport)
}

fn read(archive: &Archive, summary: &ArchiveSummary) -> Result<ArchivedReport, ArchiveError> {
    let record = archive.get(summary.key)?;
    if record.summary() != summary {
        return Err(ArchiveError::Conflict);
    }
    Ok(record)
}

fn daily(archive: &Archive, selected: &ArchiveSummary) -> Result<(String, Vec<u8>), ArchiveError> {
    let mut daily = DailyCsv::new(&read(archive, selected)?)?;
    let history = archive.history()?;
    if !history.contains(selected) {
        return Err(ArchiveError::Conflict);
    }
    for summary in history.iter().rev() {
        daily.push(&read(archive, summary)?)?;
    }
    Ok(daily.finish())
}

impl FactoryTask {
    pub fn archive_save(
        directory: &Path,
        record: &ArchivedReport,
    ) -> Result<SaveOutcome, ArchiveError> {
        validate(record)?;
        let _directories = crate::protocol_csv::naming::checked_directory(directory)?;
        let archive = Archive::open(directory)?;
        for summary in archive.history()? {
            validate(&read(&archive, &summary)?)?;
        }
        archive.save(record)
    }

    pub fn archive_history(directory: &Path) -> Result<Vec<ArchiveSummary>, ArchiveError> {
        let _directories = crate::protocol_csv::naming::checked_directory(directory)?;
        let archive = Archive::open(directory)?;
        let history = archive.history()?;
        for summary in &history {
            validate(&read(&archive, summary)?)?;
        }
        Ok(history)
    }

    pub fn archive_read(
        directory: &Path,
        selected: &ArchiveSummary,
    ) -> Result<Vec<u8>, ArchiveError> {
        let _directories = crate::protocol_csv::naming::checked_directory(directory)?;
        let archive = Archive::open(directory)?;
        let record = read(&archive, selected)?;
        validate(&record)?;
        Ok(record.report().to_vec())
    }

    /// Rebuild the selected day from verified immutable snapshots, oldest first.
    pub fn archive_daily_csv(
        directory: &Path,
        selected: &ArchiveSummary,
    ) -> Result<(String, Vec<u8>), ArchiveError> {
        let _directories = crate::protocol_csv::naming::checked_directory(directory)?;
        daily(&Archive::open(directory)?, selected)
    }

    /// Only append a complete suffix in the selected archive, never overwrite.
    pub fn archive_sync_daily(
        directory: &Path,
        selected: &ArchiveSummary,
    ) -> Result<(), ArchiveError> {
        let _directories = crate::protocol_csv::naming::checked_directory(directory)?;
        let archive = Archive::open(directory)?;
        let (name, bytes) = daily(&archive, selected)?;
        archive.append_daily(&name, &bytes)
    }
}

impl AppService {
    /// Freeze the exact selected terminal snapshot before opening a native picker.
    pub fn factory_archive_snapshot(
        &mut self,
        run_id: u64,
        provenance: Provenance,
    ) -> Result<ArchivedReport, ArchiveError> {
        let report = self
            .factory_history_report(run_id)
            .ok_or(ArchiveError::InvalidReport)?;
        let instance = match self.factory_jobs.archive_instance {
            Some(instance) => instance,
            None => {
                let instance = ArchiveInstance::new()?;
                self.factory_jobs.archive_instance = Some(instance);
                instance
            }
        };
        ArchivedReport::new(instance, provenance, &report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn snapshot(app: &mut AppService) -> ArchivedReport {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        let binding = app
            .bind_protocol(app.stream_binding(id).unwrap(), "gh-uprotocol", 1, None)
            .unwrap();
        let yaml = br#"
project: bench
version: '1'
chip: gh3220
compute_mode: mcu
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
"#;
        let first = app.start_factory_mcu(binding, yaml).unwrap();
        let freeze = |app: &mut AppService, owner: &Owner| {
            app.factory_archive_snapshot(owner.run_id, Provenance::Simulator)
        };
        assert!(freeze(app, &first).is_err());
        assert!(app.cancel_factory(&first));
        app.pump();
        let snapshot = freeze(app, &first).unwrap();
        assert_eq!(freeze(app, &first).unwrap(), snapshot);
        let second = app.start_factory_mcu(binding, yaml).unwrap();
        assert_ne!(first.run_id, second.run_id);
        assert!(!app.cancel_factory(&first));
        assert!(!app.confirm_factory_environment(&first));
        assert!(app.cancel_factory(&second));
        app.pump();
        assert_eq!(freeze(app, &first).unwrap(), snapshot);
        assert_ne!(
            freeze(app, &second).unwrap().summary().key,
            snapshot.summary().key
        );
        app.disconnect(id).unwrap();
        drop(peer);
        snapshot
    }

    #[test]
    fn archive_restart_isolates_runs_and_rejects_incompatible_reports() {
        let fixed = |snapshot: ArchivedReport, time: u64| {
            let mut report: serde_json::Value = serde_json::from_slice(snapshot.report()).unwrap();
            report["started_unix_ms"] = time.into();
            ArchivedReport::new(
                snapshot.summary().key.instance,
                Provenance::Simulator,
                &serde_json::to_vec(&report).unwrap(),
            )
            .unwrap()
        };
        let first = fixed(snapshot(&mut AppService::new()), 1_767_225_600_000);
        let other = fixed(snapshot(&mut AppService::new()), 1_767_225_600_001);
        assert_eq!(first.summary().key.run_id, other.summary().key.run_id);
        assert_ne!(first.summary().key, other.summary().key);
        let dir = std::env::temp_dir().join(first.summary().key.id());
        fs::create_dir(&dir).unwrap();
        assert_eq!(
            FactoryTask::archive_save(&dir, &first).unwrap(),
            SaveOutcome::Created
        );
        assert_eq!(
            FactoryTask::archive_save(&dir, &first).unwrap(),
            SaveOutcome::AlreadyPresent
        );
        FactoryTask::archive_sync_daily(&dir, first.summary()).unwrap();
        let (name, csv) = FactoryTask::archive_daily_csv(&dir, first.summary()).unwrap();
        assert_eq!(fs::read(dir.join(&name)).unwrap(), csv);
        FactoryTask::archive_save(&dir, &other).unwrap();
        let path = dir.join(&name);
        #[cfg(windows)]
        {
            let original = fs::metadata(&path).unwrap().permissions();
            let mut readonly = original.clone();
            readonly.set_readonly(true);
            fs::set_permissions(&path, readonly).unwrap();
            let result = FactoryTask::archive_sync_daily(&dir, other.summary());
            fs::set_permissions(&path, original).unwrap();
            assert!(matches!(result, Err(ArchiveError::Io(error))
                if error.kind() == std::io::ErrorKind::PermissionDenied));
            assert_eq!(fs::read(&path).unwrap(), csv);
        }
        let locked = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        locked.try_lock().unwrap();
        assert!(FactoryTask::archive_sync_daily(&dir, other.summary()).is_err());
        drop(locked);
        assert_eq!(fs::read(&path).unwrap(), csv);
        for record in [&first, &other] {
            assert_eq!(
                FactoryTask::archive_read(&dir, record.summary()).unwrap(),
                record.report()
            );
        }
        FactoryTask::archive_sync_daily(&dir, other.summary()).unwrap();
        let (other_name, expected) = FactoryTask::archive_daily_csv(&dir, other.summary()).unwrap();
        assert_eq!(name, other_name);
        assert!(expected.starts_with(&csv));
        assert!(expected.len() > csv.len());
        assert_eq!(fs::read(dir.join(other_name)).unwrap(), expected);
        FactoryTask::archive_sync_daily(&dir, other.summary()).unwrap();
        let history = FactoryTask::archive_history(&dir).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(
            FactoryTask::archive_read(&dir, first.summary()).unwrap(),
            first.report()
        );
        let mut stale = first.summary().clone();
        stale.report_sha256.clear();
        assert!(FactoryTask::archive_read(&dir, &stale).is_err());
        let mut altered: serde_json::Value = serde_json::from_slice(first.report()).unwrap();
        altered["profile"]["steps"][0]["mode"] = 32.into();
        altered["run_id"] = 7.into();
        let invalid = ArchivedReport::new(
            ArchiveInstance::new().unwrap(),
            Provenance::Simulator,
            &serde_json::to_vec(&altered).unwrap(),
        )
        .unwrap();
        assert!(FactoryTask::archive_save(&dir, &invalid).is_err());
        Archive::open(&dir).unwrap().save(&invalid).unwrap();
        assert!(FactoryTask::archive_save(&dir, &first).is_err());
        assert!(FactoryTask::archive_sync_daily(&dir, first.summary()).is_err());
        assert!(FactoryTask::archive_history(&dir).is_err());
        assert!(FactoryTask::archive_read(&dir, invalid.summary()).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
