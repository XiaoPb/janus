//! Pure viewport geometry shared by overview and plot interactions.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    PanPlot,
    ZoomPlot,
    SelectPlot,
    MoveOverview,
    StartOverview,
    EndOverview,
    SelectOverview,
}

// Both plotting hosts use the same modifier precedence. Shift measures a
// range; Alt temporarily pans without changing the persistent box-zoom mode.
pub(super) fn plot_mode(box_zoom: bool, shift: bool, alt: bool) -> Mode {
    if shift {
        Mode::SelectPlot
    } else if box_zoom && !alt {
        Mode::ZoomPlot
    } else {
        Mode::PanPlot
    }
}

pub(super) fn hit_overview(x: f32, left: f32, right: f32, padding: f32) -> Mode {
    let edge = padding.min((right - left).max(0.) / 3.);
    // Expand the two ends outward, not into the center of a tiny lens.
    if x >= left - padding && x <= left + edge {
        Mode::StartOverview
    } else if x >= right - edge && x <= right + padding {
        Mode::EndOverview
    } else if (left..=right).contains(&x) {
        Mode::MoveOverview
    } else {
        Mode::SelectOverview
    }
}

/// Coordinate and distance arithmetic is wide enough for signed nanoseconds.
pub(super) fn target(
    mode: Mode,
    interval: (i64, i64),
    origin: i64,
    end: i64,
    moved: bool,
    extent: (i64, i64),
    quantum: i64,
) -> Option<(i64, i64)> {
    use Mode::*;
    let (lo, hi) = (i128::from(extent.0), i128::from(extent.1));
    if hi <= lo || (!moved && mode != SelectOverview) {
        return None;
    }
    let min = i128::from(quantum.max(1)).min(hi - lo);
    let a = i128::from(interval.0).clamp(lo, hi - min);
    let b = i128::from(interval.1).clamp(a + min, hi);
    let (origin, end) = (i128::from(origin), i128::from(end));
    let width = b - a;
    let delta = end - origin;
    let slide = |start: i128| {
        let start = start.clamp(lo, hi - width);
        (start, start + width)
    };
    let pair = match mode {
        PanPlot => slide(a - delta),
        MoveOverview => slide(a + delta),
        SelectOverview if !moved => slide(end - width / 2),
        StartOverview => ((a + delta).clamp(lo, b - min), b),
        EndOverview => (a, (b + delta).clamp(a + min, hi)),
        ZoomPlot | SelectPlot | SelectOverview => {
            let first = origin.min(end).clamp(lo, hi - min);
            let last = origin.max(end).clamp(first + min, hi);
            (first, last)
        }
    };
    Some((pair.0 as i64, pair.1 as i64))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_hosts_share_modifier_precedence() {
        for box_zoom in [false, true] {
            assert_eq!(plot_mode(box_zoom, true, false), Mode::SelectPlot);
            assert_eq!(plot_mode(box_zoom, true, true), Mode::SelectPlot);
            assert_eq!(plot_mode(box_zoom, false, true), Mode::PanPlot);
        }
        assert_eq!(plot_mode(false, false, false), Mode::PanPlot);
        assert_eq!(plot_mode(true, false, false), Mode::ZoomPlot);
    }

    #[test]
    fn overview_prefers_the_nearest_edge_and_preserves_a_center_grab() {
        use Mode::*;
        assert_eq!(hit_overview(46., 50., 130., 8.), StartOverview);
        assert_eq!(hit_overview(134., 50., 130., 8.), EndOverview);
        assert_eq!(hit_overview(53., 50., 56., 8.), MoveOverview);
        assert_eq!(hit_overview(145., 50., 130., 8.), SelectOverview);
    }

    #[test]
    fn dragging_an_edge_preserves_the_other_edge_and_minimum_span() {
        use Mode::*;
        let f = |k, x| {
            target(
                k,
                (20, 60),
                if k == StartOverview { 20 } else { 60 },
                x,
                true,
                (0, 100),
                4,
            )
        };
        assert_eq!(f(StartOverview, 31), Some((31, 60)));
        assert_eq!(f(StartOverview, 75), Some((56, 60)));
        assert_eq!(f(EndOverview, 12), Some((20, 24)));
        assert_eq!(f(EndOverview, 138), Some((20, 100)));
    }

    #[test]
    fn moving_overview_or_plot_preserves_width_and_clamps() {
        use Mode::*;
        assert_eq!(
            target(MoveOverview, (20, 60), 35, 90, true, (0, 100), 1),
            Some((60, 100))
        );
        assert_eq!(
            target(PanPlot, (20, 60), 35, 5, true, (0, 100), 1),
            Some((50, 90))
        );
        assert_eq!(target(PanPlot, (20, 60), 35, 34, false, (0, 100), 1), None);
    }

    #[test]
    fn reverse_brush_and_click_to_center_have_distinct_meanings() {
        use Mode::*;
        assert_eq!(
            target(SelectOverview, (20, 60), 88, 83, true, (0, 100), 1),
            Some((83, 88))
        );
        assert_eq!(
            target(SelectOverview, (20, 60), 90, 90, false, (0, 100), 1),
            Some((60, 100))
        );
        assert_eq!(target(ZoomPlot, (20, 60), 45, 45, false, (0, 100), 1), None);
        assert_eq!(
            target(SelectPlot, (20, 60), 40, 30, true, (0, 100), 1),
            Some((30, 40))
        );
    }

    #[test]
    fn extreme_time_coordinates_do_not_overflow() {
        let (left, right) = (i64::MIN, i64::MAX);
        assert_eq!(
            target(
                Mode::MoveOverview,
                (-1, 9),
                -1,
                right,
                true,
                (left, right),
                1
            ),
            Some((right - 10, right))
        );
        assert_eq!(
            target(
                Mode::StartOverview,
                (-1, 9),
                -1,
                left,
                true,
                (left, right),
                1
            ),
            Some((left, 9))
        );
    }
}
