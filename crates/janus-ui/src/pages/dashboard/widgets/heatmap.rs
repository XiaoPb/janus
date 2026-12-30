//! Bounded row-by-channel matrix; every cell corresponds to a real record.
use super::*;
// Reserve a two-digit channel gutter and a compact, continuous colour key.
const CHANNEL_GUTTER: f32 = 32.;
const SCALE_HEIGHT: f32 = 7.;
const MISSING_SWATCH: f32 = 9.;
use gpui_kit::{Bounds, Pixels, canvas, component::tooltip::Tooltip, fill, point, size};
use std::{cell::Cell, rc::Rc};
#[derive(Clone, Debug)]
struct Column {
    time_ms: u64,
    seq: u64,
    values: [Option<f64>; 32],
}
#[derive(Debug)]
struct Matrix {
    columns: Vec<Column>,
    channels: usize,
    range: Option<(f64, f64)>,
    valid: usize,
}
impl Matrix {
    fn collect(anchor: usize, rows: impl Iterator<Item = (u64, u64, Vec<(usize, f64)>)>) -> Self {
        let mut out = Self {
            columns: Vec::new(),
            channels: anchor + 1,
            range: None,
            valid: 0,
        };
        for (time_ms, seq, fields) in rows.take(128) {
            let mut values = [None; 32];
            let mut seen = [false; 32];
            for (i, n) in fields {
                if i >= 32 || seen[i] {
                    continue;
                }
                seen[i] = true;
                out.channels = out.channels.max(i + 1);
                if !n.is_finite() {
                    continue;
                }
                values[i] = Some(n);
                out.valid += 1;
                out.range = Some(match out.range {
                    Some((a, b)) => (a.min(n), b.max(n)),
                    None => (n, n),
                });
            }
            out.columns.push(Column {
                time_ms,
                seq,
                values,
            });
        }
        // Feed rows were newest first. Retain exact sequence and time even if
        // multiple samples share a timestamp; no interpolation or fabricated cell.
        out.columns.reverse();
        out
    }
}
pub(super) fn render(card: &Card, feed: &Feed, t: Tokens, en: bool, height: f32) -> Div {
    let Some((family, anchor)) = card.source.channels() else {
        return empty(t, en);
    };
    let rows = feed.rows().rev().filter(|r| group(r) == card.group);
    let matrix = Rc::new(Matrix::collect(
        anchor,
        rows.map(|r| {
            let values = if matches!(card.source, fields::Source::Algo(_)) {
                r.rpc
                    .iter()
                    .flat_map(|s| s.algo.iter().copied().map(f64::from).enumerate())
                    .collect()
            } else {
                r.fields
                    .iter()
                    .filter_map(|(key, v)| {
                        let (name, index) = fields::channel(key)?;
                        (name == family).then_some((index, *v))
                    })
                    .collect()
            };
            (r.time_ms, r.seq, values)
        }),
    ));
    if matrix.columns.is_empty() {
        return empty(t, en);
    }
    // At least one readable row per channel. Larger cards use available
    // height; many channels remain scrollable rather than compressing labels.
    let map_height = (height - 80.).max((matrix.channels as f32 * 14.).max(64.));
    let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let pre = bounds.clone();
    let m = matrix.clone();
    let hover = matrix.clone();
    let family = family.to_owned();
    let map = canvas(
        move |b, _, _| pre.set(Some(b)),
        move |b, _, win, _| {
            let dx = b.size.width / m.columns.len() as f32;
            let dy = b.size.height / m.channels as f32;
            for (x, col) in m.columns.iter().enumerate() {
                for y in 0..m.channels {
                    let n = col.values[y];
                    let rect = Bounds {
                        origin: point(b.origin.x + dx * x as f32, b.origin.y + dy * y as f32),
                        size: size((dx - px(0.7)).max(px(0.2)), (dy - px(1.)).max(px(0.2))),
                    };
                    let color = n.zip(m.range).map_or(t.line, |(v, (a, b))| {
                        let f = fields::normalized(v, a, b).unwrap_or(0.5);
                        ui::mix_rgb(t.accent_soft, t.accent, (f * 100.).round() as u32)
                    });
                    win.paint_quad(fill(rect, rgb(color)));
                }
            }
        },
    )
    .w_full()
    .h(px(map_height));
    let tooltip = move |win: &mut Window, cx: &mut gpui_kit::App| {
        let text = bounds
            .get()
            .and_then(|b| {
                let cursor = win.mouse_position();
                let x = (f32::from(cursor.x - b.origin.x) / f32::from(b.size.width)
                    * hover.columns.len() as f32)
                    .floor() as usize;
                let y = (f32::from(cursor.y - b.origin.y) / f32::from(b.size.height)
                    * hover.channels as f32)
                    .floor() as usize;
                if !b.contains(&cursor) || y >= hover.channels {
                    return None;
                }
                let col = hover.columns.get(x)?;
                Some(format!(
                    "{family}[{y}] · #{} · {} ms · {}",
                    col.seq,
                    col.time_ms,
                    col.values[y]
                        .map_or_else(|| word(en, "缺测", "Missing").into(), |n| n.to_string())
                ))
            })
            .unwrap_or_else(|| word(en, "通道 × 记录", "Channel × record").into());
        Tooltip::new(text).build(win, cx)
    };
    let min = matrix.range.map(|r| r.0);
    let max = matrix.range.map(|r| r.1);
    let first = matrix.columns.first().unwrap().time_ms;
    let last = matrix.columns.last().unwrap().time_ms;
    let mut labels = stack().flex_none().gap_0().w(px(CHANNEL_GUTTER));
    for y in 0..matrix.channels {
        labels = labels.child(
            hint(format!("{y}"), t)
                .flex()
                .items_center()
                .justify_end()
                .h(px(map_height / matrix.channels as f32))
                .text_right(),
        );
    }
    let mut gradient = row().w_full().gap_0();
    for i in 0..8 {
        gradient = gradient.child(div().flex_1().h(px(SCALE_HEIGHT)).bg(rgb(ui::mix_rgb(
            t.accent_soft,
            t.accent,
            i * 100 / 7,
        ))));
    }
    stack()
        .w_full()
        .gap(px(space::XS))
        .child(hint(
            format!(
                "{} {} · {}/{}",
                word(en, "记录 · 旧→新", "Records · old→new"),
                matrix.columns.len(),
                matrix.valid,
                matrix.channels * matrix.columns.len()
            ),
            t,
        ))
        .child(
            row().items_start().gap(px(space::XS)).child(labels).child(
                div()
                    .id("heatmap-grid")
                    .flex_1()
                    .min_w_0()
                    .tooltip(tooltip)
                    .child(map),
            ),
        )
        .child(
            row()
                .justify_between()
                .child(hint(format!("{first} ms"), t))
                .child(hint(format!("{last} ms"), t)),
        )
        .child(gradient)
        .child(
            row()
                .justify_between()
                .child(hint(format::visible(min.map(Value::Number)), t))
                .child(
                    row()
                        .gap(px(space::XS))
                        .child(div().size(px(MISSING_SWATCH)).bg(rgb(t.line)))
                        .child(hint(word(en, "缺测", "Missing"), t)),
                )
                .child(hint(format::visible(max.map(Value::Number)), t)),
        )
}
#[test]
fn matrix_keeps_order_missing_and_extremes() {
    let m = Matrix::collect(
        1,
        vec![
            (3, 3, vec![(0, 3.), (1, f64::NAN)]),
            (1, 1, vec![(1, -2.), (1, 9.)]),
        ]
        .into_iter(),
    );
    assert_eq!(m.columns[0].seq, 1);
    assert_eq!(m.columns[1].values[1], None);
    assert_eq!(m.columns[0].values[1], Some(-2.));
    assert_eq!(m.range, Some((-2., 3.)));
    assert_eq!(m.valid, 2);
}

#[test]
fn matrix_bounds_rows_channels_and_does_not_fill_missing() {
    let m = Matrix::collect(
        31,
        (0..200)
            .rev()
            .map(|i| (i, i, vec![(32, 1.), (31, i as f64)])),
    );
    assert_eq!(m.columns.len(), 128);
    assert_eq!(m.channels, 32);
    assert_eq!(m.columns[0].seq, 72);
    assert_eq!(m.valid, 128);
    assert_eq!(m.columns[0].values[0], None);
    assert_eq!(m.range, Some((72., 199.)));
}
