use super::super::invalid_rules::CompiledLimits;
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
    value_with_limits(v, None, key, t, en, size)
}

pub(super) fn visible_limited(
    v: Option<Value<'_>>,
    limits: Option<&CompiledLimits<'_>>,
) -> (String, bool) {
    if let Some(bound) = limits.and_then(|l| v.and_then(|v| l.bound(v))) {
        // Keep user-entered decimal precision; an exact u64 boundary must
        // not first be rounded to f64 or displayed as the original sample.
        (bound.to_owned(), true)
    } else {
        (visible(v), false)
    }
}

pub(super) fn value_with_limits(
    v: Option<Value<'_>>,
    limits: Option<&CompiledLimits<'_>>,
    key: impl Into<gpui_kit::ElementId>,
    t: Tokens,
    en: bool,
    size: f32,
) -> Div {
    let (d, clamped) = value_label(v, limits, t, size);
    match v {
        Some(v) => div()
            .w_full()
            .min_w_0()
            .child(selectable(d, key, v, clamped, en)),
        None => d,
    }
}

// A grid cell already has its own fixed column. Let the interactive label
// occupy it directly instead of measuring two extra flex containers per cell.
pub(super) fn grid_cell(
    value: Option<Value<'_>>,
    key: impl Into<gpui_kit::ElementId>,
    column: f32,
    t: Tokens,
    en: bool,
) -> gpui_kit::AnyElement {
    let (label, _) = value_label(value, None, t, crate::theme::typography::FONT_SIZE_SM);
    let cell = label.w(px(column)).flex_none().text_right();
    match value {
        Some(v) => selectable(cell, key, v, None, en).into_any_element(),
        None => cell.into_any_element(),
    }
}

fn value_label(
    v: Option<Value<'_>>,
    limits: Option<&CompiledLimits<'_>>,
    t: Tokens,
    size: f32,
) -> (Div, Option<String>) {
    let (label, clamped) = visible_limited(v, limits);
    let clamped_label = clamped.then(|| label.clone());
    let d = div()
        .w_full()
        .min_w_0()
        .text_size(px(size))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if clamped {
            t.warn
        } else if v.is_some() {
            t.ink
        } else {
            t.ink_muted
        }))
        .truncate()
        .child(label);
    (d, clamped_label)
}

fn selectable(
    d: Div,
    key: impl Into<gpui_kit::ElementId>,
    v: Value<'_>,
    clamped_label: Option<String>,
    en: bool,
) -> gpui_kit::Stateful<Div> {
    let exact = gpui_kit::SharedString::from(raw(v));
    let copy = exact.clone();
    d.id(key)
        .cursor_pointer()
        .tooltip(move |w, cx| {
            let tooltip = if let Some(clamped_label) = &clamped_label {
                format!(
                    "{}: {} · {}: {} · {}",
                    word(en, "显示限幅", "Display clamp"),
                    clamped_label,
                    word(en, "完整数值", "Full value"),
                    exact,
                    word(en, "点击复制原值", "Click to copy original")
                )
            } else {
                format!(
                    "{}: {} · {}",
                    word(en, "完整数值", "Full value"),
                    exact,
                    word(en, "点击复制", "Click to copy")
                )
            };
            Tooltip::new(tooltip).build(w, cx)
        })
        // Clipboard always receives the original representation.
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
        })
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

#[test]
fn display_clamp_label_is_separate_from_the_exact_original_copy_value() {
    let limits = DisplayLimits::parse("10,18446744073709551614")
        .unwrap()
        .unwrap();
    let c = limits.compile().unwrap();
    let v = Value::Unsigned(u64::MAX);
    assert_eq!(
        visible_limited(Some(v), Some(&c)),
        ("18446744073709551614".into(), true)
    );
    assert_eq!(raw(v), "18446744073709551615");
    assert_eq!(visible_limited(Some(v), None), (raw(v), false));

    let v = Value::Signed(-42);
    assert_eq!(visible_limited(Some(v), Some(&c)), ("10".into(), true));
    assert_eq!(raw(v), "-42");
    assert_eq!(visible_limited(None, Some(&c)), ("—".into(), false));
    for v in [
        Value::Number(f64::NAN),
        Value::Number(f64::INFINITY),
        Value::Text("0"),
    ] {
        assert_eq!(
            visible_limited(Some(v), Some(&c)),
            (visible(Some(v)), false)
        );
    }
}
