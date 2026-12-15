// Each column must hold one channel with its complete statistics row.
// The workspace measurement includes the card's lateral padding and border.
const TWO_COLUMN_WIDTH: f32 = 1260.;

pub(super) fn columns(width: f32) -> usize {
    if width >= TWO_COLUMN_WIDTH { 2 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legend_columns_follow_available_workspace() {
        for (width, expected) in [(0., 1), (1259.9, 1), (1260., 2), (3000., 2), (800., 1)] {
            assert_eq!(columns(width), expected);
        }
    }
}
