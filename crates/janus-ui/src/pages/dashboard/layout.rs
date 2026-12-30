//! Desktop coordinates are authoritative. Projection and drag previews are copies.
use super::*;
use crate::ui::grid::{Columns, Grid};
use serde::{Deserialize, Serialize};

pub(super) const TRACKS: u32 = 24;
pub(super) const BOTTOM: u32 = 4096;
pub(super) const STEP: f32 = control::FORM + space::SM;

impl Widget {
    // Three rows leave only 54 px below the header. Four fit a compact
    // gauge/table; five leave 82 px for the trend after toolbar and X axis.
    // Heatmaps reserve 80 px for labels plus at least 64 px for the map.
    pub(super) fn min_rows(&self) -> u32 {
        match self.kind {
            Kind::Latest | Kind::Table | Kind::Gauge => 4,
            Kind::Bits if self.indicator.is_some() => 4,
            Kind::Bits | Kind::Stats | Kind::Trend => 5,
            Kind::Heatmap | Kind::Xy | Kind::Spectrum | Kind::Compass => 6,
            Kind::NumberRows => 4 + self.series.len().saturating_sub(1) as u32,
            Kind::Orientation3 | Kind::Motion6 => 8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}
impl Rect {
    pub fn valid(self) -> bool {
        self.w > 0
            && self.h > 0
            && self.w <= TRACKS
            && self.h <= BOTTOM
            && self.x <= TRACKS - self.w
            && self.y <= BOTTOM - self.h
    }
    fn overlaps(self, b: Self) -> bool {
        self.x < b.x + b.w && b.x < self.x + self.w && self.y < b.y + b.h && b.y < self.y + self.h
    }
    pub fn height(self) -> f32 {
        self.h as f32 * STEP - space::SM
    }
}
pub(super) type Areas = Vec<(u32, Rect)>;
pub(super) fn valid(items: &[(u32, Rect)]) -> bool {
    items
        .iter()
        .enumerate()
        .all(|(i, (id, r))| r.valid() && items[..i].iter().all(|(k, s)| id != k && !r.overlaps(*s)))
}
pub(super) fn place(original: &[(u32, Rect)], target: u32, rect: Rect) -> Option<Areas> {
    if !rect.valid() || !valid(original) {
        return None;
    }
    let mut out = vec![(target, rect)];
    let mut rest = original.to_vec();
    rest.sort_by_key(|(id, r)| (r.y, r.x, *id));
    for (id, mut r) in rest {
        if id == target {
            continue;
        }
        while let Some(bottom) = out
            .iter()
            .filter(|(_, s)| r.overlaps(*s))
            .map(|(_, s)| s.y + s.h)
            .max()
        {
            r.y = bottom;
            if !r.valid() {
                return None;
            }
        }
        out.push((id, r));
    }
    Some(out)
}

#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub width: f32,
    pub pitch: f32,
    pub gap: f32,
}
impl Metrics {
    pub fn new(width: f32) -> Self {
        let grid = Grid::new(width, Columns::Twelve);
        Self {
            width: grid.width(),
            pitch: (grid.width() + grid.gutter()) / TRACKS as f32,
            gap: grid.gutter(),
        }
    }
    pub fn span(self, w: u32) -> f32 {
        (self.pitch * w as f32 - self.gap).max(0.)
    }
    pub fn project(self, items: &[(u32, Rect)], min: impl Fn(u32) -> (f32, u32)) -> (Areas, bool) {
        let single = self.pitch <= self.gap;
        let mut result = items.to_vec();
        let mut reflow = single;
        let mut taller = false;
        for (id, r) in &mut result {
            let (width, rows) = min(*id);
            if r.h < rows {
                r.h = rows;
                taller = true;
            }
            if single {
                r.w = TRACKS;
            } else if self.span(r.w) < width {
                reflow = true;
                r.w = [6, 8, 12, 16, 18, 24]
                    .into_iter()
                    .find(|&n| self.span(n) >= width)
                    .unwrap_or(TRACKS);
            }
        }
        if !reflow && !taller {
            return (result, false);
        }
        result.sort_by_key(|(id, r)| (r.y, r.x, *id));
        if reflow {
            let (mut x, mut y, mut end) = (0, 0, 0);
            for (_, r) in &mut result {
                if x + r.w > TRACKS {
                    x = 0;
                    y = end;
                }
                r.x = x;
                r.y = y;
                x += r.w;
                end = end.max(y + r.h);
            }
        } else {
            // A legacy short card must not repack the entire desktop. Advance only
            // the columns it occupies, preserving gaps and independent neighbours.
            let mut bottom = [0; TRACKS as usize];
            for (_, r) in &mut result {
                let columns = &mut bottom[r.x as usize..(r.x + r.w) as usize];
                r.y = r.y.max(columns.iter().copied().max().unwrap_or_default());
                columns.fill(r.y + r.h);
            }
        }
        (result, true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn r(x: u32, y: u32, w: u32) -> Rect {
        Rect { x, y, w, h: 4 }
    }
    #[test]
    fn deterministic_placement_never_introduces_an_overlap() {
        let mut seed = 17u32;
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        };
        let mut a = vec![];
        for i in 1..=32 {
            a.push((i, r(0, i * 4, 24)))
        }
        for _ in 0..500 {
            let id = random() % 32 + 1;
            let w = random() % 24 + 1;
            let rect = Rect {
                x: random() % (25 - w),
                y: random() % 120,
                w,
                h: 3 + random() % 13,
            };
            let next = place(&a, id, rect).unwrap();
            assert!(valid(&next));
            assert_eq!(next.len(), 32);
            a.reverse();
            assert_eq!(place(&a, id, rect).unwrap(), next);
            a = next;
        }
    }
    #[test]
    fn no_swap_or_hole_filling() {
        let a = [(1, r(0, 0, 12)), (2, r(0, 4, 12))];
        assert_eq!(
            place(&a, 1, r(0, 4, 12)),
            Some(vec![(1, r(0, 4, 12)), (2, r(0, 8, 12))])
        );
        let mut b = [(1, r(0, 0, 12)), (2, r(12, 0, 12)), (3, r(0, 4, 24))];
        let result = place(&b, 1, r(0, 0, 16)).unwrap();
        b.reverse();
        assert_eq!(place(&b, 1, r(0, 0, 16)).unwrap(), result);
        assert_eq!(result[1].1.y, 4);
        assert_eq!(result[2].1.y, 8);
        assert!(place(&b, 1, r(0, u32::MAX, 12)).is_none());
        assert!(place(&[(2, r(0, BOTTOM - 4, 12))], 1, r(0, BOTTOM - 4, 12)).is_none());
    }
    #[test]
    fn width_round_trip_never_rewrites_original() {
        let a = vec![(1, r(0, 4, 12)), (2, r(12, 4, 12))];
        for w in [1342., 846., 534., 1039., 1040., 1342.] {
            let m = Metrics::new(w);
            for n in 1..=12 {
                assert!(
                    (m.span(n * 2) - Grid::new(w, Columns::Twelve).span(n as usize)).abs() < 0.001
                )
            }
            let (display, projected) = m.project(&a, |_| (488., 4));
            assert!(valid(&display));
            if projected {
                assert!(display[0].1.w > 12)
            } else {
                assert_eq!(display, a)
            }
        }
        assert_eq!(a[0].1, r(0, 4, 12));
    }

    #[test]
    fn old_height_projects_without_mutating_or_repacking_unrelated_cards() {
        let old = Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 3,
        };
        let mut a = vec![
            (3, r(0, 3, 12)),
            (1, old),
            (2, r(12, 3, 12)),
            (4, r(0, 7, 24)),
        ];
        let min = |id| (320., if id == 1 { 5 } else { 4 });
        let m = Metrics::new(1342.);
        let (display, projected) = m.project(&a, min);
        assert!(projected && valid(&display));
        assert_eq!(
            display,
            vec![
                (1, Rect { h: 5, ..old }),
                (3, r(0, 5, 12)),
                (2, r(12, 3, 12)),
                (4, r(0, 9, 24))
            ]
        );
        a.reverse();
        assert_eq!(m.project(&a, min).0, display);
        let (narrow, projected) = Metrics::new(400.).project(&a, min);
        assert!(projected && valid(&narrow));
        assert_eq!(narrow[0].1.h, 5);
        assert_eq!(a[2].1, old);
    }

