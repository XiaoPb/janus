//! Opt-in salvage only. Never open a live capture for append or replace a file.
use super::*;
use janus_protocols::csv_projection::ColumnPlan;
use std::{
    fs,
    io::{BufRead, BufReader, Read},
};

/// Copy only validated complete CRLF rows into a new sibling CSV. The original
/// partial is retained even on success. A partial header or malformed complete
/// row aborts recovery; this does not claim to detect valid-looking corruption.
pub fn recover_complete_rows(
    source: &Path,
    destination: &Path,
    plan: &ColumnPlan,
) -> io::Result<u64> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let _handles = naming::checked_directory(source.parent().ok_or_else(invalid)?)?;
    if !source.is_absolute()
        || source.parent() != destination.parent()
        || !source
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.ends_with(".csv.partial"))
        || destination.extension().is_none_or(|s| s != "csv")
        || !fs::symlink_metadata(source)?.is_file()
        || destination.try_exists()?
    {
        return Err(invalid());
    }
    let header = header_for(plan)?;
    let file = File::open(source)?;
    let size = file.metadata()?.len();
    if size > ROTATE + header.len() as u64 {
        return Err(invalid());
    }
    let mut reader = BufReader::new(file.take(size));
    let mut prefix = vec![0; header.len()];
    reader.read_exact(&mut prefix)?;
    if prefix != header.as_bytes() {
        return Err(invalid());
    }
    let temporary = destination.with_extension("csv.partial");
    let mut out = BufWriter::new(File::create_new(&temporary)?);
    let result = (|| {
        out.write_all(&prefix)?;
        let mut rows = 0;
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.by_ref().take(32768).read_line(&mut line)?;
            if n == 32768 {
                return Err(invalid());
            }
            if n == 0 || !line.ends_with('\n') {
                break;
            }
            let body = line.strip_suffix("\r\n").ok_or_else(invalid)?;
            if body.split(',').count() != plan.columns.len()
                || body
                    .split(',')
                    .any(|s| !s.is_empty() && s.parse::<i128>().is_err())
            {
                return Err(invalid());
            }
            // Normalize only the new copy. The source may predate zero filling.
            for (i, cell) in body.split(',').enumerate() {
                if i != 0 {
                    out.write_all(b",")?;
                }
                out.write_all(if cell.is_empty() {
                    b"0"
                } else {
                    cell.as_bytes()
                })?;
            }
            out.write_all(b"\r\n")?;
            rows += 1;
        }
        if rows == 0 {
            return Err(invalid());
        }
        out.flush()?;
        out.get_ref().sync_all()?;
        drop(out);
        naming::publish(&temporary, destination)?;
        Ok(rows)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
