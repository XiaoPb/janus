//! Generate an editable board from one explicitly selected read-only GATT source.
//! Fields are exact characteristic identities, never joined across packets.
use super::*;
use crate::pages::dashboard::{Workspace, fields, sources::Target};
use janus_services::{
    AppService, SessionKey, StreamBinding, ble::Channel, ble_gatt, dashboard::Feed,
};

#[derive(Clone, Debug)]
struct Metric {
    field: Source,
    unit: String,
}
impl Metric {
    fn name(&self) -> &str {
        match &self.field {
            Source::Signal(s) | Source::Text(s) => s.rsplit('.').next().unwrap_or(s),
            _ => "",
        }
    }
    fn text(&self) -> bool {
        matches!(self.field, Source::Text(_))
    }
}

const MAX_WIDGETS: usize = 64;
const MAX_METRICS_PER_PAIR: usize = 12;

// Only fixed-unit or mandatory, semantically known fields can be prepared
// before receiving data. Flag-dependent unit variants come from actual records.
fn initial(s: u16, c: u16) -> &'static [(&'static str, &'static str, bool)] {
    match (s, c) {
        (0x180f, 0x2a19) => &[("battery_level_percent", "%", false)],
        (0x180d, 0x2a37) => &[("heart_rate_bpm", "bpm", false)],
        (0x180d, 0x2a38) => &[("body_sensor_location", "", false)],
        (0x180a, 0x2a23) => &[
            ("manufacturer_identifier", "", false),
            ("organizationally_unique_identifier", "", false),
        ],
        (0x180a, 0x2a24) => &[("model_number", "", true)],
        (0x180a, 0x2a25) => &[("serial_number", "", true)],
        (0x180a, 0x2a26) => &[("firmware_revision", "", true)],
        (0x180a, 0x2a27) => &[("hardware_revision", "", true)],
        (0x180a, 0x2a28) => &[("software_revision", "", true)],
        (0x180a, 0x2a29) => &[("manufacturer_name", "", true)],
        (0x180a, 0x2a50) => &[
            ("vendor_id", "", false),
            ("product_id", "", false),
            ("product_version", "", false),
        ],
        (0x1809, 0x2a1d) => &[("temperature_type", "", false)],
        (0x1809, 0x2a21) => &[("measurement_interval_s", "s", false)],
        (0x1822, 0x2a5e | 0x2a5f) => &[
            ("spo2_percent", "%", false),
            ("pulse_rate_bpm", "bpm", false),
        ],
        (0x1810, 0x2a49) => &[("blood_pressure_feature", "", false)],
        (0x181a, 0x2a6d) => &[("pressure_pa", "Pa", false)],
        (0x181a, 0x2a6e) => &[("temperature_c", "°C", false)],
        (0x181a, 0x2a6f) => &[("humidity_percent", "%", false)],
        (0x181d, 0x2a9e) => &[("weight_scale_feature", "", false)],
        (0x1814, 0x2a53) => &[
            ("instantaneous_speed_m_s", "m/s", false),
            ("instantaneous_cadence_per_min", "1/min", false),
        ],
        (0x1814, 0x2a54) => &[("rsc_feature", "", false)],
        (0x1816, 0x2a5c) => &[("csc_feature", "", false)],
        (0x1805, 0x2a2b) => &[("device_local_date_time", "", true)],
        (0x1808, 0x2a18) => &[("sequence_number", "", false), ("base_date_time", "", true)],
        (0x1808, 0x2a34) => &[("sequence_number", "", false)],
        (0x1808, 0x2a51) => &[("glucose_feature", "", false)],
        (0x1822, 0x2a60) => &[("supported_features", "", false)],
        _ => &[],
    }
}
fn gauge(name: &str) -> Option<(&'static str, &'static str, GaugeVisual)> {
    let (min, max, style, accent) = match name {
        "battery_level_percent" => ("0", "100", GaugeStyle::Capacity, 0x35A879),
        "heart_rate_bpm" | "pulse_rate_bpm" => ("40", "240", GaugeStyle::Ring, 0xD95B69),
        "spo2_percent" => ("60", "100", GaugeStyle::SegmentedArc, 0x4A90E2),
        "humidity_percent" => ("0", "100", GaugeStyle::Ring, 0x4A90E2),
        _ => return None,
    };
    // Ranges are presentation only. No clinical alarms or inferred status.
    let mut visual = GaugeVisual {
        style,
        accent: Some(accent),
        ..Default::default()
    };
    if name == "spo2_percent" {
        visual.zones = "70,80,90,95".into();
        visual.zone_colors = "#C94856,#E16B50,#EA9140,#D8AE36,#35A879".into();
    }
    Some((min, max, visual))
}
fn field_title(name: &str, en: bool) -> String {
    let pair = match name {
        "battery_level_percent" => ("电量", "Battery"),
        "heart_rate_bpm" => ("心率", "Heart rate"),
        "pulse_rate_bpm" => ("脉率", "Pulse rate"),
        "spo2_percent" => ("血氧", "SpO₂"),
        "temperature_c" | "temperature_f" => ("温度", "Temperature"),
        "humidity_percent" => ("湿度", "Humidity"),
        "pressure_pa" => ("气压", "Pressure"),
        "instantaneous_speed_m_s" => ("速度", "Speed"),
        "instantaneous_cadence_per_min" => ("步频", "Cadence"),
        "weight_kg" | "weight_lb" => ("体重", "Weight"),
        "glucose_mmol_l" | "glucose_mg_dl" => ("血糖", "Glucose"),
        "systolic_mmhg" | "systolic_kpa" => ("收缩压", "Systolic"),
        "diastolic_mmhg" | "diastolic_kpa" => ("舒张压", "Diastolic"),
        "mean_arterial_pressure_mmhg" | "mean_arterial_pressure_kpa" => {
            ("平均动脉压", "Mean arterial pressure")
        }
        "device_local_date_time" | "device_date_time" | "base_date_time" => {
            ("设备时间", "Device time")
        }
        "sensor_contact_detected" => ("接触状态", "Sensor contact"),
        "energy_expended_kj" => ("能量", "Energy"),
        "model_number" => ("型号", "Model"),
        "manufacturer_name" => ("制造商", "Manufacturer"),
        "serial_number" => ("序列号", "Serial"),
        "firmware_revision" => ("固件版本", "Firmware"),
        "hardware_revision" => ("硬件版本", "Hardware"),
        "software_revision" => ("软件版本", "Software"),
        _ => {
            if let Some(index) = name
                .strip_prefix("rr_interval_ms[")
                .and_then(|n| n.strip_suffix(']'))
            {
                return format!("RR {index}");
            }
            return name.replace('_', " ");
        }
    };
    tr(en, pair.0, pair.1).into()
}

