use super::*;
use gpui_kit::{ClipboardItem, FontWeight, component::tooltip::Tooltip};

pub(crate) fn compact(n: f64) -> String {
    if !n.is_finite() {
        return n.to_string();
    }
    if n == 0. {
        return "0".into();
    }
    // Use the rounded scientific mantissa to determine decimal precision,
    // including values crossing a decade due to rounding.
    let scientific = format!("{n:.5e}");
    let Some((m, e)) = scientific.split_once('e') else {
        return n.to_string();
    };
    let exponent = e.parse::<i32>().unwrap_or_default();
    fn trim(s: &str) -> &str {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.')
        } else {
            s
        }
    }
    if (-3..=5).contains(&exponent) {
        let s = format!("{n:.*}", (5 - exponent) as usize);
        trim(&s).to_owned()
    } else {
        format!("{}e{exponent}", trim(m))
    }
}
pub(super) fn raw(v: Value<'_>) -> String {
    match v {
        Value::Number(n) => n.to_string(),
        Value::Signed(n) => n.to_string(),
        Value::Unsigned(n) => n.to_string(),
        Value::Text(s) => s.to_owned(),
        Value::Words(a, b) => format!("{a:08X} {b:08X}"),
    }
}
pub(super) fn visible(v: Option<Value<'_>>) -> String {
    match v {
        Some(Value::Number(n)) => compact(n),
        Some(v) => raw(v),
        None => "—".into(),
    }
}
pub(super) fn value(
    v: Option<Value<'_>>,
    key: impl Into<gpui_kit::ElementId>,
    t: Tokens,
    en: bool,
    size: f32,
) -> Div {
    let label = visible(v);
    let d = div()
        .w_full()
        .min_w_0()
        .text_size(px(size))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if v.is_some() { t.ink } else { t.ink_muted }))
        .truncate()
        .child(label);
    if let Some(v) = v {
        let exact = raw(v);
        let tooltip = format!(
            "{}: {} · {}",
            word(en, "完整数值", "Full value"),
            exact,
            word(en, "点击复制", "Click to copy")
        );
        // Clipboard receives the exact original textual representation, never the compact label.
        return div().w_full().min_w_0().child(
            d.id(key)
                .cursor_pointer()
                .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(exact.clone()))
                }),
        );
    }
    d
}
pub(super) fn finite(
    v: Option<f64>,
    key: impl Into<gpui_kit::ElementId>,
    t: Tokens,
    en: bool,
    size: f32,
) -> Div {
    value(v.map(Value::Number), key, t, en, size)
}
#[test]
fn six_digits_and_exact_integrals() {
    assert_eq!(compact(0.), "0");
    assert_eq!(compact(-0.), "0");
    assert_eq!(compact(0.000012345678), "1.23457e-5");
    assert_eq!(compact(123456789.), "1.23457e8");
    assert_eq!(compact(12345.6789), "12345.7");
    assert_eq!(compact(999999.99), "1e6");
    assert_eq!(compact(100.), "100");
    assert_eq!(raw(Value::Unsigned(u64::MAX)), u64::MAX.to_string());
    assert_eq!(
        raw(Value::Number(f64::MIN_POSITIVE)),
        f64::MIN_POSITIVE.to_string()
    );
    assert_eq!(compact(f64::MAX), "1.79769e308");
}
