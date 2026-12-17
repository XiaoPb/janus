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
    let reading = c.read_y_col.and_then(|col| {
        c.lines
            .iter()
            .find(|line| line.col == col && line.visible)
            .map(|line| key(c, line, c.fixed))
    });
    lane_bounds(
        c,
        c.fixed,
        order.filter_map(|col| {
            let l = c.lines.iter().find(|l| l.visible && l.col == col)?;
            Some((col, data.y_bounds(col, range, l.delta)))
        }),
    )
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
    let (a, b) = if overview { data.extent() } else { c.range };
    let windows: Vec<_> = c
        .lines
        .iter()
        .filter(|l| l.visible)
        .map(|l| (l, data.window(l.col, (a, b), l.delta)))
        .collect();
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
                    .into_iter()
                    .map(|(x, value, gap)| {
                        (
                            ((x - a) as f64 / (b - a) as f64) as f32,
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
        let traces = project(data, c, t, false);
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
        assert_eq!(other.lines[1].color, 1);
        assert!(c.draft_replacement(1, 2, 3));
        assert!(c.apply_replacement(3));
        assert_eq!(c.lines[0].color, 2);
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
