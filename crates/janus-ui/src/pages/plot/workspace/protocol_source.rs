//! The current Mock scope publishes one decoded field per endpoint + RX route.
//! A changing binding never redirects a user's selection to another route.
use super::*;
use janus_services::protocol_mock::{Field as PublishedField, TARGETS, Target};

fn matches_route(source: &Source, target: Target) -> bool {
    source.endpoint == target.id && source.route == target.rx
}

pub(super) fn binding_target(source: &Source) -> Option<usize> {
    TARGETS
        .iter()
        .position(|&target| matches_route(source, target))
}

pub(super) fn endpoint_label(source: &Source) -> &str {
    binding_target(source)
        .map(|ix| TARGETS[ix].label)
        .unwrap_or(&source.endpoint)
}

pub(super) fn initial_target(sources: &[Source]) -> usize {
    TARGETS
        .iter()
        .position(|&target| sources.iter().any(|s| matches_route(s, target)))
        .unwrap_or(0)
}

fn published(sources: &[Source], selected: usize) -> Option<&Source> {
    let target = *TARGETS.get(selected)?;
    let mut found = sources.iter().filter(|s| matches_route(s, target));
    let first = found.next()?;
    // Fail closed if a future provider emits multiple fields for one route:
    // this single-field Mock must never start an arbitrary stream.
    found.next().is_none().then_some(first)
}

impl PlotWorkspace {
    /// Inspect the selected mock route only; starting a plot still needs confirmation.
    pub(crate) fn show_bound_source(&mut self, expected: &janus_services::LiveSource) -> bool {
        let Some(ix) = TARGETS
            .iter()
            .position(|t| t.id == expected.endpoint && t.rx == expected.route)
        else {
            return false;
        };
        if self.parity_sources.is_some()
            || !published(&self.sources, ix).is_some_and(|s| {
                s.session == expected.session.session_id
                    && s.epoch == expected.session.epoch
                    && s.binding == expected.binding_id
                    && s.revision == expected.revision
                    && s.channel == expected.channel
            })
        {
            return false;
        }
        // A previous attempt takes precedence over the source chooser in
        // source_page. Retire it only after validating this explicit jump.
        self.first_frame = None;
        self.select_tab(0);
        self.source_target = ix;
        self.entry = SourcePage::Protocol;
        true
    }
}

pub(super) fn field_unit(source: &Source) -> Option<&'static str> {
    PublishedField::ALL
        .into_iter()
        .find(|f| f.key() == source.channel)
        .map(PublishedField::unit)
        .filter(|unit| !unit.trim().is_empty())
}

pub(super) fn output(source: &Source) -> String {
    field_unit(source)
        .map(|unit| format!("{} · {unit}", source.channel))
        .unwrap_or_else(|| source.channel.clone())
}

fn column(title: &'static str, t: Tokens) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .flex_none()
        .child(div().text_sm().text_color(rgb(t.ink_muted)).child(title))
}

