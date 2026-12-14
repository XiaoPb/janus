//! Worker-side display projection, not storage decimation. Supply raw data:
//! samples already evicted by a live buffer cannot be recovered here.
use std::ops::RangeInclusive;

#[derive(Debug, PartialEq)]
pub struct View {
    /// Original row indices shared across aligned columns, in input order.
    pub indices: Vec<usize>,
    pub visible: usize,
    /// Empty for an empty viewport; otherwise one entry per column.
    pub stats: Vec<Stats>,
}

#[derive(Debug, PartialEq)]
pub struct Stats {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
}
impl Stats {
    pub fn diff(&self) -> f64 {
        self.max - self.min
    }
}

#[derive(Debug, PartialEq)]
pub enum Invalid {
    Window,
    Columns,
    Timeline,
    Value,
}

/// Closed time range in seconds. Call separately for each asynchronous timeline;
/// never pad, interpolate, or zip unrelated sources. Only visible values are read.
/// At most (2 + 2 * columns) indices per pixel on average, including endpoints.
/// Equal timestamps retain source order; ties select the first extremum.
pub fn reduce(
    times: &[f64],
    columns: &[&[f64]],
    window: RangeInclusive<f64>,
    pixels: usize,
) -> Result<View, Invalid> {
    let (lo, hi) = window.into_inner();
    let span = hi - lo;
    if !(1..=65536).contains(&pixels) || !span.is_finite() || span < 0.0 {
        return Err(Invalid::Window);
    }
    if !(1..=4).contains(&columns.len()) || columns.iter().any(|c| c.len() != times.len()) {
        return Err(Invalid::Columns);
    }
    if times.iter().any(|t| !t.is_finite()) || times.windows(2).any(|p| p[0] > p[1]) {
        return Err(Invalid::Timeline);
    }
    let start = times.partition_point(|t| *t < lo);
    let end = times.partition_point(|t| *t <= hi);
    let visible = end - start;
    let raw = visible <= 4 * pixels;
    let mut indices = Vec::with_capacity(visible.min((2 + 2 * columns.len()) * pixels));
    let mut stats = Vec::with_capacity(columns.len());
    if visible > 0 {
        for c in columns {
            stats.push(Stats {
                min: c[start],
                max: c[start],
                mean: 0.0,
            });
        }
    }
    let bucket = |t: f64| {
        if span == 0.0 {
            0
        } else {
            (((t - lo) / span * pixels as f64) as usize).min(pixels - 1)
        }
    };
    let mut first = start;
    while first < end {
        let key = bucket(times[first]);
        let mut next = first + 1;
        while next < end && bucket(times[next]) == key {
            next += 1
        }
        let mut selected = [first; 10];
        selected[1] = next - 1;
        for (j, (c, s)) in columns.iter().zip(&mut stats).enumerate() {
            let mut low = first;
            let mut high = first;
            for i in first..next {
                let x = c[i];
                if !x.is_finite() {
                    return Err(Invalid::Value);
                }
                if x < c[low] {
                    low = i
                }
                if x > c[high] {
                    high = i
                }
                let n = (i - start + 1) as f64;
                let delta = x - s.mean;
                s.mean = if delta.is_finite() {
                    s.mean + delta / n
                } else {
                    s.mean * ((n - 1.0) / n) + x / n
                };
            }
            s.min = s.min.min(c[low]);
            s.max = s.max.max(c[high]);
            selected[2 + 2 * j] = low;
            selected[3 + 2 * j] = high;
        }
        if raw {
            indices.extend(first..next)
        } else {
            let rows = &mut selected[..2 + 2 * columns.len()];
            rows.sort_unstable();
            for &i in rows.iter() {
                if indices.last() != Some(&i) {
                    indices.push(i)
                }
            }
        }
        first = next;
    }
    Ok(View {
        indices,
        visible,
        stats,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_rows_keep_max_before_min_and_stats_use_hidden_samples() {
        let t = [0., 1., 2., 3., 4., 5., 6., 7., 8., 9.];
        let a = [999., 1., 9., 0., 0., 0., -2., 0., 0., 999.];
        let b = [0., 0., 0., -9., 0., 9., 0., 0., 0., 0.];
        let v = reduce(&t, &[&a, &b], 1.0..=8.0, 1).unwrap();
        assert_eq!(v.indices, [1, 2, 3, 5, 6, 8]);
        assert_eq!(v.visible, 8);
        assert_eq!(v.stats[0].diff(), 11.);
        assert!((v.stats[0].mean - 1.).abs() < 1e-12);
        assert_eq!(v.stats, reduce(&t, &[&a, &b], 1.0..=8.0, 10).unwrap().stats);
    }
    #[test]
    fn raw_duplicate_times_and_empty_window() {
        let t = [1., 2., 2., 2., 3.];
        assert_eq!(reduce(&t, &[&t], 2.0..=2.0, 1).unwrap().indices, [1, 2, 3]);
        assert!(reduce(&t, &[&t], 4.0..=5.0, 1).unwrap().stats.is_empty());
    }
    #[test]
    fn large_trace_preserves_isolated_spikes() {
        let t: Vec<_> = (0..500000).map(f64::from).collect();
        let mut y = vec![0.; t.len()];
        y[12345] = 20.;
        y[490001] = -7.;
        let v = reduce(&t, &[&y], 0.0..=499999.0, 800).unwrap();
        assert!(v.indices.len() <= 3200);
        assert!(v.indices.windows(2).all(|p| p[0] < p[1]));
        for i in [0, 12345, 490001, 499999] {
            assert!(v.indices.contains(&i))
        }
    }
    #[test]
    fn rejects_invalid_inputs() {
        let r = |t: &[f64], a: &[f64], p| reduce(t, &[a], 0.0..=1.0, p);
        assert_eq!(r(&[], &[], 0), Err(Invalid::Window));
        assert_eq!(r(&[1.], &[], 1), Err(Invalid::Columns));
        assert_eq!(r(&[1., 0.], &[0., 1.], 1), Err(Invalid::Timeline));
        assert_eq!(r(&[1.], &[f64::NAN], 1), Err(Invalid::Value));
    }
}
