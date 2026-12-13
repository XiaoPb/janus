//! The divider and oversampling are independent; this is not a UART configuration.
use super::*;
use gpui_kit::component::input::NumberInput;

pub(super) fn fields(w: &mut Window, cx: &mut Context<JanusApp>) -> [Entity<InputState>; 4] {
    ["8000000", "69", "1", "115200"].map(|v| {
        let e = cx.new(|cx| InputState::new(w, cx).default_value(v));
        cx.subscribe_in(&e, w, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        e
    })
}

#[derive(Debug, PartialEq)]
struct Reading {
    effective: u64,
    actual: f64,
    difference: f64,
    percent: f64,
}
fn compute(values: [&str; 4]) -> Result<Reading, usize> {
    let mut inputs = [0u32; 4];
    for (i, text) in values.iter().enumerate() {
        let v = text.trim();
        if !v.bytes().all(|b| b.is_ascii_digit()) {
            return Err(i);
        }
        inputs[i] = v.parse::<u32>().ok().filter(|&n| n > 0).ok_or(i)?;
    }
    let [hz, divider, oversampling, target] = inputs;
    let effective = u64::from(divider) * u64::from(oversampling);
    let actual = f64::from(hz) / effective as f64;
    let difference = actual - f64::from(target);
    Ok(Reading {
        effective,
        actual,
        difference,
        percent: difference * 100. / f64::from(target),
    })
}

pub(super) fn view(
    fields: &[Entity<InputState>; 4],
    t: &Tokens,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let labels = if en {
        ["Clock (Hz)", "Divider", "Oversampling (×)", "Target (baud)"]
    } else {
        ["时钟频率 · Hz", "分频系数", "过采样倍数", "目标速率 · baud"]
    };
    let values = fields.each_ref().map(|f| f.read(cx).value());
    let mut body = div().flex().flex_col().gap_2();
    for pair in [0, 2] {
        let mut row = div().flex().gap_3();
        for i in [pair, pair + 1] {
            row = row.child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_1()
                    .gap_1()
                    .child(note(t, labels[i]))
                    .child(
                        NumberInput::new(&fields[i])
                            .accessibility_label(labels[i])
                            .stepper(false),
                    ),
            );
        }
        body = body.child(row);
    }
    body = body.child(note(
        t,
        if en {
            "Rate = clock ÷ (divider × oversampling)"
        } else {
            "实际速率 = 时钟频率 ÷（分频系数 × 过采样倍数）"
        },
    ));
    let mut panel = div()
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .rounded_md()
        .bg(rgb(t.background));
    match compute(values.each_ref().map(|x| x.as_ref())) {
        Ok(v) => {
            for (label, value) in [
                (
                    if en {
                        "Effective divisor"
                    } else {
                        "有效分频"
                    },
                    format!("{}", v.effective),
                ),
                (
                    if en { "Actual rate" } else { "实际速率" },
                    format!("{:.2} baud", v.actual),
                ),
                (
                    if en { "Difference" } else { "差值" },
                    format!("{:+.2} baud", v.difference),
                ),
                (
                    if en { "Relative error" } else { "相对误差" },
                    format!("{:+.2}%", v.percent),
                ),
            ] {
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .child(note(t, label))
                        .child(
                            div()
                                .text_color(rgb(t.ink))
                                .font_family("Consolas")
                                .text_size(px(15.))
                                .child(value),
                        ),
                );
            }
        }
        Err(i) => {
            panel = panel.child(div().text_color(rgb(t.danger)).child(format!(
                "{} · {}",
                labels[i],
                if en {
                    "Enter a whole number from 1 to 4294967295."
                } else {
                    "请输入 1 至 4294967295 的整数。"
                }
            )));
        }
    }
    body.child(panel).child(note(
        t,
        if en {
            "Local estimate only. Device settings are not changed."
        } else {
            "仅作本地估算，不修改设备参数。"
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::compute;
    #[test]
    fn prototype_and_signed_errors() {
        let v = compute(["8000000", "69", "1", "115200"]).unwrap();
        assert_eq!(v.effective, 69);
        assert_eq!(
            format!("{:.2} {:+.2} {:+.2}", v.actual, v.difference, v.percent),
            "115942.03 +742.03 +0.64"
        );
        let slow = compute(["8000000", "5", "16", "115200"]).unwrap();
        assert_eq!(slow.effective, 80);
        assert_eq!(slow.difference, -15200.);
        assert_eq!(format!("{:+.2}", slow.percent), "-13.19");
        assert_eq!(
            compute(["1843200", "1", "16", "115200"])
                .unwrap()
                .difference,
            0.
        );
    }
    #[test]
    fn invalid_values_do_not_leave_a_stale_result() {
        for i in 0..4 {
            for bad in ["", "0", "1.5", "1 2", "-1", "4294967296"] {
                let mut v = ["1"; 4];
                v[i] = bad;
                assert_eq!(compute(v), Err(i));
            }
        }
        assert_eq!(
            compute(["1", "4294967295", "4294967295", "1"])
                .unwrap()
                .effective,
            18446744065119617025
        );
    }
}
