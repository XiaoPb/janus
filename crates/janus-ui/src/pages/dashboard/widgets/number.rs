use super::*;
pub(super) fn render(
    v: Option<Value<'_>>,
    limits: Option<&DisplayLimits>,
    unit: &str,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    let compiled = limits.and_then(DisplayLimits::compile);
    let len = format::visible_limited(v, compiled.as_ref())
        .0
        .chars()
        .count()
        .max(1) as f32;
    let size = ((width - space::SM).max(0.) / (len * 0.57)).clamp(18., 36.);
    let size = if matches!(v, Some(Value::Text(_) | Value::Words(..))) {
        size.min(22.)
    } else {
        size
    };
    let status = match v {
        None => word(en, "当前缺测", "Current missing"),
        Some(Value::Number(n)) if !n.is_finite() => word(en, "非有限值", "Non-finite"),
        _ => "",
    };
    let size = size.min(if !unit.is_empty() || !status.is_empty() {
        (height - 24.).clamp(18., 36.)
    } else {
        height.clamp(18., 36.)
    });
    stack()
        .size_full()
        .justify_center()
        .gap(px(space::XS))
        .child(
            div()
                .w_full()
                .text_center()
                .child(format::value_with_limits(
                    v,
                    compiled.as_ref(),
                    "latest-value",
                    t,
                    en,
                    size,
                )),
        )
        .when(!unit.is_empty() || !status.is_empty(), |d| {
            d.child(
                row()
                    .justify_center()
                    .when(!unit.is_empty(), |d| {
                        d.child(hint(unit.to_owned(), t).truncate())
                    })
                    .when(!status.is_empty(), |d| d.child(hint(status, t))),
            )
        })
}
