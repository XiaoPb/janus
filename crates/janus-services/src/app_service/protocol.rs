use super::*;
mod acquired;
mod capture;
pub mod dashboard;
mod factory_ingress;
#[cfg(feature = "ble-native")]
mod gatt;
pub(super) mod modbus;
pub(in crate::app_service) mod mqtt_feed;
mod transactions;
pub use modbus::{ModbusPhase, ModbusStatus};
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub use transactions::{McpGhRpcLinkStatusConsent, McpGhRpcQueryRefusal};
pub use transactions::{TypedPhase, TypedPreview, TypedStatus};
mod gh;
pub use gh::{GH_DEFAULT_FPS, GH_FRAME_ID, GhBatch, GhFrame, GhGroup, gh_field_label};
use janus_protocols::session::{SessionRegistry, StructuredEvent};
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Debug)]
pub struct ProtocolConfig {
    pub id: String,
    pub version: u16,
    pub line: Option<janus_protocols::line_rules::LineRule>,
}
impl ProtocolConfig {
    fn open(self) -> Result<(Session, &'static janus_protocols::ProtocolDescriptor), Error> {
        let protocol = SessionRegistry::DESCRIPTORS
            .iter()
            .find(|p| p.id == self.id && p.version == self.version)
            .ok_or_else(|| Error::InvalidConfiguration("unknown protocol".into()))?;
        let codec = SessionRegistry::open_config(&self.id, self.version, self.line)
            .map_err(|e| Error::InvalidConfiguration(e.to_string()))?;
        Ok((codec, protocol))
    }
}

/// A passive decoder for a complete message, not a persistent byte-stream
/// binding. Parser state is finalized at every message boundary.
pub struct MessageProtocol {
    codec: Session,
    id: &'static str,
}

impl MessageProtocol {
    pub fn supports(id: &str) -> bool {
        matches!(
            id,
            "plain-text"
                | "json-lines"
                | "line-delimited"
                | "line-regex"
                | "wave-text"
                | "wave-regex"
                | "justfloat"
                | "wave-binary"
        )
    }

    pub fn open(config: ProtocolConfig) -> Result<Self, Error> {
        if !Self::supports(&config.id) {
            return Err(Error::InvalidConfiguration(
                "unsupported message protocol".into(),
            ));
        }
        let (codec, descriptor) = config.open()?;
        Ok(Self {
            codec,
            id: descriptor.id,
        })
    }

    pub fn id(&self) -> &'static str {
        self.id
    }

    pub fn receive(
        &mut self,
        bytes: &[u8],
        row: impl FnMut(Vec<(String, f64)>, Vec<(String, String)>),
    ) -> (u64, u64) {
        Self::receive_codec(&mut self.codec, self.id, bytes, row)
    }

    /// The same passive decoder is used for UDP datagrams and MQTT messages.
    /// Finish resets partial bytes after every packet, never stitching peers.
    pub(super) fn receive_codec(
        codec: &mut Session,
        id: &str,
        bytes: &[u8],
        mut row: impl FnMut(Vec<(String, f64)>, Vec<(String, String)>),
    ) -> (u64, u64) {
        use janus_protocols::DecodeEvent;
        // A datagram/message supplies the final text boundary. Binary decoders keep
        // their own framing; never add a byte to a binary message.
        let add_lf = !bytes.is_empty()
            && !bytes.ends_with(b"\n")
            && !matches!(id, "justfloat" | "wave-binary");
        let mut errors = 0;
        let mut unmatched = 0;
        match codec {
            Session::Structured(codec) => {
                let mut event = |event| match event {
                    StructuredEvent::Line { fields, text } => row(fields, text),
                    StructuredEvent::Record(fields) => row(fields, Vec::new()),
                    StructuredEvent::Unmatched => unmatched += 1,
                    StructuredEvent::Diagnostic(_) => errors += 1,
                    _ => {}
                };
                codec.feed_into(bytes, &mut event);
                if add_lf {
                    codec.feed_into(b"\n", event);
                }
                errors += u64::from(codec.finish().is_some());
            }
            Session::Lines(codec) => {
                let mut event = |event| match event {
                    DecodeEvent::Text(text) => row(Vec::new(), vec![(TEXT_CHANNEL.into(), text)]),
                    DecodeEvent::Sample { channel, value } => {
                        row(vec![(channel, value)], Vec::new())
                    }
                    DecodeEvent::Diagnostic(_) => errors += 1,
                };
                codec.feed(bytes).into_iter().for_each(&mut event);
                if add_lf {
                    codec.feed(b"\n").into_iter().for_each(event);
                }
                errors += u64::from(codec.finish().is_some());
            }
            Session::Rpc(_) => unreachable!("not in the passive message catalog"),
        }
        (errors, unmatched)
    }
}

