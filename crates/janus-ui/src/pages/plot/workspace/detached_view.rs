use super::{chart_art, metric_cells, source_devices, title_for_chart, trace_label};
use crate::{JanusApp, pages::plot::channel_color, ui::design::space};
use gpui_kit::{
    AnyWindowHandle, Context, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window,
    component::button::Button, div, px, rgb,
};
use std::collections::BTreeMap;

pub(super) struct DetachedView {
    owner: WeakEntity<JanusApp>,
    primary: AnyWindowHandle,
    tab: usize,
    ranges: BTreeMap<usize, (i64, i64)>,
}

impl DetachedView {
    pub(super) fn new(
        owner: WeakEntity<JanusApp>,
        tab: usize,
        primary: AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(entity) = owner.upgrade() {
            cx.observe(&entity, |_, _, cx| cx.notify()).detach();
            cx.observe_release_in(&entity, window, |_, _, window, _| window.remove_window())
                .detach();
        }
        Self {
            owner,
            primary,
            tab,
            ranges: BTreeMap::new(),
        }
    }
}

impl Render for DetachedView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().id("detached-plot").size_full().overflow_y_scroll();
        let Some(owner) = self.owner.upgrade() else {
            return root;
        };
        let app = owner.read(cx);
        let t = app
            .preferences
            .appearance_for(crate::Route::Plot)
            .appearance_tokens(crate::ui::Tokens::for_theme(app.theme));
        let en = app.language == janus_services::Language::English;
        let w = &app.plot_workspace;
        let root = root
            .bg(rgb(t.background))
            .text_color(rgb(t.ink))
            .flex()
            .flex_col()
            .gap(px(space::MD))
            .p(px(space::MD));
        if self.tab == 0 {
            let weak = self.owner.clone();
            let primary = self.primary;
            return root
                .child(
                    Button::new("detached-open-csv")
                        .label(if en { "Open CSV" } else { "鎵撳紑 CSV" })
                        .on_click(move |_, _, cx| {
                            let _ = primary.update(cx, |_, window, cx| {
                                let _ = weak.update(cx, |app, cx| {
                                    app.goto(crate::Route::Plot);
                                    app.plot_workspace.choose_csv(window, cx);
                                    cx.notify();
                                });
                            });
                        }),
                )
                .children(
                    (!app.is_mock())
                        .then(|| source_devices::panel_for(app, t, en, self.owner.clone())),
                );
        }
        let Some(doc) = w.document(self.tab) else {
            return root;
        };
        let extent = doc.data.extent();
        let ranges = &self.ranges;
        root.children(doc.charts.iter().enumerate().map(|(i, original)| {
            let mut chart = original.clone();
            let number = chart.number;
            if let Some(range) = ranges.get(&number) {
                let clipped = (range.0.max(extent.0), range.1.min(extent.1));
                if clipped.0 < clipped.1 {
                    chart.range = clipped;
                }
            }
            let range = chart.range;
            chart.cursor = None;
            chart.selection = None;
            let plot = div()
                .id(("detached-chart", number))
                .h(px(chart.height))
                .child(chart_art(doc, &chart, t, false, |_, _, _| {}))
                .on_scroll(cx.listener(move |view, e: &gpui_kit::ScrollEvent, _, cx| {
                    let delta = f32::from(e.delta.pixel_delta(px(space::LG)).y);
                    if e.modifiers.control && delta != 0. {
                        view.ranges.insert(number, zoom(extent, range, delta > 0.));
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, e: &gpui_kit::MouseDownEvent, _, cx| {
                        if e.click_count == 2 && view.ranges.remove(&number).is_some() {
                            cx.notify();
                        }
                    }),
                );
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(space::SM))
                .p(px(space::MD))
                .bg(rgb(t.surface))
                .child(title_for_chart(doc, i, en))
                .child(plot)
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_xs()
                        .text_color(rgb(t.ink_muted))
                        .child(doc.data.axis.display(chart.range.0))
                        .child(doc.data.axis.display(chart.range.1)),
                )
                .child(div().flex().flex_wrap().gap(px(space::MD)).children(
                    chart.lines.iter().filter(|line| line.visible).map(|line| {
                        div()
                            .text_color(rgb(channel_color(&t, line.color)))
                            .child(trace_label(doc, line.col, 32))
                            .children(doc.show_stats.then(|| {
                                let stats = doc.data.window(line.col, range, line.delta).stats;
                                div().text_xs().text_color(rgb(t.ink_muted)).child(
                                    metric_cells(stats, en)
                                        .into_iter()
                                        .map(|(key, value)| format!("{key} {value}"))
                                        .collect::<Vec<_>>()
                                        .join(" · "),
                                )
                            }))
                    }),
                ))
        }))
    }
}

fn zoom(extent: (i64, i64), range: (i64, i64), inward: bool) -> (i64, i64) {
    let (lo, hi) = (i128::from(extent.0), i128::from(extent.1));
    if lo >= hi {
        return extent;
    }
    let (start, end) = (i128::from(range.0), i128::from(range.1));
    let span = (end - start).max(1);
    let target = (if inward {
        span * 4 / 5
    } else {
        span * 5 / 4 + 1
    })
    .clamp(1, hi - lo);
    let left = ((start + end - target) / 2).clamp(lo, hi - target);
    (left as i64, (left + target) as i64)
}

#[cfg(test)]
mod tests {
    use super::zoom;
    #[test]
    fn detached_zoom_is_bounded_and_handles_large_timestamps() {
        assert_eq!(zoom((0, 100), (20, 80), true), (26, 74));
        assert_eq!(zoom((0, 100), (0, 100), false), (0, 100));
        let range = zoom((i64::MIN, i64::MAX), (i64::MIN, i64::MAX), true);
        assert!(range.0 > i64::MIN && range.1 < i64::MAX);
    }
}
