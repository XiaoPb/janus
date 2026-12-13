//! Bounded reader used by the desktop's explicitly selected CSV preview.
//! Decoding the CSV and deciding whether to open a dataset are separate steps.

use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

pub const MAX_CSV_PREVIEW_BYTES: usize = 1024 * 1024;

fn local_absolute_path(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        )
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Read an explicitly selected, local UTF-8 file up to the preview budget.
///
/// This function blocks: call it on a worker, not the GPUI event thread.
/// A rejected input leaves any currently opened dataset unchanged. Returning a
/// string here does not attest that its contents are valid CSV.
pub fn read_csv_preview(path: &Path) -> Result<String, String> {
    if !local_absolute_path(path) {
        return Err("Select an absolute local CSV file.".into());
    }
    if path
        .extension()
        .and_then(|x| x.to_str())
        .is_none_or(|x| !x.eq_ignore_ascii_case("csv"))
    {
        return Err("Select a file with the .csv extension.".into());
    }
    let resolved =
        fs::canonicalize(path).map_err(|_| "Could not resolve the selected CSV file.")?;
    if !local_absolute_path(&resolved) {
        return Err("CSV preview does not open network shares.".into());
    }
    let info = fs::metadata(&resolved).map_err(|_| "Could not inspect the selected CSV file.")?;
    if !info.is_file() {
        return Err("The selected path is not a regular file.".into());
    }
    if info.len() > MAX_CSV_PREVIEW_BYTES as u64 {
        return Err("CSV exceeds the 1 MiB preview limit.".into());
    }
    let input = File::open(&resolved).map_err(|_| "Could not open the selected CSV file.")?;
    let mut bytes = Vec::with_capacity(info.len() as usize);
    input
        .take(MAX_CSV_PREVIEW_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the selected CSV file.")?;
    if bytes.len() > MAX_CSV_PREVIEW_BYTES {
        return Err("CSV exceeds the 1 MiB preview limit.".into());
    }
    if bytes.starts_with(b"\xef\xbb\xbf") {
        bytes.drain(..3);
    }
    String::from_utf8(bytes).map_err(|_| "CSV preview requires UTF-8.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static ID: AtomicU64 = AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn write(bytes: &[u8], suffix: &str) -> Self {
            let id = ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "janus-csv-preview-{}-{id}.{suffix}",
                std::process::id()
            ));
            let mut f = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
                .unwrap();
            std::io::Write::write_all(&mut f, bytes).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    #[test]
    fn strips_only_the_utf8_bom() {
        let f = Fixture::write(b"\xef\xbb\xbftime,value\r\n1,2\r\n", "CSV");
        assert_eq!(read_csv_preview(&f.0).unwrap(), "time,value\r\n1,2\r\n");
    }
    #[test]
    fn rejects_non_utf8_and_other_extensions() {
        let f = Fixture::write(b"\xff", "csv");
        assert_eq!(
            read_csv_preview(&f.0).unwrap_err(),
            "CSV preview requires UTF-8."
        );
        let f = Fixture::write(b"a,b\n", "txt");
        assert!(read_csv_preview(&f.0).unwrap_err().contains(".csv"));
    }
    #[test]
    fn bounds_reads_without_truncating_or_accepting_relative_paths() {
        let f = Fixture::write(&vec![b'a'; MAX_CSV_PREVIEW_BYTES + 1], "csv");
        assert!(read_csv_preview(&f.0).unwrap_err().contains("1 MiB"));
        assert!(
            read_csv_preview(Path::new("notes.csv"))
                .unwrap_err()
                .contains("absolute")
        );
    }
}