#[derive(Clone, Debug)]
pub struct ProtocolRecord {
    /// Unprojected G record. The surrounding StreamBinding supplies the codec
    /// version and generation. An absent function ID is never inferred.
    pub rpc: Option<Arc<janus_protocols::gh_rpc::Sample>>,
    pub gh: Option<GhFrame>,
    /// Packed AGC words and FIFO IDs are not waveform samples.
    pub metadata: Vec<(String, f64)>,
    pub seq: u64,
    /// Host receive time since opening. Multiple records can share a timestamp.
    pub time_ms: u64,
    pub route: String,
    pub fields: Vec<(String, f64)>,
    pub text: Vec<(String, String)>,
}
impl ProtocolRecord {
    fn cost(&self) -> usize {
        size_of::<Self>()
            + self.rpc.as_deref().map_or(0, |s| {
                size_of_val(s)
                    + 2 * size_of::<usize>()
                    + (s.rawdata.capacity()
                        + s.ipd_pa.capacity()
                        + s.gs.capacity()
                        + s.algo.capacity())
                        * size_of::<i32>()
                    + s.flags.capacity() * size_of::<u32>()
                    + s.agc_info.capacity() * size_of::<(u32, u32)>()
            })
            + 2 * size_of::<usize>()
            + size_of::<Arc<Self>>()
            + self.route.capacity()
            + self.metadata.capacity() * size_of::<(String, f64)>()
            + self
                .metadata
                .iter()
                .map(|(k, _)| k.capacity())
                .sum::<usize>()
            + self.fields.capacity() * size_of::<(String, f64)>()
            + self.text.capacity() * size_of::<(String, String)>()
            + self.fields.iter().map(|(k, _)| k.capacity()).sum::<usize>()
            + self
                .text
                .iter()
                .map(|(k, v)| k.capacity() + v.capacity())
                .sum::<usize>()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ProtocolSummary {
    /// Elapsed host milliseconds since this transport opened.
    pub last_rx_ms: Option<u64>,
    /// Total decoded RX data frames for this binding. Control frames are separate.
    pub records: u64,
    /// Decoded data frames still retained in the bounded protocol history.
    pub cached_frames: u64,
    /// Finite signal fields only; excludes GH control metadata.
    pub numeric_fields: u64,
    pub metadata_fields: u64,
    /// Extra same-key values preserved under diagnostic keys in metadata.
    pub duplicate_fields: u64,
    pub errors: u64,
    pub replies: u64,
    pub unknown: u64,
    pub unmatched: u64,
    /// Records no longer available in the bounded protocol history due to its
    /// row/byte capacity. This is independent of transport errors and CSV writes.
    pub dropped: u64,
}
#[derive(Clone, Debug)]
pub struct ProtocolSnapshot {
    pub binding: StreamBinding,
    pub cursor: u64,
    /// Unavailable records since caller's cursor, not total historical evictions.
    pub dropped: u64,
    pub records: Vec<ProtocolRecord>,
    pub fields: Vec<String>,
    pub errors: u64,
    pub replies: u64,
    pub unknown: u64,
    pub unmatched: u64,
}

#[derive(Default)]
pub(super) struct History {
    pub(super) dashboard_raw: dashboard::RawWindow,
    function_info: Option<janus_protocols::session::FunctionInfo>,
    ingress: factory_ingress::Ingress,
    pub(super) csv: Option<crate::protocol_csv::Sink>,
    pub(super) profile: Option<Arc<janus_protocols::profile::Profile>>,
    pub(super) transactions: transactions::Transactions,
    pub(super) last_command: Option<Instant>,
    rows: VecDeque<Arc<ProtocolRecord>>,
    // Bound binding-wide ordering state independently of the record ring.
    numeric_order: Vec<String>,
    gatt_units: std::collections::BTreeMap<String, &'static str>,
    seen_numeric: HashSet<String>,
    rpc_orders: std::collections::BTreeMap<u8, Vec<String>>,
    rpc_first_function: Option<u8>,
    rpc_mixed: bool,
    groups: std::collections::BTreeMap<u8, gh::GroupState>,
    used: usize,
    stats: ProtocolSummary,
}
fn default_plot_profile(protocol: &str) -> Option<&'static janus_protocols::profile::Profile> {
    type Cache = std::sync::OnceLock<Option<janus_protocols::profile::Profile>>;
    static U: Cache = Cache::new();
    static RPC: Cache = Cache::new();
    let cache = match protocol {
        "gh-uprotocol" => &U,
        "gh-rpc" => &RPC,
        _ => return None,
    };
    cache
        .get_or_init(|| janus_protocols::profile::builtin(protocol).ok())
        .as_ref()
}

fn rank(order: &[String], key: &str) -> usize {
    order
        .iter()
        .position(|name| name == key)
        .unwrap_or(usize::MAX)
}

/// GH RPC keeps its existing flat live names. Translate canonical CSV sources
/// for this sample's function without borrowing another function's layout.
fn gh_rpc_plot_key(source: &str) -> Option<String> {
    if let Some(index) = source.strip_prefix("raw[") {
        Some(format!("rawdata[{index}"))
    } else if let Some(index) = source.strip_prefix("ipd[") {
        Some(format!("ipd_pa[{index}"))
    } else {
        Some(
            match source {
                "gs[x]" => "acc[0]",
                "gs[y]" => "acc[1]",
                "gs[z]" => "acc[2]",
                _ => return None,
            }
            .into(),
        )
    }
}
impl History {
    fn summary(&self) -> ProtocolSummary {
        ProtocolSummary {
            cached_frames: self.rows.len() as u64,
            ..self.stats
        }
    }