fn add_widget(
    board: &mut Board,
    section: u32,
    group: Group,
    kind: Kind,
    metrics: &[Metric],
    title: &str,
) -> Option<u32> {
    if metrics.is_empty() || board.widgets.len() >= MAX_WIDGETS {
        return None;
    }
    let span = match kind {
        Kind::Trend => 12,
        Kind::FixedGauge => 8,
        Kind::NumberRows => 12,
        _ => 8,
    };
    let id = board.append(
        section,
        1,
        &Card {
            group,
            source: metrics[0].field.clone(),
            kind,
            span,
        },
    );
    let w = board.widget(id)?;
    w.title = title.into();
    w.series = metrics
        .iter()
        .map(|m| Line {
            slot: 1,
            group: group.into(),
            field: m.field.clone(),
            axis: None,
            unit: m.unit.clone(),
        })
        .collect();
    Some(id)
}

fn make_board(
    channels: &[Channel],
    observed: &[Card],
    unit: impl Fn(&str) -> Option<&'static str>,
    en: bool,
) -> Option<Board> {
    let mut board = Board::default();
    board.name = tr(en, "标准 BLE GATT", "Standard BLE GATT").into();
    board.slots.push(Slot {
        id: 1,
        protocol: "ble-gatt".into(),
        protocol_version: Some(1),
        label: "BLE GATT".into(),
        max_age_ms: None,
    });

    // Sort exact discovered pairs, put common measurements first, then
    // metadata. Keep one section per service; cards never join different pairs.
    let mut pairs = channels
        .iter()
        .filter_map(|ch| {
            let info = ble_gatt::characteristic_info(ch.path.service, ch.path.characteristic)?;
            Some((info, ch.notify))
        })
        .collect::<Vec<_>>();
    pairs.sort_by_key(|(i, _)| {
        let rank = match i.service {
            0x180d => 0,
            0x1822 => 1,
            0x180f => 2,
            0x1810 => 3,
            0x1809 => 4,
            0x181a => 5,
            0x180a => 99,
            _ => 6,
        };
        (rank, i.service, i.characteristic)
    });
    pairs.dedup_by_key(|(i, _)| (i.service, i.characteristic));
    let mut current_service = None;
    let mut section = 0;
    // First add main readouts for every detected characteristic before trends.
    let mut trend_candidates = Vec::new();
    for (info, notify) in pairs {
        let group = Group::Gatt {
            service: info.service,
            characteristic: info.characteristic,
        };
        let prefix = format!("gatt.{:04x}.{:04x}.", info.service, info.characteristic);
        let mut metrics = initial(info.service, info.characteristic)
            .iter()
            .map(|(key, u, text)| {
                let key = format!("{prefix}{key}");
                Metric {
                    field: if *text {
                        Source::Text(key)
                    } else {
                        Source::Signal(key)
                    },
                    unit: (*u).into(),
                }
            })
            .collect::<Vec<_>>();
        for card in observed.iter().filter(|c| c.group == group) {
            let key = match &card.source {
                Source::Signal(k) | Source::Text(k)
                    if k.starts_with(&prefix) && !k.ends_with(".decode_error") =>
                {
                    k
                }
                _ => continue,
            };
            if metrics.iter().any(|m| m.field == card.source) {
                continue;
            }
            metrics.push(Metric {
                field: card.source.clone(),
                unit: unit(key).unwrap_or("").into(),
            });
        }
        // Stable priority by measurement/unit then flags; bound very wide RR
        // lists. Every remaining catalog field stays selectable in the editor.
        metrics.sort_by_key(|m| {
            (
                gauge(m.name()).is_none(),
                m.unit.is_empty(),
                m.text(),
                m.name().to_owned(),
            )
        });
        metrics.truncate(MAX_METRICS_PER_PAIR);
        if metrics.is_empty() {
            continue;
        }
        let full_title = fields::gatt_group_label(info.service, info.characteristic, en);
        let label = full_title.split(" (").next().unwrap_or(&full_title);
        let (service_title, characteristic) = label.split_once(" · ").unwrap_or((label, label));
        if current_service != Some(info.service) {
            current_service = Some(info.service);
            section += 1;
            if section == 1 {
                board.sections[0].title = service_title.into();
            } else {
                board.sections.push(super::super::model::Section {
                    id: section,
                    title: service_title.into(),
                    collapsed: false,
                    filter: None,
                    rule: None,
                });
            }
        }
        let mut number = Vec::new();
        let mut text = Vec::new();
        let mut history = Vec::new();
        for m in metrics {
            if !m.text() && !m.unit.is_empty() && notify {
                history.push(m.clone());
            }
            if !m.text()
                && let Some((min, max, visual)) = gauge(m.name())
            {
                if let Some(id) = add_widget(
                    &mut board,
                    section,
                    group,
                    Kind::FixedGauge,
                    std::slice::from_ref(&m),
                    &field_title(m.name(), en),
                ) {
                    let w = board.widget(id).unwrap();
                    let g = w.fixed_gauge.as_mut().unwrap();
                    g.min = min.into();
                    g.max = max.into();
                    g.visual = Some(visual);
                }
            } else if m.text() {
                text.push(m);
            } else {
                number.push(m);
            }
        }
        for chunk in number.chunks(4) {
            let kind = if chunk.len() == 1 {
                Kind::Latest
            } else {
                Kind::NumberRows
            };
            let title = if chunk.len() == 1 {
                field_title(chunk[0].name(), en)
            } else {
                characteristic.to_owned()
            };
            if let Some(id) = add_widget(&mut board, section, group, kind, chunk, &title) {
                if kind == Kind::NumberRows {
                    let w = board.widget(id).unwrap();
                    w.number_labels = chunk.iter().map(|m| field_title(m.name(), en)).collect();
                    w.number_labels_explicit = true;
                }
            }
        }
        for m in text {
            add_widget(
                &mut board,
                section,
                group,
                Kind::Latest,
                std::slice::from_ref(&m),
                &field_title(m.name(), en),
            );
        }
        if !history.is_empty() {
            trend_candidates.push((section, group, characteristic.to_owned(), history));
        }
    }
    for (section, group, label, history) in trend_candidates {
        for chunk in history.chunks(4) {
            let title = format!("{label} · {}", tr(en, "趋势", "Trend"));
            add_widget(&mut board, section, group, Kind::Trend, chunk, &title);
        }
    }
    if board.widgets.is_empty() {
        return None;
    }
    board.compact_layout();
    board.valid().then_some(board)
}

