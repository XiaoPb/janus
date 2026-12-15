//! Real PlainText channels enter the same document renderer as offline traces.
//! A UART sample has its own clock, so never splice unrelated fields into one row.
use super::*;
use crate::{DeviceView, pages::plot::ChannelSeries, state::navigation::Tabs};

use janus_services::{ProtocolSnapshot, StreamBinding};

struct Feed {
    binding: StreamBinding,
    route: String,
    cursor: u64,
    series: ChannelSeries,
    wave: janus_services::WaveTable,
    stale: bool,
}
pub(super) fn wave_data(table: &janus_services::WaveTable) -> Dataset {
    let mut values = (0..table.names.len())
        .map(|_| Vec::with_capacity(table.rows.len()))
        .collect::<Vec<_>>();
    let mut x = Vec::with_capacity(table.rows.len());
    let mut blank_cells = 0;
    for (frame, row) in &table.rows {
        x.push(*frame as i64);
        for (i, col) in values.iter_mut().enumerate() {
            let v = row.get(i).copied().flatten();
            blank_cells += usize::from(v.is_none());
            col.push(v)
        }
    }
    Dataset {
        axis: Axis::Regular { hz: 25. },
        x,
        names: table.names.clone(),
        values,
        blank_cells,
        na_cells: 0,
    }
}
impl Feed {
    fn cached(&self) -> usize {
        if janus_services::is_waveform(self.binding.protocol.id) {
            self.wave.rows.len()
        } else {
            self.series.len()
        }
    }
    fn samples(&self) -> u64 {
        if janus_services::is_waveform(self.binding.protocol.id) {
            self.cursor
        } else {
            self.series.samples()
        }
    }

    fn data(&self, name: &str) -> Dataset {
        if janus_services::is_waveform(self.binding.protocol.id) {
            wave_data(&self.wave)
        } else {
            snapshot(name, &self.series)
        }
    }
    fn consume(&mut self, s: ProtocolSnapshot, field: &str) {
        if self.stale || s.binding != self.binding || s.cursor < self.cursor {
            return;
        }
        if s.dropped > 0 {
            self.series.clear();
            self.wave.rows.clear();
        }
        for r in s.records {
            if r.route != self.route || r.seq <= self.cursor {
                continue;
            }
            if janus_services::is_waveform(self.binding.protocol.id) {
                // Track one counter tick per complete row, not per channel or transport read.
                if self.wave.names.is_empty() && !field.is_empty() {
                    self.wave.names.push(field.to_owned())
                }
                if r.fields.is_empty() {
                    continue;
                }

                if self.wave.rows.len() >= 8192 {
                    self.wave.rows.pop_front();
                }
                self.wave.push(r.seq, r.fields);
                continue;
            }
            for (k, v) in r.fields {
                if k == field && v.is_finite() {
                    self.series.push(r.time_ms as f64 / 1000., v, 8192);
                }
            }
        }
        self.cursor = s.cursor;
    }
}