    /// All complete decoder observations (including control and errors) get
    /// a single ingress ordinal before field projection; plot rows are lossy.
    pub(super) fn observe_raw(
        &mut self,
        device: DeviceId,
        generation: u64,
        route: &str,
        time_ms: u64,
        received: Instant,
        event: &StructuredEvent,
    ) -> Option<factory_ingress::Stamp> {
        let stamp = self.ingress.stamp(device, generation, time_ms);
        let ack = self.transactions.observe(route, received, event);
        if let Some((fields, text)) = self.transactions.take_acquired_read(route) {
            self.record(route, time_ms, fields, text);
        }
        self.ingress.observe(stamp, route, ack);
        self.capture_raw(stamp, route, event);
        stamp
    }
    pub(super) fn observed(&mut self, ms: u64) {
        self.stats.last_rx_ms = Some(ms);
    }
    pub(super) fn clear(&mut self) {
        self.transactions.reset();
        *self = Self {
            transactions: std::mem::take(&mut self.transactions),
            profile: self.profile.take(),
            last_command: self.last_command,
            ..Default::default()
        };
    }
    pub(super) fn record(
        &mut self,
        route: &str,
        time_ms: u64,
        fields: Vec<(String, f64)>,
        text: Vec<(String, String)>,
    ) {
        self.push_record(route, time_ms, fields, text, None, vec![])
    }
    fn push_record(
        &mut self,
        route: &str,
        time_ms: u64,
        fields: Vec<(String, f64)>,
        text: Vec<(String, String)>,
        source: Option<SampleSource>,
        metadata: Vec<(String, f64)>,
    ) {
        const LIMIT: usize = 1 << 20;
        self.stats.records += 1;
        self.stats.numeric_fields += fields.len() as u64;
        self.stats.metadata_fields += metadata.len() as u64;
        let row = ProtocolRecord {
            metadata,
            gh: match &source {
                Some(SampleSource::Gh(frame)) => Some(*frame),
                _ => None,
            },
            rpc: match source {
                Some(SampleSource::Rpc(sample)) => Some(sample),
                _ => None,
            },
            seq: self.stats.records,
            time_ms,
            route: route.into(),
            fields,
            text,
        };
        if row.gh.is_none() {
            for (name, value) in &row.fields {
                if value.is_finite()
                    && self.numeric_order.len() < 1024
                    && name.len() <= 128
                    && !self.seen_numeric.contains(name)
                {
                    self.seen_numeric.insert(name.clone());
                    self.numeric_order.push(name.clone());
                }
            }
        }
        let cost = row.cost();
        while !self.rows.is_empty() && (self.rows.len() >= 256 || self.used + cost > LIMIT) {
            self.used -= self.rows.pop_front().unwrap().cost();
            self.stats.dropped += 1;
        }
        if cost > LIMIT {
            self.stats.dropped += 1;
            return;
        }
        self.used += cost;
        self.rows.push_back(Arc::new(row));
    }
    pub(super) fn error(&mut self) {
        self.stats.errors += 1;
    }
    pub(super) fn message_diagnostics(&mut self, errors: u64, unmatched: u64) {
        self.stats.errors = self.stats.errors.saturating_add(errors);
        self.stats.unmatched = self.stats.unmatched.saturating_add(unmatched);
    }
    pub(super) fn rpc(&mut self, ok: bool) {
        if ok {
            self.stats.replies += 1;
        } else {
            self.error()
        }
    }
    pub(super) fn event(&mut self, route: &str, time_ms: u64, event: StructuredEvent) {
        match event {
            StructuredEvent::GhSample(sample) => self.gh_sample(route, time_ms, sample),
            StructuredEvent::RpcSample(sample) => {
                let mut fields = sample.fields();
                if let Some(id) = sample.id {
                    match self.rpc_first_function {
                        Some(first) => self.rpc_mixed |= first != id,
                        None => self.rpc_first_function = Some(id),
                    }
                    let order = self.rpc_orders.entry(id).or_insert_with(|| {
                        self.profile
                            .as_deref()
                            .or_else(|| default_plot_profile("gh-rpc"))
                            .and_then(|p| p.functions.iter().find(|f| f.id == id))
                            .map(|spec| {
                                spec.csv.source_keys().filter_map(gh_rpc_plot_key).collect()
                            })
                            .unwrap_or_default()
                    });
                    fields.sort_by_key(|(key, _)| rank(order, key));
                } else {
                    self.rpc_mixed = true;
                }
                self.push_record(
                    route,
                    time_ms,
                    fields,
                    vec![],
                    Some(SampleSource::Rpc(Arc::new(sample))),
                    vec![],
                )
            }
            StructuredEvent::Record(fields) => self.record(route, time_ms, fields, vec![]),
            StructuredEvent::Line { fields, text } => self.record(route, time_ms, fields, text),
            StructuredEvent::GhFunctionInfo(info) => self.function_info = Some(info),
            StructuredEvent::Reply(_) => self.stats.replies += 1,
            StructuredEvent::Unknown(_) => self.stats.unknown += 1,
            StructuredEvent::Unmatched => self.stats.unmatched += 1,
            StructuredEvent::Diagnostic(_) => {
                self.gap();
                self.error();
            }
        }
    }
    fn snapshot(
        &self,
        binding: StreamBinding,
        after: u64,
        source_order: &[String],
    ) -> Result<ProtocolSnapshot, Error> {
        let cursor = self.stats.records;
        if after > cursor {
            return Err(Error::InvalidConfiguration(
                "invalid protocol cursor".into(),
            ));
        }
        let records: Vec<_> = self
            .rows
            .iter()
            .filter(|r| r.seq > after)
            .map(|row| row.as_ref().clone())
            .collect();
        let fields = if binding.protocol.id == "gh-uprotocol" {
            self.gh_signals()
        } else {
            let live = self
                .rows
                .iter()
                .flat_map(|r| r.fields.iter())
                .filter(|(_, value)| value.is_finite())
                .map(|(name, _)| name);
            let mut seen = HashSet::new();
            let mut fields: Vec<_> = self
                .numeric_order
                .iter()
                .chain(live)
                .filter(|name| seen.insert(*name))
                .cloned()
                .collect();
            let effective_order = if self.rpc_mixed {
                source_order
            } else {
                self.rpc_first_function
                    .and_then(|id| self.rpc_orders.get(&id))
                    .map_or(source_order, Vec::as_slice)
            };
            fields.sort_by_key(|key| rank(effective_order, key));
            fields
        };
        Ok(ProtocolSnapshot {
            binding,
            cursor,
            dropped: cursor - after - records.len() as u64,
            records,
            fields,
            errors: self.stats.errors,
            replies: self.stats.replies,
            unknown: self.stats.unknown,
            unmatched: self.stats.unmatched,
        })
    }
}

impl AppService {
    pub fn bind_protocol_config(
        &mut self,
        expected: StreamBinding,
        config: ProtocolConfig,
    ) -> Result<StreamBinding, Error> {
        self.checked_stream(expected)?;
        let (codec, protocol) = config.open()?;
        self.replace_binding(expected, codec, protocol)
    }
    fn protocol_history(&self, expected: StreamBinding) -> Result<&History, Error> {
        Ok(&self.protocol_stream(expected)?.history)
    }
    pub fn protocol_route(&self, binding: StreamBinding) -> Result<String, Error> {
        if binding.transport == TransportType::Mqtt {
            return self.mqtt_dashboard_route(binding);
        }
        let stream = self.protocol_stream(binding)?;
        Ok(if stream.protocol.id == "ble-gatt" {
            "ble/gatt/rx".to_string()
        } else if stream.protocol.id == "modbus-read" {
            "modbus/read/rx".to_string()
        } else {
            stream.raw_channel(Direction::Rx)
        })
    }
    pub fn gh3220_function_info(
        &self,
        expected: StreamBinding,
    ) -> Option<&janus_protocols::session::FunctionInfo> {
        self.protocol_history(expected).ok()?.function_info.as_ref()
    }
    pub fn protocol_field_unit(&self, binding: StreamBinding, field: &str) -> Option<&'static str> {
        self.protocol_history(binding)
            .ok()?
            .gatt_units
            .get(field)
            .copied()
    }
    pub fn protocol_summary(&self, expected: StreamBinding) -> Result<ProtocolSummary, Error> {
        Ok(self.protocol_history(expected)?.summary())
    }
    /// One immutable row at a time; an evicted cursor must never silently jump
    /// to a newer sample. The existing L2 decoder owns all UI field mappings.
    pub fn protocol_next_record(
        &self,
        expected: StreamBinding,
        after: u64,
    ) -> Result<Option<Arc<ProtocolRecord>>, Error> {
        let history = self.protocol_history(expected)?;
        if after == history.stats.records {
            return Ok(None);
        }
        history
            .rows
            .iter()
            .find(|row| after.checked_add(1) == Some(row.seq))
            .cloned()
            .map(Some)
            .ok_or_else(|| Error::Operation("protocol cursor lost".into()))
    }
    pub fn protocol_snapshot(
        &self,
        expected: StreamBinding,
        after: u64,
    ) -> Result<ProtocolSnapshot, Error> {
        let history = self.protocol_history(expected)?;
        let source_order = self.protocol_stream(expected)?.codec.numeric_source_order();
        history.snapshot(expected, after, source_order)
    }
}