    #[test]
    fn compact_cards_leave_space_for_their_required_content() {
        let mut card = Widget {
            id: 1,
            section: 1,
            rect: r(0, 0, 12),
            title: String::new(),
            kind: Kind::Trend,
            series: vec![],
            transparent: false,
            panel: None,
            indicator: None,
            spectrum: None,
            number_labels: Vec::new(),
            motion_rate_hz: String::new(),
        };
        let body = |rows| {
            widgets::content_size(
                320.,
                Rect {
                    h: rows,
                    ..r(0, 0, 12)
                }
                .height(),
            )
            .1
        };
        assert!(body(3) < control::PLOT + space::XS + 16. + control::FORM);
        for (kind, required) in [
            (
                Kind::Trend,
                control::PLOT + space::XS + 16. + 2. * control::FORM,
            ),
            (Kind::Heatmap, 80. + 64.),
            (Kind::Stats, 125.),
            (Kind::Bits, 112.),
            (Kind::Gauge, 80.),
            (Kind::Table, 64.),
            (Kind::Latest, 64.),
        ] {
            card.kind = kind;
            assert!(body(card.min_rows()) >= required);
            assert!(Widget::height(kind) >= card.min_rows());
        }
        card.kind = Kind::Bits;
        card.indicator = Some(Indicator {
            bit: 0,
            invert: false,
        });
        assert_eq!(card.min_rows(), 4);
    }
}
