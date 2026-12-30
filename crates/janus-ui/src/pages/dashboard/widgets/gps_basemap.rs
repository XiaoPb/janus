//! Embedded public-domain Natural Earth land polygons. The drawing range is
//! longitude-unwrapped and geographic; clipping is local, never a tile query.
use std::sync::OnceLock;

const REGIONAL: &[u8] = include_bytes!("gps_map_data/ne_50m_land.bin");
const OVERVIEW: &[u8] = include_bytes!("gps_map_data/ne_110m_land.bin");
pub(super) type Geo = (f64, f64);
const QUANT: f64 = 100_000.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rect {
    pub left: f64,
    pub right: f64,
    pub bottom: f64,
    pub top: f64,
}
impl Rect {
    pub fn new(left: f64, right: f64, bottom: f64, top: f64) -> Self {
        Self {
            left,
            right,
            bottom,
            top,
        }
    }
    pub fn contains(self, (x, y): Geo) -> bool {
        x >= self.left && x <= self.right && y >= self.bottom && y <= self.top
    }
    fn intersects(self, other: Self, shift: f64) -> bool {
        self.right >= other.left + shift
            && self.left <= other.right + shift
            && self.top >= other.bottom
            && self.bottom <= other.top
    }
    pub fn screen(self, (x, y): Geo, width: f32, height: f32) -> (f32, f32) {
        (
            ((x - self.left) / (self.right - self.left)) as f32 * width,
            ((self.top - y) / (self.top - self.bottom)) as f32 * height,
        )
    }
}
#[derive(Clone, Debug)]
struct Ring {
    bounds: Rect,
    points: Vec<Geo>,
}
type Land = Vec<Vec<Ring>>;
fn decode(bytes: &[u8]) -> Option<Land> {
    if bytes.get(..4)? != b"NEL1" {
        return None;
    }
    let mut data = bytes.get(4..)?;
    fn read_u32(data: &mut &[u8]) -> Option<u32> {
        let (a, b) = data.split_at_checked(4)?;
        *data = b;
        Some(u32::from_le_bytes(a.try_into().ok()?))
    }
    let count = usize::try_from(read_u32(&mut data)?).ok()?;
    // Bounds derived from the two vendored datasets; guard accidental
    // truncation/corruption without reserving based on unchecked counts.
    if count > 2000 || count == 0 {
        return None;
    }
    let mut land = Vec::with_capacity(count);
    for _ in 0..count {
        let rings = usize::try_from(read_u32(&mut data)?).ok()?;
        if rings == 0 || rings > 128 {
            return None;
        }
        let mut polygon = Vec::with_capacity(rings);
        for _ in 0..rings {
            let n = usize::try_from(read_u32(&mut data)?).ok()?;
            if !(3..=100_000).contains(&n) || n > data.len() / 8 {
                return None;
            }
            let mut points = Vec::with_capacity(n);
            let mut bounds = Rect::new(180., -180., 90., -90.);
            for _ in 0..n {
                let x = f64::from(read_u32(&mut data)? as i32) / QUANT;
                let y = f64::from(read_u32(&mut data)? as i32) / QUANT;
                if !(-180. ..=180.).contains(&x) || !(-90. ..=90.).contains(&y) {
                    return None;
                }
                bounds.left = bounds.left.min(x);
                bounds.right = bounds.right.max(x);
                bounds.bottom = bounds.bottom.min(y);
                bounds.top = bounds.top.max(y);
                points.push((x, y));
            }
            polygon.push(Ring { bounds, points });
        }
        land.push(polygon);
    }
    data.is_empty().then_some(land)
}
fn dataset(regional: bool) -> Option<&'static Land> {
    static LOW: OnceLock<Option<Land>> = OnceLock::new();
    static MEDIUM: OnceLock<Option<Land>> = OnceLock::new();
    if regional {
        MEDIUM.get_or_init(|| decode(REGIONAL)).as_ref()
    } else {
        LOW.get_or_init(|| decode(OVERVIEW)).as_ref()
    }
}