/// Isolated preview. ID zero is never allocated by AppService.
pub fn preview_protocol(config: ProtocolConfig, bytes: &[u8]) -> Result<ProtocolSnapshot, Error> {
    let (codec, protocol) = config.open()?;
    preview_with_codec(codec, protocol, bytes)
}

/// Preview one UDP payload using exactly the datagram parser, not a stream
/// parser that requires another read or a user-supplied newline.
pub fn preview_udp_protocol(
    config: ProtocolConfig,
    bytes: &[u8],
) -> Result<ProtocolSnapshot, Error> {
    if bytes.len() > 65_535 || !MessageProtocol::supports(&config.id) {
        return Err(Error::InvalidConfiguration(
            "invalid UDP protocol preview".into(),
        ));
    }
    let (mut codec, protocol) = config.open()?;
    let mut history = History::default();
    let (errors, unmatched) =
        MessageProtocol::receive_codec(&mut codec, protocol.id, bytes, |fields, text| {
            history.record("udp/preview/rx", 0, fields, text);
        });
    history.message_diagnostics(errors, unmatched);
    history.snapshot(
        StreamBinding {
            device_id: 0,
            generation: 0,
            transport: TransportType::Udp,
            protocol: *protocol,
        },
        0,
        codec.numeric_source_order(),
    )
}