pub(super) fn panel(w: &PlotWorkspace, t: Tokens, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    let ix = w.source_target;
    let target = TARGETS[ix];
    let current = published(&w.sources, ix);
    let name = if en { "Endpoint" } else { "端口" };
    let chooser = choices::single(
        Button::new("plot-source-endpoint")
            .outline()
            .label(target.label)
            .accessibility_label(format!("{name}: {}", target.label))
            .child(Icon::new(IconId::Expand).size(px(14.))),
        TARGETS
            .iter()
            .enumerate()
            .map(|(id, item)| (item.label.to_owned(), id == ix, false))
            .collect(),
        cx,
        move |w, id| {
            if id < TARGETS.len()
                && w.source_target == ix
                && w.entry == SourcePage::Protocol
                && w.first_frame.is_none()
                && w.live.is_none()
            {
                w.source_target = id;
            }
        },
    );
    let binding = current
        .map(|s| format!("Mock #{} · r{}", s.binding, s.revision))
        .unwrap_or_else(|| if en { "Unbound" } else { "未绑定" }.into());
    let manage = Button::new("plot-source-manage")
        .link()
        .label(match (current.is_some(), en) {
            (false, true) => "Bind protocol",
            (false, false) => "去绑定协议",
            (true, true) => "View binding",
            (true, false) => "查看协议绑定",
        })
        .on_click(cx.listener(move |app, _, _, cx| {
            if app.plot_workspace.source_target == ix && app.protocol_panel.inspect_from_plot(ix) {
                app.goto(crate::Route::Protocols);
                cx.notify();
            }
        }));
    let layout = row()
        .gap_4()
        .child(column(name, t).child(chooser))
        .child(
            column(
                if en {
                    "Applied binding"
                } else {
                    "生效协议配置"
                },
                t,
            )
            .child(div().h(px(32.)).flex().items_center().child(binding)),
        )
        .child(
            column(if en { "Output field" } else { "输出字段" }, t).child(
                div()
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .child(current.map(output).unwrap_or_else(|| "—".into())),
            ),
        );
    let mut preview = div()
        .flex()
        .flex_col()
        .items_center()
        .rounded_md()
        .bg(rgb(t.surface_hover))
        .p_4()
        .gap_2();
    if let Some(source) = current.cloned() {
        let title = if en {
            format!("{} is ready", target.label)
        } else {
            format!("{} 已就绪", target.label)
        };
        let summary = if en {
            format!("{} · 1 chart · Mock 10 Hz", output(&source))
        } else {
            format!("{} · 1 张图表 · Mock 10 Hz", output(&source))
        };
        preview = preview
            .child(
                Icon::new(IconId::Success)
                    .size(px(24.))
                    .text_color(rgb(t.accent)),
            )
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().text_color(rgb(t.ink_muted)).child(summary))
            .child(
                button(
                    "start-plot",
                    if en { "Start plot" } else { "开始绘图" },
                    cx,
                    move |w, _, _| {
                        if w.entry == SourcePage::Protocol
                            && w.active == 0
                            && w.first_frame.is_none()
                            && w.source_target == ix
                            && published(&w.sources, ix) == Some(&source)
                        {
                            w.await_first(source.clone());
                        }
                    },
                )
                .primary(),
            );
    } else {
        preview = preview
            .child(
                Icon::new(IconId::Warning)
                    .size(px(24.))
                    .text_color(rgb(t.ink_muted)),
            )
            .child(div().font_weight(FontWeight::SEMIBOLD).child(if en {
                "No published field"
            } else {
                "暂无已发布字段"
            }))
            .child(div().text_color(rgb(t.ink_muted)).child(if en {
                "Apply a binding in Protocols, then return here."
            } else {
                "请在设备协议中应用绑定，然后返回绘图。"
            }));
    }
    card(t)
        .gap_3()
        .child(
            row()
                .pb_2()
                .border_b_1()
                .border_color(rgb(t.line))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(if en {
                    "Protocol source"
                } else {
                    "协议数据源"
                }))
                .child(div().text_sm().text_color(rgb(t.ink_muted)).child(if en {
                    "Only decoded numeric fields are plotted."
                } else {
                    "仅绘制协议解析后的数值字段，不直接绘制原始字节。"
                })),
        )
        .child(layout)
        .child(preview)
        .child(
            row().child(manage).child(div().flex_1()).child(
                div()
                    .text_color(rgb(t.ink_muted))
                    .child(format!("RX · {}", target.rx)),
            ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(ix: usize) -> Source {
        Source {
            endpoint: TARGETS[ix].id.into(),
            route: TARGETS[ix].rx.into(),
            ..Source::demo()
        }
    }
    #[test]
    fn endpoint_labels_require_the_exact_route_and_preserve_detached_names() {
        assert_eq!(endpoint_label(&sample(0)), "UART · COM3");
        for (ix, target) in TARGETS.iter().enumerate() {
            assert_eq!(endpoint_label(&sample(ix)), target.label);
        }
        let mut unmatched = sample(0);
        unmatched.route = "other".into();
        assert_eq!(endpoint_label(&unmatched), unmatched.endpoint);
        assert_eq!(endpoint_label(&Source::demo()), "Mock / gateway");
    }

    #[test]
    fn topic_selection_never_follows_a_different_binding() {
        let a = sample(3);
        let mut b = sample(4);
        b.revision = 2;
        b.binding = 5;
        b.channel = "voltage".into();
        let mut sources = vec![b.clone(), a.clone()];
        assert_eq!(binding_target(&a), Some(3));
        assert_eq!(binding_target(&b), Some(4));
        assert_eq!(binding_target(&Source::demo()), None);
        assert_eq!(initial_target(&sources), 3);
        assert_eq!(published(&sources, 4), Some(&b));
        assert_eq!(output(&b), "voltage · V");
        sources.remove(0);
        assert!(published(&sources, 4).is_none());
        assert!(published(&sources, usize::MAX).is_none());
        assert_eq!(published(&sources, 3), Some(&a));
        sources.push(a);
        assert!(published(&sources, 3).is_none());
    }
    #[test]
    fn bound_revision_and_channel_must_match_the_confirmation() {
        let src = sample(0);
        let mut revised = src.clone();
        revised.revision += 1;
        assert_ne!(published(&[revised], 0), Some(&src));
        assert!(published(&[], 0).is_none());
        assert_eq!(initial_target(&[]), 0);
    }
}
