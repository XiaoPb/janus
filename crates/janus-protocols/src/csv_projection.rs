//! CSV shape and exact integer projection, no file access or timestamp inference.
use crate::{gh_rpc, gh3220, profile::Chip};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedRow {
    pub cells: Vec<Option<i128>>,
    pub unmapped: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnPlan {
    pub columns: Vec<String>,
    pub info: String,
    pub info_row: usize,
    pub header_row: usize,
    pub data_start_row: usize,
    pub(crate) sources: Vec<String>,
    pub(crate) chip: Chip,
}
impl ColumnPlan {
    fn row(
        &self,
        mut values: BTreeMap<String, i128>,
        host: u64,
        extra: usize,
    ) -> Result<ProjectedRow, String> {
        if self.columns.len() != self.sources.len() {
            return Err("invalid column plan".into());
        }
        let cells = self
            .sources
            .iter()
            .map(|k| {
                if k == "host_rx_ms" {
                    Some(host as i128)
                } else {
                    values.remove(k)
                }
            })
            .collect();
        Ok(ProjectedRow {
            cells,
            unmapped: values.len() + extra,
        })
    }
    pub fn project_3220(
        &self,
        s: &gh3220::Sample,
        host_rx_ms: u64,
    ) -> Result<ProjectedRow, String> {
        if self.chip != Chip::Gh3220 {
            return Err("wrong chip".into());
        }
        let mut values = BTreeMap::from([("frame_id".into(), s.frame_id as i128)]);
        for (i, v) in s.flags.iter().enumerate() {
            if s.flags_present & (1 << i) != 0 {
                values.insert(format!("flags[{i}]"), *v as i128);
            }
        }
        let mut extra = 0;
        let prefix = format!("f{}.", s.function_id);
        for (k, v) in &s.fields {
            let Some(key) = k.strip_prefix(&prefix) else {
                return Err("wrong function".into());
            };
            if key == "fifo_id[0]" {
                continue;
            }
            if !v.is_finite() || v.fract() != 0. || *v < i32::MIN as f64 || *v > u32::MAX as f64 {
                return Err("invalid wire integer".into());
            }
            if values.contains_key(key) {
                extra += 1;
            } else {
                values.insert(key.into(), *v as i128);
            }
        }
        self.row(values, host_rx_ms, extra)
    }
    pub fn project_3036(
        &self,
        s: &gh_rpc::Sample,
        host_rx_ms: u64,
    ) -> Result<ProjectedRow, String> {
        if self.chip != Chip::Gh3036 || s.id.is_none() {
            return Err("wrong chip or missing function".into());
        }
        let mut values = BTreeMap::from([("frame_id".into(), s.frame_cnt as i128)]);
        if let Some(ts) = s.timestamp {
            values.insert("timestamp".into(), ts as i128);
        }
        for (k, items) in [("raw", &s.rawdata), ("ipd", &s.ipd_pa), ("algo", &s.algo)] {
            for (i, v) in items.iter().enumerate() {
                values.insert(format!("{k}[{i}]"), *v as i128);
            }
        }
        for (i, v) in s.flags.iter().enumerate() {
            values.insert(format!("flags[{i}]"), *v as i128);
        }
        for (axis, v) in ["x", "y", "z"].iter().zip(&s.gs) {
            values.insert(format!("gs[{axis}]"), (*v as i16) as i128);
        }
        // gh-rpc/types.rs::GhAgcInfo::from_bytes, frame_decoder.rs
        // (first channel FS) and gh3036/types.rs::from_func_frame.
        // Device word pairs must be repacked once for the legacy CSV.
        if let Some(&(first, _)) = s.agc_info.first() {
            let fs = (first >> 16) & 255;
            let tenths = |code: u32| 10 * (code & 255) * fs / 255;
            for (i, &(word0, word1)) in s.agc_info.iter().enumerate() {
                let a = tenths(word0 >> 24);
                let b = tenths(word1);
                values.insert(
                    format!("agc[{i}]"),
                    i128::from((word0 & 65535) | ((a + b) << 16)),
                );
                values.insert(format!("led[{i}]"), i128::from(a | (b << 12)));
            }
        }
        self.row(values, host_rx_ms, s.gs.len().saturating_sub(3))
    }
}

pub(crate) fn source(chip: Chip, name: &str) -> Option<String> {
    let key = match name {
        "TimeStamp" => "timestamp",
        "FRAME_ID" => "frame_id",
        "ACCX" => "gs[x]",
        "ACCY" => "gs[y]",
        "ACCZ" => "gs[z]",
        "GYRO_X" => "gyro[x]",
        "GYRO_Y" => "gyro[y]",
        "GYRO_Z" => "gyro[z]",
        _ => {
            for (p, k) in [
                ("FLAG", "flags"),
                ("REF_RESULT", "ref"),
                ("ALGO_RESULT", "algo"),
                ("AGC_INFO_CH", "agc"),
                ("AMB_CH", "amb"),
                ("CAP_CH", "cap"),
                ("TEMP_CH", "temp"),
                ("LED_INFO_CH", "led"),
                ("Ipd", "ipd"),
                (
                    if chip == Chip::Gh3220 {
                        "CH"
                    } else {
                        "Rawdata"
                    },
                    "raw",
                ),
            ] {
                if let Some(i) = name.strip_prefix(p) {
                    return Some(format!("{k}[{}]", i.parse::<u8>().ok()?));
                }
            }
            return None;
        }
    };
    Some(key.into())
}
pub(crate) fn expand(value: &str) -> Result<Vec<(String, Option<u16>)>, String> {
    let mut out = vec![];
    if let Some((prefix, range)) = value.split_once('{') {
        let (lo, hi) = range
            .strip_suffix('}')
            .and_then(|r| r.split_once('-'))
            .ok_or("invalid range")?;
        let lo = lo.parse::<u16>().map_err(|_| "range start")?;
        let hi = hi.parse::<u16>().map_err(|_| "range end")?;
        if hi < lo || hi >= 512 {
            return Err("range exceeds limit".into());
        }
        for i in lo..=hi {
            out.push((format!("{prefix}{i}"), Some(i)))
        }
    } else {
        out.push((value.into(), None))
    }
    Ok(out)
}
pub(crate) fn validate(plan: &ColumnPlan) -> Result<(), String> {
    let n = plan.columns.len();
    if n == 0
        || n > 512
        || n != plan.sources.len()
        || plan.columns.iter().collect::<BTreeSet<_>>().len() != n
        || plan.sources.iter().collect::<BTreeSet<_>>().len() != n
    {
        return Err("columns: empty, duplicate or excessive".into());
    }
    if plan.columns.iter().any(|s| {
        s.is_empty() || s.len() > 80 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    }) {
        return Err("unsafe column name".into());
    }
    if plan.info_row == 0
        || plan.info_row == plan.header_row
        || plan.data_start_row <= plan.info_row.max(plan.header_row)
        || plan.data_start_row > 512
    {
        return Err("invalid CSV row order".into());
    }
    if plan.info.len() > 256
        || plan.info.contains(['\n', '\r', ',', '"'])
        || plan.info.trim_start().starts_with(['=', '+', '-', '@'])
    {
        return Err("unsafe CSV metadata".into());
    }
    Ok(())
}