pub fn preview_json_lines(
    pointer: &str,
    channel: &str,
    bytes: &[u8],
) -> Result<ProtocolSnapshot, Error> {
    let codec = SessionRegistry::open(
        "json-lines",
        1,
        Some(janus_protocols::session::NumericMapping { pointer, channel }),
    )
    .map_err(|e| Error::InvalidConfiguration(e.to_string()))?;
    preview_with_codec(codec, &janus_protocols::json_lines::JSON_LINES_V1, bytes)
}

fn preview_with_codec(
    codec: Session,
    protocol: &'static janus_protocols::ProtocolDescriptor,
    bytes: &[u8],
) -> Result<ProtocolSnapshot, Error> {
    if bytes.len() > 65536 {
        return Err(Error::InvalidConfiguration("preview exceeds 64 KiB".into()));
    }
    let now = Instant::now();
    let mut stream = PlainStream::new("preview", now);
    stream.codec = codec;
    stream.protocol = protocol;
    stream.receive(
        &DataPacket {
            timestamp: now,
            direction: Direction::Rx,
            payload: bytes.to_vec(),
        },
        0,
        0,
        &EventBus::default(),
        &mut PlotPipeline::default(),
    );
    let partial = match &mut stream.codec {
        Session::Structured(c) => c.finish().is_some(),
        Session::Lines(c) => c.finish().is_some(),
        Session::Rpc(c) => c.finish().is_err(),
    };
    if partial {
        stream.history.error()
    }
    stream.history.snapshot(
        StreamBinding {
            device_id: 0,
            generation: 0,
            transport: TransportType::Serial,
            protocol: *protocol,
        },
        0,
        stream.codec.numeric_source_order(),
    )
}

