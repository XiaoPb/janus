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
            Kind::Spectrum => 1 + 5 * self.series.len().max(1) as u32,
            Kind::Heatmap | Kind::Xy | Kind::Compass => 6,
            Kind::NumberRows => 4 + self.series.len().saturating_sub(1) as u32,
            Kind::Orientation3
            | Kind::Motion6
            | Kind::Radar
            | Kind::Waterfall
            | Kind::GpsTrack
            | Kind::Trajectory3d => 8,
            Kind::FixedGauge | Kind::Sparkline | Kind::Histogram | Kind::Bar | Kind::Terminal => 6,
            Kind::LedPanel => 4 + (self.series.len() as u32).div_ceil(4),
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
// Pack a section vertically without changing any column or span. Ordering by
// original row/column/id preserves the relative order of intersecting columns.
// Disjoint columns can rise independently; the fixed 24-track skyline avoids
// hole scans and never allocates in proportion to the number of empty rows.
pub(super) fn compact(items: &[(u32, Rect)]) -> Option<Areas> {
    if !valid(items) {
        return None;
    }
    pack(items.to_vec())
}

fn pack(mut items: Areas) -> Option<Areas> {
    items.sort_by_key(|(id, r)| (r.y, r.x, *id));
    let mut bottom = [0; TRACKS as usize];
    for (_, r) in &mut items {
        if r.w == 0 || r.x > TRACKS || r.w > TRACKS - r.x {
            return None;
        }
        let columns = &mut bottom[r.x as usize..(r.x + r.w) as usize];
        r.y = columns.iter().copied().max().unwrap_or_default();
        if !r.valid() {
            return None;
        }
        columns.fill(r.y + r.h);
    }
    items.sort_by_key(|(id, r)| (r.y, r.x, *id));
    Some(items)
}

