//! Bounded reader used by the desktop's explicitly selected CSV preview.
//! Decoding the CSV and deciding whether to open a dataset are separate steps.

use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

pub const MAX_CSV_PREVIEW_BYTES: usize = 1024 * 1024;
pub const MAX_PLOT_CSV_BYTES: usize = 8 * 1024 * 1024;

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

pub(super) fn open_csv(path: &Path) -> Result<File, String> {
    open_local(path, "csv")
}
pub(super) fn open_local(path: &Path, extension: &str) -> Result<File, String> {
    if !local_absolute_path(path) {
        return Err("Select an absolute local CSV file.".into());
    }
    if path
        .extension()
        .and_then(|x| x.to_str())
        .is_none_or(|x| !x.eq_ignore_ascii_case(extension))
    {
        return Err(format!("Select a file with the .{extension} extension."));
    }
    let resolved =
        fs::canonicalize(path).map_err(|_| "Could not resolve the selected CSV file.")?;
    if !local_absolute_path(&resolved) {
        return Err("CSV reader does not open network shares.".into());
    }
    let info = fs::metadata(&resolved).map_err(|_| "Could not inspect the selected CSV file.")?;
    if !info.is_file() {
        return Err("The selected path is not a regular file.".into());
    }
    let input = File::open(&resolved).map_err(|_| "Could not open the selected CSV file.")?;
    Ok(input)
}

/// Read an explicitly selected, local UTF-8 file up to the preview budget.
///
/// This function blocks: call it on a worker, not the GPUI event thread.
/// A rejected input leaves any currently opened dataset unchanged. Returning a
/// string here does not attest that its contents are valid CSV.
pub fn read_csv_preview(path: &Path) -> Result<String, String> {
    read_bounded_csv(path, MAX_CSV_PREVIEW_BYTES)
}

/// Use the plotting budget only for explicit imports, never for generic previews.
pub fn read_plot_csv(path: &Path) -> Result<String, String> {
    read_bounded_csv(path, MAX_PLOT_CSV_BYTES)
}

fn read_bounded_csv(path: &Path, limit: usize) -> Result<String, String> {
    let too_large = || {
        format!(
            "CSV exceeds the {} MiB preview limit.",
            limit / (1024 * 1024)
        )
    };
    let input = open_csv(path)?;
    let info = input
        .metadata()
        .map_err(|_| "Could not inspect the selected CSV file.")?;
    if info.len() > limit as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    input
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the selected CSV file.")?;
    if bytes.len() > limit {
        return Err(too_large());
    }
    if bytes.starts_with(b"\xef\xbb\xbf") {
        bytes.drain(..3);
    }
    String::from_utf8(bytes).map_err(|_| "CSV preview requires UTF-8.".into())
}

/// Write only an explicit local destination. Do not truncate an existing file,
/// even when a second process wins the race after the save dialog closed.
pub fn write_plot_export(path: &Path, bytes: &[u8], extension: &str) -> Result<(), String> {
    use std::io::Write;
    if !matches!(extension, "csv" | "png") || bytes.is_empty() || bytes.len() > 16 * 1024 * 1024 {
        return Err("导出内容为空、格式错误或超出 16 MiB 上限".into());
    }
    if !local_absolute_path(path)
        || path
            .extension()
            .and_then(|n| n.to_str())
            .is_none_or(|e| !e.eq_ignore_ascii_case(extension))
    {
        return Err(format!("请选择本地 .{extension} 文件"));
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.contains(':'))
        .ok_or("无效文件名")?;
    let folder =
        fs::canonicalize(path.parent().ok_or("目录无效")?).map_err(|_| "无法访问目标目录")?;
    if !local_absolute_path(&folder) {
        return Err("不支持网络路径".into());
    }
    let target = folder.join(name);
    let mut file = File::create_new(target).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            "文件已存在，请另选新名称"
        } else {
            "无法新建文件，检查目录权限"
        }
    })?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "写入未完成，目标文件可能不完整".into())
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
    fn export_round_trip_never_overwrites_existing_data() {
        let path = std::env::temp_dir().join(format!(
            "janus-{}-{}.csv",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        assert!(write_plot_export(&path, b"", "csv").is_err());
        assert!(write_plot_export(&path, b"abc", "png").is_err());
        let raw = "Time,V\n0,1\n";
        write_plot_export(&path, raw.as_bytes(), "csv").unwrap();
        let saved = Fixture(path);
        assert!(write_plot_export(&saved.0, b"changed", "csv").is_err());
        assert_eq!(read_csv_preview(&saved.0).unwrap(), raw);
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
    fn plotting_budget_is_isolated_and_keeps_the_local_utf8_contract() {
        let f = Fixture::write(&vec![b'a'; MAX_PLOT_CSV_BYTES], "csv");
        assert_eq!(read_plot_csv(&f.0).unwrap().len(), MAX_PLOT_CSV_BYTES);
        assert!(read_csv_preview(&f.0).unwrap_err().contains("1 MiB"));
        let f = Fixture::write(&vec![b'a'; MAX_PLOT_CSV_BYTES + 1], "csv");
        assert!(read_plot_csv(&f.0).unwrap_err().contains("8 MiB"));
        assert!(read_plot_csv(Path::new("notes.csv")).is_err());
        assert!(read_plot_csv(&Fixture::write(b"\xff", "csv").0).is_err());
        assert!(read_plot_csv(&Fixture::write(b"1", "txt").0).is_err());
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