pub(super) struct Binding {
    feed: Option<Feed>,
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
    pub(super) fn protocol_label(&self, en: bool) -> String {
        let Some(f) = &self.feed else {
            return "PlainText".into();
        };
        let status = if f.stale {
            if en {
                " · Disconnected"
            } else {
                " · 已断开"
            }
        } else {
            ""
        };
        format!("{}{status}", f.binding.protocol.name)
    }
    pub(super) fn sample_counts(&self, doc: &Document, en: bool) -> String {
        // Protocol snapshots may contain other fields/routes: count only the
        // selected numeric stream, never the global record sequence.
        let (cached, total) = match &self.feed {
            Some(feed) => (feed.cached(), feed.samples()),
            None => (doc.queued.as_ref().unwrap_or(&doc.data).x.len(), self.seen),
        };
        // Generic protocol snapshots contain only retained history plus subsequent
        // updates. The count cannot recover per-field points evicted before opening.
        match (self.feed.is_some(), en) {
            (true, true) => format!(" · {cached} cached samples · Current span RX {total} samples"),
            (true, false) => format!(" · 缓存 {cached} 点 · 当前段已接收 {total} 点"),
            (false, true) => format!(" · {cached} cached samples · RX {total} samples"),
            (false, false) => format!(" · 缓存 {cached} 点 · RX 总计 {total} 点"),
        }
    }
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
    pub(crate) fn open_protocol_plot(
        &mut self,
        binding: StreamBinding,
        port: String,
        route: String,
        name: String,
    ) {
        if !self.binding_open(binding) || self.is_plot_tab_detached(LIVE_TAB) {
            return;
        }
        self.plot_workspace.dock.pin_live_source = false;
        let Ok(s) = self.service.protocol_snapshot(binding, 0) else {
            return;
        };
        let mut feed = Feed {
            binding,
            route,
            cursor: 0,
            series: ChannelSeries::new(0),
            wave: Default::default(),
            stale: false,
        };
        feed.consume(s, &name);
        if feed.cached() == 0 {
            return;
        }
        let w = &mut self.plot_workspace;
        w.uart = Some(Binding {
            feed: Some(feed),
            device: binding.device_id,
            generation: binding.generation,
            port,
            name,
            names: vec![],
            closed: false,
            seen: 0,
        });
        w.live = None;
        self.goto(crate::Route::Plot);
    }
    fn sync_protocol_plot(&mut self, b: StreamBinding) {
        let open = self.binding_open(b);
        let w = &mut self.plot_workspace;
        let Some(src) = w.uart.as_mut() else { return };
        let Some(feed) = src.feed.as_mut() else {
            return;
        };
        if src.closed || feed.stale {
            return;
        }
        if open && let Ok(s) = self.service.protocol_snapshot(b, feed.cursor) {
            if s.dropped > 0 {
                src.seen = 0;
            }
            feed.consume(s, &src.name);
        } else {
            feed.stale = true;
            if let Some(doc) = w.live.as_mut() {
                doc.stale = true;
                doc.queued = None;
            }
            return;
        }
        if (self.route != crate::Route::Plot && !w.dock.away(LIVE_TAB))
            || feed.cached() == 0
            || src.seen == feed.samples()
        {
            return;
        }
        if let Some(doc) = w.live.as_mut() {
            let data = feed.data(&src.name);
            if doc.paused {
                doc.queued = Some(data);
            } else {
                doc.data = data;
                if doc.follow || doc.charts.iter().any(|c| c.range.1 <= doc.data.x[0]) {
                    doc.latest();
                }
            }
            src.seen = feed.samples();
        } else {
            let mut doc = Document::build(feed.data(&src.name));
            doc.uart = true;
            w.defaults.apply(&mut doc);
            doc.latest();
            src.seen = feed.samples();
            w.live = Some(doc);
            w.select_tab(LIVE_TAB);
        }
    }
    pub(crate) fn sync_uart_plot(&mut self) {
        self.sync_function_tabs();
        if !self.plot_workspace.functions.is_empty()
            && self
                .plot_workspace
                .uart
                .as_ref()
                .is_none_or(|u| u.feed.is_none())
        {
            // A background UART tab keeps its own original binding. Never steal
            // focus or follow some different terminal merely because it was selected.
            let w = &mut self.plot_workspace;
            if let (Some(b), Some(doc)) = (&mut w.uart, &mut w.live)
                && !b.closed
                && !doc.stale
            {
                if let Some(view) = self.views.get(&b.device)
                    && b.matches(b.device, view)
                    && self.service.stream_binding(b.device).is_ok_and(|s| {
                        s.generation == b.generation && s.protocol.id == "plain-text"
                    })
                    && let Some(series) = view.channels.channel(&b.name).filter(|s| !s.is_empty())
                {
                    b.refresh(doc, series);
                } else {
                    doc.stale = true;
                    doc.queued = None;
                }
            }
            return;
        }
        if let Some(b) = self
            .plot_workspace
            .uart
            .as_ref()
            .and_then(|src| src.feed.as_ref())
            .map(|f| f.binding)
        {
            return self.sync_protocol_plot(b);
        }
        if self.is_mock() {
            return;
        }
        let w = &mut self.plot_workspace;
        if w.dock.pin_live_source
            && let (Some(b), Some(doc)) = (&mut w.uart, &mut w.live)
        {
            if !b.closed && !doc.stale {
                if let Some(view) = self.views.get(&b.device)
                    && b.matches(b.device, view)
                    && self.service.stream_binding(b.device).is_ok_and(|s| {
                        s.generation == b.generation && s.protocol.id == "plain-text"
                    })
                    && let Some(series) = view.channels.channel(&b.name).filter(|s| !s.is_empty())
                {
                    b.refresh(doc, series);
                } else {
                    doc.stale = true;
                    doc.queued = None;
                }
            }
            return;
        }
        if self.route != crate::Route::Plot {
            return;
        }
        let selected = self
            .live_tab
            .filter(|&id| {
                self.service.stream_binding(id).is_ok_and(|b| {
                    b.protocol.id == "plain-text"
                        && self
                            .views
                            .get(&id)
                            .is_some_and(|v| v.plot_generation == b.generation)
                })
            })
            .and_then(|id| Some((id, self.live_configs.get(&id)?, self.views.get(&id)?)));
        let Some((device, config, view)) = selected else {
            w.uart = None;
            w.live = None;
            if w.pane.active == LIVE_TAB {
                w.select_tab(0);
            }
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
            if w.pane.active == LIVE_TAB {
                w.select_tab(0);
            }
            return;
        };
        if !w
            .uart
            .as_ref()
            .is_some_and(|b| b.matches(device, view) && names.contains(&b.name))
        {
            w.uart = Some(Binding {
                feed: None,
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
        }
    }

    pub(crate) fn uart_plot_tabs(&self) -> Tabs {
        let w = &self.plot_workspace;
        Tabs::from_items(
            w.tabs(self.language == janus_services::Language::English),
            Some(w.active_tab() as u64),
        )
    }

    pub(crate) fn render_plot_page(&self, t: Tokens, cx: &mut Cx<'_>) -> AnyElement {
        let w = &self.plot_workspace;
        if self.is_mock() || w.current().is_some() || w.pane.entry == SourcePage::Csv {
            return self.with_page_context(|ctx| {
                let context = PageContext { tokens: t, ..*ctx };
                render(&context, w, cx)
            });
        }
        let en = self.language == janus_services::Language::English;
        div()
            .id("plot-source-cards")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(space::MD))
            .p(px(space::MD))
            .child(csv_source_card(t, en, cx))
            .children(w.live.as_ref().map(|_| {
                row().child(button(
                    "active-live",
                    if en {
                        "Show current plot"
                    } else {
                        "查看当前图"
                    },
                    cx,
                    |w, _, _| w.navigate_to(LIVE_TAB),
                ))
            }))
            .child(source_devices::panel(self, t, en, cx))
            .into_any_element()
    }
}

pub(super) fn manage(en: bool, cx: &mut Cx<'_>) -> Button {
    Button::new("live-manage-source")
        .h(px(super::TOOLBAR_HEIGHT))
        .label(if en {
            "Select protocol source"
        } else {
            "选择协议数据源"
        })
        .on_click(pane::listen(cx, |app, _, _, cx| {
            app.plot_workspace.show_sources();
            cx.notify();
        }))
}
pub(super) fn selector(b: &Binding, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    if b.feed.is_some() {
        return manage(en, cx).into_any_element();
    }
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
            .h(px(super::TOOLBAR_HEIGHT))
            .label(b.name.clone())
            .child(Icon::new(IconId::Expand).size(px(COMPACT_GLYPH)))
            .accessibility_label(if en { "Protocol field" } else { "协议字段" }),
        opts,
        cx,
        move |app, i, _, _| {
            if app.plot_workspace.pane.active != LIVE_TAB {
                return;
            }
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
            let Some(view) = app
                .views
                .get(&device)
                .filter(|view| b.matches(device, view))
            else {
                return;
            };
            let Some(series) = view
                .channels
                .channel(name)
                .filter(|series| !series.is_empty())
            else {
                return;
            };
            if app
                .plot_workspace
                .live
                .as_ref()
                .is_some_and(|doc| doc.saving)
            {
                return;
            }
            let mut doc = Document::build(snapshot(name, series));
            doc.uart = true;
            app.plot_workspace.defaults.apply(&mut doc);
            doc.latest();
            b.name.clone_from(name);
            b.closed = false;
            b.seen = series.samples();
            app.plot_workspace.live = Some(doc);
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn feed_does_not_merge_same_named_fields_across_routes_or_generations() {
        use janus_services::{ProtocolConfig, preview_protocol};
        let mut s = preview_protocol(
            ProtocolConfig {
                id: "plain-text".into(),
                version: 1,
                line: None,
            },
            b"a=1\na=2\n",
        )
        .unwrap();
        assert_eq!(s.records.len(), 2);
        s.records[1].route = "other".into();
        let mut f = Feed {
            binding: s.binding,
            route: s.records[0].route.clone(),
            cursor: 0,
            series: ChannelSeries::new(0),
            wave: Default::default(),
            stale: false,
        };
        f.consume(s.clone(), "a");
        assert_eq!(f.series.samples(), 1);
        f.consume(s.clone(), "a");
        s.binding.generation += 1;
        s.cursor = 3;
        s.records[0].seq = 3;
        f.consume(s, "a");
        assert_eq!(f.series.samples(), 1);
        let mut gap = janus_services::preview_protocol(
            janus_services::ProtocolConfig {
                id: "plain-text".into(),
                version: 1,
                line: None,
            },
            b"a=2\n",
        )
        .unwrap();
        gap.binding = f.binding;
        gap.cursor = 12;
        gap.dropped = 10;
        gap.records[0].seq = 12;
        gap.records[0].route.clone_from(&f.route);
        f.consume(gap, "a");
        assert_eq!((f.series.len(), f.series.samples()), (1, 1));
    }
    #[test]
    fn sparse_wave_rows_are_aligned_and_survive_new_channels() {
        let s = janus_services::preview_protocol(
            janus_services::ProtocolConfig {
                id: "wave-text".into(),
                version: 1,
                line: None,
            },
            b"a:1,b:2\rb:5,c:8\na:7\n",
        )
        .unwrap();
        let mut feed = Feed {
            binding: s.binding,
            route: s.records[0].route.clone(),
            cursor: 0,
            series: ChannelSeries::new(0),
            wave: Default::default(),
            stale: false,
        };
        feed.consume(s, "a");
        let data = feed.data("a");
        assert_eq!(data.x, [1, 2, 3]);
        assert_eq!(data.names, ["a", "b", "c"]);
        assert_eq!(data.values[0], [Some(1.), None, Some(7.)]);
        assert_eq!(data.values[2], [None, Some(8.), None]);
        assert_eq!(data.blank_cells, 4);
    }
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
            feed: None,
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
