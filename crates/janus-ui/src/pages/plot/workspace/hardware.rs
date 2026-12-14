//! Real PlainText channels enter the same document renderer as offline traces.
//! A UART sample has its own clock, so never splice unrelated fields into one row.
use super::*;
use crate::{DeviceView, pages::plot::ChannelSeries, state::navigation::Tabs};

pub(super) struct Binding {
    device: u64,
    generation: u64,
    pub(super) port: String,
    pub(super) name: String,
    names: Vec<String>,
    pub(super) closed: bool,
    seen: u64,
}

fn snapshot(name: &str, series: &ChannelSeries) -> Dataset {
    let mut x = Vec::<i64>::with_capacity(series.len());
    let mut values = Vec::with_capacity(series.len());
    for &(seconds, value) in series.points() {
        let nanos = (seconds * 1e9).round() as i64;
        // Frames decoded from a single OS read may have less than one ns separation.
        x.push(nanos.max(x.last().map_or(0, |n| n.saturating_add(1))));
        values.push(Some(value));
    }
    Dataset {
        axis: Axis::Time {
            unix: false,
            quantum: 1,
        },
        x,
        names: vec![name.into()],
        values: vec![values],
        blank_cells: 0,
        na_cells: 0,
    }
}

impl Binding {
    fn matches(&self, device: u64, view: &DeviceView) -> bool {
        self.device == device && self.generation == view.plot_generation
    }
    fn refresh(&mut self, doc: &mut Document, series: &ChannelSeries) {
        if self.seen == series.samples() {
            return;
        }
        self.seen = series.samples();
        let data = snapshot(&self.name, series);
        if doc.paused {
            doc.queued = Some(data);
            return;
        }
        doc.data = data;
        if doc.follow || doc.charts.iter().any(|c| c.range.1 <= doc.data.x[0]) {
            doc.latest();
        }
    }
}

impl JanusApp {
    pub(crate) fn sync_uart_plot(&mut self) {
        if self.is_mock() || self.route != crate::Route::Plot {
            return;
        }
        let w = &mut self.plot_workspace;
        let selected = self
            .live_tab
            .and_then(|id| Some((id, self.live_configs.get(&id)?, self.views.get(&id)?)));
        let Some((device, config, view)) = selected else {
            w.uart = None;
            w.live = None;
            w.select_tab(0);
            return;
        };
        let channels = view.channels.channels();
        let names: Vec<String> = channels
            .iter()
            .filter(|(_, s)| !s.is_empty())
            .map(|(n, _)| n.to_string())
            .collect();
        let Some(first) = names.first() else {
            w.uart = None;
            w.live = None;
            w.select_tab(0);
            return;
        };
        if !w
            .uart
            .as_ref()
            .is_some_and(|b| b.matches(device, view) && names.contains(&b.name))
        {
            w.uart = Some(Binding {
                device,
                generation: view.plot_generation,
                port: config.port_name.clone(),
                name: first.clone(),
                names: vec![],
                closed: false,
                seen: 0,
            });
            w.live = None;
        }
        let b = w.uart.as_mut().unwrap();
        b.names = names;
        if b.closed {
            return;
        }
        let Some(series) = view.channels.channel(&b.name) else {
            return;
        };
        if let Some(doc) = w.live.as_mut() {
            b.refresh(doc, series);
        } else {
            let mut doc = Document::build(snapshot(&b.name, series));
            doc.uart = true;
            w.defaults.apply(&mut doc);
            doc.latest();
            b.seen = series.samples();
            w.live = Some(doc);
            w.select_tab(LIVE_TAB);
        }
    }

    pub(crate) fn uart_plot_tabs(&self) -> Tabs {
        let w = &self.plot_workspace;
        Tabs::from_items(
            w.tabs(self.language == janus_services::Language::English),
            Some(w.active_tab() as u64),
        )
    }

    pub(crate) fn render_uart_plot(&self, cx: &mut Cx<'_>) -> AnyElement {
        let w = &self.plot_workspace;
        if w.current().is_some() {
            let y = YRangeInputs {
                min: None,
                max: None,
                error: None,
            };
            return self.with_page_context(|ctx| render(ctx, &y, w, cx));
        }
        let t = self.ui_tokens();
        let en = self.language == janus_services::Language::English;
        let mut content = card(t).child(if en {
            "UART · PlainText"
        } else {
            "串口 · PlainText"
        });
        if let Some(b) = &w.uart {
            content = content.child(
                toolbar()
                    .child(b.port.clone())
                    .child(selector(b, en, cx))
                    .child(
                        Button::new("uart-plot-open")
                            .small()
                            .primary()
                            .label(if en { "Open plot" } else { "打开绘图" })
                            .on_click(cx.listener(|app, _, _, cx| {
                                if let Some(b) = &mut app.plot_workspace.uart {
                                    b.closed = false;
                                }
                                app.sync_uart_plot();
                                app.plot_workspace.select_tab(LIVE_TAB);
                                cx.notify();
                            })),
                    ),
            );
        } else {
            content = content.child(if en {
                "Select a UART session and receive a numeric key=value line."
            } else {
                "请选择串口会话，接收一行 key=value 格式的数值数据。"
            });
        }
        div().size_full().p_3().child(content).into_any_element()
    }
}

pub(super) fn selector(b: &Binding, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    let device = b.device;
    let generation = b.generation;
    let names = b.names.clone();
    let opts = names
        .iter()
        .map(|n| (n.clone(), *n == b.name, false))
        .collect();
    choices::single_in(
        Button::new("uart-plot-channel")
            .small()
            .label(b.name.clone())
            .child(Icon::new(IconId::Expand).size(px(13.)))
            .accessibility_label(if en { "Protocol field" } else { "协议字段" }),
        opts,
        cx,
        move |app, i, _, _| {
            let Some(b) = app.plot_workspace.uart.as_mut() else {
                return;
            };
            let Some(name) = names.get(i) else {
                return;
            };
            if device != b.device
                || generation != b.generation
                || !b.names.contains(name)
                || *name == b.name
            {
                return;
            }
            b.name = name.clone();
            b.closed = false;
            app.plot_workspace.live = None;
            app.sync_uart_plot();
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uart_dataset_preserves_duplicate_read_timestamps_and_alignment() {
        let mut series = ChannelSeries::new(0);
        for n in 1..=4 {
            series.push(0.25, n as f64, 3);
        }
        let data = snapshot("temp", &series);
        assert_eq!(data.x, [250000000, 250000001, 250000002]);
        assert_eq!(data.values[0], [Some(2.), Some(3.), Some(4.)]);
        assert_eq!(data.names, ["temp"]);
    }
    #[test]
    fn uart_pause_freezes_view_but_resume_reads_latest_in_scope() {
        let mut b = Binding {
            device: 42,
            generation: 0,
            name: "temp".into(),
            port: "COM10".into(),
            names: vec![],
            closed: false,
            seen: 1,
        };
        let mut v = DeviceView::default();
        assert!(!b.matches(43, &v));
        let mut series = ChannelSeries::new(0);
        series.push(0.1, 1., 50);
        let mut d = Document::build(snapshot("temp", &series));
        d.uart = true;
        d.latest();
        d.toggle_live_pause();
        series.push(0.2, 2., 50);
        b.refresh(&mut d, &series);
        assert_eq!(d.data.x.len(), 1);
        d.toggle_live_pause();
        assert_eq!(d.charts[0].range, (100000000, 200000001));
        assert_eq!(d.data.values[0], [Some(1.), Some(2.)]);
        v.plot_generation += 1;
        assert!(!b.matches(42, &v));
    }
}