/// Fit local geographic context, preserving north-up and approximate
/// equirectangular aspect. For very broad or repeated-world tracks, use an
/// explicit canonical overview rather than painting unbounded world copies.
#[derive(Clone, Copy, Debug)]
pub(super) struct Viewport {
    pub rect: Rect,
    pub wrapped_world: bool,
    pub regional: bool,
}
impl Viewport {
    fn world() -> Self {
        Self {
            rect: Rect::new(-180., 180., -90., 90.),
            wrapped_world: true,
            regional: false,
        }
    }
    pub fn fit(points: &[Geo], width: f32, height: f32, context: bool) -> Self {
        if points.is_empty() || width <= 0. || height <= 0. {
            return Self::world();
        }
        let first = points[0];
        let bounds = points.iter().fold(
            Rect::new(first.0, first.0, first.1, first.1),
            |b, &(x, y)| Rect::new(b.left.min(x), b.right.max(x), b.bottom.min(y), b.top.max(y)),
        );
        let center_lon = (bounds.left + bounds.right) * 0.5;
        let center_lat = (bounds.bottom + bounds.top) * 0.5;
        let lon_factor = center_lat.to_radians().cos().max(0.05);
        let lon_span = bounds.right - bounds.left;
        let lat_span = bounds.top - bounds.bottom;
        // Tiny tracks retain a detailed local view, with a separate regional
        // context when space permits. Regional traces get enough coastline.
        let min_span = if context || lon_span.max(lat_span) >= 0.15 {
            1.
        } else {
            0.005
        };
        let aspect = f64::from(width) / f64::from(height);
        let mut h = (lat_span * 1.2).max(min_span * 0.65);
        let mut w = (lon_span * 1.2).max(min_span);
        if w * lon_factor / h < aspect {
            w = h * aspect / lon_factor;
        } else {
            h = w * lon_factor / aspect;
        }
        if lon_span >= 360. || w >= 360. || h >= 180. {
            return Self::world();
        }
        let bottom = (center_lat - h / 2.).clamp(-90., 90. - h);
        Self {
            rect: Rect::new(center_lon - w / 2., center_lon + w / 2., bottom, bottom + h),
            wrapped_world: false,
            regional: w.max(h) <= 45.,
        }
    }
    /// Keep the canonical equirectangular world at 2:1 even when the
    /// dashboard card is wide or tall. A local view already fits its aspect.
    /// All geometry, including track markers, must use this same box.
    pub fn plot_box(self, width: f32, height: f32) -> (f32, f32, f32, f32) {
        let width = width.max(0.);
        let height = height.max(0.);
        if !self.wrapped_world {
            return (0., 0., width, height);
        }
        let map_w = width.min(height * 2.);
        let map_h = map_w * 0.5;
        ((width - map_w) * 0.5, (height - map_h) * 0.5, map_w, map_h)
    }
    pub fn local_detail(self) -> bool {
        (self.rect.right - self.rect.left).max(self.rect.top - self.rect.bottom) < 0.15
    }
    pub fn map_point(self, (lon, lat): Geo) -> Geo {
        if self.wrapped_world {
            ((lon + 180.).rem_euclid(360.) - 180., lat)
        } else {
            (lon, lat)
        }
    }
    /// Clip actual track segments, duplicating only the adjacent date-line
    /// portion when a canonical world view needs seam wrapping.
    pub fn segment(self, a: Geo, b: Geo) -> Vec<(Geo, Geo)> {
        if !self.wrapped_world {
            return clip_segment(self.rect, a, b).into_iter().collect();
        }
        let a_lon = self.map_point(a).0;
        let delta = b.0 - a.0;
        let a = (a_lon, a.1);
        let b = (a_lon + delta, b.1);
        [-360., 0., 360.]
            .into_iter()
            .filter_map(|s| clip_segment(self.rect, (a.0 + s, a.1), (b.0 + s, b.1)))
            .collect()
    }
}
/// Liang-Barsky clipping, including crossing segments with both endpoints
/// outside the viewport. Coordinates remain geographic until projection.
pub(super) fn clip_segment(r: Rect, a: Geo, b: Geo) -> Option<(Geo, Geo)> {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let mut enter = 0_f64;
    let mut exit = 1_f64;
    for (p, q) in [
        (-dx, a.0 - r.left),
        (dx, r.right - a.0),
        (-dy, a.1 - r.bottom),
        (dy, r.top - a.1),
    ] {
        if p == 0. {
            if q < 0. {
                return None;
            }
        } else {
            let fraction = q / p;
            if p < 0. {
                enter = enter.max(fraction);
            } else {
                exit = exit.min(fraction);
            }
            if enter > exit {
                return None;
            }
        }
    }
    let at = |t: f64| {
        (
            (a.0 + t * dx).clamp(r.left, r.right),
            (a.1 + t * dy).clamp(r.bottom, r.top),
        )
    };
    Some((at(enter), at(exit)))
}

