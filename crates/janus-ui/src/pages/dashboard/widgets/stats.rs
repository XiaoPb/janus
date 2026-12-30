use super::*;
fn difference(p: &VecDeque<Point<'_>>) -> Option<f64> {
    p.iter()
        .rev()
        .nth(1)
        .filter(|_| !p.back().is_some_and(|p| p.gap_before))
        .and_then(|prev| fields::numeric(prev.value))
        .zip(p.back().and_then(|p| fields::numeric(p.value)))
        .map(|(a, b)| b - a)
        .filter(|n| n.is_finite())
}

fn stat_columns(width: f32) -> usize {
    if width >= content_width(240.) { 2 } else { 1 }
}

#[test]
fn two_columns_fit_default_minimum_width() {
    assert_eq!(stat_columns(content_width(240.)), 2);
    assert_eq!(stat_columns(content_width(340.)), 2);
    assert_eq!(stat_columns(content_width(180.)), 1);
}

pub(super) fn render(p: &VecDeque<Point<'_>>, unit: &str, t: Tokens, en: bool, width: f32) -> Div {
    let s = fields::summarize(p.iter().map(|p| fields::numeric(p.value)));
    let v = s.values.as_ref();
    let last = p.back().and_then(|p| fields::numeric(p.value));
    let delta = difference(p);
    let pairs = [
        (word(en, "当前", "Current"), last),
        (word(en, "差值", "Delta"), delta),
        (word(en, "最小", "Min"), v.map(|v| v.min)),
        (word(en, "最大", "Max"), v.map(|v| v.max)),
        (word(en, "均值", "Mean"), v.map(|v| v.mean)),
        (word(en, "标准差", "Std dev"), v.map(|v| v.std_dev)),
    ];
    let mut body = stack().gap(px(space::XXS)).w_full().flex_none().child(
        hint(
            format!(
                "{} {}/{} · {} 128{}",
                word(en, "有效", "Valid"),
                s.valid,
                s.records,
                word(en, "最近", "Last"),
                if unit.is_empty() {
                    String::new()
                } else {
                    format!(" · {unit}")
                }
            ),
            t,
        )
        .truncate()
        .line_height(px(14.))
        .flex_none(),
    );
    let cols = stat_columns(width);
    let inline = width >= content_width(370.) || cols == 1;
    for (i, chunk) in pairs.chunks(cols).enumerate() {
        let mut r = row()
            .gap(px(if inline { space::LG } else { space::MD }))
            .w_full()
            .flex_none();
        for (j, (label, n)) in chunk.iter().enumerate() {
            let key = ("stat", (i * cols + j) as u64);
            let value = if i == 0 && j == 0 {
                format::value(p.back().and_then(|p| p.value), key, t, en, 15.)
            } else {
                format::finite(*n, key, t, en, 15.)
            }
            .line_height(px(18.));
            let cell = if inline {
                row()
                    .gap(px(space::XS))
                    .justify_between()
                    .child(hint(*label, t).line_height(px(14.)).flex_none())
                    .child(div().flex_1().min_w_0().text_right().child(value))
            } else {
                // Two columns still fit a 240px card; compact stacked labels
                // and values occupy just one 30px row per metric pair.
                stack()
                    .gap_0()
                    .child(hint(*label, t).line_height(px(14.)))
                    .child(value)
            };
            r = r.child(
                cell.flex_1()
                    .min_w_0()
                    .px(px(if inline { space::XS } else { space::XXS }))
                    .border_b_1()
                    .border_color(rgb(t.line))
                    .pb(px(space::XXS)),
            );
        }
        body = body.child(r);
    }
    body
}

#[test]
fn difference_never_bridges_gap_missing_or_overflow() {
    fn make(
        a: Option<Value<'static>>,
        b: Option<Value<'static>>,
        gap: bool,
    ) -> VecDeque<Point<'static>> {
        VecDeque::from([
            Point {
                seq: 1,
                time_ms: 1,
                gap_before: true,
                value: a,
            },
            Point {
                seq: 2,
                time_ms: 2,
                gap_before: gap,
                value: b,
            },
        ])
    }
    let a = Some(Value::Number(2.));
    let b = Some(Value::Number(6.));
    assert_eq!(difference(&make(a, b, false)), Some(4.));
    assert_eq!(difference(&make(a, b, true)), None);
    assert_eq!(difference(&make(None, b, false)), None);
    assert_eq!(difference(&make(a, None, false)), None);
    assert_eq!(
        difference(&make(
            Some(Value::Number(-f64::MAX)),
            Some(Value::Number(f64::MAX)),
            false
        )),
        None
    );
}