/// Stream endpoints exposed for protocol editing. Topic-oriented MQTT actors
/// need an explicit concrete topic and must not masquerade as byte streams.
impl AppService {
    pub fn protocol_bindings(&self) -> Vec<StreamBinding> {
        let mut streams: Vec<_> = self
            .connections
            .keys()
            .filter_map(|&id| {
                let session = self.live_session(self.session_key(id)?)?;
                (session.state == crate::TransportState::Open)
                    .then(|| self.stream_binding(id).ok())
                    .flatten()
            })
            .collect();
        let parallel: Vec<_> = streams
            .iter()
            .filter_map(|primary| {
                self.standard_gatt_binding(primary.device_id)
                    .filter(|standard| standard != primary)
            })
            .collect();
        streams.extend(parallel);
        let modbus: Vec<_> = streams
            .iter()
            .filter_map(|primary| {
                (primary.protocol.id == "raw")
                    .then(|| self.modbus_read_binding(primary.device_id))
                    .flatten()
            })
            .collect();
        streams.extend(modbus);
        streams.sort_by_key(|b| {
            (
                b.device_id,
                b.protocol.id == "ble-gatt",
                b.protocol.id == "modbus-read",
            )
        });
        streams
    }
    pub fn protocol_catalog(&self) -> &'static [janus_protocols::ProtocolDescriptor] {
        SessionRegistry::DESCRIPTORS
    }
}

