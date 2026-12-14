use crate::{
    csv_projection::{ColumnPlan, ProjectedRow},
    gh3220,
    profile::Chip,
};
use std::collections::BTreeMap;

impl ColumnPlan {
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
}
