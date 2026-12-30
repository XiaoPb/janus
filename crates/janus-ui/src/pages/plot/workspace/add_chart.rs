//! New charts are edited against a per-document draft, never a live chart slot.
use super::*;
const CHANNEL_WIDTH: f32 = 165.;
const UNIT_WIDTH: f32 = 65.;
const OPTION_WIDTH: f32 = 68.;
const CHANNEL_LIST_MAX_HEIGHT: f32 = 234.;

pub(super) fn append_empty(doc: &mut Document) -> bool {
    if doc.charts.len() >= 6 {
        doc.notice = Some("最多六张分图".into());
        return false;
    }
    let number = doc.charts.last().map_or(1, |c| c.number + 1);
    let mut chart = Chart::new(doc.metadata(), std::iter::empty()).numbered(number);
    chart.height = 200.;
    if let Some(first) = doc
        .charts
        .first()
        .filter(|_| doc.linked || doc.source.is_some())
    {
        chart.range = first.range;
        if doc.linked {
            chart.history.clone_from(&first.history);
            chart.redo.clone_from(&first.redo);
        }
    }
    doc.draft = None;
    doc.notice = None;
    doc.reveal_chart.set(Some(doc.charts.len()));
    doc.charts.push(chart);
    true
}

#[cfg(test)]
mod inline_tests {
    use super::*;

    #[test]
    fn empty_chart_is_appended_without_replacing_current_workspace() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        let n = doc.charts.len();
        let old_range = doc.charts[0].range;
        assert!(append_empty(&mut doc));
        assert!(doc.draft.is_none());
        assert_eq!(doc.charts.len(), n + 1);
        assert_eq!(doc.charts[0].range, old_range);
        assert!(doc.charts[n].lines.is_empty());
        assert_eq!(doc.charts[n].height, 200.);
    }
}

pub(super) fn panel(
    doc: &Document,
    draft: &Chart,
    tab: usize,
    t: Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let caption = if en { "Add chart" } else { "添加图" };
    let mut body = card(t).gap(px(space::XS)).child(
        row()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{caption} {}", draft.number)),
            )
            .child(div().flex_1())
            .child(format!("{} / 4", draft.lines.len())),
    );

    body = body.child(
        row()
            .child(choices::channels(doc, draft, None, en, cx))
            .child(choices::axis(doc, draft, None, en, cx))
            .child(choices::height(
                draft,
                tab,
                choices::HeightTarget::Draft(draft.number),
                en,
                cx,
            )),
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

pub(super) fn target(w: &mut PlotWorkspace, id: Option<usize>) -> Option<&mut Chart> {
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
    let total = doc.names().len();
    let candidate = first_unused(doc, draft);
    let heading = row()
        .text_sm()
        .text_color(rgb(t.ink_muted))
        .child(
            div()
                .w(px(CHANNEL_WIDTH))
                .child(if en { "Channel" } else { "通道分配" }),
        )
        .child(
            div()
                .w(px(UNIT_WIDTH))
                .child(if en { "Unit" } else { "单位" }),
        )
        .child(
            div()
                .w(px(OPTION_WIDTH))
                .child(if en { "Axis" } else { "坐标轴" }),
        )
        .child(
            div()
                .w(px(OPTION_WIDTH))
                .child(if en { "Color" } else { "线色" }),
        )
        .child(if en { "Visible" } else { "显示" });
    let mut columns = div()
        .id(SharedString::from(format!("assign-{id:?}")))
        .max_h(px(CHANNEL_LIST_MAX_HEIGHT))
        .overflow_y_scroll()
        .flex()
        .flex_col();
    let mut slots: Vec<_> = draft.lines.iter().enumerate().collect();
    slots.sort_by_key(|(_, line)| doc.display_rank(line.col));
    // Visual order does not change axis assignment or the stored first trace.
    for (i, line) in slots {
        let col = line.col;
        let name = &doc.names()[col];
        let axis = axis_label(draft, Some(i), draft.shared, en);
        let units = units(doc, name);
        let mut item = row()
            .flex_none()
            .border_b_1()
            .border_color(rgb(t.line))
            .child(
                div()
                    .w(px(CHANNEL_WIDTH))
                    .truncate()
                    .child(document_column_label(doc, col)),
            )
            .child(div().w(px(UNIT_WIDTH)).child(units.to_owned()))
            .child(div().w(px(OPTION_WIDTH)).child(axis));

        let key = format!("plot-assign-{id:?}-{col}");
        item = item
            .child(
                div()
                    .w(px(OPTION_WIDTH))
                    .child(choices::color(line, id, t, en, cx)),
            )
            .child(
                Switch::new(SharedString::from(format!("{key}-visible")))
                    .with_size(Size::Small)
                    .checked(line.visible)
                    .accessibility_label(format!("{} {name}", if en { "Show" } else { "显示" }))
                    .on_change(pane::listen(cx, move |app, b: &bool, _, cx| {
                        if let Some(l) = target(&mut app.plot_workspace, id)
                            .and_then(|c| c.lines.iter_mut().find(|l| l.col == col))
                        {
                            l.set_visible(*b);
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
    if matches!(doc.axis(), Axis::Frames { .. }) {
        return "—";
    }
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
    let name = &doc.names()[new];
    format!(
        "{} {} [{}]  →  {} [{}] · {}",
        if en { "Replace" } else { "替换" },
        document_column_label(doc, old),
        units(doc, &doc.names()[old]),
        document_column_label(doc, new),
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

fn first_unused(doc: &Document, chart: &Chart) -> Option<usize> {
    doc.ordered_cols()
        .into_iter()
        .find(|&col| !chart.lines.iter().any(|l| l.col == col))
}

#[test]
fn assignments_offer_the_next_channel_in_source_order() {
    let mut doc = Document::build(Import::sample().parse().unwrap());
    doc.source_order = [2, 1, 0].map(|i| doc.data.names[i].clone()).to_vec();
    let chart = Chart::new(&doc.data, [1].into_iter());
    assert_eq!(first_unused(&doc, &chart), Some(2));
}