enum SampleSource {
    Gh(GhFrame),
    Rpc(Arc<janus_protocols::gh_rpc::Sample>),
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rpc_identity_and_native_values_survive_projection() {
        let mut h = History::default();
        for (id, frame_cnt) in [(Some(6), u32::MAX), (Some(2), 8), (None, 1), (Some(6), 0)] {
            let sample = janus_protocols::gh_rpc::Sample {
                id,
                frame_cnt,
                timestamp: Some(u64::MAX),
                slot_cfg: Some(42),
                rawdata: vec![-3],
                algo: vec![i32::MIN],
                flags: vec![u32::MAX],
                agc_info: vec![(123, u32::MAX)],
                ..Default::default()
            };
            h.event("rx", 1, StructuredEvent::RpcSample(sample.clone()));
            let row = h.rows.back().unwrap();
            assert_eq!(row.rpc.as_deref(), Some(&sample));
            assert_eq!(row.fields, sample.fields());
            assert!(row.gh.is_none());
        }
        assert_eq!(h.used, h.rows.iter().map(|r| r.cost()).sum::<usize>());
        assert_eq!(h.rows.back().unwrap().seq, 4);
        h.clear();
        assert!(h.rows.is_empty());
        assert_eq!(h.used, 0);
        let sample = janus_protocols::gh_rpc::Sample {
            algo: Vec::with_capacity(1 << 19),
            ..Default::default()
        };
        h.event("rx", 2, StructuredEvent::RpcSample(sample));
        assert_eq!(h.stats.dropped, 1);
        assert!(h.rows.is_empty());
    }
    #[test]
    fn gh_function_info_stays_out_of_rows_and_clears_with_binding() {
        let mut h = History::default();
        for id in [1, 2] {
            h.event(
                "serial/rx",
                1,
                StructuredEvent::GhFunctionInfo(janus_protocols::session::FunctionInfo {
                    payload: vec![id],
                }),
            );
        }
        assert_eq!(h.function_info.as_ref().unwrap().payload, [2]);
        assert!(h.rows.is_empty() && h.groups.is_empty());
        assert_eq!(h.stats.replies, 0);
        h.clear();
        assert!(h.function_info.is_none());
    }
    #[test]
    fn live_snapshot_fields_follow_dynamic_arrival_not_spelling() {
        let snap = preview_protocol(
            ProtocolConfig {
                id: "wave-text".into(),
                version: 1,
                line: None,
            },
            b"z=9 a=1\nb=2 a=3\n",
        )
        .unwrap();
        assert_eq!(snap.fields, ["z", "a", "b"]);
        assert_eq!(snap.records[0].fields[0].0, "z");
    }

    #[test]
    fn sparse_delimited_fields_follow_binding_column_order() {
        let rule = janus_protocols::line_rules::LineRule::comma(vec![
            janus_protocols::line_rules::LineField {
                source: janus_protocols::line_rules::LineSource::Column(1),
                alias: "alias-z".into(),
                kind: janus_protocols::line_rules::LineKind::Number,
            },
        ]);
        let snapshot = preview_protocol(
            ProtocolConfig {
                id: "line-delimited".into(),
                version: 1,
                line: Some(rule),
            },
            b"1,,3\n4,5,6\n",
        )
        .unwrap();
        assert_eq!(snapshot.fields, ["ch0", "alias-z", "ch2"]);
        assert_eq!(
            snapshot.records[0].fields,
            [("ch0".into(), 1.), ("ch2".into(), 3.)]
        );
    }

