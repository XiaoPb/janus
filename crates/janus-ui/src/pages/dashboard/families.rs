//! Picker-only widget families. Stored V2 kinds remain the exact renderer
//! modes, so previously saved boards require no lossy schema rewrite.
use super::{Kind, Line, Widget};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Kind(Kind),
    SingleLamp,
    Numeric,
    OrientationEuler,
    OrientationAcceleration,
}
impl Mode {
    pub fn kind(self) -> Kind {
        match self {
            Self::Kind(kind) => kind,
            Self::SingleLamp => Kind::Bits,
            Self::Numeric => Kind::Latest,
            Self::OrientationEuler | Self::OrientationAcceleration => Kind::Orientation3,
        }
    }
    pub fn of(w: &Widget) -> Self {
        if matches!(w.kind, Kind::Latest | Kind::NumberRows) {
            Self::Numeric
        } else if w.kind == Kind::Bits && w.indicator.is_some() {
            Self::SingleLamp
        } else if w.kind == Kind::Orientation3 {
            if w.orientation3_mode.map_or_else(
                || {
                    w.series
                        .iter()
                        .any(|l| super::widgets::is_acceleration_unit(&l.unit))
                },
                |mode| mode == super::Orientation3Mode::Acceleration,
            ) {
                Self::OrientationAcceleration
            } else {
                Self::OrientationEuler
            }
        } else {
            Self::Kind(w.kind)
        }
    }
}

pub(super) fn family(kind: Kind) -> Kind {
    match kind {
        Kind::NumberRows | Kind::Sparkline => Kind::Latest,
        Kind::FixedGauge => Kind::Gauge,
        Kind::LedPanel => Kind::Bits,
        Kind::Waterfall => Kind::Spectrum,
        Kind::Motion6 => Kind::Orientation3,
        other => other,
    }
}

pub(super) fn numeric(kind: Kind) -> bool {
    family(kind) == Kind::Latest
}

pub(super) fn modes(group: Kind, series: &[Line]) -> Vec<Mode> {
    let candidates: &[Mode] = match group {
        Kind::Latest => &[Mode::Numeric, Mode::Kind(Kind::Sparkline)],
        Kind::Gauge => &[Mode::Kind(Kind::Gauge), Mode::Kind(Kind::FixedGauge)],
        Kind::Bits => &[
            Mode::Kind(Kind::Bits),
            Mode::SingleLamp,
            Mode::Kind(Kind::LedPanel),
        ],
        Kind::Spectrum => &[Mode::Kind(Kind::Spectrum), Mode::Kind(Kind::Waterfall)],
        Kind::Orientation3 => &[
            Mode::OrientationEuler,
            Mode::OrientationAcceleration,
            Mode::Kind(Kind::Motion6),
        ],
        _ => {
            return vec![Mode::Kind(group)]
                .into_iter()
                .filter(|m| {
                    Widget::supports_series(
                        if *m == Mode::Numeric && series.len() > 1 {
                            Kind::NumberRows
                        } else {
                            m.kind()
                        },
                        series,
                    )
                })
                .collect();
        }
    };
    candidates
        .iter()
        .copied()
        .filter(|m| {
            Widget::supports_series(
                if *m == Mode::Numeric && series.len() > 1 {
                    Kind::NumberRows
                } else {
                    m.kind()
                },
                series,
            )
        })
        .collect()
}

pub(super) fn options(series: &[Line]) -> Vec<Kind> {
    let Some(line) = series.first() else {
        return vec![];
    };
    let mut result = Vec::new();
    for kind in line.kinds() {
        let group = family(kind);
        if !result.contains(&group) && !modes(group, series).is_empty() {
            result.push(group);
        }
    }
    result
}

pub(super) fn append_kind(kind: Kind) -> Kind {
    match kind {
        Kind::Latest | Kind::Sparkline => Kind::NumberRows,
        Kind::Bits => Kind::LedPanel,
        other => other,
    }
}

// Inactive single-lamp state never writes into an existing panel entry.
fn remember_lamp(w: &mut Widget) {
    if let Some(lamp) = w.indicator {
        w.lamp_memory = Some(lamp);
    }
}

