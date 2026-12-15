//! Workspace grid. Layout math in logical pixels; content sets minimum widths.
use super::design::space;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Columns {
    Twelve,
    TwentyFour,
}

impl Columns {
    const fn count(self) -> usize {
        match self {
            Self::Twelve => 12,
            Self::TwentyFour => 24,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Grid {
    width: f32,
    count: usize,
    gutter: f32,
}

impl Grid {
    pub(crate) fn new(width: f32, columns: Columns) -> Self {
        let width = if width.is_finite() { width.max(0.) } else { 0. };
        let count = columns.count();
        let gutters = (count - 1) as f32;
        Self {
            width,
            count,
            gutter: (if width >= super::design::shell::GRID_WIDE_WIDTH {
                space::XXL
            } else {
                space::LG
            })
            .min(width / gutters),
        }
    }
    pub(crate) fn width(self) -> f32 {
        self.width
    }
    pub(crate) fn gutter(self) -> f32 {
        self.gutter
    }
    pub(crate) fn span(self, count: usize) -> f32 {
        if count == 0 {
            return 0.;
        }
        let count = count.min(self.count);
        if count == self.count {
            return self.width();
        }
        let col =
            ((self.width - self.gutter * (self.count - 1) as f32) / self.count as f32).max(0.);
        count as f32 * col + (count - 1) as f32 * self.gutter
    }
    pub(crate) fn fits(self, columns: &[(usize, f32)]) -> bool {
        columns
            .iter()
            .try_fold(0usize, |sum, &(span, min)| {
                let sum = sum.checked_add(span)?;
                (sum <= self.count && span != 0 && min.is_finite() && self.span(span) >= min)
                    .then_some(sum)
            })
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_by_track_and_never_loses_content_width() {
        for (schema, a, b) in [(Columns::Twelve, 7, 5), (Columns::TwentyFour, 6, 18)] {
            for width in [0., 32., 719., 720., 1039., 1040., 1480.] {
                let grid = Grid::new(width, schema);
                assert!((grid.span(a) + grid.span(b) + grid.gutter() - grid.width()).abs() < 0.001);
                assert_eq!(grid.span(a + b), width);
                assert!(grid.span(a) >= 0. && grid.span(b) >= 0.);
            }
        }
    }

    #[test]
    fn gutter_switch_and_content_minima_are_independent() {
        assert_eq!(Grid::new(1039., Columns::Twelve).gutter(), space::LG);
        assert_eq!(Grid::new(1040., Columns::Twelve).gutter(), space::XXL);
        assert!(!Grid::new(719., Columns::Twelve).fits(&[(6, 352.), (6, 352.)]));
        assert!(Grid::new(720., Columns::Twelve).fits(&[(6, 352.), (6, 352.)]));
        assert!(!Grid::new(720., Columns::Twelve).fits(&[(7, 0.), (6, 0.)]));
        assert!(!Grid::new(720., Columns::Twelve).fits(&[(0, 0.)]));
        assert_eq!(Grid::new(f32::NAN, Columns::TwentyFour).span(24), 0.);
    }
}
