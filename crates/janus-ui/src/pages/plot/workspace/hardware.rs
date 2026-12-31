//! Real PlainText channels enter the same document renderer as offline traces.
//! A UART sample has its own clock, so never splice unrelated fields into one row.
use super::*;
use crate::{
    DeviceView,
    pages::{
        plot::ChannelSeries,
        protocols::{TargetCaption, protocol_display_name, target_captions},
    },
    state::navigation::Tabs,
};

use janus_services::{ProtocolDescriptor, ProtocolSnapshot, StreamBinding};

#[derive(Clone)]
pub(super) enum PlotCaption {
    Device(TargetCaption),
    Protocol(ProtocolDescriptor),
}

impl PlotCaption {
    fn endpoint(&self) -> &str {
        match self {
            Self::Device(caption) => caption.endpoint(),
            Self::Protocol(protocol) => protocol.name,
        }
    }

    pub(super) fn render(&self, en: bool) -> String {
        let language = plot_language(en);
        match self {
            Self::Device(caption) => caption.render(language),
            Self::Protocol(protocol) => protocol_display_name(*protocol, language).to_owned(),
        }
    }
}

pub(super) fn capture_device_caption(
    app: &JanusApp,
    binding: StreamBinding,
) -> Option<TargetCaption> {
    // Capture only the exact authorized binding. A later disconnect/rename can
    // never retarget an already open or frozen waveform to another device.
    target_captions(app)
        .into_iter()
        .find_map(|(current, caption)| (current == binding).then_some(caption))
}

struct Feed {
    binding: StreamBinding,
    route: String,
    cursor: u64,
    series: ChannelSeries,
    wave: janus_services::WaveTable,
    stale: bool,
}
pub(super) struct DeviceWave {
    pub(super) binding: StreamBinding,
    pub(super) caption: PlotCaption,
    feed: Feed,
    projection_pending: bool,
}

impl DeviceWave {
    fn apply_snapshot(&mut self, doc: &mut Document, defaults: &Defaults, s: ProtocolSnapshot) {
        if !doc.paused {
            self.flush_deferred_projection(doc);
        }
        if self.feed.cursor == s.cursor {
            return;
        }
        // If overrun would clear the only buffered copy and this batch has no
        // sample of our route, preserve the last valid paused projection.
        if self.projection_pending
            && s.dropped > 0
            && !s.records.iter().any(|row| {
                self.feed.accepts_route(&row.route)
                    && row.seq > self.feed.cursor
                    && !row.fields.is_empty()
            })
        {
            self.flush_deferred_projection(doc);
        }
        let order = s.fields.clone();
        self.feed.consume_wave(s);
        self.refresh_document(doc, defaults, order);
    }

    fn refresh_document(&mut self, doc: &mut Document, defaults: &Defaults, order: Vec<String>) {
        if self.feed.wave.rows.is_empty() {
            return;
        }
        if doc.paused && !doc.data.x.is_empty() {
            self.projection_pending = true;
            doc.source_order = order;
            return;
        }
        self.projection_pending = false;
        let data = retain_frequency(doc, wave_data(&self.feed.wave));
        if data.x.is_empty() {
            return;
        }
        if doc.data.x.is_empty() {
            *doc = wave_document(data, order.clone());
            defaults.apply(doc);
            doc.uart = true;
            doc.latest();
        } else {
            doc.data = data;
            if doc.follow {
                doc.latest();
            }
        }
        doc.source_order = order;
    }

    fn flush_deferred_projection(&mut self, doc: &mut Document) {
        if doc.stale || !std::mem::take(&mut self.projection_pending) {
            return;
        }
        let data = retain_frequency(doc, wave_data(&self.feed.wave));
        if data.x.is_empty() {
            return;
        }
        if doc.paused {
            doc.queued = Some(data);
        } else {
            doc.queued = None;
            doc.data = data;
            if doc.follow {
                doc.latest();
            }
        }
    }

    pub(super) fn toggle_pause(&mut self, doc: &mut Document) {
        if doc.paused {
            self.flush_deferred_projection(doc);
        }
        doc.toggle_live_pause();
    }
}

