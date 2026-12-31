//! Built-in, offline board templates. A template creates a fresh unbound slot;
//! it never starts a sampler or derives a measurement from missing fields.
use super::{
    fields::{Card, Kind, Source},
    invalid_rules::RuleSet,
    layout::Rect,
    model::{Board, Line, Orientation3Mode, Slot},
    orientation_model::Model,
    widgets::{GaugeStyle, GaugeVisual},
};
use janus_services::dashboard::Group;
mod gatt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HealthPreset {
    Gh3036,
    Gh3220,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Template {
    BuiltIn(HealthPreset),
    Saved(uuid::Uuid),
    GattLive(janus_services::StreamBinding, janus_services::SessionKey),
}

#[derive(Clone, Copy)]
enum Function {
    Hr,
    Spo2,
    Hrv,
    Wear,
}
const CHANNELS: [Function; 4] = [Function::Hr, Function::Spo2, Function::Hrv, Function::Wear];
fn tr(en: bool, zh: &'static str, english: &'static str) -> &'static str {
    if en { english } else { zh }
}

impl HealthPreset {
    pub(super) const ALL: [Self; 2] = [Self::Gh3036, Self::Gh3220];
    fn protocol(self) -> &'static str {
        match self {
            Self::Gh3036 => "gh-rpc",
            Self::Gh3220 => "gh-uprotocol",
        }
    }
    fn chip(self) -> &'static str {
        match self {
            Self::Gh3036 => "GH3036",
            Self::Gh3220 => "GH3220",
        }
    }
    pub(super) fn label(self, en: bool) -> String {
        format!(
            "{} {}",
            self.chip(),
            tr(en, "健康数据模板", "Health dashboard")
        )
    }
    // Protocol-local report group IDs, not function mask bit positions.
    // GH3036 source: ComBridge gh3036Store.ts::addFramesData and Janus
    // gh_rpc::Sample::fields. GH3220 source: gh3220::function_name/field_label
    // and ComBridge gh3220.metrics.ts. Use the documented green SADT report
    // because its wear-state algorithm slots have confirmed meaning.
    fn function_id(self, f: Function) -> u8 {
        match (self, f) {
            (_, Function::Hr) => 1,
            (Self::Gh3036, Function::Spo2) => 2,
            (Self::Gh3036, Function::Hrv) => 3,
            (Self::Gh3036, Function::Wear) => 0,
            (Self::Gh3220, Function::Spo2) => 6,
            (Self::Gh3220, Function::Hrv) => 2,
            (Self::Gh3220, Function::Wear) => 9,
        }
    }
    fn group(self, f: Function) -> Group {
        let id = self.function_id(f);
        match self {
            Self::Gh3036 => Group::Rpc(Some(id)),
            Self::Gh3220 => Group::Gh {
                function: id,
                revision: 0,
            },
        }
    }
    fn algo(self, f: Function, i: usize) -> Source {
        match self {
            Self::Gh3036 => Source::Algo(i),
            Self::Gh3220 => Source::Signal(format!("f{}.algo[{i}]", self.function_id(f))),
        }
    }
    fn acc(self, f: Function, i: usize) -> Source {
        match self {
            Self::Gh3036 => Source::Signal(format!("acc[{i}]")),
            Self::Gh3220 => Source::Signal(format!(
                "f{}.gs[{}]",
                self.function_id(f),
                ["x", "y", "z"][i]
            )),
        }
    }
    fn raw(self, f: Function, i: usize) -> Source {
        match self {
            Self::Gh3036 => Source::Signal(format!("rawdata[{i}]")),
            Self::Gh3220 => Source::Signal(format!("f{}.raw[{i}]", self.function_id(f))),
        }
    }
    fn title(self, f: Function, en: bool) -> &'static str {
        match f {
            Function::Hr => tr(en, "心率", "Heart rate"),
            Function::Spo2 => tr(en, "血氧", "SpO₂"),
            Function::Hrv => "HRV",
            Function::Wear if self == Self::Gh3220 => {
                tr(en, "佩戴状态（绿光SADT）", "Wear (SADT-G)")
            }
            Function::Wear => tr(en, "佩戴状态（ADT）", "Wear (ADT)"),
        }
    }
    pub(super) fn board(self, en: bool) -> Board {
        let mut board = Board::default();
        board.name = self.label(en);
        board.slots.push(Slot {
            id: 1,
            protocol: self.protocol().into(),
            protocol_version: Some(1),
            label: self.chip().into(),
            max_age_ms: None,
        });
        // Independent editable visual ranges and colors are presentation
        // settings, not diagnostic rules. Heart rate uses a warm ring; the
        // oxygen percentage uses the requested zoomed 60–100 segmented arc.
        let hr = Function::Hr;
        let id = place(
            &mut board,
            self.group(hr),
            Kind::FixedGauge,
            &[(self.algo(hr, 0), "bpm")],
            self.title(hr, en),
            0,
            0,
            6,
            7,
        );
        let w = board.widget(id).unwrap();
        let gauge = w.fixed_gauge.as_mut().unwrap();
        gauge.min = "40".into();
        gauge.max = "240".into();
        gauge.visual = Some(GaugeVisual {
            style: GaugeStyle::Ring,
            accent: Some(0xD95B69),
            ..Default::default()
        });
        w.invalid.card = zero_rule();
        let spo2 = Function::Spo2;
        let id = place(
            &mut board,
            self.group(spo2),
            Kind::FixedGauge,
            &[(self.algo(spo2, 0), "%")],
            self.title(spo2, en),
            6,
            0,
            6,
            7,
        );
        let w = board.widget(id).unwrap();
        let gauge = w.fixed_gauge.as_mut().unwrap();
        gauge.min = "60".into();
        gauge.visual = Some(GaugeVisual {
            style: GaugeStyle::SegmentedArc,
            zones: "70,80,90,95".into(),
            zone_colors: "#C94856,#E16B50,#EA9140,#D8AE36,#35A879".into(),
            ..Default::default()
        });
        w.invalid.card = zero_rule();
        let r = place(
            &mut board,
            self.group(Function::Spo2),
            Kind::Latest,
            &[(self.algo(Function::Spo2, 1), "")],
            "R",
            12,
            0,
            3,
            7,
        );
        board.widget(r).unwrap().invalid.card = zero_rule();
        let hrv = Function::Hrv;
        let lines = (0..4)
            .map(|i| (self.algo(hrv, i), "ms"))
            .collect::<Vec<_>>();
        let id = place(
            &mut board,
            self.group(hrv),
            Kind::NumberRows,
            &lines,
            self.title(hrv, en),
            15,
            0,
            6,
            7,
        );
        let w = board.widget(id).unwrap();
        w.number_labels = (0..4).map(|i| format!("RRI{i}")).collect();
        w.number_labels_explicit = true;
        w.invalid.rows = vec![zero_rule(); 4];
        // ADT/SADT zero is legitimate, not a missing reading.
        let wear = Function::Wear;
        place(
            &mut board,
            self.group(wear),
            Kind::Latest,
            &[(self.algo(wear, 0), "")],
            self.title(wear, en),
            21,
            0,
            3,
            7,
        );
        for (col, f) in CHANNELS.into_iter().enumerate() {
            let axes = (0..3)
                .map(|i| (self.acc(f, i), "512LSB/G"))
                .collect::<Vec<_>>();
            let title = format!(
                "{} · {}",
                self.title(f, en),
                tr(en, "重力姿态", "Gravity pose")
            );
            let id = place(
                &mut board,
                self.group(f),
                Kind::Orientation3,
                &axes,
                &title,
                col as u32 * 6,
                7,
                6,
                9,
            );
            let w = board.widget(id).unwrap();
            w.orientation3_mode = Some(Orientation3Mode::Acceleration);
            w.orientation_model = Model::Watch;
        }
        for (col, f) in CHANNELS.into_iter().enumerate() {
            let lines = (0..4).map(|i| (self.raw(f, i), "")).collect::<Vec<_>>();
            let title = format!(
                "{} · {}",
                self.title(f, en),
                tr(en, "原始波形", "Raw waveform")
            );
            place(
                &mut board,
                self.group(f),
                Kind::Trend,
                &lines,
                &title,
                0,
                16 + col as u32 * 9,
                24,
                9,
            );
        }
        board
    }
}