// Explicit section-level presets keep each card's height and its stable
// row-major reading order. Shortest-column placement makes the result
// compact and idempotent under the normal edit-time skyline pack.
pub(super) fn preset(items: &[(u32, Rect)], columns: u32) -> Option<Areas> {
    if !matches!(columns, 1..=4) || !valid(items) {
        return None;
    }
    let span = TRACKS / columns;
    let mut items = items.to_vec();
    items.sort_by_key(|(id, r)| (r.y, r.x, *id));
    let mut bottom = [0u32; 4];
    for (_, r) in &mut items {
        let col = (0..columns as usize).min_by_key(|&i| (bottom[i], i))?;
        r.x = col as u32 * span;
        r.w = span;
        r.y = bottom[col];
        if !r.valid() {
            return None;
        }
        bottom[col] = r.y + r.h;
    }
    Some(items)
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
    pack(out)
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
            // Filtered views and older sparse templates must not reserve hidden
            // rows. Only an actual size projection locks desktop gestures.
            return (pack(result).unwrap_or_else(|| items.to_vec()), false);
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
        }
        // Minimum-size projection may introduce overlaps; pack the widened or
        // taller rectangles using the same deterministic per-column order.
        let display = pack(result).unwrap_or_else(|| items.to_vec());
        (display, true)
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
    fn placement_pushes_collisions_then_fills_vertical_holes() {
        let a = [(1, r(0, 0, 12)), (2, r(0, 4, 12))];
        assert_eq!(
            place(&a, 1, r(0, 4, 12)),
            Some(vec![(1, r(0, 0, 12)), (2, r(0, 4, 12))])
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
                assert_eq!(display, compact(&a).unwrap())
            }
        }
        assert_eq!(a[0].1, r(0, 4, 12));
    }

    #[test]
    fn old_height_projects_compact_without_mutating_desktop() {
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
                (2, r(12, 0, 12)),
                (3, r(0, 5, 12)),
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
    fn sparse_mixed_height_section_compacts_without_moving_columns() {
        let items = vec![
            (
                1,
                Rect {
                    h: 6,
                    ..r(0, 0, 12)
                },
            ),
            (2, r(12, 0, 12)),
            (
                3,
                Rect {
                    h: 8,
                    ..r(0, 16, 8)
                },
            ),
            (
                4,
                Rect {
                    h: 8,
                    ..r(8, 16, 8)
                },
            ),
            (
                5,
                Rect {
                    h: 8,
                    ..r(16, 16, 8)
                },
            ),
            (6, r(0, 24, 24)),
        ];
        let compacted = compact(&items).unwrap();
        assert!(valid(&compacted));
        for (id, rect) in &compacted {
            let old = items.iter().find(|(key, _)| key == id).unwrap().1;
            assert_eq!((rect.x, rect.w, rect.h), (old.x, old.w, old.h));
            assert!(rect.y <= old.y);
        }
        let y = |id| compacted.iter().find(|(key, _)| *key == id).unwrap().1.y;
        assert_eq!((y(3), y(4), y(5), y(6)), (6, 6, 4, 14));
        assert_eq!(compact(&compacted).unwrap(), compacted);
        let reversed = items.iter().rev().copied().collect::<Vec<_>>();
        assert_eq!(compact(&reversed).unwrap(), compacted);
        assert_eq!(
            compact(&[(1, r(0, BOTTOM - 4, 24))]).unwrap(),
            vec![(1, r(0, 0, 24))]
        );
        assert!(compact(&[(1, r(0, BOTTOM, 24))]).is_none());
        let without_top = compacted
            .iter()
            .copied()
            .filter(|(id, _)| *id != 1)
            .collect::<Vec<_>>();
        let filled = compact(&without_top).unwrap();
        assert_eq!(filled.iter().find(|(id, _)| *id == 3).unwrap().1.y, 0);
        assert!(valid(&filled));
    }

    #[test]
    fn column_presets_keep_heights_reading_order_and_compact_atomically() {
        let items = vec![
            (11, Rect { h: 6, ..r(0, 1, 8) }),
            (12, Rect { h: 4, ..r(8, 1, 8) }),
            (
                13,
                Rect {
                    h: 8,
                    ..r(16, 1, 8)
                },
            ),
            (
                14,
                Rect {
                    h: 5,
                    ..r(0, 11, 24)
                },
            ),
            (
                15,
                Rect {
                    h: 12,
                    ..r(0, 18, 12)
                },
            ),
        ];
        for count in 1..=4 {
            let arranged = preset(&items, count).unwrap();
            assert!(valid(&arranged));
            assert_eq!(
                arranged.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
                [11, 12, 13, 14, 15]
            );
            assert!(
                arranged
                    .iter()
                    .zip(&items)
                    .all(|((_, a), (_, before))| a.h == before.h && a.w == TRACKS / count)
            );
            assert_eq!(compact(&arranged), Some(arranged.clone()));
            assert_eq!(preset(&arranged, count), Some(arranged.clone()));
            let mut reversed = items.clone();
            reversed.reverse();
            assert_eq!(preset(&reversed, count), Some(arranged));
        }
        assert!(preset(&items, 0).is_none());
        assert!(preset(&items, 5).is_none());
        assert!(
            preset(
                &[
                    (
                        1,
                        Rect {
                            h: BOTTOM,
                            ..r(0, 0, 12)
                        }
                    ),
                    (
                        2,
                        Rect {
                            h: BOTTOM,
                            ..r(12, 0, 12)
                        }
                    )
                ],
                1
            )
            .is_none()
        );
        assert!(preset(&[(1, r(0, 0, 12)), (1, r(12, 0, 12))], 2).is_none());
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
            appearance: Default::default(),
            panel: None,
            indicator: None,
            lamp_memory: None,
            spectrum: None,
            number_labels: Vec::new(),
            number_labels_explicit: false,
            invalid: Default::default(),
            display_limits: None,
            motion_rate_hz: String::new(),
            orientation3_mode: None,
            orientation_model: Default::default(),
            fixed_gauge: None,
            led_panel: None,
            histogram: None,
            radar: None,
            terminal: None,
            terminal_slot: None,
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
