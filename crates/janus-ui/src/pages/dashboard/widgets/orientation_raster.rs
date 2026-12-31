//! Deterministic bounded depth raster for orientation meshes. Orthographic
//! polygon scanlines interpolate actual camera depth (including concave
//! polygons) rather than sorting whole faces by their average depth, which is
//! incorrect where the watch's glass, crown and sensors overlap.
use crate::pages::dashboard::orientation_model::{self, Face, Vec3};
#[cfg(test)]
use std::collections::{BTreeMap, HashMap};
// Normal cards use at most 320 samples; the larger allocation is only
// reached when the orientation widget is explicitly opened on its own.
pub(super) const MAX_SIDE: usize = 640;
/// Fixed right-handed orthographic camera viewing physical models from
/// +X/-Y/+Z. At zero pose +Y (twelve) and +Z (top) point up, while +X
/// (crown) points right. Mesh guides share this exact camera; the legacy
/// cube/compass cameras and all quaternion/physical data are unchanged.
pub(super) fn mesh_project([x, y, z]: Vec3) -> (f64, f64, f64) {
    let a = std::f64::consts::FRAC_1_SQRT_2;
    let b = 1. / 6f64.sqrt();
    let c = 1. / 3f64.sqrt();
    ((x + y) * a, (-x + y + 2. * z) * b, (x - y + z) * c)
}
const CLEAR: u32 = u32::MAX;
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rect {
    pub x0: usize,
    pub x1: usize,
    pub y0: usize,
    pub y1: usize,
}
#[derive(Debug)]
pub(super) struct Raster {
    side: usize,
    pixels: Vec<u32>,
}
impl Raster {
    /// GPUI RenderImage expects BGRA bytes. Keep the same visibility mask and
    /// color from the depth raster, with an RGB-only one-pixel border outside
    /// the silhouette. GPUI filters the image using straight alpha; extending
    /// neighboring colors only into transparent texels avoids a dark fringe
    /// without making a single extra pixel opaque.
    pub(super) fn bgra_image(&self) -> image::RgbaImage {
        let bgra = |p: u32, a: u8| [p as u8, (p >> 8) as u8, (p >> 16) as u8, a];
        let mut bytes = self
            .pixels
            .iter()
            .flat_map(|&p| if p == CLEAR { [0; 4] } else { bgra(p, 255) })
            .collect::<Vec<_>>();
        let side = self.side;
        // All actual geometry remains identical. Write only color (alpha=0)
        // on clear neighbors, including diagonals used by bilinear filtering.
        for y in 0..side {
            for x in 0..side {
                let p = self.pixels[y * side + x];
                if p == CLEAR {
                    continue;
                }
                let color = bgra(p, 0);
                for ny in y.saturating_sub(1)..=(y + 1).min(side - 1) {
                    let start = ny * side + x.saturating_sub(1);
                    let end = ny * side + (x + 1).min(side - 1);
                    for n in start..=end {
                        if self.pixels[n] == CLEAR {
                            bytes[n * 4..n * 4 + 4].copy_from_slice(&color);
                        }
                    }
                }
            }
        }
        image::RgbaImage::from_raw(side as u32, side as u32, bytes)
            .expect("bounded square raster has an exact BGRA byte count")
    }

    // Retain independent geometry coverage tests for the original scanline
    // rectangle partition; it is no longer used for runtime paint.
    #[cfg(test)]
    fn rectangles(&self) -> BTreeMap<u32, Vec<Rect>> {
        let mut out: BTreeMap<u32, Vec<Rect>> = BTreeMap::new();
        let mut prior = HashMap::<(u32, usize, usize), usize>::new();
        for y in 0..self.side {
            let mut row = HashMap::new();
            let mut x = 0;
            while x < self.side {
                let color = self.pixels[y * self.side + x];
                let start = x;
                x += 1;
                while x < self.side && self.pixels[y * self.side + x] == color {
                    x += 1;
                }
                if color == CLEAR {
                    continue;
                }
                let key = (color, start, x);
                let rects = out.entry(color).or_default();
                let index = if let Some(&i) = prior.get(&key) {
                    rects[i].y1 = y + 1;
                    i
                } else {
                    let i = rects.len();
                    rects.push(Rect {
                        x0: start,
                        x1: x,
                        y0: y,
                        y1: y + 1,
                    });
                    i
                };
                row.insert(key, index);
            }
            prior = row;
        }
        out
    }
}
/// Input points have already undergone the same world-to-camera projection
/// as the original orientation cube. Each face is scanned at pixel centers;
/// only the closest actual surface contributes color at any pixel.
#[cfg(test)]
pub(super) fn rasterize(
    points: &[Vec3],
    faces: &[Face],
    side: usize,
    closed: bool,
    color: impl Fn(u8, f64) -> u32,
) -> Option<Raster> {
    rasterize_lit(points, faces, side, closed, None, color)
}