fn zero_rule() -> RuleSet {
    RuleSet {
        enabled: true,
        expression: "0".into(),
    }
}

fn place(
    board: &mut Board,
    group: Group,
    kind: Kind,
    lines: &[(Source, &str)],
    title: &str,
    x: u32,
    y: u32,
    width: u32,
    h: u32,
) -> u32 {
    let id = board.append(
        1,
        1,
        &Card {
            group,
            source: lines[0].0.clone(),
            kind,
            span: width as usize,
        },
    );
    let w = board.widget(id).unwrap();
    w.series = lines
        .iter()
        .map(|(field, unit)| Line {
            slot: 1,
            group: group.into(),
            field: field.clone(),
            axis: None,
            unit: unit.to_string(),
        })
        .collect();
    w.title = title.into();
    w.rect = Rect { x, y, w: width, h };
    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::dashboard::{model::Channel, storage};
    use janus_services::dashboard::Value;
    #[test]
    fn health_presets_are_independent_valid_unbound_saved_layouts() {
        for (preset, ids, proto) in [
            (HealthPreset::Gh3036, [1, 2, 3, 0], "gh-rpc"),
            (HealthPreset::Gh3220, [1, 6, 2, 9], "gh-uprotocol"),
        ] {
            let b = preset.board(false);
            assert_ne!(b.board_id, preset.board(false).board_id);
            assert_eq!(b.slots.len(), 1);
            assert_eq!(b.slots[0].protocol, proto);
            assert_eq!(b.widgets.len(), 13);
            assert!(b.valid());
            let encoded = storage::encode(&b).unwrap();
            let saved: Board = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(b, saved);
            let at = |x, y| {
                b.widgets
                    .iter()
                    .find(|w| w.rect.x == x && w.rect.y == y)
                    .unwrap()
            };
            let row = [
                (0, 6, 0, 0),
                (6, 6, 1, 0),
                (12, 3, 1, 1),
                (15, 6, 2, 0),
                (21, 3, 3, 0),
            ];
            for ((x, width, col, offset), count) in row.into_iter().zip([1, 1, 1, 4, 1]) {
                let w = at(x, 0);
                assert_eq!((w.rect.w, w.rect.h), (width, 7));
                assert_eq!(w.series.len(), count);
                let f = CHANNELS[col];
                for (i, line) in w.series.iter().enumerate() {
                    assert_eq!(line.slot, 1);
                    assert_eq!(line.group, Channel::from(preset.group(f)));
                    assert_eq!(line.field, preset.algo(f, i + offset));
                }
                if col == 3 {
                    assert!(w.invalid.is_empty());
                } else {
                    let filters = if count == 1 {
                        vec![&w.invalid.card]
                    } else {
                        w.invalid.rows.iter().collect()
                    };
                    assert_eq!(filters.len(), count);
                    for filter in filters {
                        let rule = filter.compile().unwrap();
                        assert!(rule.matches(Value::Number(0.)));
                        assert!(rule.matches(Value::Signed(0)));
                        assert!(!rule.matches(Value::Number(1.)));
                    }
                }
            }
            let hr = at(0, 0);
            assert_eq!(hr.kind, Kind::FixedGauge);
            assert_eq!(hr.series[0].unit, "bpm");
            let gauge = hr.fixed_gauge.as_ref().unwrap();
            assert_eq!((gauge.min.as_str(), gauge.max.as_str()), ("40", "240"));
            assert!(gauge.warning_low.is_empty() && gauge.warning_high.is_empty());
            let visual = gauge.visual.as_ref().unwrap();
            assert_eq!(visual.style, GaugeStyle::Ring);
            assert_eq!(visual.accent, Some(0xD95B69));
            assert!(visual.target.is_empty());
            let spo2 = at(6, 0);
            assert_eq!(spo2.kind, Kind::FixedGauge);
            assert_eq!(spo2.series[0].unit, "%");
            let gauge = spo2.fixed_gauge.as_ref().unwrap();
            assert_eq!((gauge.min.as_str(), gauge.max.as_str()), ("60", "100"));
            assert!(gauge.warning_low.is_empty() && gauge.warning_high.is_empty());
            let visual = gauge.visual.as_ref().unwrap();
            assert_eq!(visual.style, GaugeStyle::SegmentedArc);
            assert_eq!(
                visual.bands().unwrap(),
                (
                    vec![70., 80., 90., 95.],
                    vec![
                        Some(0xC94856),
                        Some(0xE16B50),
                        Some(0xEA9140),
                        Some(0xD8AE36),
                        Some(0x35A879)
                    ]
                )
            );
            assert!(visual.target.is_empty());
            assert_eq!(at(12, 0).kind, Kind::Latest);
            assert_eq!(at(12, 0).series[0].unit, "");
            assert_eq!(at(15, 0).kind, Kind::NumberRows);
            assert!(at(15, 0).series.iter().all(|l| l.unit == "ms"));
            for col in 0..4 {
                let expected = match preset {
                    HealthPreset::Gh3036 => Channel::Rpc(Some(ids[col])),
                    HealthPreset::Gh3220 => Channel::Gh(ids[col]),
                };
                let pose = at(col as u32 * 6, 7);
                let raw = at(0, 16 + col as u32 * 9);
                assert_eq!((pose.rect.w, pose.rect.h), (6, 9));
                assert_eq!((raw.rect.w, raw.rect.h), (24, 9));
                for w in [pose, raw] {
                    assert!(w.series.iter().all(|l| l.slot == 1 && l.group == expected));
                    assert!(w.invalid.is_empty());
                }
                assert_eq!(pose.kind, Kind::Orientation3);
                assert_eq!(pose.orientation_model, Model::Watch);
                assert_eq!(pose.orientation3_mode, Some(Orientation3Mode::Acceleration));
                assert!(pose.series.iter().all(|l| l.unit == "512LSB/G"));
                assert_eq!(raw.kind, Kind::Trend);
                assert_eq!(raw.series.len(), 4);
                for i in 0..3 {
                    let key = if proto == "gh-rpc" {
                        format!("acc[{i}]")
                    } else {
                        format!("f{}.gs[{}]", ids[col], ["x", "y", "z"][i])
                    };
                    assert_eq!(pose.series[i].field, Source::Signal(key));
                }
                for i in 0..4 {
                    let key = if proto == "gh-rpc" {
                        format!("rawdata[{i}]")
                    } else {
                        format!("f{}.raw[{i}]", ids[col])
                    };
                    assert_eq!(raw.series[i].field, Source::Signal(key));
                }
            }
        }
    }
    // Independent wire fixture encoded by the external synthetic health TCP
    // simulator. Each protocol has three complete four-function batches:
    // cold zeros, valid measurements, then a partially invalid update.
    // These bytes exercise the production codec, not invented UI-only fields.
    const RPC_WIRE: &str = concat!(
        "aa111fda47055d1aaa0508bcda0e80ba10e48712aebc13060000800802005000020220aa1121da47055d1caa050880d117c0",
        "911984b91adccf1b06800400f6060400005000020425aa1123da47055d1eaa0508e69320d8b021aac422fcde230600ff03f6",
        "060800000000500002068baa1120da47055d1baa0508cca52882bb29b4df2a9c9c2c06ff0300f606020050000200cdaa1121",
        "da47055d1caa0508ece10e88bf10bc8812b2b8130600008008029001a00100040223aa1124da47055d1faa0508eed317ca8f",
        "198eb31a9ec81b06800400f60604c401f602a0010004046faa1126da47055d21aa0508c28f20c6a921a2bd22ecda230600ff",
        "03f60608c00ce80c0000a0010004063daa1121da47055d1caa0508909e289eb529d8dd2aa09f2c06ff0300f6060202a00100",
        "04001faa1120da47055d1baa050882e90eb6c310a08812d8b31306000080080200f001000602b8aa1123da47055d1eaa0508",
        "eed517e88c19d8ac1ae4c01b06800400f6060400f802f0010006049baa1126da47055d21aa0508c28a2098a221c6b622c0d7",
        "230600ff03f6060800900dca0c00f001000606f6aa1121da47055d1caa0508dc962886b029ecdc2a8ca32c06ff0300f60602",
        "02f0010006009b",
    );
    const UPROTO_WIRE: &str = concat!(
        "aa110b2501030000000f001d010000000002000001d69e00020e80000241f200026f17058000000000e3aa110b2a06030000",
        "000f0022010100000001bb0002f4400003246000034e42000373ee0a8000000000810000000039aa110b3402030000000f00",
        "2c010000ff0001bb000404f300042c2c00045115000477be14800000000081000000008200000000830000000016aa110b25",
        "09030000000f001d01ff00000001bb0005096600052ec1000557da0005870e05800000000067aa110b2501030000000f001d",
        "020000000002000001d87600020fc40002421e00026e1905804800000093aa110b2a06030000000f0022020100000001bb00",
        "02f4f7000323e500034cc70003720f0a806200000081bb00000081aa110b3402030000000f002c020000ff0001bb000403e1",
        "00042a6300044f51000476b6148020030000813403000082000000008300000000a7aa110b2509030000000f001d02ff0000",
        "0001bb0005078800052d4f0005576c000587d005800100000084aa110b2501030000000f001d030000000002000001da4100",
        "0210db0002421000026cec05800000000043aa110b2a06030000000f0022030100000001bb0002f5770003233400034b2c00",
        "0370320a800000000081bc0000002eaa110b3402030000000f002c030000ff0001bb000402a10004288c00044da3000475e0",
        "1480000000008148030000822503000083000000001caa110b2509030000000f001d03ff00000001bb000505ae00052c0300",
        "055736000588c60580010000007d",
    );

    #[test]
    fn health_presets_decode_real_wire_batches_and_hold_only_invalid_algorithm_fields() {
        use janus_services::{ProtocolConfig, ProtocolRecord, decode_hex, preview_protocol};
        fn value(row: &ProtocolRecord, source: &Source) -> Value<'static> {
            match source {
                Source::Algo(i) => Value::Signed(row.rpc.as_ref().unwrap().algo[*i]),
                Source::Signal(key) => {
                    Value::Number(row.fields.iter().find(|(k, _)| k == key).unwrap().1)
                }
                _ => panic!("unexpected field"),
            }
        }
        let numeric = |v| match v {
            Value::Signed(x) => x as f64,
            Value::Number(x) => x,
            _ => panic!("not numeric"),
        };
        let actual: [Vec<Vec<f64>>; 4] = [
            vec![vec![0.], vec![72.], vec![0.]],
            vec![vec![0., 0.], vec![98., 187.], vec![0., 188.]],
            vec![
                vec![0., 0., 0., 0.],
                vec![800., 820., 0., 0.],
                vec![0., 840., 805., 0.],
            ],
            vec![vec![0.], vec![1.], vec![1.]],
        ];
        let held: [Vec<Vec<Option<f64>>>; 4] = [
            vec![vec![None], vec![Some(72.)], vec![Some(72.)]],
            vec![
                vec![None, None],
                vec![Some(98.), Some(187.)],
                vec![Some(98.), Some(188.)],
            ],
            vec![
                vec![None, None, None, None],
                vec![Some(800.), Some(820.), None, None],
                vec![Some(800.), Some(840.), Some(805.), None],
            ],
            vec![vec![Some(0.)], vec![Some(1.)], vec![Some(1.)]],
        ];
        let accelerations = [
            [0., 0., 512.],
            [256., 0., 443.],
            [0., -256., 443.],
            [-256., 0., 443.],
        ];
        for (preset, hex) in [
            (HealthPreset::Gh3036, RPC_WIRE),
            (HealthPreset::Gh3220, UPROTO_WIRE),
        ] {
            let board = preset.board(true);
            let wire = decode_hex(hex).unwrap();
            let snapshot = preview_protocol(
                ProtocolConfig {
                    id: preset.protocol().into(),
                    version: 1,
                    line: None,
                },
                &wire,
            )
            .unwrap();
            assert_eq!(snapshot.errors, 0);
            assert_eq!(snapshot.records.len(), 12);
            for col in 0..4 {
                let group = Channel::from(preset.group(CHANNELS[col]));
                let algorithms = board
                    .widgets
                    .iter()
                    .filter(|w| w.rect.y == 0 && w.series[0].group == group)
                    .collect::<Vec<_>>();
                let rows = snapshot
                    .records
                    .iter()
                    .filter(|r| Channel::from(janus_services::dashboard::group(r)) == group)
                    .collect::<Vec<_>>();
                assert_eq!(rows.len(), 3);
                let mut last = vec![None; algorithms.iter().map(|w| w.series.len()).sum()];
                let pose = board
                    .widgets
                    .iter()
                    .find(|w| w.kind == Kind::Orientation3 && w.series[0].group == group)
                    .unwrap();
                let raw = board
                    .widgets
                    .iter()
                    .find(|w| w.kind == Kind::Trend && w.series[0].group == group)
                    .unwrap();
                for (phase, row) in rows.iter().enumerate() {
                    let mut offset = 0;
                    for widget in &algorithms {
                        for (i, line) in widget.series.iter().enumerate() {
                            let v = value(row, &line.field);
                            assert_eq!(numeric(v), actual[col][phase][offset]);
                            let filtered =
                                widget.invalid.card.compile().is_some_and(|r| r.matches(v))
                                    || widget
                                        .invalid
                                        .rows
                                        .get(i)
                                        .and_then(RuleSet::compile)
                                        .is_some_and(|r| r.matches(v));
                            if !filtered {
                                last[offset] = Some(numeric(v));
                            }
                            offset += 1;
                        }
                    }
                    assert_eq!(last, held[col][phase]);
                    for (i, line) in pose.series.iter().enumerate() {
                        assert_eq!(numeric(value(row, &line.field)), accelerations[col][i]);
                    }
                    for line in &raw.series {
                        assert!(numeric(value(row, &line.field)) > 0.);
                    }
                }
            }
        }
    }
}