fn set_lamp(w: &mut Widget, enabled: bool) {
    if w.kind != Kind::Bits {
        return;
    }
    if enabled {
        if w.indicator.is_none() {
            w.indicator = Some(
                // V2 legacy boards stored inactive single-lamp settings in
                // the first panel entry; use it only as an initial default
                // when an independent selection has never been saved.
                w.lamp_memory
                    .or_else(|| {
                        w.led_panel
                            .as_ref()
                            .and_then(|s| s.entries.first())
                            .and_then(|e| {
                                e.bit.filter(|bit| *bit < 32).map(|bit| super::Indicator {
                                    bit,
                                    invert: e.invert,
                                })
                            })
                    })
                    .unwrap_or(super::Indicator {
                        bit: 0,
                        invert: false,
                    }),
            );
        }
    } else {
        remember_lamp(w);
        w.indicator = None;
    }
}

/// Retain relevant settings across modes in a family. Cross-family type
/// changes use the old reset behavior; unsupported modes never drop fields.
pub(super) fn set_mode(w: &mut Widget, mode: Mode) -> bool {
    let kind = if mode == Mode::Numeric && (w.series.len() > 1 || w.kind == Kind::NumberRows) {
        Kind::NumberRows
    } else {
        mode.kind()
    };
    if w.panel.is_some() || w.kind == Kind::Terminal || !Widget::supports_series(kind, &w.series) {
        return false;
    }
    if w.kind != kind {
        let old_family = family(w.kind);
        let new_family = family(kind);
        if old_family == new_family {
            if w.kind == Kind::Bits {
                remember_lamp(w);
            }
            let previous = w.clone();
            w.reset_kind(kind);
            match new_family {
                Kind::Latest => {
                    w.number_labels = previous.number_labels;
                    w.number_labels_explicit = previous.number_labels_explicit;
                    w.invalid.rows = previous.invalid.rows;
                }
                Kind::Gauge => {
                    if previous.fixed_gauge.is_some() {
                        w.fixed_gauge = previous.fixed_gauge;
                    }
                }
                Kind::Bits => {
                    w.lamp_memory = previous.lamp_memory;
                    let had_panel = previous.led_panel.is_some();
                    if had_panel {
                        w.led_panel = previous.led_panel;
                    }
                    if kind == Kind::LedPanel
                        && !had_panel
                        && let Some(lamp) = w.lamp_memory
                    {
                        let settings = w.led_panel.get_or_insert_with(Default::default);
                        // First promotion can carry the active/remembered
                        // single lamp, but never overwrite a panel's own
                        // existing bit, inversion, color or caption.
                        if settings.entries.is_empty() {
                            let mut entry = super::widgets::LedEntry::default();
                            entry.bit = Some(lamp.bit);
                            entry.invert = lamp.invert;
                            settings.entries.push(entry);
                        }
                    }
                }
                Kind::Spectrum => {
                    w.spectrum = previous.spectrum.or(w.spectrum.take());
                }
                Kind::Orientation3 => {
                    w.orientation3_mode = previous.orientation3_mode;
                    w.orientation_model = previous.orientation_model;
                    w.motion_rate_hz = previous.motion_rate_hz;
                }
                _ => {}
            }
        } else {
            w.reset_kind(kind);
        }
    }
    if kind == Kind::Bits {
        set_lamp(w, mode == Mode::SingleLamp);
    }
    // Selecting a mode never silently rewrites unit strings or converts raw
    // values. Explicit modes use the corresponding unit validation in render.
    match mode {
        Mode::OrientationEuler => w.orientation3_mode = Some(super::Orientation3Mode::Euler),
        Mode::OrientationAcceleration => {
            w.orientation3_mode = Some(super::Orientation3Mode::Acceleration)
        }
        _ => {}
    }
    true
}

