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
    body = body.child(assignments(doc, draft, None, t, en, cx));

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

fn target(w: &mut PlotWorkspace, id: Option<usize>) -> Option<&mut Chart> {
    let doc = w.current_mut()?;
    match id {
        Some(i) => doc.charts.get_mut(i),
        None => doc.draft.as_mut(),
    }
}

pub(super) fn assignments(
    doc: &Document,
    draft: &Chart,
    id: Option<usize>,
    t: Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let total = doc.data.names.len();
    let candidate = (0..total).find(|&col| !draft.lines.iter().any(|l| l.col == col));
    let heading = row()
        .text_sm()
        .text_color(rgb(t.ink_muted))
        .child(
            div()
                .w(px(165.))
                .child(if en { "Channel" } else { "通道分配" }),
        )
        .child(div().w(px(65.)).child(if en { "Unit" } else { "单位" }))
        .child(div().w(px(68.)).child(if en { "Axis" } else { "坐标轴" }))
        .child(div().w(px(68.)).child(if en { "Color" } else { "线色" }))
        .child(if en { "Visible" } else { "显示" });
    let mut columns = div()
        .id(SharedString::from(format!("assign-{id:?}")))
        .max_h(px(234.))
        .overflow_y_scroll()
        .flex()
        .flex_col();
    for (col, name) in doc.data.names.iter().enumerate() {
        let slot = draft.lines.iter().position(|l| l.col == col);
        let axis = axis_label(draft, slot, draft.shared, en);
        let units = units(doc, name);
        let control = button(
            &format!("select-{id:?}-{col}"),
            format!(
                "{} {}",
                if slot.is_some() { "✓" } else { "+" },
                name.chars().take(16).collect::<String>()
            ),
            cx,
            move |w, _, _| {
                if let Some(c) = target(w, id) {
                    c.assign(col);
                }
            },
        )
        .tooltip(name.clone());
        let mut item = row()
            .flex_none()
            .border_b_1()
            .border_color(rgb(t.line))
            .child(div().w(px(165.)).child(if slot.is_some() {
                control.primary()
            } else {
                control
            }))
            .child(div().w(px(65.)).child(units.to_owned()))
            .child(div().w(px(68.)).child(axis));
        if let Some(i) = slot {
            let line = &draft.lines[i];
            let key = format!("plot-assign-{id:?}-{col}");
            let count = t.channel_palette().len();
            item = item
                .child(
                    div().w(px(68.)).child(
                        button(&format!("{key}-color"), "●  ›", cx, move |w, _, _| {
                            if let Some(l) = target(w, id)
                                .and_then(|c| c.lines.iter_mut().find(|l| l.col == col))
                            {
                                l.color = (l.color + 1) % count;
                            }
                        })
                        .text_color(rgb(channel_color(&t, line.color)))
                        .tooltip(if en {
                            "Cycle line color"
                        } else {
                            "切换线色"
                        }),
                    ),
                )
                .child(
                    Switch::new(SharedString::from(format!("{key}-visible")))
                        .with_size(Size::Small)
                        .checked(line.visible)
                        .accessibility_label(format!("{} {name}", if en { "Show" } else { "显示" }))
                        .on_change(cx.listener(move |app, b: &bool, _, cx| {
                            if let Some(l) = target(&mut app.plot_workspace, id)
                                .and_then(|c| c.lines.iter_mut().find(|l| l.col == col))
                            {
                                l.visible = *b;
                                cx.notify()
                            }
                        })),
                )
                .child(div().flex_1());
            if i != 0 {
                item = item.child(button(
                    &format!("{key}-first"),
                    if en { "First" } else { "置首" },
                    cx,
                    move |w, _, _| {
                        if let Some(c) = target(w, id) {
                            c.promote(col);
                        }
                    },
                ));
            }
            if id.is_some()
                && let Some(new) = candidate
            {
                item = item.child(button(
                    &format!("{key}-replace"),
                    if en { "Replace" } else { "替换" },
                    cx,
                    move |w, _, _| {
                        if let Some(c) = target(w, id) {
                            c.draft_replacement(col, new, total);
                        }
                    },
                ));
            }
        }
        columns = columns.child(item);
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .child(heading)
        .child(columns)
        .into_any_element()
}

fn axis_label(draft: &Chart, slot: Option<usize>, shared: bool, en: bool) -> String {
    let visible = slot
        .filter(|&i| draft.lines[i].visible)
        .map(|i| draft.lines[..i].iter().filter(|l| l.visible).count());
    match (visible, en, shared) {
        (None, _, _) => "—".to_owned(),
        (Some(_), true, true) => "Shared".into(),
        (Some(_), false, true) => "共轴".into(),
        (Some(i), _, false) => side(i, en),
    }
}
fn units<'a>(doc: &Document, name: &'a str) -> &'a str {
    if doc.is_example && matches!(name, "Green" | "IR" | "Red" | "Blue") {
        "ADC"
    } else if doc.is_example && matches!(name, "AccX" | "AccY" | "AccZ") {
        "g"
    } else {
        name.strip_suffix(']')
            .and_then(|s| s.rsplit_once('['))
            .map_or("—", |(_, u)| u)
    }
}
// Applying a replacement always returns to independent axes and reveals the new trace.
pub(super) fn preview(doc: &Document, chart: &Chart, old: usize, new: usize, en: bool) -> String {
    let slot = chart.lines.iter().position(|l| l.col == old).unwrap();
    let i = chart.lines[..slot].iter().filter(|l| l.visible).count();
    let axis = side(i, en);
    let name = &doc.data.names[new];
    format!(
        "{} {} [{}]  →  {} [{}] · {}",
        if en { "Replace" } else { "替换" },
        doc.data.names[old],
        units(doc, &doc.data.names[old]),
        name,
        units(doc, name),
        axis
    )
}
fn side(i: usize, en: bool) -> String {
    format!(
        "{} {}",
        match (en, i % 2) {
            (true, 0) => "Left",
            (true, _) => "Right",
            (false, 0) => "左轴",
            (false, _) => "右轴",
        },
        i / 2 + 1
    )
}