fn retain_frequency(doc: &Document, mut data: Dataset) -> Dataset {
    if let Axis::Regular { ref mut hz } = data.axis
        && let Axis::Regular { hz: prior } | Axis::Frames { fps: prior, .. } = doc.data.axis
    {
        *hz = prior;
    }
    data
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
        axis: if x.is_empty() {
            Axis::Frames {
                function_id: 0,
                fps: 25.,
                breaks: Default::default(),
            }
        } else {
            Axis::Regular { hz: 25. }
        },
        x,
        names: table.names.clone(),
        values,
        source_x: None,
        blank_cells,
        na_cells: 0,
    }
}
fn wave_document(data: Dataset, order: Vec<String>) -> Document {
    let mut doc = Document::build(data);
    doc.source_order = order;
    let cols = doc.ordered_cols();
    if !cols.is_empty() {
        doc.charts = cols
            .chunks(4)
            .take(2)
            .map(|chunk| Chart::new(&doc.data, chunk.iter().copied()))
            .enumerate()
            .map(|(i, chart)| chart.numbered(i + 1))
            .collect();
    }
    doc
}
// Generic waveform projection keeps each characteristic's full namespaced
// fields separate; only accept records of a supported exact GATT pair.
fn standard_gatt_route(route: &str) -> bool {
    use janus_services::ble_gatt::{characteristic_info, uuid16};
    let Some(path) = route
        .strip_prefix("ble/gatt/")
        .and_then(|s| s.strip_suffix("/rx"))
    else {
        return false;
    };
    let Some((s, c)) = path.split_once('/') else {
        return false;
    };
    if s.len() != 4 || c.len() != 4 || !s.bytes().chain(c.bytes()).all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let (Ok(s), Ok(c)) = (u16::from_str_radix(s, 16), u16::from_str_radix(c, 16)) else {
        return false;
    };
    characteristic_info(uuid16(s), uuid16(c)).is_some()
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
    fn accepts_route(&self, route: &str) -> bool {
        if self.binding.transport == janus_services::TransportType::BleNative
            && self.binding.protocol.id == "ble-gatt"
            && self.route == "ble/gatt/rx"
        {
            return standard_gatt_route(route);
        }
        if self.binding.transport != janus_services::TransportType::Udp {
            return route == self.route;
        }
        // This snapshot already carries the exact StreamBinding/epoch.
        // UDP records additionally retain the actual peer for each row.
        self.route == "udp/rx"
            && route
                .strip_prefix("udp/")
                .and_then(|s| s.strip_suffix("/rx"))
                .is_some_and(|peer| peer.parse::<std::net::SocketAddr>().is_ok())
    }
    fn consume_wave(&mut self, s: ProtocolSnapshot) {
        if s.binding != self.binding || s.cursor < self.cursor {
            return;
        }
        if s.dropped > 0 {
            self.wave.rows.clear();
        }
        for row in s.records {
            if self.accepts_route(&row.route) && row.seq > self.cursor && !row.fields.is_empty() {
                if self.wave.rows.len() >= 8192 {
                    self.wave.rows.pop_front();
                }
                self.wave.push(row.seq, row.fields);
            }
        }
        self.cursor = s.cursor;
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
            if !self.accepts_route(&r.route) || r.seq <= self.cursor {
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
    port: String,
    caption: Option<TargetCaption>,
    pub(super) name: String,
    names: Vec<String>,
    pub(super) closed: bool,
    seen: u64,
}

impl Binding {
    pub(super) fn search_identity(&self) -> (u64, u64, u64, u64, String) {
        (self.device, self.generation, 0, 0, self.name.clone())
    }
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
        source_x: None,
        blank_cells: 0,
        na_cells: 0,
    }
}

impl Binding {
    pub(super) fn port_label(&self, en: bool) -> String {
        self.caption
            .as_ref()
            .map_or_else(|| self.port.clone(), |name| name.render(plot_language(en)))
    }

    pub(super) fn protocol_label(&self, en: bool) -> String {
        let Some(f) = &self.feed else {
            return if en { "Plain text" } else { "纯文本" }.into();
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
        let protocol = protocol_display_name(f.binding.protocol, plot_language(en));
        format!("{protocol}{status}")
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
        let data = retain_frequency(doc, snapshot(&self.name, series));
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

// The hidden Windows plot smoke runs this with the real view model and no port.
pub(super) fn smoke_device_wave_locale(window: &mut Window, cx: &mut Cx<'_>) {
    use janus_services::TransportType;

    let mut plot = PlotWorkspace::new(window, cx, true);
    let binding = StreamBinding {
        device_id: 6,
        generation: 1,
        transport: TransportType::Serial,
        protocol: ProtocolDescriptor {
            id: "wave-text",
            version: 1,
            name: "Wave Text",
            max_frame_bytes: 4096,
        },
    };
    let endpoint = TargetCaption::new(crate::Route::Uart, "COM6".into());
    let caption = PlotCaption::Device(endpoint.clone());
    let name = caption.endpoint().to_owned();
    let mut feed = Feed {
        binding,
        route: String::new(),
        cursor: 2,
        series: ChannelSeries::new(0),
        wave: Default::default(),
        stale: false,
    };
    feed.wave.push(1, vec![("ch0".into(), 10.)]);
    feed.wave.push(2, vec![("ch0".into(), 40.)]);
    let id = plot.csv.next;
    plot.csv.next += 1;
    let mut doc = wave_document(wave_data(&feed.wave), vec!["ch0".into()]);
    doc.uart = true;
    doc.latest();
    plot.csv.documents.insert(id, (name, doc));
    plot.device_waves.insert(
        id,
        DeviceWave {
            binding,
            caption,
            feed,
            projection_pending: false,
        },
    );
    plot.select_tab(id);
    let original_range = plot.current().unwrap().charts[0].range;
    let locales = [
        (false, "串口 · COM6"),
        (true, "Serial · COM6"),
        (false, "串口 · COM6"),
    ];
    for frozen in [false, true] {
        plot.current_mut().unwrap().stale = frozen;
        for (en, expected) in locales {
            let doc = plot.current().unwrap();
            assert_eq!(plot.tab_title(id, en), expected, "detached caption");
            assert_eq!(plot.toolbar_identity(doc, en).as_deref(), Some(expected));
            assert_eq!(plot.all_tabs(en), vec![(id as u64, expected.into())]);
            let status = plot.tab_status(en);
            assert!(status.starts_with(expected));
            if frozen {
                assert!(status.ends_with(if en { "Frozen" } else { "已冻结" }));
            }
            assert_eq!(plot.active_tab(), id);
            assert_eq!(plot.device_waves[&id].binding, binding);
            assert_eq!(doc.data.x, [1, 2]);
            assert_eq!(doc.data.values[0], [Some(10.), Some(40.)]);
            assert_eq!(doc.charts.len(), 1);
            assert_eq!(doc.charts[0].range, original_range);
        }
    }

    // The selected-field protocol tab uses the same renderer, but has a
    // separate legacy Binding and should keep its protocol field as user data.
    let field = "通道 A";
    let mut series = ChannelSeries::new(0);
    series.push(0.1, 33., 2);
    let doc = Document::build(snapshot(field, &series));
    plot.uart = Some(Binding {
        feed: Some(Feed {
            binding,
            route: String::new(),
            cursor: 1,
            series,
            wave: Default::default(),
            stale: false,
        }),
        device: binding.device_id,
        generation: binding.generation,
        port: endpoint.endpoint().into(),
        caption: Some(endpoint),
        name: field.into(),
        names: vec![],
        closed: false,
        seen: 1,
    });
    plot.live = Some(doc);
    plot.select_tab(LIVE_TAB);
    let identity = plot.search_live_stamp(LIVE_TAB as u64).unwrap();
    for (en, expected) in locales {
        let title = format!("{expected} · {field}");
        assert_eq!(plot.tab_title(LIVE_TAB, en), title);
        assert!(plot.all_tabs(en).contains(&(LIVE_TAB as u64, title)));
        assert_eq!(
            plot.toolbar_identity(plot.current().unwrap(), en).unwrap(),
            format!("{field} · {expected}")
        );
        let status = plot.tab_status(en);
        assert!(status.starts_with(expected) && status.contains(field));
        assert_eq!(
            plot.search_live_stamp(LIVE_TAB as u64),
            Some(identity.clone())
        );
        assert_eq!(plot.active_tab(), LIVE_TAB);
    }

    let file = "串口 · COM6.csv";
    let csv = plot
        .csv
        .insert(file.into(), Import::sample().parse().unwrap())
        .unwrap();
    plot.select_tab(csv);
    for en in [false, true, false] {
        assert_eq!(plot.tab_title(csv, en), file);
        assert_eq!(
            plot.toolbar_identity(plot.current().unwrap(), en)
                .as_deref(),
            Some(file)
        );
        assert!(plot.tab_status(en).starts_with(file));
    }
    functions::smoke_gh_device_caption(&mut plot);
    eprintln!(
        "JANUS_PLOT_LOCALE_OK generic=true frozen=true selected_field=true gh=true raw_names=true"
    );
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
        let caption = capture_device_caption(self, binding);
        let w = &mut self.plot_workspace;
        w.uart = Some(Binding {
            feed: Some(feed),
            caption,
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
            let data = retain_frequency(doc, feed.data(&src.name));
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
    pub(crate) fn open_device_waveform_window(
        &mut self,
        binding: StreamBinding,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) -> bool {
        self.open_device_wave_window(binding, None, window, cx)
    }
    pub(super) fn open_device_wave_window(
        &mut self,
        binding: StreamBinding,
        group: Option<&janus_services::GhGroup>,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) -> bool {
        if !self.binding_open(binding) || matches!(binding.protocol.id, "raw" | "rpc") {
            return false;
        }
        self.sync_device_waves();
        let Ok(route) = self.service.protocol_route(binding) else {
            return false;
        };
        let caption = capture_device_caption(self, binding)
            .map(PlotCaption::Device)
            .unwrap_or(PlotCaption::Protocol(binding.protocol));
        if binding.protocol.id == "gh-uprotocol" {
            let groups = self.service.gh_groups(binding).unwrap_or_default();
            let mut primary = None;
            for g in groups
                .into_iter()
                .filter(|g| group.is_none_or(|want| want.function_id == g.function_id))
            {
                if let Some(id) = self.attach_wave_function(g, Some(caption.clone()), None)
                    && (primary.is_none()
                        || self.plot_workspace.dock.reserved(id)
                            && !primary.is_some_and(|selected| {
                                self.plot_workspace.dock.reserved(selected)
                            }))
                {
                    primary = Some(id);
                }
            }
            if let Some(id) = primary {
                self.detach_plot_beside(id, window, cx);
                return true;
            }
            if group.is_some() {
                return false;
            }
        }
        let w = &mut self.plot_workspace;
        if let Some((&id, _)) = w.device_waves.iter().find(|(_, f)| f.binding == binding) {
            self.detach_plot_beside(id, window, cx);
            return true;
        }
        let mut feed = Feed {
            binding,
            route,
            cursor: 0,
            series: ChannelSeries::new(0),
            wave: Default::default(),
            stale: false,
        };
        let mut order = Vec::new();
        if let Ok(s) = self.service.protocol_snapshot(binding, 0) {
            order = s.fields.clone();
            feed.consume_wave(s);
        }
        let data = wave_data(&feed.wave);
        if w.device_waves.len() >= 8 {
            let reclaim = w.device_waves.keys().copied().find(|&id| {
                w.pane.active != id
                    && !w.dock.reserved(id)
                    && w.document(id)
                        .is_some_and(|doc| doc.stale && !doc.saving && doc.data.x.is_empty())
            });
            let Some(id) = reclaim else { return false };
            w.close_tab(id);
        }
        let id = w.csv.next;
        let Some(next) = id.checked_add(1) else {
            return false;
        };
        w.csv.next = next;
        w.csv.documents.insert(
            id,
            (caption.endpoint().to_owned(), wave_document(data, order)),
        );
        if let Some((_, doc)) = w.csv.documents.get_mut(&id) {
            w.defaults.apply(doc);
            doc.uart = true;
            if !doc.data.x.is_empty() {
                doc.latest();
            }
        }
        w.device_waves.insert(
            id,
            DeviceWave {
                binding,
                caption,
                feed,
                projection_pending: false,
            },
        );
        self.detach_plot_beside(id, window, cx);
        true
    }
    fn sync_device_waves(&mut self) {
        let ids = self
            .plot_workspace
            .device_waves
            .keys()
            .copied()
            .collect::<Vec<_>>();
        for id in ids {
            let b = self.plot_workspace.device_waves[&id].binding;
            let open = self.binding_open(b);
            if open && b.protocol.id == "gh-uprotocol" {
                let found = self
                    .service
                    .gh_groups(b)
                    .ok()
                    .and_then(|groups| groups.into_iter().find(|g| g.cursor > 0));
                if let Some(g) = found {
                    let caption = self.plot_workspace.device_waves[&id].caption.clone();
                    if self.attach_wave_function(g, Some(caption), Some(id)) == Some(id) {
                        self.plot_workspace.device_waves.remove(&id);
                        self.plot_workspace.csv.documents.remove(&id);
                    }
                }
                continue;
            }
            let w = &mut self.plot_workspace;
            let wave = w.device_waves.get_mut(&id).unwrap();
            let Some((_, doc)) = w.csv.documents.get_mut(&id) else {
                continue;
            };
            if doc.stale {
                continue;
            }
            let Ok(s) = (if open {
                self.service.protocol_snapshot(b, wave.feed.cursor)
            } else {
                doc.stale = true;
                doc.queued = None;
                wave.projection_pending = false;
                continue;
            }) else {
                doc.stale = true;
                doc.queued = None;
                wave.projection_pending = false;
                continue;
            };
            wave.apply_snapshot(doc, &w.defaults, s);
        }
    }
    pub(crate) fn sync_uart_plot(&mut self) {
        self.sync_device_waves();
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
                caption: None,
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

pub(super) fn selector(b: &Binding, en: bool, cx: &mut Cx<'_>) -> Option<AnyElement> {
    if b.feed.is_some() {
        return None;
    }
    let device = b.device;
    let generation = b.generation;
    let names = b.names.clone();
    let opts = names
        .iter()
        .map(|n| (n.clone(), *n == b.name, false))
        .collect();
    Some(choices::single_in(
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
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ble_gatt_snapshot_keeps_characteristic_fields_independent() {
        let binding = StreamBinding {
            transport: janus_services::TransportType::BleNative,
            device_id: 42,
            generation: 1,
            protocol: ProtocolDescriptor {
                id: "ble-gatt",
                version: 1,
                name: "BLE GATT",
                max_frame_bytes: 512,
            },
        };
        let mut feed = Feed {
            binding,
            route: "ble/gatt/rx".into(),
            cursor: 0,
            series: ChannelSeries::new(8),
            wave: Default::default(),
            stale: false,
        };
        let row = |seq, field: &str, route: &str, value| janus_services::ProtocolRecord {
            rpc: None,
            gh: None,
            metadata: vec![],
            text: vec![],
            seq,
            time_ms: seq,
            route: route.into(),
            fields: vec![(field.into(), value)],
        };
        let hr = "gatt.180d.2a37.heart_rate_bpm";
        let battery = "gatt.180f.2a19.battery_level_percent";
        feed.consume_wave(ProtocolSnapshot {
            binding,
            cursor: 4,
            dropped: 0,
            records: vec![
                row(1, hr, "ble/gatt/180d/2a37/rx", 72.),
                row(2, battery, "ble/gatt/180f/2a19/rx", 0.),
                row(3, hr, "ble/gatt/180f/2a37/rx", 100.),
                row(4, hr, "ble/gatt/180d/2a37/tx", 102.),
            ],
            fields: vec![hr.into(), battery.into()],
            errors: 0,
            replies: 0,
            unknown: 0,
            unmatched: 0,
        });
        assert_eq!(feed.wave.rows.len(), 2);
        assert_eq!(feed.wave.names, [hr, battery]);
        let data = wave_data(&feed.wave);
        assert_eq!(data.values[0], vec![Some(72.), None]);
        assert_eq!(data.values[1], vec![None, Some(0.)]);
        assert!(!standard_gatt_route("ble/gatt/+180/2a37/rx"));
        assert!(!standard_gatt_route("ble/gatt/180d/2a37/a/rx"));
        assert!(!standard_gatt_route("ble/gatt/rx"));
    }

    #[test]
    fn udp_snapshot_routes_preserve_separate_peer_fields() {
        let binding = StreamBinding {
            transport: janus_services::TransportType::Udp,
            device_id: 42,
            generation: 1,
            protocol: ProtocolDescriptor {
                id: "wave-text",
                version: 1,
                name: "Wave Text",
                max_frame_bytes: 4096,
            },
        };
        let mut feed = Feed {
            binding,
            route: "udp/rx".into(),
            cursor: 0,
            series: ChannelSeries::new(8),
            wave: Default::default(),
            stale: false,
        };
        let row = |seq, peer: &str, route: String| janus_services::ProtocolRecord {
            rpc: None,
            gh: None,
            metadata: vec![],
            seq,
            time_ms: seq,
            route,
            fields: vec![(format!("{peer}/ch0"), seq as f64)],
            text: vec![],
        };
        let a = "127.0.0.1:3210";
        let b = "[::1]:3211";
        feed.consume_wave(ProtocolSnapshot {
            binding,
            cursor: 3,
            dropped: 0,
            records: vec![
                row(1, a, format!("udp/{a}/rx")),
                row(2, b, format!("udp/{b}/rx")),
                row(3, a, "tcp/rx".into()),
            ],
            fields: vec![],
            errors: 0,
            replies: 0,
            unknown: 0,
            unmatched: 0,
        });
        assert_eq!(feed.wave.rows.len(), 2);
        assert_eq!(feed.wave.names, [format!("{a}/ch0"), format!("{b}/ch0")]);
        let data = wave_data(&feed.wave);
        assert_eq!(data.values[0], vec![Some(1.), None]);
        assert_eq!(data.values[1], vec![None, Some(2.)]);
        assert!(!feed.accepts_route("udp/not-a-peer/rx"));
        assert!(!feed.accepts_route("udp/127.0.0.1:3210/tx"));
    }

    #[test]
    fn paused_device_wave_does_not_materialize_pending_data() {
        let binding = StreamBinding {
            protocol: ProtocolDescriptor {
                id: "delimited",
                version: 1,
                name: "Delimited",
                max_frame_bytes: 4096,
            },
            device_id: 10,
            transport: janus_core::TransportType::Tcp,
            generation: 1,
        };
        let mut wave = DeviceWave {
            binding,
            caption: PlotCaption::Protocol(binding.protocol),
            feed: Feed {
                binding,
                route: "test".into(),
                cursor: 0,
                series: ChannelSeries::new(8),
                wave: Default::default(),
                stale: false,
            },
            projection_pending: false,
        };
        let mut doc = wave_document(wave_data(&wave.feed.wave), vec![]);
        let defaults = Defaults {
            skip: 0,
            header: false,
            stats: true,
            linked: true,
            window: 30,
        };
        let snapshot = |cursor, dropped, route: &str| ProtocolSnapshot {
            binding,
            cursor,
            dropped,
            records: vec![janus_services::ProtocolRecord {
                rpc: None,
                gh: None,
                metadata: vec![],
                seq: cursor,
                time_ms: cursor,
                route: route.into(),
                fields: vec![("ch0".into(), cursor as f64)],
                text: vec![],
            }],
            fields: vec!["ch0".into()],
            errors: 0,
            replies: 0,
            unknown: 0,
            unmatched: 0,
        };
        wave.apply_snapshot(&mut doc, &defaults, snapshot(1, 0, "test"));
        doc.toggle_live_pause();
        wave.apply_snapshot(&mut doc, &defaults, snapshot(2, 0, "test"));
        assert_eq!(doc.data.x, [1]);
        assert!(
            doc.queued.is_none(),
            "only the raw feed should retain incoming data while paused"
        );
        assert!(wave.projection_pending);
        wave.apply_snapshot(&mut doc, &defaults, snapshot(3, 0, "test"));
        assert_eq!(doc.data.x, [1]);
        assert!(doc.queued.is_none());

        wave.toggle_pause(&mut doc);
        assert!(!doc.paused);
        assert!(!wave.projection_pending);
        assert_eq!(doc.data.x, [1, 2, 3]);
        assert_eq!(doc.data.values[0], [Some(1.), Some(2.), Some(3.)]);
        assert!(doc.queued.is_none());

        wave.toggle_pause(&mut doc);
        wave.apply_snapshot(&mut doc, &defaults, snapshot(4, 0, "test"));
        wave.apply_snapshot(&mut doc, &defaults, snapshot(6, 1, "other-route"));
        assert_eq!(doc.data.x, [1, 2, 3]);
        assert!(wave.feed.wave.rows.is_empty());
        wave.toggle_pause(&mut doc);
        assert_eq!(doc.data.x, [1, 2, 3, 4]);
    }

    #[test]
    fn search_live_binding_identity_rejects_a_reused_slot_even_with_equal_title() {
        let binding = |device, generation| Binding {
            feed: None,
            caption: None,
            device,
            generation,
            port: "COM9".into(),
            name: "value".into(),
            names: vec!["value".into()],
            closed: false,
            seen: 0,
        };
        let original = binding(9, 2);
        let different_device = binding(10, 2);
        let reconnected = binding(9, 3);
        assert_eq!(original.port, different_device.port);
        assert_eq!(original.name, different_device.name);
        assert_eq!(original.search_identity(), binding(9, 2).search_identity());
        assert_ne!(
            original.search_identity(),
            different_device.search_identity()
        );
        assert_ne!(original.search_identity(), reconnected.search_identity());
    }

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
    fn device_feed_accepts_only_its_own_route_and_binding() {
        let mut snapshot = janus_services::preview_protocol(
            janus_services::ProtocolConfig {
                id: "wave-text".into(),
                version: 1,
                line: None,
            },
            b"a:1\nb:2\nc:4\n",
        )
        .unwrap();
        let mut feed = Feed {
            binding: snapshot.binding,
            route: snapshot.records[0].route.clone(),
            cursor: 0,
            series: ChannelSeries::new(0),
            wave: Default::default(),
            stale: false,
        };
        let mut other = snapshot.clone();
        other.binding.device_id += 1;
        feed.consume_wave(other);
        assert!(feed.wave.rows.is_empty());
        snapshot.records[1].route = "another-route".into();
        feed.consume_wave(snapshot.clone());
        feed.consume_wave(snapshot);
        assert_eq!(feed.wave.names, ["a", "c"]);
        assert_eq!(
            feed.wave.rows.iter().map(|r| r.0).collect::<Vec<_>>(),
            [1, 3]
        );
        assert_eq!(feed.cursor, 3);
    }
    #[test]
    fn waiting_wave_builds_without_rows_or_chart_extent() {
        let doc = Document::build(wave_data(&janus_services::WaveTable::default()));
        assert!(doc.data.x.is_empty());
        assert!(doc.charts.is_empty());
    }
    #[test]
    fn wave_defaults_use_source_rank_without_shuffling_storage() {
        let mut table = janus_services::WaveTable::default();
        table.push(1, ["c", "d", "e", "f"].map(|n| (n.into(), 1.)).to_vec());
        table.push(2, vec![("a".into(), 2.), ("b".into(), 3.)]);
        let order = ["a", "b", "c", "d", "e", "f"].map(str::to_owned).to_vec();
        let doc = wave_document(wave_data(&table), order);
        assert_eq!(doc.data.names, ["c", "d", "e", "f", "a", "b"]);
        assert_eq!(
            doc.charts[0]
                .lines
                .iter()
                .map(|l| l.col)
                .collect::<Vec<_>>(),
            [4, 5, 0, 1]
        );
        assert_eq!(doc.data.values[4], [None, Some(2.)]);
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
            caption: None,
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
