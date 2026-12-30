//! Immutable plot-plane snapshots. GPUI and PNG use the same shifted geometry.
use super::{channel_color, memory::*};
use crate::ui::Tokens;
pub(super) struct Trace {
    pub color: u32,
    pub points: Vec<(f32, f32, bool)>,
}
impl Trace {
    // A finite run ends before the next gap flag, not at a fixed X interval.
    // Both renderers draw isolated samples last, above coincident polylines.
    pub(super) fn runs(&self) -> impl Iterator<Item = &[(f32, f32, bool)]> {
        let mut remaining = self.points.as_slice();
        std::iter::from_fn(move || {
            let tail = remaining.get(1..)?;
            let len = tail
                .iter()
                .position(|p| p.2)
                .map_or(remaining.len(), |i| i + 1);
            let (run, next) = remaining.split_at(len);
            remaining = next;
            Some(run)
        })
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) struct YProjection {
    low: f64,
    high: f64,
}

pub(super) const Y_TICK_COUNT: usize = 5;

impl YProjection {
    fn new((min, max): (f64, f64), scale: f64, fixed: bool) -> Self {
        // Halves avoid overflow for e.g. [-MAX, MAX]. Bounds that would fall
        // outside the representable range are clipped *before* projection so
        // ticks still describe the plotted coordinates.
        let scale = if scale.is_finite() && scale > 0. {
            scale
        } else {
            1.
        };
        let mid = min * 0.5 + max * 0.5;
        let half = if min == max {
            (min.abs() * 0.05).max(0.5) / scale
        } else {
            (max * 0.5 - min * 0.5) / if fixed { 1. } else { 0.88 } / scale
        };
        let low = (mid - half).max(f64::MIN);
        let high = (mid + half).min(f64::MAX);
        if low < high {
            Self { low, high }
        } else {
            // Very small adjacent values may round the computed half to zero.
            Self {
                low: min,
                high: max,
            }
        }
    }

    fn project(self, value: f64) -> f32 {
        let span = self.high - self.low;
        let value = value.clamp(self.low, self.high);
        let fraction = if span == 0. {
            0.5
        } else if span.is_finite() {
            (value - self.low) / span
        } else {
            (value * 0.5 - self.low * 0.5) / (self.high * 0.5 - self.low * 0.5)
        };
        (1. - fraction) as f32
    }

    pub(super) fn ticks(self) -> [f64; Y_TICK_COUNT] {
        std::array::from_fn(|i| self.value_at(i as f64 / (Y_TICK_COUNT - 1) as f64))
    }

