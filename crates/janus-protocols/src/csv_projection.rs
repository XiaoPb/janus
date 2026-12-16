//! CSV shape and exact integer projection, no file access or timestamp inference.
use crate::profile::Chip;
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
    /// Canonical recording keys in exactly the order of the CSV headers.
    pub fn source_keys(&self) -> impl Iterator<Item = &str> {
        self.sources.iter().map(String::as_str)
    }

    pub(crate) fn row(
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