impl Workspace {
    pub(in super::super) fn open_gatt_template(
        &mut self,
        service: &AppService,
        binding: StreamBinding,
        session: SessionKey,
        en: bool,
    ) -> bool {
        if self.busy
            || self.recording.is_some()
            || binding.protocol.id != "ble-gatt"
            || service.standard_gatt_binding(session.session_id) != Some(binding)
        {
            return false;
        }
        let Some(target) = Target::read(service, binding).filter(|t| t.session == session) else {
            return false;
        };
        let Some(feed) = Feed::attach(service, binding) else {
            return false;
        };
        let catalog = fields::collect_choices(&feed, true);
        let channels = service.standard_gatt_channels(session);
        let Some(board) = make_board(
            &channels,
            &catalog,
            |key| service.protocol_field_unit(binding, key),
            en,
        ) else {
            self.error = Some(super::super::Problem::Unavailable);
            return false;
        };
        // The selection itself is explicit user authorization to bind the
        // existing monitor; no scan, connection, GATT read or write is issued.
        if Target::read(service, binding).as_ref() != Some(&target) || !self.open(board) {
            return false;
        }
        self.editing = true;
        self.attach(service, target, Some(1));
        if !self
            .hub
            .slots
            .get(&1)
            .is_some_and(|live| !live.invalid && live.target.session == session)
        {
            self.error = Some(super::super::Problem::Unavailable);
            return false;
        }
        self.editing = false;
        self.left = false;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::dashboard::storage;
    fn channel(service: u16, characteristic: u16, notify: bool) -> Channel {
        Channel {
            path: janus_services::ble::Path {
                service: ble_gatt::uuid16(service),
                characteristic: ble_gatt::uuid16(characteristic),
            },
            notify,
            write: false,
            write_without_response: false,
        }
    }
    fn observed(s: u16, c: u16, field: &str, text: bool) -> Card {
        let key = format!("gatt.{s:04x}.{c:04x}.{field}");
        Card {
            group: Group::Gatt {
                service: s,
                characteristic: c,
            },
            source: if text {
                Source::Text(key)
            } else {
                Source::Signal(key)
            },
            kind: Kind::Latest,
            span: 8,
        }
    }
    #[test]
    fn gatt_template_selected_pairs_and_observed_unit_variants_only() {
        let channels = [
            channel(0x180d, 0x2a37, true),
            channel(0x180f, 0x2a19, false),
            channel(0x1810, 0x2a35, true),
        ];
        let records = [
            observed(0x180d, 0x2a37, "rr_interval_ms[0]", false),
            observed(0x1810, 0x2a35, "systolic_kpa", false),
            observed(0x180a, 0x2a29, "manufacturer_name", true),
            observed(0x180d, 0x2a37, "decode_error", true),
        ];
        let b = make_board(
            &channels,
            &records,
            |k| {
                if k.ends_with("rr_interval_ms[0]") {
                    Some("ms")
                } else if k.ends_with("systolic_kpa") {
                    Some("kPa")
                } else {
                    None
                }
            },
            false,
        )
        .unwrap();
        assert!(b.valid());
        assert_eq!(b.slots.len(), 1);
        assert_eq!(b.sections.len(), 3);
        assert!(
            b.widgets.iter().any(|w| w.kind == Kind::FixedGauge
                && w.series[0].field.label().ends_with("heart_rate_bpm"))
        );
        assert!(
            b.widgets
                .iter()
                .any(|w| w.kind == Kind::Trend && w.series.iter().any(|l| l.unit == "ms"))
        );
        assert!(
            b.widgets
                .iter()
                .flat_map(|w| &w.series)
                .any(|l| l.unit == "kPa")
        );
        assert!(!b.widgets.iter().flat_map(|w| &w.series).any(|l| {
            l.field.label().contains("manufacturer")
                || l.field.label().contains("decode_error")
                || l.field.label().contains("mmhg")
        }));
        assert!(!b.widgets.iter().any(|w| w.kind == Kind::Trend
            && w.series[0].field.label().ends_with("battery_level_percent")));
        assert_eq!(storage::decode(&storage::encode(&b).unwrap()).unwrap(), b);
    }
    #[test]
    fn gatt_template_battery_only_and_all_pairs_are_bounded() {
        let b = make_board(&[channel(0x180f, 0x2a19, false)], &[], |_| None, true).unwrap();
        assert_eq!(b.widgets.len(), 1);
        assert_eq!(b.sections.len(), 1);
        assert!(make_board(&[], &[], |_| None, true).is_none());
        let all = ble_gatt::CHARACTERISTICS
            .iter()
            .map(|i| channel(i.service, i.characteristic, true))
            .collect::<Vec<_>>();
        let b = make_board(&all, &[], |_| None, true).unwrap();
        assert!(b.valid());
        assert!(b.widgets.len() <= 64);
    }
    // Explicit opt-in, exact address and name, no other BLE connection.
    // This is a physical test of the production service, monitor and board entry.
    #[test]
    #[ignore = "requires expressly selected physical BLE test firmware"]
    fn gatt_template_native_fixture() {
        use janus_services::ble::{self, BleBackend, BleMonitorConfig, NativeBle, Path};
        use std::{
            thread,
            time::{Duration, Instant},
        };
        let name = std::env::var("JANUS_BLE_FIXTURE_NAME").expect("explicit fixture name");
        let address = std::env::var("JANUS_BLE_FIXTURE_ADDRESS").expect("explicit fixture address");
        let output = std::path::PathBuf::from(
            std::env::var("JANUS_BLE_FIXTURE_OUTPUT").expect("explicit evidence directory"),
        );
        let normalize = |s: &str| {
            s.chars()
                .filter(|c| c.is_ascii_hexdigit())
                .map(|c| c.to_ascii_lowercase())
                .collect::<String>()
        };
        let expected = normalize(&address);
        assert_eq!(expected.len(), 12);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (backend, target) = rt.block_on(async {
            let backend = NativeBle::new().await.unwrap();
            let (_keep, stop) = tokio::sync::oneshot::channel();
            let mut found = Vec::new();
            ble::scan(&backend, Duration::from_secs(8), stop, |ad| {
                if ad.name.as_deref() == Some(name.as_str())
                    && normalize(&backend.address(&ad.id)) == expected
                    && !found.contains(&ad.id)
                {
                    found.push(ad.id);
                }
            })
            .await
            .unwrap();
            assert_eq!(
                found.len(),
                1,
                "exact authorized fixture was not uniquely discovered"
            );
            (backend, found.pop().unwrap())
        });
        let path = |s, c| Path {
            service: ble_gatt::uuid16(s),
            characteristic: ble_gatt::uuid16(c),
        };
        let hr = path(0x180d, 0x2a37);
        let bas = path(0x180f, 0x2a19);
        let temp = path(0x181a, 0x2a6e);
        let humidity = path(0x181a, 0x2a6f);
        let model = path(0x180a, 0x2a24);
        let ready_channels = rt
            .block_on(ble::discover_monitor(&backend, &target))
            .unwrap();
        assert!(ready_channels.iter().any(|c| c.path == hr && c.notify));
        assert!(
            ready_channels
                .iter()
                .any(|c| c.path == bas && c.read && c.notify)
        );
        assert!(
            ready_channels
                .iter()
                .any(|c| c.path == temp && c.read && c.notify)
        );
        assert!(
            ready_channels
                .iter()
                .any(|c| c.path == humidity && c.read && c.notify)
        );
        assert!(ready_channels.iter().any(|c| c.path == model && c.read));
        let mut app = AppService::new();
        let ready = app
            .begin_ble_monitor(
                backend,
                BleMonitorConfig {
                    id: target,
                    notify: vec![hr, bas, temp, humidity],
                    read: vec![bas, temp, humidity, model],
                },
            )
            .unwrap()
            .recv_timeout(Duration::from_secs(20))
            .unwrap()
            .unwrap();
        let id = app.attach_ble(ready).unwrap();
        let session = app.session_key(id).unwrap();
        let binding = app.stream_binding(id).unwrap();
        std::fs::create_dir_all(&output).unwrap();
        app.start_simple_protocol_csv(binding, &output, "Janus-BLE-Fixture")
            .unwrap();
        for p in [bas, temp, humidity, model] {
            app.read_ble_monitor(session, p).unwrap();
        }
        let until = Instant::now() + Duration::from_secs(8);
        while Instant::now() < until {
            app.pump();
            thread::sleep(Duration::from_millis(10));
        }
        let snap = app.protocol_snapshot(binding, 0).unwrap();
        assert_eq!(snap.errors, 0, "fixture decode errors");
        let mut w = Workspace::default();
        assert!(w.open_gatt_template(&app, binding, session, false));
        assert!(w.doc.valid());
        assert_eq!(w.doc.sections.len(), 4);
        assert!(
            w.hub
                .slots
                .get(&1)
                .is_some_and(|s| !s.invalid && s.target.session == session)
        );
        let keys = w
            .doc
            .widgets
            .iter()
            .flat_map(|w| &w.series)
            .map(|l| l.field.label())
            .collect::<Vec<_>>();
        for field in [
            "heart_rate_bpm",
            "rr_interval_ms[0]",
            "battery_level_percent",
            "temperature_c",
            "humidity_percent",
            "model_number",
        ] {
            assert!(keys.iter().any(|k| k.ends_with(field)), "missing {field}");
        }
        let distinct = |key: &str| {
            let values = snap
                .records
                .iter()
                .flat_map(|r| &r.fields)
                .filter(|(k, _)| k.ends_with(key))
                .map(|(_, v)| v.to_bits())
                .collect::<std::collections::BTreeSet<_>>();
            values.len()
        };
        for key in [
            "heart_rate_bpm",
            "rr_interval_ms[0]",
            "battery_level_percent",
            "temperature_c",
            "humidity_percent",
        ] {
            assert!(distinct(key) >= 2, "field did not change: {key}");
        }
        assert_eq!(app.live_session(session).unwrap().tx_bytes, 0);
        app.stop_protocol_csv(binding).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            app.pump();
            if app.protocol_csv_status(binding).unwrap().finished {
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        let status = app.protocol_csv_status(binding).unwrap();
        assert!(status.error.is_none() && status.files.len() == 1);
        let csv = std::fs::read_to_string(&status.files[0]).unwrap();
        for field in [
            "heart_rate_bpm",
            "rr_interval_ms[0]",
            "battery_level_percent",
            "temperature_c",
            "humidity_percent",
            "model_number",
        ] {
            assert!(csv.contains(field));
        }
        std::fs::write(
            output.join("dashboard.json"),
            storage::encode(&w.doc).unwrap(),
        )
        .unwrap();
        println!(
            "physical BLE fixture: {} records, {} widgets, {} sections, {} CSV lines, TX=0",
            snap.records.len(),
            w.doc.widgets.len(),
            w.doc.sections.len(),
            csv.lines().count()
        );
        app.disconnect(id).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.session_key(id).is_some() && Instant::now() < deadline {
            app.pump();
            thread::sleep(Duration::from_millis(20));
        }
    }
    // Exercise the ordinary GUI opening path with no explicit RX/TX routes.
    // Only an exact, user-designated physical fixture can be connected.
    #[test]
    #[ignore = "requires expressly selected physical BLE test firmware"]
    fn gatt_template_native_auto_acquisition_fixture() {
        use janus_services::{
            AppEvent, EventFilter,
            acquisition::{Action, Definition, Scheduler, Source, State},
            scan_ble,
        };
        use std::{
            thread,
            time::{Duration, Instant},
        };
        let name = std::env::var("JANUS_BLE_FIXTURE_NAME").expect("explicit fixture name");
        let address = std::env::var("JANUS_BLE_FIXTURE_ADDRESS").expect("explicit fixture address");
        let output = std::path::PathBuf::from(
            std::env::var("JANUS_BLE_FIXTURE_OUTPUT").expect("explicit evidence directory"),
        );
        let normalize = |value: &str| {
            value
                .chars()
                .filter(|c| c.is_ascii_hexdigit())
                .map(|c| c.to_ascii_lowercase())
                .collect::<String>()
        };
        let expected = normalize(&address);
        assert_eq!(expected.len(), 12);
        let devices = scan_ble(Duration::from_secs(8))
            .unwrap()
            .recv_timeout(Duration::from_secs(15))
            .unwrap()
            .unwrap();
        let mut exact = devices
            .into_iter()
            .filter(|device| {
                device.name.as_deref() == Some(name.as_str())
                    && device
                        .mac
                        .as_deref()
                        .is_some_and(|m| normalize(m) == expected)
            })
            .collect::<Vec<_>>();
        assert_eq!(exact.len(), 1, "authorized fixture was not unique");
        let (ready, rx, tx, _) = exact
            .pop()
            .unwrap()
            .open_with_characteristics("", "")
            .unwrap();
        assert_eq!(
            (rx, tx),
            (0, 0),
            "read-only fixture unexpectedly acquired a raw pair"
        );
        let mut app = AppService::new();
        let id = app.attach_ble(ready).unwrap();
        let session = app.session_key(id).unwrap();
        let binding = app.standard_gatt_binding(id).unwrap();
        assert!(app.is_ble_monitor(session));
        let events = app.subscribe(EventFilter::all());
        let model = "gatt.180a.2a24.model_number";
        let model_count = |app: &AppService| {
            app.protocol_snapshot(binding, 0)
                .unwrap()
                .records
                .iter()
                .filter(|row| row.text.iter().any(|(field, _)| field == model))
                .count()
        };
        let until = Instant::now() + Duration::from_secs(8);
        while model_count(&app) == 0 || app.protocol_summary(binding).unwrap().records < 8 {
            assert!(
                Instant::now() < until,
                "initial GATT reads/notifications missing"
            );
            app.pump();
            thread::sleep(Duration::from_millis(10));
        }
        let initial = model_count(&app);
        assert_eq!(
            initial, 1,
            "read-only model should be read exactly once at initial connection"
        );
        std::fs::create_dir_all(&output).unwrap();
        app.start_simple_protocol_csv(binding, &output, &name)
            .unwrap();
        let mut scheduler = Scheduler::default();
        let definition = Definition {
            id: 1,
            slot: 1,
            interval_ms: 300,
            action: Action::BleRead {
                service: format!("{:032x}", ble_gatt::uuid16(0x180a)),
                characteristic: format!("{:032x}", ble_gatt::uuid16(0x2a24)),
            },
        };
        assert!(scheduler.start(definition, Source { session, binding }, Instant::now()));
        let until = Instant::now() + Duration::from_secs(12);
        while model_count(&app) < initial + 4 {
            assert!(
                Instant::now() < until,
                "periodic GATT read did not complete"
            );
            app.pump();
            for event in events.try_iter() {
                if let AppEvent::Transport {
                    session: key,
                    event,
                    ..
                } = event
                {
                    scheduler.observe(key, &event, Instant::now());
                }
            }
            scheduler.tick(&mut app, Instant::now(), |_, _| true);
            assert_ne!(scheduler.state(1), Some(State::Failed));
            thread::sleep(Duration::from_millis(10));
        }
        scheduler.stop(1);
        let until = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < until {
            app.pump();
            for event in events.try_iter() {
                if let AppEvent::Transport {
                    session: key,
                    event,
                    ..
                } = event
                {
                    scheduler.observe(key, &event, Instant::now());
                }
            }
            scheduler.tick(&mut app, Instant::now(), |_, _| true);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(scheduler.state(1), Some(State::Stopped));
        let final_count = model_count(&app);
        assert!(
            (initial + 4..=initial + 5).contains(&final_count),
            "unexpected duplicate/late read"
        );
        assert_eq!(app.live_session(session).unwrap().tx_bytes, 0);
        assert_eq!(app.protocol_snapshot(binding, 0).unwrap().errors, 0);
        let mut w = Workspace::default();
        assert!(w.open_gatt_template(&app, binding, session, false));
        assert!(w.doc.valid());
        std::fs::write(
            output.join("dashboard.json"),
            storage::encode(&w.doc).unwrap(),
        )
        .unwrap();
        app.stop_protocol_csv(binding).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.protocol_csv_status(binding).unwrap().finished {
            assert!(Instant::now() < deadline);
            app.pump();
            thread::sleep(Duration::from_millis(10));
        }
        let status = app.protocol_csv_status(binding).unwrap();
        assert!(status.error.is_none());
        #[cfg(windows)]
        assert!(
            status.files[0]
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains(&format!("MAC-{}", expected.to_ascii_uppercase())),
            "recording name must contain the exact selected fixture MAC"
        );
        let csv = std::fs::read_to_string(&status.files[0]).unwrap();
        assert!(csv.contains(model));
        println!(
            "NATIVE_AUTO_GATT initial={initial} final={final_count} records={} widgets={} csv_lines={} tx=0",
            app.protocol_summary(binding).unwrap().records,
            w.doc.widgets.len(),
            csv.lines().count()
        );
        app.disconnect(id).unwrap();
    }
}
