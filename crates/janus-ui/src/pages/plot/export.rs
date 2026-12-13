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
pub(super) fn project(data: &Dataset, c: &Chart, t: Tokens, overview: bool) -> Vec<Trace> {
    let (a, b) = if overview { data.extent() } else { c.range };
    let windows: Vec<_> = c
        .lines
        .iter()
        .filter(|l| l.visible)
        .map(|l| {
            (
                channel_color(&t, l.color),
                data.window(l.col, (a, b), l.delta),
            )
        })
        .collect();
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for (_, v) in &windows {
        if v.stats.n > 0 {
            low = low.min(v.stats.min);
            high = high.max(v.stats.max);
        }
    }
    let fixed = if overview { None } else { c.fixed };
    let scale = if overview { 1. } else { c.scale };
    windows
        .into_iter()
        .map(|(color, v)| {
            let (min, max) = fixed.unwrap_or({
                if c.shared {
                    (low, high)
                } else {
                    (v.stats.min, v.stats.max)
                }
            });
            let points = v
                .points
                .into_iter()
                .filter_map(|(x, y, gap)| {
                    let frac = if min == max {
                        0.5
                    } else if (max - min).is_finite() {
                        (y - min) / (max - min)
                    } else {
                        (y * 0.5 - min * 0.5) / (max * 0.5 - min * 0.5)
                    };
                    let y = (0.5 - (frac - 0.5) * if fixed.is_some() { 1. } else { 0.88 } * scale)
                        .clamp(0., 1.);
                    y.is_finite().then_some((
                        ((x - a) as f64 / (b - a) as f64) as f32,
                        y as f32,
                        gap,
                    ))
                })
                .collect();
            Trace { color, points }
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