// Keep field insertion transactional and preserve existing mode options. The
// normal numeric input can grow into rows without requiring a new component;
// a single status can grow into a panel. Never pair different sources.
pub(super) fn append(w: &mut Widget, line: Line) -> bool {
    if !w.accepts_line(&line) {
        return false;
    }
    let next = append_kind(w.kind);
    if next != w.kind && !set_mode(w, Mode::Kind(next)) {
        return false;
    }
    w.push_line(line);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::dashboard::{Board, Channel, RuleSet, Slot, fields};
    use janus_services::dashboard::Group;

    fn line(name: &str) -> Line {
        Line {
            slot: 1,
            group: Channel::Generic,
            field: fields::Source::Signal(name.into()),
            axis: None,
            unit: "mV".into(),
        }
    }

    fn card(kind: Kind) -> (Board, u32) {
        let mut b = Board::default();
        b.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "A".into(),
            max_age_ms: None,
        });
        let key = b.append(
            1,
            1,
            &fields::Card {
                group: Group::Generic,
                source: if kind == Kind::Bits {
                    fields::Source::Flag(0)
                } else {
                    line("CH1").field
                },
                kind,
                span: 12,
            },
        );
        (b, key)
    }

    #[test]
    fn twenty_three_renderers_map_to_seventeen_families() {
        let kinds = [
            Kind::Latest,
            Kind::Trend,
            Kind::Table,
            Kind::Bits,
            Kind::Stats,
            Kind::Gauge,
            Kind::Heatmap,
            Kind::Xy,
            Kind::Spectrum,
            Kind::NumberRows,
            Kind::Compass,
            Kind::Orientation3,
            Kind::Motion6,
            Kind::Bar,
            Kind::FixedGauge,
            Kind::LedPanel,
            Kind::Histogram,
            Kind::Waterfall,
            Kind::Radar,
            Kind::Sparkline,
            Kind::Terminal,
            Kind::GpsTrack,
            Kind::Trajectory3d,
        ];
        let mut groups = Vec::new();
        for k in kinds {
            let f = family(k);
            if !groups.contains(&f) {
                groups.push(f);
            }
            assert_eq!(family(f), f);
        }
        assert_eq!(groups.len(), 17);
        let offered = options(&[line("CH1")]);
        assert_eq!(offered.iter().filter(|k| **k == Kind::Latest).count(), 1);
        assert_eq!(offered.iter().filter(|k| **k == Kind::Gauge).count(), 1);
        assert_eq!(offered.iter().filter(|k| **k == Kind::Spectrum).count(), 1);
        for old in [
            Kind::NumberRows,
            Kind::Sparkline,
            Kind::FixedGauge,
            Kind::LedPanel,
            Kind::Waterfall,
        ] {
            assert!(!offered.contains(&old));
        }
    }

    #[test]
    fn numeric_mode_automatically_changes_row_count_and_keeps_optional_captions() {
        let (mut board, id) = card(Kind::Latest);
        let w = board.widget(id).unwrap();
        assert_eq!(Mode::of(w), Mode::Numeric);
        assert_eq!(
            modes(Kind::Latest, &w.series),
            [Mode::Numeric, Mode::Kind(Kind::Sparkline)]
        );
        w.set_number_label(0, "".into());
        w.series[0].unit.clear();
        assert!(append(w, line("CH2")));
        assert_eq!(Mode::of(w), Mode::Numeric);
        assert_eq!(modes(Kind::Latest, &w.series), [Mode::Numeric]);
        assert_eq!(w.number_label(0), "");
        assert_eq!(w.series[0].unit, "");
        w.set_number_label(1, "Second".into());
        w.remove_line(0);
        assert_eq!(Mode::of(w), Mode::Numeric);
        assert_eq!(w.number_label(0), "Second");
        assert_eq!(w.series[0].field.label(), "CH2");
        let restored: Board = serde_json::from_slice(&serde_json::to_vec(&board).unwrap()).unwrap();
        assert!(restored.valid());
        assert_eq!(restored, board);
    }

    #[test]
    fn numeric_append_promotion_and_old_layout_preserve_data() {
        let (mut b, id) = card(Kind::Latest);
        let w = b.widget(id).unwrap();
        w.title = "Value".into();
        w.invalid.card = RuleSet {
            enabled: true,
            expression: "0".into(),
        };
        assert!(append(w, line("CH2")));
        assert_eq!(w.kind, Kind::NumberRows);
        assert_eq!(w.title, "Value");
        assert_eq!(w.invalid.card.expression, "0");
        assert_eq!(w.series.len(), 2);
        assert!(!set_mode(w, Mode::Kind(Kind::Sparkline)));
        assert!(!append(
            w,
            Line {
                slot: 2,
                ..line("CH3")
            }
        ));
        w.remove_line(1);
        w.number_labels = vec!["reading".into()];
        w.invalid.rows = vec![RuleSet {
            enabled: true,
            expression: "-1".into(),
        }];
        let original = w.clone();
        assert!(set_mode(w, Mode::Kind(Kind::Sparkline)));
        assert_eq!(w.invalid.rows, original.invalid.rows);
        assert_eq!(w.number_labels, original.number_labels);
        assert!(b.valid());
        let mut read: Board = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!(read, b);
        let w = read.widget(id).unwrap();
        assert!(set_mode(w, Mode::Kind(Kind::NumberRows)));
        assert_eq!(*w, original);
    }

    #[test]
    fn gauge_spectrum_switches_keep_user_settings_and_serialization() {
        let (mut b, id) = card(Kind::FixedGauge);
        let w = b.widget(id).unwrap();
        w.fixed_gauge.as_mut().unwrap().max = "255".into();
        w.fixed_gauge.as_mut().unwrap().warning_high = "210".into();
        let saved = w.fixed_gauge.clone();
        assert!(set_mode(w, Mode::Kind(Kind::Gauge)));
        assert_eq!(w.fixed_gauge, saved);
        assert!(b.valid());
        let mut b: Board = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        let w = b.widget(id).unwrap();
        assert!(set_mode(w, Mode::Kind(Kind::FixedGauge)));
        assert_eq!(w.fixed_gauge, saved);
        assert!(set_mode(w, Mode::Kind(Kind::Spectrum)));
        assert!(w.fixed_gauge.is_none());
        let s = w.spectrum.as_mut().unwrap();
        s.rate_hz = "25".into();
        s.samples = 64;
        s.hann = false;
        s.density = true;
        let saved = w.spectrum.clone();
        assert!(set_mode(w, Mode::Kind(Kind::Waterfall)));
        assert_eq!(w.spectrum, saved);
        assert!(set_mode(w, Mode::Kind(Kind::Spectrum)));
        assert_eq!(w.spectrum, saved);
        assert!(b.valid());
    }

    #[test]
    fn new_orientation_cards_use_watch_without_changing_saved_model_choices() {
        use super::super::orientation_model::{self, Model};
        // The actual Board::append path is used for every new mode. The
        // explicit model survives round-tripping instead of being inferred.
        for mode in [
            Mode::OrientationEuler,
            Mode::OrientationAcceleration,
            Mode::Kind(Kind::Motion6),
        ] {
            let (mut b, id) = card(mode.kind());
            let w = b.widget(id).unwrap();
            assert_eq!(w.orientation_model, Model::Watch);
            assert!(set_mode(w, mode));
            assert_eq!(w.orientation_model, Model::Watch);
            let encoded = serde_json::to_string(&b).unwrap();
            assert!(encoded.contains("orientation_model"));
            let mut loaded: Board = serde_json::from_str(&encoded).unwrap();
            let w = loaded.widget(id).unwrap();
            assert_eq!(w.orientation_model, Model::Watch);
            // User selection of Cube remains deliberate: omitting the field
            // in the compatibility format must not silently switch it.
            w.orientation_model = Model::Cube;
            let encoded = serde_json::to_string(&loaded).unwrap();
            assert!(!encoded.contains("orientation_model"));
            let mut legacy: Board = serde_json::from_str(&encoded).unwrap();
            let w = legacy.widget(id).unwrap();
            assert_eq!(w.orientation_model, Model::Cube);
            assert!(set_mode(w, Mode::OrientationEuler));
            assert_eq!(w.orientation_model, Model::Cube);
            assert!(set_mode(w, Mode::Kind(Kind::Motion6)));
            assert_eq!(w.orientation_model, Model::Cube);
        }
        // Changing a previously non-orientation card into this family is a
        // fresh model choice; changing physical modes is not.
        let (mut b, id) = card(Kind::Latest);
        let w = b.widget(id).unwrap();
        assert_eq!(w.orientation_model, Model::Cube);
        assert!(set_mode(w, Mode::OrientationAcceleration));
        assert_eq!(w.orientation_model, Model::Watch);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sensor.obj");
        std::fs::write(&path, "v -3 0 0\nv 3 0 0\nv 0 3 2\nf 1 2 3\n").unwrap();
        let custom = orientation_model::load(&path).unwrap();
        w.orientation_model = custom.clone();
        assert!(set_mode(w, Mode::Kind(Kind::Motion6)));
        assert_eq!(w.orientation_model, custom);
        assert!(set_mode(w, Mode::OrientationEuler));
        assert_eq!(w.orientation_model, custom);
        let encoded = serde_json::to_vec(&b).unwrap();
        let mut b: Board = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(b.widget(id).unwrap().orientation_model, custom);
    }
    #[test]
    fn orientation_modes_preserve_legacy_units_and_six_axis_settings() {
        let (mut b, id) = card(Kind::Orientation3);
        let w = b.widget(id).unwrap();
        // Recreate the legacy V2 widget lacking an orientation_model field.
        use super::super::orientation_model::Model;
        w.orientation_model = Model::Cube;
        w.series[0].unit = "512LSB/G".into();
        let mut second = line("CH2");
        second.unit = "512LSB/G".into();
        assert!(append(w, second.clone()));
        second.field = fields::Source::Signal("CH3".into());
        assert!(append(w, second));
        // Older saved templates infer only from the declared units; no rewrite.
        assert_eq!(Mode::of(w), Mode::OrientationAcceleration);
        assert!(w.orientation3_mode.is_none());
        let encoded = serde_json::to_string(&b).unwrap();
        assert!(!encoded.contains("orientation3_mode"));
        assert!(!encoded.contains("orientation_model"));
        b = serde_json::from_str(&encoded).unwrap();
        let w = b.widget(id).unwrap();
        assert_eq!(w.orientation_model, Model::Cube);
        w.orientation_model = Model::Watch;
        let old_lines = w.series.clone();
        assert!(set_mode(w, Mode::OrientationEuler));
        assert_eq!(Mode::of(w), Mode::OrientationEuler);
        assert_eq!(w.series, old_lines); // no inferred unit conversion
        assert!(set_mode(w, Mode::OrientationAcceleration));
        assert_eq!(Mode::of(w), Mode::OrientationAcceleration);
        assert_eq!(w.series, old_lines);
        assert!(set_mode(w, Mode::Kind(Kind::Motion6)));
        assert_eq!(w.orientation_model, Model::Watch);
        w.motion_rate_hz = "125".into();
        for name in ["GX", "GY", "GZ"] {
            let mut gyro = line(name);
            gyro.unit = "16LSB/(deg/s)".into();
            assert!(append(w, gyro));
        }
        assert_eq!(w.series.len(), 6);
        assert!(!set_mode(w, Mode::OrientationEuler));
        assert!(!set_mode(w, Mode::OrientationAcceleration));
        assert_eq!(
            modes(Kind::Orientation3, &w.series),
            [Mode::Kind(Kind::Motion6)]
        );
        assert!(b.valid());
        let mut b: Board = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        let w = b.widget(id).unwrap();
        assert_eq!(w.orientation_model, Model::Watch);
        for i in (3..6).rev() {
            w.remove_line(i);
        }
        assert!(set_mode(w, Mode::OrientationAcceleration));
        assert_eq!(w.motion_rate_hz, "125");
        assert_eq!(w.series, old_lines);
        assert!(set_mode(w, Mode::Kind(Kind::Motion6)));
        assert_eq!(w.orientation_model, Model::Watch);
        assert_eq!(w.motion_rate_hz, "125");
        assert_eq!(
            w.orientation3_mode,
            Some(super::super::Orientation3Mode::Acceleration)
        );
        assert!(b.valid());
    }
    #[test]
    fn single_lamp_panel_and_grid_keep_bit_and_inversion() {
        let (mut b, id) = card(Kind::Bits);
        let w = b.widget(id).unwrap();
        assert!(set_mode(w, Mode::SingleLamp));
        w.indicator = Some(super::super::Indicator {
            bit: 7,
            invert: true,
        });
        assert!(set_mode(w, Mode::Kind(Kind::Bits)));
        assert!(w.indicator.is_none());
        assert!(set_mode(w, Mode::SingleLamp));
        assert_eq!(w.indicator.unwrap().bit, 7);
        assert!(w.indicator.unwrap().invert);
        assert!(append(w, line("CH2")));
        assert_eq!(w.kind, Kind::LedPanel);
        let e = &w.led_panel.as_ref().unwrap().entries[0];
        assert_eq!(e.bit, Some(7));
        assert!(e.invert);
        assert!(!set_mode(w, Mode::SingleLamp));
        w.remove_line(1);
        assert!(set_mode(w, Mode::SingleLamp));
        assert_eq!(w.indicator.unwrap().bit, 7);
        assert!(w.indicator.unwrap().invert);
        assert!(b.valid());
    }
    #[test]
    fn single_lamp_settings_do_not_overwrite_panel_first_entry() {
        use super::super::{
            Indicator,
            widgets::{LampColor, LedEntry},
        };
        let (mut b, id) = card(Kind::Bits);
        let w = b.widget(id).unwrap();
        assert!(set_mode(w, Mode::Kind(Kind::LedPanel)));
        let original = LedEntry {
            label: "Alarm".into(),
            color: LampColor::Red,
            bit: Some(11),
            invert: false,
        };
        w.led_panel.as_mut().unwrap().entries = vec![original.clone()];
        assert!(set_mode(w, Mode::SingleLamp));
        let single = Indicator {
            bit: 4,
            invert: true,
        };
        w.indicator = Some(single);
        assert!(set_mode(w, Mode::Kind(Kind::Bits)));
        assert!(w.indicator.is_none());
        assert!(set_mode(w, Mode::Kind(Kind::LedPanel)));
        assert_eq!(w.led_panel.as_ref().unwrap().entries[0], original);
        assert!(set_mode(w, Mode::SingleLamp));
        assert_eq!(w.indicator, Some(single));
        assert!(append(w, line("CH2")));
        assert_eq!(w.kind, Kind::LedPanel);
        assert_eq!(w.led_panel.as_ref().unwrap().entries[0], original);
        w.remove_line(1);
        assert!(set_mode(w, Mode::SingleLamp));
        assert_eq!(w.indicator, Some(single));
        assert!(b.valid());
        assert_eq!(
            serde_json::from_str::<Board>(&serde_json::to_string(&b).unwrap()).unwrap(),
            b
        );
    }
    #[test]
    fn legacy_indicator_and_default_panel_roundtrip_without_cross_mode_mutation() {
        use super::super::{Indicator, widgets::LedEntry};
        let (mut b, id) = card(Kind::Bits);
        let w = b.widget(id).unwrap();
        // Old V2 single-lamp boards have indicator but no memory field.
        w.indicator = Some(Indicator {
            bit: 3,
            invert: true,
        });
        let old = serde_json::to_string(&b).unwrap();
        assert!(!old.contains("\"lamp_memory\""));
        let mut restored = serde_json::from_str::<Board>(&old).unwrap();
        assert!(restored.valid());
        let w = restored.widget(id).unwrap();
        assert_eq!(Mode::of(w), Mode::SingleLamp);
        assert!(set_mode(w, Mode::Kind(Kind::Bits)));
        assert!(set_mode(w, Mode::SingleLamp));
        assert_eq!(
            w.indicator,
            Some(Indicator {
                bit: 3,
                invert: true
            })
        );

        // An existing panel can intentionally use the default nonzero rule
        // with no explicit entries. It is not an uninitialized single lamp.
        assert!(set_mode(w, Mode::Kind(Kind::LedPanel)));
        w.led_panel.as_mut().unwrap().entries.clear();
        assert!(set_mode(w, Mode::SingleLamp));
        w.indicator = Some(Indicator {
            bit: 9,
            invert: false,
        });
        assert!(set_mode(w, Mode::Kind(Kind::LedPanel)));
        assert!(w.led_panel.as_ref().unwrap().entries.is_empty());
        assert!(append(w, line("CH2")));
        w.led_panel.as_mut().unwrap().entries = vec![
            LedEntry {
                bit: Some(5),
                ..Default::default()
            },
            LedEntry {
                bit: Some(8),
                invert: true,
                ..Default::default()
            },
        ];
        // Removing the old first source cannot carry its independent lamp
        // state to the newly promoted first field.
        w.remove_line(0);
        assert!(w.lamp_memory.is_none());
        // The new first field may not support Bits (a float signal); choose
        // an actual flag field to exercise legitimate Bits mode promotion.
        w.series[0].field = fields::Source::Flag(1);
        assert!(set_mode(w, Mode::SingleLamp));
        assert_eq!(
            w.indicator,
            Some(Indicator {
                bit: 8,
                invert: true
            })
        );
        assert!(restored.valid());
    }
}
