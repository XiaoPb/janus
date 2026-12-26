//! Layer-aware curved bevel. Eight non-overlapping perimeter tiles share one
//! rounded-rectangle signed distance field; image pixels are sampled off-thread.
use super::Refraction;
use gpui_kit::{
    App, Bounds, Div, ObjectFit, ParentElement, Pixels, RenderImage, Styled, Window, WindowId,
    canvas, div, point, px, size,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_ENTRIES: usize = 64;
const MAX_PIXELS: u32 = 100_000;
const MAX_PENDING: usize = 16;
const SETTLE: Duration = Duration::from_millis(90);
/// Reconstruct the visible application base and known ancestor fills only.
/// No framebuffer readback; opacity/mix/blur use the same cached image as root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Recipe {
    stops: [u32; 2],
    opacity: u8,
    texture_upper: u32,
    layers: [u32; 3],
    count: usize,
}
impl Recipe {
    pub(crate) fn new(stops: [u32; 2], opacity: f32) -> Self {
        Self {
            stops,
            opacity: (opacity.clamp(0., 1.) * 255.).round() as u8,
            texture_upper: 0xffffff,
            layers: [0; 3],
            count: 0,
        }
    }
    pub(crate) fn push(&mut self, fill: gpui_kit::Rgba) {
        if self.count < self.layers.len() {
            let ch = |c: f32| (c.clamp(0., 1.) * 255.).round() as u32;
            self.layers[self.count] =
                ch(fill.r) << 24 | ch(fill.g) << 16 | ch(fill.b) << 8 | ch(fill.a);
            self.count += 1;
        }
    }
    pub(crate) fn with_texture_upper(mut self, upper: u32) -> Self {
        self.texture_upper = upper;
        self
    }
    /// Conservative upper channel across the visible parent material.
    pub(crate) fn max_channel(self) -> f32 {
        let texel = std::array::from_fn(|i| {
            if i == 3 {
                255.
            } else {
                ((self.texture_upper >> (i * 8)) & 255) as f32
            }
        });
        [[0., 100.], [100., 0.]]
            .into_iter()
            .flat_map(|p| {
                [
                    self.rgb_at(texel, p, [100, 100]),
                    self.rgb_at([0.; 4], p, [100, 100]),
                ]
            })
            .flatten()
            .fold(0., f32::max)
    }
    pub(crate) fn opacity(self) -> f32 {
        f32::from(self.opacity) / 255.
    }
    pub(crate) fn projected_surface(self, base: u32, opacity: f32) -> Self {
        Self::new([base; 2], opacity).with_texture_upper(self.texture_upper)
    }
    pub(crate) fn has_parent(&self) -> bool {
        self.count != 0
    }
    fn rgb_at(self, texel: [f32; 4], p: [f32; 2], viewport: [i32; 2]) -> [f32; 3] {
        // 32-degree shell gradient. A uniform child root uses equal stops.
        let theta = 32_f32.to_radians();
        let (dx, dy) = (theta.sin(), theta.cos());
        let (w, h) = (viewport[0].max(1) as f32, viewport[1].max(1) as f32);
        let u = ((p[0] * dx + (h - p[1]) * dy) / (w * dx + h * dy)).clamp(0., 1.);
        let channel = |c: u32, i: usize| ((c >> (i * 8)) & 255) as f32;
        let amount = texel[3] / 255. * f32::from(self.opacity) / 255.;
        std::array::from_fn(|i| {
            let root = channel(self.stops[0], i) * (1. - u) + channel(self.stops[1], i) * u;
            let mut out = root * (1. - amount) + texel[i] * amount;
            for fill in &self.layers[..self.count] {
                let a = (*fill & 255) as f32 / 255.;
                let rgb = *fill >> 8;
                out = out * (1. - a) + channel(rgb, i) * a;
            }
            out
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    image: usize,
    rect: [i32; 4],
    viewport: [i32; 2],
    dpi: u32,
    radius: u32,
    highlight: u32,
    recipe: Recipe,
}
struct Tile {
    rect: [u32; 4],
    image: Arc<RenderImage>,
}
struct Entry {
    slot: (WindowId, usize),
    desired: Key,
    ready: Option<(Key, Arc<Vec<Tile>>)>,
    pending: bool,
    changed: Instant,
}
thread_local! {
    static CACHE: RefCell<VecDeque<Entry>> = const { RefCell::new(VecDeque::new()) };
}
pub(super) fn close_window(id: WindowId) {
    CACHE.with_borrow_mut(|cache| cache.retain(|e| e.slot.0 != id));
}
pub(super) fn clear_disabled(window: &mut Window) {
    let id = window.window_handle().window_id();
    CACHE.with_borrow_mut(|cache| {
        cache.retain(|e| {
            if e.slot.0 != id || e.pending {
                return true;
            }
            if let Some((_, tiles)) = &e.ready {
                for tile in tiles.iter() {
                    let _ = window.drop_image(tile.image.clone());
                }
            }
            false
        });
    });
}
fn geometry(p: [f32; 2], w: f32, h: f32, r: f32) -> (f32, [f32; 2]) {
    let local = [p[0] - w / 2., p[1] - h / 2.];
    let q = [local[0].abs() - w / 2. + r, local[1].abs() - h / 2. + r];
    let positive = [q[0].max(0.), q[1].max(0.)];
    let len = positive[0].hypot(positive[1]);
    let d = len + q[0].max(q[1]).min(0.) - r;
    let n = if len > 1e-4 {
        [
            positive[0] / len * local[0].signum(),
            positive[1] / len * local[1].signum(),
        ]
    } else if q[0] > q[1] {
        [local[0].signum(), 0.]
    } else {
        [0., local[1].signum()]
    };
    (d, n)
}
fn sample(data: &[u8], w: u32, h: u32, x: f32, y: f32) -> [f32; 4] {
    let x = x.clamp(0., (w - 1) as f32);
    let y = y.clamp(0., (h - 1) as f32);
    let (a, b) = (x.floor() as u32, y.floor() as u32);
    let (c, d) = ((a + 1).min(w - 1), (b + 1).min(h - 1));
    let (u, v) = (x - a as f32, y - b as f32);
    let pixel = |x, y, i: usize| data[((y * w + x) * 4) as usize + i] as f32;
    std::array::from_fn(|i| {
        let top = pixel(a, b, i) * (1. - u) + pixel(c, b, i) * u;
        let bottom = pixel(a, d, i) * (1. - u) + pixel(c, d, i) * u;
        top * (1. - v) + bottom * v
    })
}
/// Roll the surface normal from grazing to flat, then project the refracted
/// ray through the bevel. Both the depth and sample offsets are device pixels.
fn lens_shift(u: f32, band: f32) -> f32 {
    const AIR_TO_GLASS: f32 = 1. / 1.5;
    const DEPTH_TO_BAND: f32 = 2.8;
    let t = 1. - u;
    // Keep a broader refracting shoulder without raising the peak displacement
    // or introducing a crease where the curve joins the flat face.
    let sin_i = (t * t * (3. - 2. * t + u * u)).min(1.);
    let sin_r = AIR_TO_GLASS * sin_i;
    let cos_i = (1. - sin_i * sin_i).max(0.).sqrt();
    let cos_r = (1. - sin_r * sin_r).sqrt();
    // tan(incidence - refraction), without evaluating angles at each pixel.
    let slope = (sin_i * cos_r - cos_i * sin_r) / (cos_i * cos_r + sin_i * sin_r);
    DEPTH_TO_BAND * band * slope
}

/// Bias the existing four-tap footprint along the outward normal. Opposite
/// blue/red weights give a subpixel split with no extra texture fetches.
fn disperse(taps: [[f32; 4]; 4], n: [f32; 2], bend: f32) -> [f32; 4] {
    let [tl, tr, bl, br] = taps;
    let mut bgra = std::array::from_fn(|i| (tl[i] + tr[i] + bl[i] + br[i]) * 0.25);
    // Limit chroma at sharp transitions and suppress it across alpha cutouts.
    let opacity = tl[3].min(tr[3]).min(bl[3]).min(br[3]) / 255.;
    for (i, sign) in [(0, 1.), (2, -1.)] {
        let dx = (tr[i] - tl[i]) + (br[i] - bl[i]);
        let dy = (bl[i] - tl[i]) + (br[i] - tr[i]);
        let offset = (0.07 * (n[0] * dx + n[1] * dy)).clamp(-10., 10.);
        bgra[i] += sign * offset * bend * opacity;
    }
    bgra
}

fn build(key: Key, source: &RenderImage) -> Vec<Tile> {
    let dpi = f32::from_bits(key.dpi);
    let [ox, oy, w, h] = key.rect;
    let (w, h) = (w.max(0) as u32, h.max(0) as u32);
    if w < 4 || h < 4 || w > 8192 || h > 8192 {
        return vec![];
    }
    let r = (f32::from_bits(key.radius) * dpi).min(w.min(h) as f32 / 2.);
    let band = (8.0 * dpi).min((r * 0.9).max(dpi));
    let thick = (band + 1.).ceil() as u32;
    let k = ((r.max(band) + 1.).ceil() as u32).min(w.min(h) / 2);
    let t = thick.min(k);
    // Radius-sized corner tiles and thin axial strips share the same SDF,
    // maintaining continuous normals without allocating the full card.
    let rects = [
        [k, 0, w - 2 * k, t],
        [k, h - t, w - 2 * k, t],
        [0, k, t, h - 2 * k],
        [w - t, k, t, h - 2 * k],
        [0, 0, k, k],
        [w - k, 0, k, k],
        [0, h - k, k, k],
        [w - k, h - k, k, k],
    ];
    if rects.iter().map(|v| v[2] * v[3]).sum::<u32>() > MAX_PIXELS {
        return vec![];
    }
    let data = match source.as_bytes(0) {
        Some(d) => d,
        None => return vec![],
    };
    let image = source.size(0);
    let (sw, sh) = (image.width.0 as u32, image.height.0 as u32);
    if sw == 0 || sh == 0 {
        return vec![];
    }
    let viewport = Bounds {
        origin: point(px(0.), px(0.)),
        size: size(
            px(key.viewport[0] as f32 / dpi),
            px(key.viewport[1] as f32 / dpi),
        ),
    };
    let cover = ObjectFit::Cover.get_bounds(viewport, image);
    let scale_x = sw as f32 / (f32::from(cover.size.width) * dpi);
    let scale_y = sh as f32 / (f32::from(cover.size.height) * dpi);
    let bx = f32::from(cover.origin.x) * dpi;
    let by = f32::from(cover.origin.y) * dpi;
    let light = [
        (key.highlight & 255) as f32,
        ((key.highlight >> 8) & 255) as f32,
        ((key.highlight >> 16) & 255) as f32,
    ];
    rects
        .into_iter()
        .filter(|r| r[2] > 0 && r[3] > 0)
        .map(|rect| {
            let [tx, ty, tw, th] = rect;
            let mut img = image::RgbaImage::new(tw, th);
            for y in 0..th {
                for x in 0..tw {
                    let p = [(x + tx) as f32 + 0.5, (y + ty) as f32 + 0.5];
                    let (d, n) = geometry(p, w as f32, h as f32, r);
                    let coverage = (0.5 - d).clamp(0., 1.);
                    let inward = (-d).max(0.);
                    if coverage <= 0. || inward >= band {
                        continue;
                    }
                    let u = (inward / band).clamp(0., 1.);
                    let fade = (1. - u) * (1. - u) * (1. + 2. * u);
                    let orientation = 0.62 + 0.38 * n[1].abs().powf(1.6);
                    let shift = lens_shift(u, band);
                    let sx = (ox as f32 + p[0] + n[0] * shift - bx) * scale_x - 0.5;
                    let sy = (oy as f32 + p[1] + n[1] * shift - by) * scale_y - 0.5;
                    // Sample the same tinted/frosted image that is actually seen.
                    // Compose the previous layers at the refracted coordinate.
                    let dx = 1.2 * dpi * scale_x;
                    let dy = 1.2 * dpi * scale_y;
                    let taps = [
                        sample(data, sw, sh, sx - dx, sy - dy),
                        sample(data, sw, sh, sx + dx, sy - dy),
                        sample(data, sw, sh, sx - dx, sy + dy),
                        sample(data, sw, sh, sx + dx, sy + dy),
                    ];
                    let s = disperse(taps, n, fade);
                    let alpha = coverage * fade * (0.72 + 0.28 * orientation);
                    let parent = key.recipe.rgb_at(
                        s,
                        [
                            ox as f32 + p[0] + n[0] * shift,
                            oy as f32 + p[1] + n[1] * shift,
                        ],
                        key.viewport,
                    );
                    // The local parent drives the hue. A directional, smoothly
                    // fading shoulder restores optical depth when the already
                    // blurred source has little spatial contrast; no raw image
                    // or opaque white parallel border is introduced.
                    let parent_luma =
                        (0.0722 * parent[0] + 0.7152 * parent[1] + 0.2126 * parent[2]) / 255.;
                    let facing = (0.5 - 0.35 * n[1] - 0.15 * n[0]).clamp(0., 1.);
                    let shoulder = (1. - u).powf(1.7) * orientation;
                    let shade = shoulder * (0.04 + 0.29 * parent_luma) * (1. - 0.78 * facing);
                    let glint = (0.10 + 0.30 * facing) * orientation * (-4. * u).exp();
                    // A broad internal reflection peaks behind the outer lip.
                    let internal = 4. * u * (1. - u) * (0.18 - 0.12 * facing);
                    let reflect = (glint
                        + internal * (1. - parent_luma)
                        + shoulder * (0.10 + 0.12 * facing) * (1. - parent_luma))
                        .min(0.56);
                    let out = std::array::from_fn(|i| {
                        if i == 3 {
                            (alpha * 255.).round() as u8
                        } else {
                            (parent[i] * (1. - shade) * (1. - reflect) + light[i] * reflect)
                                .round()
                                .clamp(0., 255.) as u8
                        }
                    });
                    img.put_pixel(x, y, image::Rgba(out));
                }
            }
            Tile {
                rect,
                image: Arc::new(RenderImage::new(vec![image::Frame::new(img)])),
            }
        })
        .collect()
}
fn paint(
    slot: usize,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
    source: Refraction,
    radius: Pixels,
    highlight: u32,
) {
    let Refraction {
        texture, recipe, ..
    } = source;
    let dpi = window.scale_factor();
    let pixel = |p: Pixels| (f32::from(p) * dpi).round() as i32;
    let viewport = window.viewport_size();
    let key = Key {
        image: texture.id.0,
        rect: [
            pixel(bounds.origin.x),
            pixel(bounds.origin.y),
            pixel(bounds.size.width),
            pixel(bounds.size.height),
        ],
        viewport: [pixel(viewport.width), pixel(viewport.height)],
        dpi: dpi.to_bits(),
        radius: f32::from(radius).to_bits(),
        highlight,
        recipe,
    };
    let slot = (window.window_handle().window_id(), slot);
    let (ready, start) = CACHE.with_borrow_mut(|cache| {
        let mut entry = cache
            .iter()
            .position(|e| e.slot == slot)
            .and_then(|i| cache.remove(i))
            .unwrap_or(Entry {
                slot,
                desired: key,
                ready: None,
                pending: false,
                changed: Instant::now(),
            });
        if entry.desired != key {
            entry.desired = key;
            entry.changed = Instant::now();
            if let Some((_, tiles)) = entry.ready.take() {
                for tile in tiles.iter() {
                    let _ = window.drop_image(tile.image.clone());
                }
            }
        }
        let ready = entry
            .ready
            .as_ref()
            .filter(|(k, _)| *k == key)
            .map(|(_, tiles)| tiles.clone());
        let start = ready.is_none()
            && !entry.pending
            && cache.iter().filter(|e| e.pending).count() < MAX_PENDING;
        entry.pending |= start;
        cache.push_back(entry);
        while cache.len() > MAX_ENTRIES {
            if let Some(e) = cache
                .iter()
                .position(|e| !e.pending)
                .and_then(|i| cache.remove(i))
                && e.slot.0 == slot.0
                && let Some((_, tiles)) = e.ready
            {
                for tile in tiles.iter() {
                    let _ = window.drop_image(tile.image.clone());
                }
            }
        }
        (ready, start)
    });
    if let Some(tiles) = ready {
        for tile in tiles.iter() {
            let [x, y, w, h] = tile.rect;
            let b = Bounds {
                origin: point(
                    px((key.rect[0] as f32 + x as f32) / dpi),
                    px((key.rect[1] as f32 + y as f32) / dpi),
                ),
                size: size(px(w as f32 / dpi), px(h as f32 / dpi)),
            };
            let _ = window.paint_image(b, b, px(0.).into(), tile.image.clone(), 0, false);
        }
    }
    if start {
        window
            .spawn(cx, async move |cx| {
                // Debounce rapid resize and drag: obsolete geometry does not sample.
                cx.background_executor().timer(SETTLE).await;
                let valid = CACHE.with_borrow(|cache| {
                    cache.iter().any(|e| {
                        e.slot == slot
                            && e.desired == key
                            && e.pending
                            && e.changed.elapsed() >= SETTLE
                    })
                });
                let result = if valid {
                    Some(Arc::new(
                        cx.background_executor()
                            .spawn(async move { build(key, &texture) })
                            .await,
                    ))
                } else {
                    None
                };
                let exists = cx
                    .update(|window, _| {
                        CACHE.with_borrow_mut(|cache| {
                            if let Some(e) = cache.iter_mut().find(|e| e.slot == slot) {
                                e.pending = false;
                                if e.desired == key
                                    && let Some(tiles) = result
                                {
                                    e.ready = Some((key, tiles));
                                }
                            }
                        });
                        window.refresh();
                    })
                    .is_ok();
                if !exists {
                    CACHE.with_borrow_mut(|cache| cache.retain(|e| e.slot != slot));
                }
            })
            .detach();
    }
}
pub(super) fn overlay(
    slot: usize,
    source: Refraction,
    radius: Pixels,
    highlight: u32,
    strength: f32,
) -> Div {
    div()
        .absolute()
        .inset_0()
        .size_full()
        .opacity(strength.clamp(0., 1.))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    paint(slot, bounds, window, cx, source.clone(), radius, highlight)
                },
            )
            .size_full(),
        )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lens_tapers_to_flat_and_scales_with_bevel_depth() {
        let outer = lens_shift(0., 8.);
        assert!(outer > 20. && outer < 26.);
        assert!(lens_shift(0.5, 8.) < outer * 0.25);
        assert_eq!(lens_shift(1., 8.), 0.);
        for step in 1..=100 {
            let u = step as f32 / 100.;
            let shift = lens_shift(u, 8.);
            assert!(shift < lens_shift((step - 1) as f32 / 100., 8.));
            assert_eq!(lens_shift(u, 16.), 2. * shift);
        }
    }
    #[test]
    fn dispersion_tracks_normal_and_preserves_uniform_or_transparent_texels() {
        let a = [0., 0., 0., 255.];
        let b = [255.; 4];
        let taps = [a, b, a, b];
        let right = disperse(taps, [1., 0.], 1.);
        let left = disperse(taps, [-1., 0.], 1.);
        assert_eq!(right, [137.5, 127.5, 117.5, 255.]);
        assert_eq!(left, [117.5, 127.5, 137.5, 255.]);
        assert_eq!(disperse(taps, [0., 1.], 1.), disperse(taps, [1., 0.], 0.));
        assert_eq!(disperse([b; 4], [0., 1.], 1.), b);
        let cutout = [[0.; 4], b, [0.; 4], b];
        assert_eq!(disperse(cutout, [1., 0.], 1.), [127.5; 4]);
    }
    #[test]
    fn recipe_composes_actual_parent_bgra_and_transparency() {
        let mut r = Recipe::new([0x102030; 2], 1.);
        assert_eq!(
            r.rgb_at([100., 120., 140., 255.], [0., 0.], [100, 100]),
            [100., 120., 140.]
        );
        r.push(gpui_kit::rgba(0x20304080));
        let first = r.rgb_at([100., 120., 140., 255.], [0., 0.], [100, 100]);
        assert!((first[0] - 82.).abs() < 1.);
        r.push(gpui_kit::rgba(0x334455ff));
        assert_eq!(
            r.rgb_at([0., 0., 0., 255.], [0., 0.], [100, 100]),
            [85., 68., 51.]
        );
        assert_eq!(r.rgb_at([255.; 4], [0., 0.], [100, 100]), [85., 68., 51.]);
        let r = Recipe::new([0x102030; 2], 0.);
        assert_eq!(r.rgb_at([255.; 4], [0., 0.], [100, 100]), [48., 32., 16.]);
    }
    #[test]
    fn continuous_corner_and_axial_normals() {
        let (d, n) = geometry([20., 0.], 100., 60., 8.);
        assert!(d.abs() < 1e-5);
        assert_eq!(n, [0., -1.]);
        let (d, n) = geometry(
            [8. - 8. / 2f32.sqrt(), 8. - 8. / 2f32.sqrt()],
            100.,
            60.,
            8.,
        );
        assert!(d.abs() < 1e-4);
        assert!((n[0] + 0.7071).abs() < 0.001);
        assert!((n[1] + 0.7071).abs() < 0.001);
    }
    #[test]
    fn colour_stripe_bends_outward_then_returns_to_parent_colour() {
        // Upper strip is red, lower blue (BGRA, same as GPUI RenderImage).
        let image = RenderImage::new(vec![image::Frame::new(image::RgbaImage::from_fn(
            100,
            100,
            |_, y| {
                image::Rgba(if y < 10 {
                    [0, 0, 255, 255]
                } else {
                    [255, 0, 0, 255]
                })
            },
        ))]);
        let mut key = Key {
            image: image.id.0,
            rect: [20, 20, 60, 60],
            viewport: [100, 100],
            dpi: 1f32.to_bits(),
            radius: 16f32.to_bits(),
            highlight: 0x808080,
            recipe: Recipe::new([0x101010; 2], 1.),
        };
        let tiles = build(key, &image);
        let top = &tiles[0];
        let data = top.image.as_bytes(0).unwrap();
        let w = top.rect[2] as usize;
        let pixel = |x: usize, y: usize| &data[(y * w + x) * 4..(y * w + x) * 4 + 4];
        assert!(
            pixel(10, 0)[2] > pixel(10, 0)[0],
            "outward displacement reaches red source strip"
        );
        assert!(
            pixel(10, 6)[0] > pixel(10, 6)[2],
            "inner taper returns blue"
        );
        key.recipe.push(gpui_kit::rgba(0x405060ff));
        let covered = build(key, &image);
        let data = covered[0].image.as_bytes(0).unwrap();
        assert!(
            (i32::from(data[10 * 4]) - 96).abs() < 32,
            "opaque parent hides source stripe"
        );
        let all_white = RenderImage::new(vec![image::Frame::new(image::RgbaImage::from_pixel(
            100,
            100,
            image::Rgba([255; 4]),
        ))]);
        key = Key {
            image: all_white.id.0,
            recipe: Recipe::new([0xffffff; 2], 1.),
            ..key
        };
        let white = build(key, &all_white);
        let px = white[0].image.as_bytes(0).unwrap();
        assert!(
            (i32::from(px[10 * 4]) - i32::from(px[10 * 4 + 2])).abs() <= 1,
            "100% mixed source cannot reintroduce raw wallpaper chroma"
        );
    }
    #[test]
    fn tiles_are_bounded_and_tapered() {
        let image = RenderImage::new(vec![image::Frame::new(image::RgbaImage::from_pixel(
            32,
            32,
            image::Rgba([25, 45, 80, 255]),
        ))]);
        let key = Key {
            image: image.id.0,
            rect: [20, 20, 200, 100],
            viewport: [320, 240],
            dpi: 1f32.to_bits(),
            radius: 8f32.to_bits(),
            highlight: 0xffffff,
            recipe: Recipe::new([0x222222; 2], 1.),
        };
        let tiles = build(key, &image);
        assert_eq!(tiles.len(), 8);
        let first = &tiles[0];
        let bytes = first.image.as_bytes(0).unwrap();
        let width = first.rect[2] as usize;
        let a = |x: usize, y: usize| bytes[(y * width + x) * 4 + 3];
        assert!(a(20, 0) > a(20, 2));
        let corner = tiles[4].image.as_bytes(0).unwrap();
        assert_eq!(corner[3], 0);
        assert!(tiles.iter().map(|t| t.rect[2] * t.rect[3]).sum::<u32>() < MAX_PIXELS);
    }
}
