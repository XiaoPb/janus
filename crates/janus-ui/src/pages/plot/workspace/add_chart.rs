//! New charts are edited against a per-document draft, never a live chart slot.
use super::*;

pub(super) fn panel(
    doc: &Document,
    draft: &Chart,
    t: Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let caption = if en { "Add chart" } else { "添加图" };
    let mut body = card(t)
        .gap_1()
        .child(
            row()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                    "{caption} {} · {}",
                    doc.charts.len() + 1,
                    if en {
                        "Compare channels"
                    } else {
                        "跨通道对比"
                    }
                )))
                .child(div().flex_1())
                .child(format!("{} / 4", draft.lines.len())),
        )
        .child(div().text_sm().text_color(rgb(t.ink_muted)).child(if en {
            "Reuse columns across charts. Hidden channels still use a slot."
        } else {
            "同一列可用于多张图表。隐藏的通道仍占用名额。"
        }));
    let shared = axis_unit(doc, draft).is_some();
    body = body.child(
        row()
            .child(button(
                "draft-axis",
                match (en, draft.shared) {
                    (true, true) => "Shared Y",
                    (true, false) => "Separate Y",
                    (false, true) => "共用 Y 轴",
                    (false, false) => "独立 Y 轴",
                },
                cx,
                move |w, _, _| {
                    if let Some(c) = w.current_mut().and_then(|d| d.draft.as_mut()) {
                        if shared {
                            c.shared = !c.shared;
                            c.error = None;
                        } else {
                            c.error = Some("共轴要求所有列名以相同 [单位] 结尾".into());
                        }
                    }
                },
            ))
            .child(button(
                "draft-height",
                format!("{} px", draft.height),
                cx,
                |w, _, _| {
                    if let Some(c) = w.current_mut().and_then(|d| d.draft.as_mut()) {
                        c.height = if c.height < 150. {
                            183.
                        } else if c.height < 220. {
                            285.
                        } else {
                            116.
                        };
                    }
                },
            ))
            .child(div().text_sm().child(if en {
                "Visible window · Raw samples"
            } else {
                "可见窗口 · 原始样本"
            })),
    );
    let mut columns = div()
        .id("draft-columns")
        .max_h(px(234.))
        .overflow_y_scroll()
        .flex()
        .flex_col();
    for (col, name) in doc.data.names.iter().enumerate() {
        let slot = draft.lines.iter().position(|l| l.col == col);
        let axis = match (slot, en, draft.shared) {
            (None, _, _) => "—".to_owned(),
            (Some(_), true, true) => "Shared".into(),
            (Some(_), false, true) => "共轴".into(),
            (Some(i), _, false) => format!(
                "{} {}",
                match (en, i % 2) {
                    (true, 0) => "Left",
                    (true, _) => "Right",
                    (false, 0) => "左轴",
                    (false, _) => "右轴",
                },
                i / 2 + 1
            ),
        };
        let units = if doc.is_example && matches!(name.as_str(), "Green" | "IR" | "Red" | "Blue") {
            "ADC"
        } else if doc.is_example && matches!(name.as_str(), "AccX" | "AccY" | "AccZ") {
            "g"
        } else {
            name.strip_suffix(']')
                .and_then(|s| s.rsplit_once('['))
                .map_or("—", |(_, u)| u)
        };
        let control = button(
            &format!("draft-select-{col}"),
            format!(
                "{} {}",
                if slot.is_some() { "✓" } else { "+" },
                name.chars().take(24).collect::<String>()
            ),
            cx,
            move |w, _, _| {
                if let Some(c) = w.current_mut().and_then(|d| d.draft.as_mut()) {
                    c.assign(col);
                }
            },
        )
        .tooltip(name.clone());
        let mut item = row()
            .flex_none()
            .border_b_1()
            .border_color(rgb(t.line))
            .child(div().w(px(210.)).child(if slot.is_some() {
                control.primary()
            } else {
                control
            }))
            .child(div().w(px(65.)).child(units.to_owned()))
            .child(div().w(px(88.)).child(axis))
            .child(div().text_color(rgb(channel_color(&t, col))).child("●"));
        if let Some(i) = slot {
            item = item.child(div().flex_1()).child(button(
                &format!("draft-visible-{col}"),
                match (en, draft.lines[i].visible) {
                    (true, true) => "Shown",
                    (true, false) => "Hidden",
                    (false, true) => "显示",
                    (false, false) => "隐藏",
                },
                cx,
                move |w, _, _| {
                    if let Some(line) = w
                        .current_mut()
                        .and_then(|d| d.draft.as_mut())
                        .and_then(|c| c.lines.iter_mut().find(|l| l.col == col))
                    {
                        line.visible = !line.visible;
                    }
                },
            ));
        }
        columns = columns.child(item);
    }
    body = body.child(columns);
    if let Some(error) = &draft.error {
        body = body.child(div().text_color(rgb(t.danger)).child(
            if en && error == "至少选择一个通道" {
                "Choose a channel first".into()
            } else {
                status(error, en)
            },
        ));
    }
    body.child(
        row()
            .child(div().flex_1())
            .child(button(
                "draft-cancel",
                if en { "Cancel" } else { "取消" },
                cx,
                |w, _, _| {
                    if let Some(doc) = w.current_mut() {
                        doc.draft = None;
                    }
                },
            ))
            .child(
                button(
                    "draft-commit",
                    if en {
                        "Add and plot"
                    } else {
                        "添加并绘图"
                    },
                    cx,
                    |w, _, _| {
                        if let Some(doc) = w.current_mut() {
                            doc.commit_chart();
                        }
                    },
                )
                .primary(),
            ),
    )
    .into_any_element()
}
