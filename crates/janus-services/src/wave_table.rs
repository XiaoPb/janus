//! Stable channel coordinates for both live protocol rows and explicit TXT imports.
use janus_protocols::{session::StructuredEvent, waveform::Decoder};
use std::{collections::VecDeque, io::Read, path::Path};

#[derive(Default)]
pub struct WaveTable {
    pub names: Vec<String>,
    pub rows: VecDeque<(u64, Vec<Option<f64>>)>,
}
impl WaveTable {
    pub fn push(&mut self, frame: u64, fields: Vec<(String, f64)>) {
        let mut data = vec![None; self.names.len()];
        for (key, v) in fields {
            if let Some(i) = self.names.iter().position(|k| k == &key) {
                data[i] = Some(v);
            } else if self.names.len() < 32 {
                self.names.push(key);
                data.push(Some(v));
            }
        }
        self.rows.push_back((frame, data));
    }
}

/// Offline text uses the exact same grammar; only the file EOF terminates a final line.
pub fn read_wave_text(path: &Path) -> Result<WaveTable, String> {
    let mut bytes = Vec::new();
    crate::csv_preview::open_local(path, "txt")?
        .take((crate::MAX_PLOT_CSV_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > crate::MAX_PLOT_CSV_BYTES || std::str::from_utf8(&bytes).is_err() {
        return Err("Expected UTF-8 TXT (≤8 MiB)".into());
    }
    bytes.push(b'\n');
    let mut out = WaveTable::default();
    let mut decoder = Decoder::new("wave-text", "", "").map_err(|e| e.to_string())?;
    for chunk in bytes.chunks(4096) {
        decoder.feed_into(chunk, |event| {
            if let StructuredEvent::Line { fields, .. } = event {
                out.push(out.rows.len() as u64 + 1, fields)
            }
        });
        if out.rows.len() > 100_000 || out.rows.len() * out.names.len() > 1_000_000 {
            return Err("TXT exceeds plot capacity".into());
        }
    }
    if out.rows.is_empty() {
        return Err("No numeric records".into());
    }
    Ok(out)
}
