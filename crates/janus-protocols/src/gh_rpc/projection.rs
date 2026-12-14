use crate::{
    csv_projection::{ColumnPlan, ProjectedRow},
    gh_rpc,
    profile::Chip,
};
use std::collections::BTreeMap;

impl ColumnPlan {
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