    #[test]
    fn gh3220_uses_custom_v2_csv_source_keys_not_header_labels() {
        const YAML: &str = r#"version: "2.0"
chip: gh3220
protocol: {id: gh-uprotocol, version: 1}
unknown_function: observe_only
csv_profiles:
  compact:
    info_row: 1
    info: "Version: custom"
    header_row: 2
    data_start_row: 3
    delimiter: ","
    encoding: utf-8
    columns:
      - {name: Z, source: "algo[1]"}
      - {name: M, source: frame_id}
      - {name: A, source: "raw[0]"}
functions:
  - {id: 2, name: HRV, label: HRV, csv: compact}
commands: []
"#;
        let profile = Arc::new(janus_protocols::profile::parse(YAML).unwrap());
        let protocol = *SessionRegistry::DESCRIPTORS
            .iter()
            .find(|p| p.id == "gh-uprotocol")
            .unwrap();
        let binding = StreamBinding {
            device_id: 1,
            generation: 1,
            transport: TransportType::Tcp,
            protocol,
        };
        let mut history = History {
            profile: Some(profile.clone()),
            ..Default::default()
        };
        let wire = janus_protocols::gh3220::encode_command(
            11,
            &[
                2, 6, 0, 0, 0, 1, 0, 20, 1, 0, 0, 0, 5, 7, 0, 0, 0, 10, 0x81, 1, 0, 0, 0, 0x81, 2,
                0, 0, 0,
            ],
        )
        .unwrap();
        let Session::Structured(mut codec) =
            SessionRegistry::open("gh-uprotocol", 1, None).unwrap()
        else {
            panic!("wrong codec")
        };
        let root = std::env::temp_dir().join(format!(
            "janus-gh-order-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let (mut sink, monitor) =
            crate::protocol_csv::Sink::start(&root, binding, profile, &[2], "order-test").unwrap();
        codec.feed_into(&wire, |event| {
            sink.offer(&event, 42);
            history.event("rx", 42, event);
        });
        sink.stop(None);
        let deadline = Instant::now() + std::time::Duration::from_secs(4);
        while !monitor.finished() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(monitor.finished());
        let status = monitor.status();
        let csv = std::fs::read_to_string(&status.files[0]).unwrap();
        assert_eq!(csv.lines().nth(1), Some("Z,M,A"));
        assert_eq!(
            history.snapshot(binding, 0, &[]).unwrap().fields,
            ["f2.algo[1]", "f2.raw[0]"]
        );
        for folder in std::fs::read_dir(&root).unwrap() {
            let folder = folder.unwrap().path();
            assert_eq!(folder.parent(), Some(root.as_path()));
            for file in std::fs::read_dir(&folder).unwrap() {
                std::fs::remove_file(file.unwrap().path()).unwrap();
            }
            std::fs::remove_dir(folder).unwrap();
        }
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn rpc_live_order_matches_recorded_csv_and_handles_late_fields() {
        let profile = Arc::new(janus_protocols::profile::builtin("gh-rpc").unwrap());
        let binding = StreamBinding {
            device_id: 1,
            transport: TransportType::Tcp,
            generation: 1,
            protocol: *SessionRegistry::DESCRIPTORS
                .iter()
                .find(|p| p.id == "gh-rpc")
                .unwrap(),
        };
        let root = std::env::temp_dir().join(format!(
            "janus-rpc-order-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let (mut sink, monitor) =
            crate::protocol_csv::Sink::start(&root, binding, profile.clone(), &[1], "order-test")
                .unwrap();
        let mut history = History {
            profile: Some(profile),
            ..Default::default()
        };
        let row = |gs: Vec<i32>| {
            StructuredEvent::RpcSample(janus_protocols::gh_rpc::Sample {
                id: Some(1),
                rawdata: vec![7],
                ipd_pa: vec![8],
                gs,
                ..Default::default()
            })
        };
        sink.offer(&row(vec![]), 0);
        history.event("rx", 0, row(vec![]));
        sink.offer(&row(vec![9]), 1);
        history.event("rx", 1, row(vec![9]));
        sink.stop(None);
        let deadline = Instant::now() + std::time::Duration::from_secs(4);
        while !monitor.finished() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(monitor.finished());
        let status = monitor.status();
        assert!(!status.files.is_empty());
        for path in status.files {
            let csv = std::fs::read_to_string(path).unwrap();
            let header: Vec<_> = csv
                .lines()
                .nth(1)
                .unwrap()
                .split(',')
                .filter(|key| matches!(*key, "ACCX" | "Rawdata0" | "Ipd0"))
                .collect();
            assert_eq!(header, ["ACCX", "Ipd0", "Rawdata0"]);
        }
        assert_eq!(
            history.snapshot(binding, 0, &[]).unwrap().fields,
            ["acc[0]", "ipd_pa[0]", "rawdata[0]"]
        );
        for folder in std::fs::read_dir(&root).unwrap() {
            let folder = folder.unwrap().path();
            assert_eq!(folder.parent(), Some(root.as_path()));
            for file in std::fs::read_dir(&folder).unwrap() {
                std::fs::remove_file(file.unwrap().path()).unwrap();
            }
            std::fs::remove_dir(folder).unwrap();
        }
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn protocol_history_evicts_old_rows_without_counting_parser_errors() {
        let mut history = History::default();
        for timestamp in 0..4_113 {
            history.record("ble/rx", timestamp, vec![], vec![]);
        }
        let summary = history.summary();
        assert_eq!(summary.records, 4_113);
        assert_eq!(summary.cached_frames, 256);
        assert_eq!(summary.dropped, 3_857);
        assert_eq!(summary.errors, 0);
        assert_eq!(history.rows.front().unwrap().seq, 3_858);
    }

    #[test]
    fn text_bytes_can_evict_history_long_before_the_record_limit() {
        let mut history = History::default();
        for i in 0..24 {
            history.record(
                "serial/rx",
                i,
                vec![],
                vec![("s".into(), "x".repeat(65536))],
            );
        }
        assert!(history.used <= 1 << 20);
        assert!(history.rows.len() < 16);
        assert_eq!(history.rows.back().unwrap().seq, 24);
        assert_eq!(history.stats.dropped + history.rows.len() as u64, 24);
    }
}
