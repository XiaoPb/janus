//! Explicit engineering archives for finished jobs.
use super::*;
use crate::factory::archive::{ArchiveError, ArchiveInstance, ArchivedReport, Provenance};

impl AppService {
    /// Freeze the exact selected terminal snapshot before opening a native picker.
    pub fn factory_archive_snapshot(
        &mut self,
        run_id: u64,
        provenance: Provenance,
    ) -> Result<ArchivedReport, ArchiveError> {
        let report = self.factory_history_report(run_id).ok_or(ArchiveError::InvalidReport)?;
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
