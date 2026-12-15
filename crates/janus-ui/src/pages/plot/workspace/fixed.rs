use super::*;

const RANGE_INPUT_WIDTH: f32 = 104.;

fn field(name: &'static str, input: &Field) -> gpui_kit::Div {
    row().child(label(name)).child(
        div()
            .w(px(RANGE_INPUT_WIDTH))
            .child(regular_input(input).aria_label(name)),
    )
}

pub(super) struct Draft {
    tab: usize,
    chart: usize,
    fields: [Field; 2],
    invalid: bool,
}

fn seeds(range: Option<(f64, f64)>) -> [String; 2] {
    range
        .map(|(a, b)| [a.to_string(), b.to_string()])
        .unwrap_or_default()
}

fn apply(chart: &mut Chart, lo: &str, hi: &str) -> bool {
    let Some(range) = super::super::YRange::parse(lo, hi).and_then(|r| r.domain()) else {
        return false;
    };
    chart.fixed = Some(range);
    chart.scale = 1.;
    chart.error = None;
    true
}

pub(super) fn begin(w: &mut PlotWorkspace, id: usize, window: &mut Window, cx: &mut Cx<'_>) {
    let Some(doc) = w.current_mut() else { return };
    let Some(chart) = doc.charts.get_mut(id) else {
        return;
    };
    chart.configure = false;
    chart.replacement = None;
    chart.channel_draft = None;
    chart.offsets = false;
    chart.tools = false;
    let fields = seeds(chart.fixed)
        .map(|value| cx.new(|cx| InputState::new(window, cx).default_value(value)));
    doc.reveal_chart.set(Some(id));
    let tab = w.pane.active;
    w.pane.fixed_editor = Some(Draft {
        tab,
        chart: id,
        fields,
        invalid: false,
    });
    // Wait until the native menu releases focus; do not steal it after navigation.
    let view = cx.entity().downgrade();
    window.on_next_frame(move |window, cx| {
        let _ = view.update(cx, |app, cx| {
            pane::apply(app, window, cx, |app, window, cx| {
                let w = &app.plot_workspace;
                if (w.pane.detached || (app.route == crate::Route::Plot && !app.searching))
                    && w.pane.active == tab
                    && let Some(draft) = &w.pane.fixed_editor
                    && draft.owns(tab, id)
                {
                    focus(&draft.fields[0], window, cx);
                }
            });
        });
    });
}

fn focus(field: &Field, window: &mut Window, cx: &mut Cx<'_>) {
    field.update(cx, |field, cx| {
        field.focus(window, cx);
        field.select_all(window, cx);
    });
}

fn finish(
    w: &mut PlotWorkspace,
    tab: usize,
    id: usize,
    commit: bool,
    window: &mut Window,
    cx: &mut Cx<'_>,
) {
    if w.pane.active != tab {
        return;
    }
    let Some(mut draft) = w.pane.fixed_editor.take() else {
        return;
    };
    if !draft.owns(tab, id) {
        w.pane.fixed_editor = Some(draft);
        return;
    }
    if commit {
        let Some(chart) = w.current_mut().and_then(|d| d.charts.get_mut(id)) else {
            return;
        };
        let [lo, hi] = draft.fields.each_ref().map(|f| f.read(cx).value());
        if !apply(chart, &lo, &hi) {
            draft.invalid = true;
            let bad_min = !lo.trim().parse::<f64>().is_ok_and(f64::is_finite);
            focus(&draft.fields[usize::from(!bad_min)], window, cx);
            w.pane.fixed_editor = Some(draft);
            return;
        }
    }
    window.focus(&w.pane.handles[id], cx);
}

impl Draft {
    pub(super) fn owns(&self, tab: usize, chart: usize) -> bool {
        self.tab == tab && self.chart == chart
    }
    pub(super) fn panel(&self, t: Tokens, en: bool, cx: &mut Cx<'_>) -> gpui_kit::Div {
        let (tab, id) = (self.tab, self.chart);
        let mut bar = row().gap(px(space::SM));
        for i in 0..2 {
            let input = self.fields[i].clone();
            let next = self.fields[1].clone();
            let name = match (i, en) {
                (0, true) => "Y min",
                (0, false) => "Y 下限",
                (_, true) => "Y max",
                (_, false) => "Y 上限",
            };
            bar = bar.child(field(name, &self.fields[i]).capture_key_down(pane::listen(
                cx,
                move |app, e: &KeyDownEvent, window, cx| {
                    if input.read(cx).is_composing() {
                        return;
                    }
                    let w = &mut app.plot_workspace;
                    if w.pane.active != tab
                        || !w
                            .pane
                            .fixed_editor
                            .as_ref()
                            .is_some_and(|d| d.owns(tab, id))
                    {
                        return;
                    }
                    match e.keystroke.key.as_str() {
                        "escape" => finish(w, tab, id, false, window, cx),
                        "enter" if i == 0 => focus(&next, window, cx),
                        "enter" => finish(w, tab, id, true, window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                    cx.notify();
                },
            )));
        }
        bar = bar
            .child(
                button(
                    &format!("fixed-{id}-apply"),
                    if en { "Apply" } else { "应用" },
                    cx,
                    move |w, win, cx| finish(w, tab, id, true, win, cx),
                )
                .primary(),
            )
            .child(button(
                &format!("fixed-{id}-cancel"),
                if en { "Cancel" } else { "取消" },
                cx,
                move |w, win, cx| finish(w, tab, id, false, win, cx),
            ));
        let mut panel = div().flex().flex_col().gap(px(space::XS)).child(bar);
        if self.invalid {
            panel = panel.child(
                div()
                    .text_color(rgb(t.danger))
                    .child(status("请输入有限数字，且 Y 下限小于上限", en)),
            );
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x_navigation_with_link_off_does_not_change_other_charts_or_fixed_y() {
        let mut d = Document::build(Import::sample().parse().unwrap());
        d.linked = false;
        d.navigate(1, 100, 300);
        assert!(apply(&mut d.charts[1], "-2", "2"));
        d.navigate(0, 70, 280);
        assert_eq!(d.charts[1].range, (100, 300));
        assert_eq!(d.charts[1].fixed, Some((-2., 2.)));
        assert_eq!(d.charts[0].range, (70, 280));
        assert_eq!(d.charts[0].fixed, None);
        d.reset_viewports();
        assert!(d.charts.iter().all(|c| c.fixed.is_none()));
    }
    #[test]
    fn invalid_bounds_leave_the_existing_chart_intact_and_recovery_is_local() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        assert!(doc.charts.len() >= 2);
        doc.linked = true;
        let other = doc.charts[1].range;
        let chart = &mut doc.charts[0];
        chart.scale = 1.5;
        chart.fixed = Some((-10., 0.));
        for (lo, hi) in [
            ("1", "1"),
            ("2", "-4"),
            ("NaN", "20"),
            ("0", "inf"),
            ("", "3"),
        ] {
            assert!(!apply(chart, lo, hi));
            assert_eq!(chart.fixed, Some((-10., 0.)));
            assert_eq!(chart.scale, 1.5);
        }
        assert!(apply(chart, " 440 ", "700"));
        assert_eq!(chart.scale, 1.);
        assert_eq!(seeds(chart.fixed), ["440", "700"]);
        assert_eq!(seeds(doc.charts[1].fixed), ["", ""]);
        assert_eq!(doc.charts[1].range, other);
    }
}
