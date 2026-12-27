//! Explicit Mock first-frame transition. Only decoded, matching numeric
//! samples may create a dataset. No transport is opened by this module.
use super::*;

pub(super) struct Pending {
    pub(super) source: Source,
    generation: u64,
    pub(super) bad_width: Option<usize>,
}
impl Pending {
    fn new(source: Source, generation: u64) -> Self {
        Self {
            source,
            generation,
            bad_width: None,
        }
    }
    fn cancel(slot: &mut Option<Self>, generation: u64) {
        if slot.as_ref().is_some_and(|p| p.generation == generation) {
            *slot = None;
        }
    }
    // A decoded Mock projection, not transport bytes. A rejected attempt
    // cannot subsequently publish samples, including late success events.
    fn accept<'a>(
        &mut self,
        source: &Source,
        generation: u64,
        values: &'a [f64],
    ) -> Option<&'a [f64]> {
        if generation != self.generation || source != &self.source || self.bad_width.is_some() {
            return None;
        }
        if values.len() != source.projection()?.columns().len() {
            self.bad_width = Some(values.len());
            return None;
        }
        values.iter().all(|v| v.is_finite()).then_some(values)
    }
}
impl PlotWorkspace {
    pub(super) fn await_first(&mut self, source: Source) -> bool {
        if self.live.is_some() || !source.uniquely_published_by(&self.sources) {
            return false;
        }
        self.clock += 1;
        self.first_frame = Some(Pending::new(source, self.clock));
        true
    }
    pub(super) fn mock_incomplete(&mut self, source: &Source, generation: u64) -> bool {
        if !source.uniquely_published_by(&self.sources) || self.live.is_some() {
            return false;
        }
        let Some(p) = self.first_frame.as_mut() else {
            return false;
        };
        if p.bad_width.is_some() {
            return false;
        }
        let _ = p.accept(source, generation, &[]);
        p.bad_width == Some(0)
    }
    fn accept_first(&mut self, generation: u64, source: &Source, values: &[f64], cx: &mut Cx<'_>) {
        if self.live.is_some() || !source.uniquely_published_by(&self.sources) {
            return;
        }
        let Some(value) = self
            .first_frame
            .as_mut()
            .and_then(|p| p.accept(source, generation, values))
        else {
            return;
        };
        self.first_frame = None;
        self.start_live(source.clone(), cx);
        if let Some(doc) = &mut self.live {
            doc.receive_frame(source, doc.generation, value);
        }
    }
}
pub(super) fn panel(p: &Pending, t: Tokens, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    let source = p.source.clone();
    let target = janus_services::protocol_mock::TARGETS
        .iter()
        .find(|s| s.id == source.endpoint && s.rx == source.route)
        .map(|s| s.label)
        .unwrap_or(&source.endpoint);
    let gen_id = p.generation;
    let mut body = card(t)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(if en {
            "Protocol source · Mock"
        } else {
            "协议数据源 · Mock"
        }))
        .child(div().text_sm().text_color(rgb(t.ink_muted)).child(if en {
            "Only decoded numeric fields are plotted."
        } else {
            "仅绘制协议解析后的数值字段，不读取原始字节。"
        }))
        .child(
            row()
                .child(div().text_color(rgb(t.ink_muted)).child(if en {
                    "Endpoint"
                } else {
                    "端口"
                }))
                .child(target.to_owned())
                .child(source.route.clone()),
        )
        .child(
            row()
                .child(div().text_color(rgb(t.ink_muted)).child(if en {
                    "Binding"
                } else {
                    "协议绑定"
                }))
                .child(format!("#{} / r{}", source.binding, source.revision))
                .child(div().text_color(rgb(t.ink_muted)).child(if en {
                    "Output"
                } else {
                    "输出字段"
                }))
                .child(protocol_source::output(&source)),
        );
    let selected = source.clone();
    let valid = source.clone();
    let bad = source.clone();
    let width = source.projection().map_or(0, |field| field.columns().len());
    let actions = if let Some(actual) = p.bad_width {
        body=body.child(div().p(px(space::MD)).rounded(crate::ui::design::corner::MD).bg(crate::theme::glass::secondary_fill(t)).border_1().border_color(rgb(t.danger))
            .child(row().child(Icon::new(IconId::Warning).size(px(control::NAV_ICON)).text_color(rgb(t.danger))).child(div().text_color(rgb(t.danger)).child(if en{"Frame decoding failed"}else{"帧解析失败"})))
            .child(div().text_sm().child(if en{format!("Expected {width} decoded field(s), got {actual}. Skipped this frame; no chart or statistics were created.")}else{format!("字段长度不匹配：预期 {width} 个数值，收到 {actual} 个。无效帧已跳过，未创建图表，也未计入统计。")})));
        row().child(
            button(
                "retry-first",
                if en { "Retry decoding" } else { "重试解析" },
                cx,
                move |w, _, _| {
                    if w.first_frame
                        .as_ref()
                        .is_some_and(|p| p.generation == gen_id && p.bad_width.is_some())
                    {
                        w.await_first(valid.clone());
                    }
                },
            )
            .primary(),
        )
    } else {
        body = body.child(
            div()
                .p(px(space::MD))
                .rounded(crate::ui::design::corner::MD)
                .bg(crate::theme::glass::fill(
                    t,
                    t.accent_soft,
                    crate::theme::glass::Layer::Dialog,
                ))
                .text_color(rgb(t.ink))
                .child(if en {
                    "Waiting for the first valid frame"
                } else {
                    "等待首个有效数据帧"
                })
                .child(div().text_sm().child(if en {
                    "A complete decoded frame starts the plot."
                } else {
                    "解析器运行中，收到完整有效帧后自动开始绘图。"
                })),
        );
        row()
            .child(
                button(
                    "receive-first",
                    if en {
                        "Simulate data"
                    } else {
                        "模拟收到数据"
                    },
                    cx,
                    move |w, _, cx| {
                        if let Some(field) = valid.projection() {
                            w.accept_first(gen_id, &valid, &field.sample(0), cx);
                        }
                    },
                )
                .primary(),
            )
            .child(button(
                "bad-first",
                if en {
                    "Simulate invalid frame"
                } else {
                    "模拟解析异常"
                },
                cx,
                move |w, _, _| {
                    w.mock_incomplete(&bad, gen_id);
                },
            ))
    };
    body.child(
        actions
            .child(
                regular_button(Button::new("plot-open-binding"))
                    .ghost()
                    .label(if en {
                        "View binding"
                    } else {
                        "查看协议绑定"
                    })
                    .on_click(pane::listen(cx, move |app, _, _, cx| {
                        app.protocol_panel
                            .select_target(&selected.endpoint, &selected.route);
                        app.goto(crate::Route::Protocols);
                        if let Some(primary) = app.plot_workspace.dock.primary {
                            pane::activate(primary, cx, app.layout_probe.is_none());
                        }
                        cx.notify();
                    })),
            )
            .child(button(
                "abort-first",
                match (p.bad_width.is_some(), en) {
                    (true, true) => "Back to source",
                    (true, false) => "返回数据源",
                    (false, true) => "Cancel",
                    (false, false) => "取消等待",
                },
                cx,
                move |w, _, _| Pending::cancel(&mut w.first_frame, gen_id),
            )),
    )
    .into_any_element()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_source_rejects_ambiguous_republication_but_not_other_topics() {
        let a = Source::demo();
        let pending = Pending::new(a.clone(), 3);
        let mut b = a.clone();
        b.channel = "hr".into();
        let current = |items: &[Source]| pending.source.uniquely_published_by(items);
        assert!(!current(&[a.clone(), b.clone()]));
        assert!(!current(&[b.clone(), a.clone()]));
        assert!(!current(&[a.clone(), a.clone()]));
        assert!(!current(&[b.clone()]));
        b.route = "lab/b/data".into();
        assert!(current(&[b.clone(), a.clone()]));
        assert!(!current(&[b]));
    }
    #[test]
    fn delayed_cancel_cannot_clear_a_new_attempt() {
        let mut slot = Some(Pending::new(Source::demo(), 9));
        Pending::cancel(&mut slot, 8);
        assert_eq!(slot.as_ref().unwrap().generation, 9);
        Pending::cancel(&mut slot, 9);
        assert!(slot.is_none());
    }
    #[test]
    fn first_frame_requires_selected_binding_and_current_attempt() {
        let mut source = Source::demo();
        let mut p = Pending::new(source.clone(), 5);
        assert_eq!(p.accept(&source, 4, &[12.]), None);
        assert_eq!(p.accept(&source, 5, &[f64::NAN]), None);
        source.revision += 1;
        assert_eq!(p.accept(&source, 5, &[12.]), None);
        source = Source::demo();
        source.epoch += 1;
        assert_eq!(p.accept(&source, 5, &[12.]), None);
        source = Source::demo();
        source.route = "lab/b/data".into();
        assert_eq!(p.accept(&source, 5, &[12.]), None);
        assert_eq!(p.accept(&Source::demo(), 5, &[12.]), Some(&[12.][..]));
    }
    #[test]
    fn bad_width_never_reaches_plot_and_retry_rejects_old_callbacks() {
        let source = Source::demo();
        let mut p = Pending::new(source.clone(), 8);
        assert_eq!(p.accept(&source, 7, &[]), None);
        assert_eq!(p.bad_width, None);
        assert_eq!(p.accept(&source, 8, &[]), None);
        assert_eq!(p.bad_width, Some(0));
        assert_eq!(p.accept(&source, 8, &[23.]), None);
        let mut retry = Pending::new(source.clone(), 9);
        assert_eq!(retry.accept(&source, 8, &[23.]), None);
        assert_eq!(retry.accept(&source, 9, &[24.5]), Some(&[24.5][..]));
        assert_eq!(retry.bad_width, None);
    }

    #[test]
    fn dual_projection_requires_a_complete_frame_then_tracks_both_columns_atomically() {
        use janus_services::protocol_mock::{Field, Scope};
        let mut scope = Scope::default();
        scope.select(3);
        let rev = scope.apply(0, false, Field::DualTemperature).unwrap();
        let mut publications = scope.plot_sources();
        assert_eq!(publications.len(), 1);
        let src = publications.pop().unwrap();
        let source = Source {
            channel: src.channel,
            endpoint: src.endpoint,
            route: src.route,
            session: src.session.session_id,
            epoch: src.session.epoch,
            binding: src.binding_id,
            revision: src.revision,
        };
        assert_eq!(source.revision, rev);
        let field = source.projection().unwrap();
        let mut attempt = Pending::new(source.clone(), 1);
        assert_eq!(attempt.accept(&source, 1, &[2.]), None);
        assert_eq!(attempt.bad_width, Some(1));
        let first = field.sample(0);
        assert_eq!(attempt.accept(&source, 1, &first), None);
        let mut retry = Pending::new(source.clone(), 2);
        assert_eq!(retry.accept(&source, 1, &first), None);
        assert_eq!(retry.accept(&source, 2, &[2., f64::NAN]), None);
        let row = retry.accept(&source, 2, &first).unwrap();
        let mut d = Document::live_for(source.clone()).unwrap();
        d.receive_frame(&source, 0, row);
        assert_eq!(d.data.names, ["temp_a", "temp_b"]);
        assert_eq!(d.charts[0].lines.len(), 2);
        assert_eq!(axis_unit(&d, &d.charts[0]), Some("°C"));
        assert_eq!(d.data.values[0][1], Some(25.));
        assert_eq!(d.data.values[1][1], Some(25.4));
        d.receive_frame(&source, 0, &[3.]);
        d.receive_frame(&source, 0, &[3., f64::INFINITY]);
        let mut other = source.clone();
        other.route = "lab/b/data".into();
        d.receive_frame(&other, 0, &first);
        d.receive_frame(&source, 1, &first);
        assert_eq!(d.data.x.len(), 2);
        d.toggle_live_pause();
        for i in 1..=2100 {
            d.receive_frame(&source, 0, &field.sample(i));
        }
        assert_eq!(d.data.x.len(), 2);
        d.toggle_live_pause();
        assert_eq!(d.data.x.len(), 2000);
        for (col, value) in d.data.values.iter().zip(field.sample(2100)) {
            assert_eq!(col.len(), 2000);
            assert_eq!(col.last(), Some(&Some(value)));
        }
        d.charts[0].channel_draft = Some(vec![1]);
        assert!(d.charts[0].commit_channels(2));
        assert!(title_for_chart(&d, 0, true).contains("temp_b [°C]"));
        let mut replacement = source.clone();
        replacement.revision += 1;
        assert!(d.retire_if_changed(&[replacement.clone()]));
        let last = d.data.x.last().copied();
        d.receive_frame(&source, 0, &first);
        d.receive_frame(&replacement, 1, &first);
        assert_eq!(d.data.x.last().copied(), last);
    }
}
