//! Explicit Mock first-frame transition. Only decoded, matching scalar
//! samples may create a dataset. No transport is opened by this module.
use super::*;

pub(super) struct Pending {
    pub(super) source: Source,
    generation: u64,
}
impl Pending {
    fn new(source: Source, generation: u64) -> Self {
        Self { source, generation }
    }
    fn valid(&self, source: &Source, generation: u64, value: f64) -> bool {
        generation == self.generation && source == &self.source && value.is_finite()
    }
}
impl PlotWorkspace {
    pub(super) fn await_first(&mut self, source: Source) -> bool {
        if self.live.is_some() || !self.sources.contains(&source) {
            return false;
        }
        self.clock += 1;
        self.first_frame = Some(Pending::new(source, self.clock));
        true
    }
    fn accept_first(&mut self, generation: u64, source: &Source, value: f64, cx: &mut Cx<'_>) {
        if self.live.is_some()
            || !self.sources.contains(source)
            || !self
                .first_frame
                .as_ref()
                .is_some_and(|p| p.valid(source, generation, value))
        {
            return;
        }
        self.first_frame = None;
        self.start_live(source.clone(), cx);
        if let Some(doc) = &mut self.live {
            doc.receive(source, doc.generation, value);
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
                .child(source.channel.clone()),
        );
    let selected = source.clone();
    let valid = source.clone();
    body = body.child(
        div()
            .p_3()
            .rounded_md()
            .bg(rgb(t.accent_soft))
            .text_color(rgb(t.accent))
            .child(if en {
                "Waiting for the first valid frame"
            } else {
                "等待首个有效数据帧"
            })
            .child(div().text_sm().child(if en {
                "A valid decoded value starts the plot."
            } else {
                "解析器运行中，收到有效数值后自动开始绘图。"
            })),
    );
    let actions = row().child(
        button(
            "receive-first",
            if en {
                "Simulate data"
            } else {
                "模拟收到数据"
            },
            cx,
            move |w, _, cx| {
                let value = match valid.channel.as_str() {
                    "hr" => 74.,
                    "voltage" => 3.3,
                    _ => 25.,
                };
                w.accept_first(gen_id, &valid, value, cx);
            },
        )
        .primary(),
    );
    body.child(
        actions
            .child(
                Button::new("plot-open-binding")
                    .ghost()
                    .label(if en {
                        "View binding"
                    } else {
                        "查看协议绑定"
                    })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.protocol_panel
                            .select_target(&selected.endpoint, &selected.route);
                        app.goto(crate::Route::Protocols);
                        cx.notify();
                    })),
            )
            .child(button(
                "abort-first",
                if en { "Cancel" } else { "取消等待" },
                cx,
                |w, _, _| w.first_frame = None,
            )),
    )
    .into_any_element()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_frame_requires_selected_binding_and_current_attempt() {
        let mut source = Source::demo();
        let p = Pending::new(source.clone(), 5);
        assert!(!p.valid(&source, 4, 12.));
        assert!(!p.valid(&source, 5, f64::NAN));
        source.revision += 1;
        assert!(!p.valid(&source, 5, 12.));
        source = Source::demo();
        source.epoch += 1;
        assert!(!p.valid(&source, 5, 12.));
        source = Source::demo();
        source.route = "lab/b/data".into();
        assert!(!p.valid(&source, 5, 12.));
        assert!(p.valid(&Source::demo(), 5, 12.));
    }
}
