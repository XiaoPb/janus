use super::*;
// The lamp and its label share one compact row. Bit cells fit four rows on a short card.
const LAMP_DIAMETER: f32 = control::ICON_COMPACT - space::XXS;
const LAMP_LABEL: f32 = 18.;
const BIT_HEIGHT: f32 = 20.;
fn state(value: Option<Value<'_>>, lamp: Indicator) -> Option<bool> {
    value.and_then(|v| v.bit(lamp.bit)).map(|v| v ^ lamp.invert)
}
pub(super) fn render(
    value: Option<Value<'_>>,
    lamp: Option<Indicator>,
    t: Tokens,
    en: bool,
    width: f32,
) -> Div {
    if let Some(lamp) = lamp {
        let on = state(value, lamp);
        let (label, color) = match on {
            Some(true) => (word(en, "开启 · 1", "On · 1"), t.ok),
            Some(false) => (word(en, "关闭 · 0", "Off · 0"), t.ink_muted),
            None => (word(en, "未知", "Unknown"), t.ink_muted),
        };
        return stack()
            .size_full()
            .justify_center()
            .items_center()
            .child(
                row()
                    .justify_center()
                    .child(
                        div()
                            .size(px(LAMP_DIAMETER))
                            .rounded(ui::design::corner::FULL)
                            .border_1()
                            .border_color(rgb(color))
                            .bg(rgb(if on == Some(true) { color } else { t.line })),
                    )
                    .child(
                        div()
                            .text_size(px(LAMP_LABEL))
                            .text_color(rgb(color))
                            .child(label),
                    ),
            )
            .child(hint(
                format!(
                    "Bit {}{}",
                    lamp.bit,
                    if lamp.invert {
                        word(en, " · 反相", " · Inverted")
                    } else {
                        ""
                    }
                ),
                t,
            ))
            .child(
                div()
                    .text_center()
                    .child(format::value(value, "lamp-raw", t, en, 13.)),
            );
    }
    let count = match value {
        Some(Value::Signed(_)) => 32,
        Some(Value::Unsigned(n)) if n > u32::MAX as u64 => 64,
        Some(Value::Unsigned(_)) => 32,
        _ => return empty(t, en),
    };
    let cols = if width >= 480. { 16 } else { 8 };
    let mut body = stack()
        .w_full()
        .gap(px(space::XS))
        .child(format::value(value, "bits-raw", t, en, 16.));
    for start in (0..count).step_by(cols).rev() {
        let mut r = row().w_full().gap(px(space::XS));
        for bit in (start..(start + cols).min(count)).rev() {
            let on = value.and_then(|v| v.bit(bit as u8)).unwrap_or(false);
            r = r.child(
                stack()
                    .flex_1()
                    .min_w_0()
                    .gap(px(space::HAIRLINE))
                    .items_center()
                    .child(hint(bit.to_string(), t))
                    .child(
                        div()
                            .w_full()
                            .h(px(BIT_HEIGHT))
                            .flex()
                            .justify_center()
                            .items_center()
                            .rounded(ui::design::corner::SM)
                            .border_1()
                            .border_color(rgb(if on { t.accent } else { t.line }))
                            .text_color(rgb(if on { t.accent_ink } else { t.ink_muted }))
                            .when(on, |d| d.bg(rgb(t.accent)))
                            .child(if on { "1" } else { "0" }),
                    ),
            );
        }
        body = body.child(r);
    }
    body
}

#[test]
fn indicator_keeps_unknown_signed_and_wide_bits() {
    let lamp = Indicator {
        bit: 31,
        invert: false,
    };
    assert_eq!(state(Some(Value::Signed(-1)), lamp), Some(true));
    assert_eq!(
        state(
            Some(Value::Unsigned(0)),
            Indicator {
                invert: true,
                ..lamp
            }
        ),
        Some(true)
    );
    assert_eq!(state(None, lamp), None);
    assert_eq!(state(Some(Value::Number(1.)), lamp), None);
    assert_eq!(
        state(
            Some(Value::Unsigned(1 << 63)),
            Indicator { bit: 63, ..lamp }
        ),
        Some(true)
    );
    assert_eq!(
        state(Some(Value::Signed(-1)), Indicator { bit: 32, ..lamp }),
        None
    );
}
