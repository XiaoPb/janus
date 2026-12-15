// Allow roughly 585 logical pixels for the widest Algo statistics row,
// plus the card's lateral padding, border, and a little breathing room.
const MIN_CARD: f32 = 624.;
pub(super) const GAP: f32 = 12.;

pub(super) fn columns(width: f32) -> usize {
    if width >= 2. * MIN_CARD + GAP { 2 } else { 1 }
}

// Each range is one scroll target. A trailing single chart fills the row.
pub(super) fn rows(count: usize, columns: usize) -> impl Iterator<Item = std::ops::Range<usize>> {
    (0..count)
        .step_by(columns)
        .map(move |start| start..(start + columns).min(count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_keeps_document_order_and_reveal_targets() {
        for (width, expected) in [(0., 1), (1259.9, 1), (1260., 2), (3000., 2), (800., 1)] {
            let n = columns(width);
            assert_eq!(n, expected);
            for count in 0..=6 {
                let layout = rows(count, n).collect::<Vec<_>>();
                for id in 0..count {
                    assert!(layout[id / n].contains(&id));
                }
                assert!(layout.into_iter().flatten().eq(0..count));
            }
        }
    }
}