    pub(super) fn value_at(self, fraction_from_top: f64) -> f64 {
        let f = fraction_from_top.clamp(0., 1.);
        self.high * (1. - f) + self.low * f
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum AxisKey {
    Separate(usize),
    Group(usize),
    Combined,
}

fn key(c: &Chart, line: &Line, fixed: Option<(f64, f64)>) -> AxisKey {
    if fixed.is_some() || c.shared {
        AxisKey::Combined
    } else if let Some(group) = line.y_group {
        AxisKey::Group(group)
    } else {
        AxisKey::Separate(line.col)
    }
}

type LaneBounds = (AxisKey, usize, Option<(f64, f64)>);

fn lane_bounds(
    c: &Chart,
    fixed: Option<(f64, f64)>,
    bounds: impl Iterator<Item = (usize, Option<(f64, f64)>)>,
) -> Vec<LaneBounds> {
    let mut lanes = Vec::<(_, _, Option<(f64, f64)>)>::new();
    for (col, range) in bounds {
        let line = c
            .lines
            .iter()
            .find(|line| line.col == col)
            .expect("selected trace");
        let axis = key(c, line, fixed);
        if let Some((_, _, combined)) = lanes.iter_mut().find(|(k, _, _)| *k == axis) {
            if let Some((lo, hi)) = range {
                *combined = Some(combined.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
            }
        } else {
            lanes.push((axis, line.color, range));
        }
    }
    lanes
}

pub(super) fn y_axes(
    data: &Dataset,
    c: &Chart,
    t: Tokens,
    range: (i64, i64),
    order: impl Iterator<Item = usize>,
) -> Vec<(u32, Option<YProjection>, bool)> {
    y_axes_from_bounds(
        c,
        t,
        order.filter_map(|col| {
            let line = c.lines.iter().find(|l| l.visible && l.col == col)?;
            Some((col, data.y_bounds(col, range, line.delta)))
        }),
    )
}

/// The caller supplies exact bounds for each visible trace in display order.
/// They can come from memory or completed indexed range queries; absent bounds
/// mean a genuine empty range, not a pending worker result.
pub(super) fn y_axes_from_bounds(
    c: &Chart,
    t: Tokens,
    bounds: impl Iterator<Item = (usize, Option<(f64, f64)>)>,
) -> Vec<(u32, Option<YProjection>, bool)> {
    let reading = c.read_y_col.and_then(|col| {
        c.lines
            .iter()
            .find(|line| line.col == col && line.visible)
            .map(|line| key(c, line, c.fixed))
    });
    lane_bounds(c, c.fixed, bounds)
        .into_iter()
        .map(|(axis, color, bounds)| {
            let color = if axis == AxisKey::Combined {
                t.ink_muted
            } else {
                channel_color(&t, color)
            };
            let y = c
                .fixed
                .or(bounds)
                .map(|range| YProjection::new(range, c.scale, c.fixed.is_some()));
            (color, y, Some(axis) == reading)
        })
        .collect()
}

pub(super) fn project(data: &Dataset, c: &Chart, t: Tokens, overview: bool) -> Vec<Trace> {
    let range = if overview { data.extent() } else { c.range };
    let windows: Vec<_> = c
        .lines
        .iter()
        .filter(|l| l.visible)
        .map(|l| (l, data.window(l.col, range, l.delta)))
        .collect();
    project_windows(
        c,
        t,
        overview,
        range,
        windows.iter().map(|(line, window)| (*line, window)),
    )
}

/// Shared pure projection for the canvas and PNG. Indexed callers provide
/// already-shifted display points carrying gap flags, and exact original-row
/// statistics for each trace over this same half-open range. Bounds must not
/// be inferred from a decimated display series. No file/worker access here.
pub(super) fn project_windows<'a>(
    c: &Chart,
    t: Tokens,
    overview: bool,
    (a, b): (i64, i64),
    windows: impl Iterator<Item = (&'a Line, &'a WindowData)>,
) -> Vec<Trace> {
    if a >= b {
        return Vec::new();
    }
    let windows: Vec<_> = windows.collect();
    let fixed = if overview { None } else { c.fixed };
    let scale = if overview { 1. } else { c.scale };
    let lanes = lane_bounds(
        c,
        fixed,
        windows
            .iter()
            .map(|(l, v)| (l.col, (v.stats.n > 0).then_some((v.stats.min, v.stats.max)))),
    );
    windows
        .into_iter()
        .map(|(line, v)| {
            let axis = key(c, line, fixed);
            let bounds = fixed.or_else(|| {
                lanes
                    .iter()
                    .find(|(key, _, _)| *key == axis)
                    .and_then(|(_, _, bounds)| *bounds)
            });
            let points = bounds.map_or_else(Vec::new, |bounds| {
                let y = YProjection::new(bounds, scale, fixed.is_some());
                v.points
                    .iter()
                    .copied()
                    .map(|(x, value, gap)| {
                        (
                            ((i128::from(x) - i128::from(a)) as f64
                                / (i128::from(b) - i128::from(a)) as f64)
                                as f32,
                            y.project(value),
                            gap,
                        )
                    })
                    .collect()
            });
            Trace {
                color: channel_color(&t, line.color),
                points,
            }
        })
        .collect()
}
const W: usize = 1280;
const H: usize = 480;
fn rgb(v: u32) -> [u8; 3] {
    let [_, r, g, b] = v.to_be_bytes();
    [r, g, b]
}
fn stroke(buffer: &mut [u8], a: (i32, i32), b: (i32, i32), color: u32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let steps = dx.abs().max(dy.abs()).max(1);
    for i in 0..=steps {
        let x = (a.0 + i * dx / steps) as usize;
        let y = (a.1 + i * dy / steps) as usize;
        if x < W && y < H {
            let index = 3 * (x + y * W);
            buffer[index..index + 3].copy_from_slice(&rgb(color));
        }
    }
}
pub(super) struct Snapshot {
    traces: Vec<Trace>,
    markers: Option<[i32; 2]>,
    background: u32,
    grid: u32,
    accent: u32,
}
impl Snapshot {
    pub fn capture(data: &Dataset, c: &Chart, t: Tokens) -> Result<Self, String> {
        Self::capture_projected(c, t, project(data, c, t, false))
    }
    /// Take ownership of a completed viewport projection. The caller must
    /// check request identity/range before invoking this; stale asynchronous
    /// results must never export the wrong chart.
    pub fn capture_projected(c: &Chart, t: Tokens, traces: Vec<Trace>) -> Result<Self, String> {
        if traces.iter().all(|l| l.points.is_empty()) {
            return Err("当前视窗没有可见样本".into());
        }
        let (a, b) = c.range;
        let markers = c.selection.map(|(l, r)| {
            [l, r].map(|x| {
                ((x as i128 - a as i128) * (W - 1) as i128 / (b - a) as i128)
                    .clamp(0, (W - 1) as i128) as i32
            })
        });
        Ok(Self {
            traces,
            markers,
            background: t.background,
            grid: t.line,
            accent: t.accent,
        })
    }
    pub fn encode(self) -> Result<Vec<u8>, String> {
        let mut pixels = rgb(self.background).repeat(W * H);
        for i in 0..=8 {
            let x = (i * (W - 1) / 8) as i32;
            stroke(&mut pixels, (x, 0), (x, H as i32 - 1), self.grid);
            if i % 2 == 0 {
                let y = (i * (H - 1) / 8) as i32;
                stroke(&mut pixels, (0, y), (W as i32 - 1, y), self.grid);
            }
        }
        let pixel = |&(x, y, _): &(f32, f32, bool)| {
            (
                (x * (W - 1) as f32).round() as i32,
                (y * (H - 1) as f32).round() as i32,
            )
        };
        for trace in &self.traces {
            for run in trace.runs() {
                for pair in run.windows(2) {
                    stroke(&mut pixels, pixel(&pair[0]), pixel(&pair[1]), trace.color);
                }
            }
        }
        for trace in &self.traces {
            for run in trace.runs().filter(|r| r.len() == 1) {
                let (x, y) = pixel(&run[0]);
                stroke(&mut pixels, (x - 3, y), (x + 3, y), trace.color);
                stroke(&mut pixels, (x, y - 3), (x, y + 3), trace.color);
            }
        }
        if let Some(xs) = self.markers {
            for x in xs {
                stroke(&mut pixels, (x, 0), (x, H as i32 - 1), self.accent);
            }
        }
        let mut output = Vec::new();
        let mut encoder = png::Encoder::new(&mut output, W as u32, H as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder
            .write_header()
            .and_then(|mut writer| {
                writer.write_image_data(&pixels)?;
                writer.finish()
            })
            .map_err(|_| "PNG 编码失败")?;
        Ok(output)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projected_snapshot_equals_memory_projection() {
        let data = Import::picked("A,B,C\n0,1000,-100\n10,1100,100\n,1200,10".into())
            .parse()
            .unwrap();
        let mut chart = Chart::new(&data, 0..3);
        chart.set_y_group(0, Some(0));
        chart.set_y_group(1, Some(0));
        chart.read_y_col = Some(1);
        chart.lines[0].set_delta(1);
        chart.selection = Some((0, 2));
        let windows: Vec<_> = chart
            .lines
            .iter()
            .map(|line| (line, data.window(line.col, chart.range, line.delta)))
            .collect();
        let expected = project(&data, &chart, Tokens::LIGHT, false);
        let actual = project_windows(
            &chart,
            Tokens::LIGHT,
            false,
            chart.range,
            windows.iter().map(|(line, window)| (*line, window)),
        );
        assert_eq!(expected.len(), actual.len());
        for (expected, actual) in expected.iter().zip(&actual) {
            assert_eq!(expected.color, actual.color);
            assert_eq!(expected.points, actual.points);
        }
        let expected_axes = y_axes(&data, &chart, Tokens::LIGHT, chart.range, 0..3);
        let actual_axes = y_axes_from_bounds(
            &chart,
            Tokens::LIGHT,
            windows.iter().map(|(line, window)| {
                (
                    line.col,
                    (window.stats.n != 0).then_some((window.stats.min, window.stats.max)),
                )
            }),
        );
        for ((color, y, reading), (other_color, other_y, other_reading)) in
            expected_axes.into_iter().zip(actual_axes)
        {
            assert_eq!((color, reading), (other_color, other_reading));
            assert_eq!(y.map(YProjection::ticks), other_y.map(YProjection::ticks));
        }
        let expected_png = Snapshot::capture(&data, &chart, Tokens::LIGHT)
            .unwrap()
            .encode()
            .unwrap();
        let actual_png = Snapshot::capture_projected(&chart, Tokens::LIGHT, actual)
            .unwrap()
            .encode()
            .unwrap();
        assert_eq!(expected_png, actual_png);
    }

    #[test]
    fn projection_uses_exact_statistics_not_display_sample_extrema() {
        let data = Import::picked("A\n0\n100\n10".into()).parse().unwrap();
        let chart = Chart::new(&data, 0..1);
        let display = WindowData {
            points: vec![(0, 0., true), (2, 10., true)],
            stats: data.window(0, chart.range, 0).stats,
        };
        let trace = project_windows(
            &chart,
            Tokens::LIGHT,
            false,
            chart.range,
            std::iter::once((&chart.lines[0], &display)),
        );
        assert!(trace[0].points[1].1 > 0.5);
        assert!(trace[0].points[1].2);
    }

    #[test]
    fn explicitly_grouped_traces_share_projection_but_others_stay_independent() {
        let data = Import::picked("A,B,C\n0,1000,-100\n10,1100,100".into())
            .parse()
            .unwrap();
        let mut chart = Chart::new(&data, 0..3);
        let separate = project(&data, &chart, Tokens::LIGHT, false);
        assert_eq!(separate[0].points[0].1, separate[1].points[0].1);
        assert!(chart.set_y_group(0, Some(0)));
        assert!(chart.set_y_group(1, Some(0)));
        let grouped = project(&data, &chart, Tokens::LIGHT, false);
        assert!(grouped[0].points[0].1 > grouped[1].points[0].1);
        assert_eq!(grouped[2].points, separate[2].points);
    }
    #[test]
    fn y_ticks_invert_trace_projection_including_fixed_constant_and_extremes() {
        for (bounds, scale, fixed) in [
            ((0., 10.), 1., false),
            ((-50., -25.), 2., false),
            ((-2., 8.), 1., true),
            ((42., 42.), 1., false),
            ((f64::MIN, f64::MAX), 1., false),
        ] {
            let axis = YProjection::new(bounds, scale, fixed);
            for (i, value) in axis.ticks().into_iter().enumerate() {
                assert!(value.is_finite());
                let expected = i as f32 / (Y_TICK_COUNT - 1) as f32;
                assert!((axis.project(value) - expected).abs() <= 1e-6);
            }
        }
    }
    #[test]
    fn axis_list_follows_source_order_and_does_not_count_hidden_group_members() {
        let data = Import::picked("A,B,C\n1,1000,20\n2,1100,30".into())
            .parse()
            .unwrap();
        let mut chart = Chart::new(&data, 0..3);
        chart.set_y_group(0, Some(5));
        chart.set_y_group(1, Some(5));
        chart.lines[1].set_visible(false);
        chart.read_y_col = Some(0);
        let axes = y_axes(
            &data,
            &chart,
            Tokens::LIGHT,
            chart.range,
            [2, 1, 0].into_iter(),
        );
        assert_eq!(axes.len(), 2);
        assert!(axes[0].1.unwrap().ticks()[0] < 40.);
        assert!(axes[1].1.unwrap().ticks()[0] < 3.);
        assert!(!axes[0].2 && axes[1].2);
        chart.fixed = Some((0., 100.));
        let axes = y_axes(
            &data,
            &chart,
            Tokens::LIGHT,
            chart.range,
            [2, 1, 0].into_iter(),
        );
        assert_eq!(axes.len(), 1);
        assert_eq!(axes[0].1.unwrap().ticks(), [100., 75., 50., 25., 0.]);
    }
    #[test]
    fn isolated_runs_preserve_time_and_do_not_join_across_na_or_blank() {
        let mut input = Import::picked("Time (s),IR,Red\n0,101,210\n0.01,N/A,211\n0.02,103,212\n0.03,,213\n0.04,104,214\n0.05,105,215".into());
        input.allow_na = true;
        let data = input.parse().unwrap();
        let c = Chart::new(&data, 0..2);
        for overview in [false, true] {
            let traces = project(&data, &c, Tokens::LIGHT, overview);
            let ir = traces[0].runs().collect::<Vec<_>>();
            assert_eq!(ir.iter().map(|r| r.len()).collect::<Vec<_>>(), [1, 1, 2]);
            assert_eq!(ir[0][0].0, 0.);
            assert!(ir[1][0].0 > 0. && ir[1][0].0 < ir[2][0].0);
            assert_eq!(traces[1].runs().next().unwrap().len(), 6);
        }
    }
    #[test]
    fn singleton_markers_are_visible_above_overlapping_lines_in_png() {
        let mut input =
            Import::picked("Time (s),IR,Red\n0,101,210\n0.01,N/A,211\n0.02,103,212".into());
        input.allow_na = true;
        let data = input.parse().unwrap();
        let c = Chart::new(&data, 0..2);
        let t = Tokens::LIGHT;
        let snapshot = Snapshot::capture(&data, &c, t).unwrap();
        assert_eq!(
            snapshot.traces[0]
                .runs()
                .map(|r| r.len())
                .collect::<Vec<_>>(),
            [1, 1]
        );
        let points = snapshot.traces[0].points.clone();
        let bytes = snapshot.encode().unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();
        for (x, y, _) in points {
            let px = (x * (W - 1) as f32).round() as usize;
            let py = (y * (H - 1) as f32).round() as usize;
            for row in py - 3..=py + 3 {
                let i = (px + row * W) * 3;
                assert_eq!(&pixels[i..i + 3], &rgb(channel_color(&t, 0)));
            }
        }
    }
    #[test]
    fn chart_style_follows_channel_not_slot_and_is_local_to_one_chart() {
        let data = Import::picked("V,T,A\n1,2,3\n4,5,6".into())
            .parse()
            .unwrap();
        let mut c = Chart::new(&data, 0..2);
        let other = Chart::new(&data, 0..2);
        c.lines[1].color = 3;
        c.lines[0].visible = false;
        c.promote(1);
        for overview in [false, true] {
            let traces = project(&data, &c, Tokens::LIGHT, overview);
            assert_eq!(traces.len(), 1);
            assert_eq!(traces[0].color, channel_color(&Tokens::LIGHT, 3));
        }
        assert!(other.lines[0].visible);
        assert_eq!(
            other.lines[1].color,
            super::super::auto_channel_color(std::iter::once(0)).unwrap()
        );
        assert!(c.draft_replacement(1, 2, 3));
        assert!(c.apply_replacement(3));
        assert_eq!(c.lines[0].color, other.lines[1].color);
    }
    #[test]
    fn png_pixel_matches_shift_and_never_connects_missing_samples() {
        let data = Import::picked("V,T\n1,0\n,0\n1,0\n1,0".into())
            .parse()
            .unwrap();
        let mut c = Chart::new(&data, 0..1);
        c.lines[0].delta = 1;
        let t = Tokens::LIGHT;
        let bytes = Snapshot::capture(&data, &c, t).unwrap().encode().unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();
        let i = (W / 4 + W * (H / 2)) * 3;
        assert_eq!(&pixels[i..i + 3], &rgb(channel_color(&t, 0)));
        let gap = (W / 2 + W * (H / 2)) * 3;
        assert_ne!(&pixels[gap..gap + 3], &rgb(channel_color(&t, 0)));
        c.lines[0].visible = false;
        assert!(Snapshot::capture(&data, &c, t).is_err());
    }
}