/// Authored vertex-normal illumination indexed by polygon corner. The
/// values are transformed once per mesh, independent of the screen raster.
pub(super) struct CornerLight<'a> {
    pub(super) values: Vec<f64>,
    pub(super) indices: &'a [Vec<u16>],
}
// Quantized illumination keeps the output grouped by material and a bounded
// number of colors, avoiding a separate GPUI path for each interpolated
// pixel while preserving smooth curved-surface transitions.
const LIGHT_LEVELS: usize = 128;
pub(super) fn rasterize_lit(
    points: &[Vec3],
    faces: &[Face],
    side: usize,
    closed: bool,
    lighting: Option<&CornerLight<'_>>,
    color: impl Fn(u8, f64) -> u32,
) -> Option<Raster> {
    if side == 0 || side > MAX_SIDE || points.iter().flatten().any(|x| !x.is_finite()) {
        return None;
    }
    if let Some(l) = lighting {
        if l.indices.len() != faces.len()
            || l.values
                .iter()
                .any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
        {
            return None;
        }
    }
    let lut = lighting.map(|_| {
        std::array::from_fn::<_, { orientation_model::MATERIAL_COUNT }, _>(|material| {
            std::array::from_fn::<_, { LIGHT_LEVELS + 1 }, _>(|level| {
                color(material as u8, level as f64 / LIGHT_LEVELS as f64) & 0xffffff
            })
        })
    });
    let span = side as f64;
    let mut pixels = vec![CLEAR; side * side];
    let mut depth = vec![f64::NEG_INFINITY; side * side];
    let mut face_points = Vec::with_capacity(64);
    let mut projected = Vec::with_capacity(64);
    let mut hits = Vec::<(f64, f64, f64)>::with_capacity(64);
    for (face_index, face) in faces.iter().enumerate() {
        face_points.clear();
        for i in &face.indices {
            face_points.push(*points.get(usize::from(*i))?);
        }
        let Some(n) = orientation_model::normal(&face_points) else {
            continue;
        };
        // Mesh projection is orientation-preserving: normal winding and
        // positive camera depth agree. No reflected-normal compensation.
        let mut n = n;
        if n[2].abs() <= 1e-7 || (closed && n[2] < 0.) {
            continue;
        }
        if n[2] < 0. {
            n = n.map(|x| -x);
        }
        let diffuse = (n[0] * 0.28 + n[1] * 0.43 + n[2] * 0.86).clamp(0., 1.);
        let shade = color(face.material, diffuse) & 0xffffff;
        projected.clear();
        let light_indices = lighting.map(|l| &l.indices[face_index]);
        if light_indices.is_some_and(|v| v.len() != face_points.len()) {
            return None;
        }
        for (i, [x, y, z]) in face_points.iter().enumerate() {
            let light = if let Some(l) = lighting {
                *l.values.get(usize::from(l.indices[face_index][i]))?
            } else {
                diffuse
            };
            projected.push([
                span * 0.5 + span * 0.24 * x,
                span * 0.5 - span * 0.24 * y,
                *z,
                light,
            ]);
        }
        // A half-open edge convention avoids double counting vertices;
        // inclusive pixel-center intervals preserve contiguous coplanar joins.
        let min_y = projected.iter().map(|v| v[1]).fold(f64::INFINITY, f64::min);
        let max_y = projected
            .iter()
            .map(|v| v[1])
            .fold(f64::NEG_INFINITY, f64::max);
        let bound = |n: f64| ((n - 0.5).ceil().clamp(0., span)) as usize;
        for y in bound(min_y)..bound(max_y) {
            let sample_y = y as f64 + 0.5;
            hits.clear();
            for (a, b) in projected.iter().zip(projected.iter().cycle().skip(1)) {
                if (a[1] <= sample_y && sample_y < b[1]) || (b[1] <= sample_y && sample_y < a[1]) {
                    let k = (sample_y - a[1]) / (b[1] - a[1]);
                    hits.push((
                        a[0] + k * (b[0] - a[0]),
                        a[2] + k * (b[2] - a[2]),
                        a[3] + k * (b[3] - a[3]),
                    ));
                }
            }
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            for pair in hits.chunks_exact(2) {
                let (x0, z0, l0) = pair[0];
                let (x1, z1, l1) = pair[1];
                if x1 - x0 <= 1e-12 {
                    continue;
                }
                let dz = (z1 - z0) / (x1 - x0);
                let dl = (l1 - l0) / (x1 - x0);
                let colors = lut
                    .as_ref()
                    .and_then(|table| table.get(face.material as usize));
                for x in bound(x0)..bound(x1) {
                    let index = y * side + x;
                    let dx = x as f64 + 0.5 - x0;
                    let z = z0 + dz * dx;
                    if z > depth[index] {
                        depth[index] = z;
                        pixels[index] = colors.map_or(shade, |levels| {
                            let intensity = (l0 + dl * dx).clamp(0., 1.);
                            levels[(intensity * LIGHT_LEVELS as f64).round() as usize]
                        });
                    }
                }
            }
        }
    }
    Some(Raster { side, pixels })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn projected_pose(
        mesh: &orientation_model::Mesh,
        rotation: Vec3,
    ) -> (Vec<Vec3>, CornerLight<'_>) {
        use super::super::math::Quaternion;
        let q = Quaternion::euler_deg(rotation[0], rotation[1], rotation[2]).unwrap();
        let points = mesh
            .vertices()
            .map(|v| {
                let (x, y, z) = mesh_project(q.rotate(v));
                [x, y, z]
            })
            .collect::<Vec<_>>();
        let smooth = mesh.smooth().unwrap();
        let lighting = CornerLight {
            values: smooth
                .directions()
                .map(|v| {
                    let (x, y, z) = mesh_project(q.rotate(v));
                    (x * 0.28 + y * 0.43 + z * 0.86).clamp(0., 1.)
                })
                .collect(),
            indices: &smooth.corners,
        };
        (points, lighting)
    }

    #[test]
    fn authored_smooth_shading_interpolates_without_changing_visibility_or_materials() {
        use std::collections::BTreeSet;
        let mesh = orientation_model::Model::Watch.mesh().unwrap();
        for rotation in [
            [-17.6209, 16.6209, 160.559],
            [15.4993, -15.1776, 0.],
            [-17.0414, -19.8827, 0.],
            [0., 0., 0.],
            [180., 0., 0.],
        ] {
            let (points, lighting) = projected_pose(&mesh, rotation);
            let shade = |m: u8, light: f64| {
                (u32::from(m) << 8) | ((light * LIGHT_LEVELS as f64).round() as u32)
            };
            let flat = rasterize(&points, mesh.faces(), 320, true, shade).unwrap();
            let smooth =
                rasterize_lit(&points, mesh.faces(), 320, true, Some(&lighting), shade).unwrap();
            let oracle = rasterize_lit(
                &points,
                mesh.faces(),
                320,
                false,
                Some(&lighting),
                |m, _| m as u32,
            )
            .unwrap();
            let role = |x: u32| if x == CLEAR { CLEAR } else { x >> 8 };
            assert!(
                flat.pixels
                    .iter()
                    .zip(&smooth.pixels)
                    .all(|(&a, &b)| role(a) == role(b)),
                "shading must never change closest geometry"
            );
            assert!(
                smooth
                    .pixels
                    .iter()
                    .zip(&oracle.pixels)
                    .all(|(&a, &b)| role(a) == b),
                "smooth lighting must preserve the two-sided geometry oracle"
            );
            let differing = flat
                .pixels
                .iter()
                .zip(&smooth.pixels)
                .filter(|(a, b)| a != b)
                .count();
            assert!(
                differing > 300,
                "expected actual visible shading interpolation for {rotation:?}"
            );
            assert!(
                smooth
                    .pixels
                    .iter()
                    .filter(|&&p| role(p) == 1)
                    .copied()
                    .collect::<BTreeSet<_>>()
                    .len()
                    > 10
            );
        }
    }

    // Optional exact-pixel visual assets for development, omitted by normal CI.
    // Raster output and color function are the actual production path.
    #[test]
    #[ignore = "local rendered geometry and timing fixture"]
    fn smooth_watch_visual_and_timing_fixture() {
        use super::super::pose_color;
        use std::{path::PathBuf, time::Instant};
        let mesh = orientation_model::Model::Watch.mesh().unwrap();
        let dir = emit_dir();
        let shade = |m, light| pose_color(m, light, 0x1356b0);
        let angles = [
            [-17.0414, -19.8827, 0.],
            [15.4993, -15.1776, 0.],
            [180., 0., 0.],
            [0., 0., 0.],
        ];
        for (index, rotation) in angles.into_iter().enumerate() {
            let (points, lighting) = projected_pose(&mesh, rotation);
            let flat = rasterize(&points, mesh.faces(), 640, true, shade).unwrap();
            let smooth =
                rasterize_lit(&points, mesh.faces(), 640, true, Some(&lighting), shade).unwrap();
            let rgb = |p: u32, background: u32| {
                let p = if p == CLEAR { background } else { p };
                image::Rgb([(p >> 16) as u8, (p >> 8) as u8, p as u8])
            };
            if let Some(dir) = &dir {
                let image = image::RgbImage::from_fn(1280, 1280, |x, y| {
                    let r = if x < 640 { &flat } else { &smooth };
                    rgb(
                        r.pixels[(y as usize % 640) * 640 + x as usize % 640],
                        if y < 640 { 0xe6eaf0 } else { 0x292e35 },
                    )
                });
                image
                    .save(dir.join(format!("janus-smooth-compare-{index}.png")))
                    .unwrap();
            }
        }
        for size in [320, 640] {
            let mut elapsed = Vec::new();
            for i in 0..36 {
                let now = Instant::now();
                let (points, lighting) =
                    projected_pose(&mesh, [i as f64 * 10., 18., i as f64 * 7.]);
                let r = rasterize_lit(&points, mesh.faces(), size, true, Some(&lighting), shade)
                    .unwrap();
                let image = r.bgra_image();
                assert_eq!(image.as_raw().len(), size * size * 4);
                std::hint::black_box(image);
                elapsed.push(now.elapsed().as_secs_f64() * 1000.);
            }
            elapsed.sort_by(f64::total_cmp);
            eprintln!(
                "Smooth watch {size} px: projection/raster/BGRA tile p50 {:.3} ms, p95 {:.3} ms, max {:.3} ms; one image draw, {} bytes",
                elapsed[18],
                elapsed[34],
                elapsed[35],
                size * size * 4
            );
        }
        fn emit_dir() -> Option<PathBuf> {
            let dir = PathBuf::from(std::env::var_os("JANUS_ORIENTATION_PREVIEW_DIR")?);
            dir.is_dir().then_some(dir)
        }
    }

    #[test]
    fn bgra_texture_preserves_depth_raster_and_extends_only_transparent_rgb() {
        let mut pixels = vec![CLEAR; 25];
        pixels[12] = 0x123456;
        let r = Raster { side: 5, pixels };
        let image = r.bgra_image();
        assert_eq!(image.dimensions(), (5, 5));
        assert_eq!(image.get_pixel(2, 2).0, [0x56, 0x34, 0x12, 255]);
        // Adjacent texels use the sole edge's RGB but keep alpha zero.
        for y in 0..5 {
            for x in 0..5 {
                let p = image.get_pixel(x, y).0;
                if (x, y) != (2, 2) {
                    assert_eq!(p[3], 0);
                    if (1..=3).contains(&x) && (1..=3).contains(&y) {
                        assert_eq!(p, [0x56, 0x34, 0x12, 0]);
                    } else {
                        assert_eq!(p, [0; 4]);
                    }
                }
            }
        }
        let adjacent = Raster {
            side: 2,
            pixels: vec![0xff0000, 0x0000ff, CLEAR, 0x11ff44],
        };
        let image = adjacent.bgra_image();
        assert_eq!(image.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 1).0, [0x44, 0xff, 0x11, 255]);
        assert_eq!(image.get_pixel(0, 1).0[3], 0);
    }

    #[test]
    fn exact_depth_masks_crossing_large_polygon_regardless_of_face_order() {
        let points = [
            [-1.5, -1., 0.],
            [1.5, -1., 0.],
            [1.5, 1., 0.],
            [-1.5, 1., 0.],
            [-1., -0.5, -0.5],
            [1., -0.5, 0.5],
            [1., 0.5, 0.5],
            [-1., 0.5, -0.5],
        ];
        let mut faces = vec![
            Face {
                indices: vec![0, 1, 2, 3],
                material: 1,
            },
            Face {
                indices: vec![4, 5, 6, 7],
                material: 2,
            },
        ];
        let first = rasterize(&points, &faces, 100, true, |m, _| m as u32).unwrap();
        assert_eq!(first.pixels[50 * 100 + 35], 1);
        assert_eq!(first.pixels[50 * 100 + 65], 2);
        faces.reverse();
        let second = rasterize(&points, &faces, 100, true, |m, _| m as u32).unwrap();
        assert_eq!(first.pixels, second.pixels);
    }
    #[test]
    fn concave_polygon_has_empty_cutout_and_rectangles_reproduce_exact_pixels() {
        let points = [
            [-1.4, -1.4, 0.],
            [1.4, -1.4, 0.],
            [1.4, -0.2, 0.],
            [-0.2, -0.2, 0.],
            [-0.2, 1.4, 0.],
            [-1.4, 1.4, 0.],
        ];
        let face = Face {
            indices: (0..6).collect(),
            material: 1,
        };
        let r = rasterize(&points, &[face], 100, false, |m, _| m as u32).unwrap();
        assert_eq!(r.pixels[30 * 100 + 70], CLEAR);
        assert_eq!(r.pixels[70 * 100 + 70], 1);
        assert_eq!(r.pixels[30 * 100 + 30], 1);
        let mut reconstructed = vec![CLEAR; 10000];
        for (color, rs) in r.rectangles() {
            for rect in rs {
                for y in rect.y0..rect.y1 {
                    for x in rect.x0..rect.x1 {
                        reconstructed[y * 100 + x] = color;
                    }
                }
            }
        }
        assert_eq!(reconstructed, r.pixels);
    }
    #[test]
    fn closed_watch_winding_matches_two_sided_depth_oracle_at_oblique_live_angles() {
        use super::super::math::Quaternion;
        use crate::pages::dashboard::orientation_model::Model;
        let mesh = Model::Watch.mesh().unwrap();
        // Recorded live screenshot angles where rear ceramic edges seemed to
        // cross the FRONT-facing side of the case.
        for rotation in [
            [-20.2204, 15.9232, 313.2],
            [-20.2019, 15.8751, 0.],
            [-17.6209, 16.6209, 160.559],
            [15.5066, -15.2, 262.8],
            [15.4993, -15.1776, 0.],
            [12.3733, -15.9465, 98.178],
        ] {
            let q = Quaternion::euler_deg(rotation[0], rotation[1], rotation[2]).unwrap();
            let points = mesh
                .vertices()
                .map(|v| {
                    let (x, y, z) = mesh_project(q.rotate(v));
                    [x, y, z]
                })
                .collect::<Vec<_>>();
            let closed = rasterize(&points, mesh.faces(), 320, true, |m, _| m as u32).unwrap();
            let reference = rasterize(&points, mesh.faces(), 320, false, |m, _| m as u32).unwrap();
            assert_eq!(
                closed
                    .pixels
                    .iter()
                    .zip(&reference.pixels)
                    .filter(|(a, b)| a != b)
                    .count(),
                0,
                "angle {rotation:?}"
            );
        }
    }
    #[test]
    fn mesh_projection_preserves_handedness_and_digital_face_order() {
        use super::super::math::Quaternion;
        // Zero attitude: physical normals and the mesh's guides must use
        // an above-front camera, not an upside-down or reflected view.
        let (xx, _, x_depth) = mesh_project([1., 0., 0.]);
        let (_, yy, y_depth) = mesh_project([0., 1., 0.]);
        let (_, zz, z_depth) = mesh_project([0., 0., 1.]);
        assert!(xx > 0. && yy > 0. && zz > 0.);
        assert!(x_depth > 0. && y_depth < 0. && z_depth > 0.);
        // Positive screen right 脳 positive screen up points towards the
        // viewer (positive depth): this must remain true for every pose.
        for angles in [[0., 0., 0.], [17., -25., 33.], [90., 60., -120.]] {
            let q = Quaternion::euler_deg(angles[0], angles[1], angles[2]).unwrap();
            let axes = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].map(|v| {
                let (x, y, z) = mesh_project(q.rotate(v));
                [x, y, z]
            });
            let [a, b, c] = axes;
            let cross = [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ];
            assert!(cross.into_iter().zip(c).map(|(p, q)| p * q).sum::<f64>() > 0.9999);
        }
        // Direct front view, screen axes aligned to local +X/+Y. The upper
        // lime panel and dark hour numerals must be above the blue panel.
        let mesh = orientation_model::Model::Watch.mesh().unwrap();
        let points = mesh.vertices().collect::<Vec<_>>();
        let raster = rasterize(&points, mesh.faces(), 640, true, |m, _| m as u32).unwrap();
        let centroid = |role| {
            let coords = raster
                .pixels
                .iter()
                .enumerate()
                .filter(|&(_, &p)| p == role)
                .map(|(i, _)| i / 640)
                .collect::<Vec<_>>();
            assert!(!coords.is_empty());
            coords.iter().sum::<usize>() / coords.len()
        };
        assert!(centroid(8) < centroid(9));
        assert!(centroid(10) < centroid(5));
        // At the hour glyphs' middle row, the left-to-right run pattern is
        // 1, 0-left, 0-right. The 0's inner gap is larger than the inter-digit
        // gap; the reversed/reflective pattern would invert that ordering.
        let mut upper_rows = raster
            .pixels
            .iter()
            .enumerate()
            .filter(|&(_, &p)| p == 8)
            .map(|(i, _)| i / 640);
        let first = upper_rows.next().unwrap();
        let last = upper_rows.last().unwrap();
        let row = first + ((last - first) * 53) / 100;
        let mut runs = Vec::<(usize, usize)>::new();
        for x in 0..640 {
            if raster.pixels[row * 640 + x] == 10 {
                if let Some(last) = runs.last_mut().filter(|r| r.1 + 1 == x) {
                    last.1 = x;
                } else {
                    runs.push((x, x));
                }
            }
        }
        assert_eq!(runs.len(), 3, "digital row {row}: {runs:?}");
        assert!(runs[2].0 - runs[1].1 > runs[1].0 - runs[0].1);
    }
    #[test]
    fn watch_back_has_no_digital_face_bleed_and_all_views_are_bounded() {
        use super::super::math::Quaternion;
        use crate::pages::dashboard::orientation_model::Model;
        let mesh = Model::Watch.mesh().unwrap();
        for angles in [
            [0., 0., 0.],
            [25., 30., 0.],
            [60., 30., 10.],
            [180., 0., 0.],
            [0., -75., 0.],
            [135., 75., 30.],
        ] {
            let q = Quaternion::euler_deg(angles[0], angles[1], angles[2]).unwrap();
            let points = mesh
                .vertices()
                .map(|v| {
                    let (x, y, z) = mesh_project(q.rotate(v));
                    [x, y, z]
                })
                .collect::<Vec<_>>();
            let r = rasterize(&points, mesh.faces(), 128, true, |m, _| m as u32).unwrap();
            assert!(r.pixels.iter().filter(|&&x| x != CLEAR).count() > 500);
            // Front digital face (5,8,9,10) and back optics (6) are different
            // materials. On the front/back views the invisible side must
            // never leak through the case as the painter previously did.
            if angles == [0., 0., 0.] {
                for role in [5, 8, 9, 10, 11] {
                    assert!(r.pixels.contains(&role));
                }
                assert!(!r.pixels.contains(&6));
            }
            if angles == [180., 0., 0.] {
                assert!(r.pixels.contains(&6));
                for role in [5, 8, 9, 10] {
                    assert!(
                        !r.pixels.contains(&role),
                        "back view leaked face role {role}"
                    );
                }
            }
            assert!(r.pixels[..128].iter().all(|&x| x == CLEAR));
            assert!(r.pixels[(127 * 128)..].iter().all(|&x| x == CLEAR));
            assert!(r.rectangles().values().map(Vec::len).sum::<usize>() < r.pixels.len());
        }
        assert!(rasterize(&[], &[], MAX_SIDE + 1, false, |_, _| 0).is_none());
    }
}