fn clip_ring(rect: Rect, points: &[Geo], shift: f64) -> Vec<Geo> {
    let mut input = points
        .iter()
        .map(|&(x, y)| (x + shift, y))
        .collect::<Vec<_>>();
    // Sutherland-Hodgman against convex geographic viewport. Polygon rings
    // retain winding, including holes, for the combined fill path.
    for edge in 0..4 {
        let inside = |p: Geo| match edge {
            0 => p.0 >= rect.left,
            1 => p.0 <= rect.right,
            2 => p.1 >= rect.bottom,
            _ => p.1 <= rect.top,
        };
        let intersect = |a: Geo, b: Geo| -> Geo {
            if edge < 2 {
                let x = if edge == 0 { rect.left } else { rect.right };
                let f = (x - a.0) / (b.0 - a.0);
                (x, a.1 + (b.1 - a.1) * f)
            } else {
                let y = if edge == 2 { rect.bottom } else { rect.top };
                let f = (y - a.1) / (b.1 - a.1);
                (a.0 + (b.0 - a.0) * f, y)
            }
        };
        let Some(mut prev) = input.last().copied() else {
            return Vec::new();
        };
        let mut output = Vec::with_capacity(input.len());
        for &curr in &input {
            match (inside(prev), inside(curr)) {
                (true, true) => output.push(curr),
                (true, false) => output.push(intersect(prev, curr)),
                (false, true) => {
                    output.push(intersect(prev, curr));
                    output.push(curr);
                }
                (false, false) => {}
            }
            prev = curr;
        }
        input = output;
    }
    input
}
#[derive(Default)]
pub(super) struct VisibleLand {
    pub polygons: Vec<Vec<Vec<Geo>>>,
    pub coast: Vec<(Geo, Geo)>,
}
impl VisibleLand {
    /// At most two adjacent world copies intersect any non-world viewport.
    /// Cull polygons by bounds before clipping their rings.
    pub fn collect(view: Viewport) -> Self {
        let Some(land) = dataset(view.regional) else {
            return Self::default();
        };
        let r = view.rect;
        let center = (r.left + r.right) * 0.5;
        let world_shift = (center / 360.).round() * 360.;
        let mut visible = Self::default();
        for shift in [world_shift - 360., world_shift, world_shift + 360.] {
            if view.wrapped_world && shift != 0. {
                continue;
            }
            for polygon in land {
                if !polygon.iter().any(|ring| r.intersects(ring.bounds, shift)) {
                    continue;
                }
                let mut clipped = Vec::new();
                for ring in polygon {
                    if !r.intersects(ring.bounds, shift) {
                        continue;
                    }
                    let points = clip_ring(r, &ring.points, shift);
                    if points.len() >= 3 {
                        clipped.push(points);
                    }
                    for i in 0..ring.points.len() {
                        let a = ring.points[i];
                        let b = ring.points[(i + 1) % ring.points.len()];
                        // SHP seam closure and Antarctica's bottom edge
                        // are not physical coastlines.
                        if (a.0.abs() == 180. && b.0.abs() == 180.) || (a.1 == -90. && b.1 == -90.)
                        {
                            continue;
                        }
                        if let Some((a, b)) =
                            clip_segment(r, (a.0 + shift, a.1), (b.0 + shift, b.1))
                        {
                            if a != b {
                                visible.coast.push((a, b));
                            }
                        }
                    }
                }
                if !clipped.is_empty() {
                    visible.polygons.push(clipped);
                }
            }
        }
        visible
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vendored_payloads_valid_and_regional_coast_visible() {
        assert_eq!(dataset(false).unwrap().len(), 127);
        assert_eq!(dataset(true).unwrap().len(), 1420);
        assert!(decode(b"NEL1").is_none());
        let v = Viewport::fit(&[(-122.68, 37.58), (-122.12, 38.02)], 240., 150., false);
        let land = VisibleLand::collect(v);
        assert!(v.regional && !land.polygons.is_empty() && !land.coast.is_empty());
    }
    #[test]
    fn viewport_clipping_and_enclosed_polygon() {
        let r = Rect::new(-1., 1., -1., 1.);
        assert_eq!(
            clip_segment(r, (-2., 0.), (2., 0.)),
            Some(((-1., 0.), (1., 0.)))
        );
        assert_eq!(clip_segment(r, (-2., 2.), (2., 2.)), None);
        let clipped = clip_ring(r, &[(-2., -2.), (-2., 2.), (2., 2.), (2., -2.)], 0.);
        assert_eq!(clipped.len(), 4);
        assert!(clipped.iter().all(|p| r.contains(*p)));
    }
    #[test]
    fn dateline_local_and_wrapped_world() {
        let v = Viewport::fit(&[(179.8, 10.), (180.2, 10.2)], 240., 100., false);
        assert!(!v.wrapped_world);
        assert!(v.rect.left < 180. && v.rect.right > 180.);
        assert_eq!(v.segment((179.8, 10.), (180.2, 10.2)).len(), 1);
        let v = Viewport::fit(&[(0., 1.), (361., 2.)], 240., 100., false);
        assert!(v.wrapped_world);
        let pieces = v.segment((179.8, 10.), (180.2, 10.2));
        assert_eq!(pieces.len(), 2);
        assert!(
            pieces
                .iter()
                .all(|(a, b)| v.rect.contains(*a) && v.rect.contains(*b))
        );
        assert!(pieces.iter().all(|(a, b)| (a.0 - b.0).abs() < 1.));
    }
    #[test]
    fn canonical_world_letterboxes_and_uses_equal_degree_scale() {
        let v = Viewport::fit(&[], 400., 100., false);
        assert_eq!(v.plot_box(400., 100.), (100., 0., 200., 100.));
        assert_eq!(v.plot_box(180., 220.), (0., 65., 180., 90.));
        assert_eq!(v.plot_box(200., 100.), (0., 0., 200., 100.));
        let (left, top, w, h) = v.plot_box(400., 100.);
        let project = |p| {
            let (x, y) = v.rect.screen(p, w, h);
            (left + x, top + y)
        };
        let origin = project((0., 0.));
        let east = project((90., 0.));
        let north = project((0., 90.));
        assert_eq!(origin, (200., 50.));
        assert_eq!(east.0 - origin.0, origin.1 - north.1);
        let local = Viewport::fit(&[(113., 23.)], 400., 100., false);
        assert_eq!(local.plot_box(400., 100.), (0., 0., 400., 100.));
    }
    #[test]
    fn empty_stationary_and_polar_views_are_finite() {
        assert!(Viewport::fit(&[], 250., 150., false).wrapped_world);
        for p in [(0., 0.), (180., 90.), (-180., -90.)] {
            let v = Viewport::fit(&[p], 250., 150., false);
            assert!(v.rect.contains(p));
            let screen = v.rect.screen(p, 250., 150.);
            assert!(screen.0.is_finite() && screen.1.is_finite());
        }
    }
}
