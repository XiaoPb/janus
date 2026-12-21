//! Toolbox-only curved bevel. Eight non-overlapping perimeter tiles share one
//! rounded-rectangle signed distance field; image pixels are sampled off-thread.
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    image: usize,
    rect: [i32; 4],
    viewport: [i32; 2],
    dpi: u32,
    radius: u32,
    highlight: u32,
    surface: u32,
    dark: bool,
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
                    let fade = (1. - u).powf(1.3);
                    let orientation = 0.45 + 0.55 * n[1].abs().powf(1.6);
                    let shift = (11. + 9. * n[1].abs()) * dpi * fade;
                    let sx = (ox as f32 + p[0] + n[0] * shift - bx) * scale_x - 0.5;
                    let sy = (oy as f32 + p[1] + n[1] * shift - by) * scale_y - 0.5;
                    // Sample the existing original image at a low radius, not
                    // the heavily frosted and desaturated card background.
                    let dx = 1.2 * dpi * scale_x;
                    let dy = 1.2 * dpi * scale_y;
                    let taps = [
                        sample(data, sw, sh, sx - dx, sy - dy),
                        sample(data, sw, sh, sx + dx, sy - dy),
                        sample(data, sw, sh, sx - dx, sy + dy),
                        sample(data, sw, sh, sx + dx, sy + dy),
                    ];
                    let s: [f32; 4] =
                        std::array::from_fn(|i| taps.iter().map(|v| v[i]).sum::<f32>() * 0.25);
                    let reflect = (0.08 + 0.16 * orientation) * (-inward / (0.75 * dpi)).exp();
                    let alpha = coverage * fade * (0.62 + 0.38 * orientation) * (s[3] / 255.);
                    let out = std::array::from_fn(|i| {
                        if i == 3 {
                            (alpha * 255.).round() as u8
                        } else {
                            let base = ((key.surface >> (8 * i)) & 255) as f32;
                            let colored = if key.dark {
                                s[i] * 0.62 + base * 0.12
                            } else {
                                s[i] * 0.62 + base * 0.38
                            };
                            (colored * (1. - reflect) + light[i] * reflect)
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
    texture: Arc<RenderImage>,
    radius: Pixels,
    highlight: u32,
    surface: u32,
    dark: bool,
) {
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
        surface,
        dark,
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
            {
                if e.slot.0 == slot.0 {
                    if let Some((_, tiles)) = e.ready {
                        for tile in tiles.iter() {
                            let _ = window.drop_image(tile.image.clone());
                        }
                    }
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
                                if e.desired == key {
                                    if let Some(tiles) = result {
                                        e.ready = Some((key, tiles));
                                    }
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
    texture: Arc<RenderImage>,
    radius: Pixels,
    highlight: u32,
    surface: u32,
    dark: bool,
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
                    paint(
                        slot,
                        bounds,
                        window,
                        cx,
                        texture.clone(),
                        radius,
                        highlight,
                        surface,
                        dark,
                    )
                },
            )
            .size_full(),
        )
}
#[cfg(test)]
mod tests {
    use super::*;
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
            surface: 0x222222,
            dark: true,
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
