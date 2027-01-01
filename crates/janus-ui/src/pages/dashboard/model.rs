pub(super) use super::invalid_rules::DisplayLimits;
use super::{
    fields::{Card, Kind, Source},
    invalid_rules::InvalidFilters,
    layout::{self, Areas, Rect},
};
use janus_services::dashboard::Group;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

type Id = u32;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Channel {
    Generic,
    Rpc(Option<u8>),
    Gh(u8),
    Gatt { service: u16, characteristic: u16 },
}
impl From<Group> for Channel {
    fn from(g: Group) -> Self {
        match g {
            Group::Generic => Self::Generic,
            Group::Rpc(id) => Self::Rpc(id),
            Group::Gh { function, .. } => Self::Gh(function),
            Group::Gatt {
                service,
                characteristic,
            } => Self::Gatt {
                service,
                characteristic,
            },
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub slot: Id,
    pub group: Channel,
    pub field: Source,
    pub axis: Option<u8>,
    #[serde(default)]
    pub unit: String,
}
impl Line {
    pub fn new(slot: Id, c: &Card) -> Self {
        Self {
            slot,
            group: c.group.into(),
            field: c.source.clone(),
            axis: None,
            unit: String::new(),
        }
    }
    pub fn valid(&self) -> bool {
        safe(&self.field.label())
            && match &self.field {
                Source::Signal(k) | Source::Text(k) | Source::Meta(k) => !k.trim().is_empty(),
                Source::Agc(i) | Source::Flag(i) | Source::Algo(i) => *i < 1024,
                _ => true,
            }
            && valid_unit(&self.unit)
            && self.axis.is_none_or(|n| n < 4)
    }
    pub fn caption(&self) -> String {
        let s = format!("S{} · {}", self.slot, self.label());
        if self.unit.is_empty() {
            s
        } else {
            format!("{s} [{}]", self.unit)
        }
    }
    pub fn matches(&self, c: &Card) -> bool {
        self.group == Channel::from(c.group) && self.field == c.source
    }
    pub fn label(&self) -> String {
        let key = self.field.label();
        match self.group {
            Channel::Generic => key,
            Channel::Gh(f) => format!("F{f} · {key}"),
            Channel::Rpc(Some(id)) => format!("RPC {id} · {key}"),
            Channel::Rpc(None) => format!("RPC · {key}"),
            Channel::Gatt {
                service,
                characteristic,
            } => super::fields::gatt_field_label(service, characteristic, &self.field),
        }
    }
    pub fn kinds(&self) -> Vec<Kind> {
        let mut c = Card {
            group: Group::Generic,
            source: self.field.clone(),
            kind: Kind::Latest,
            span: 12,
        };
        let mut kinds = vec![];
        for _ in 0..Kind::COUNT {
            kinds.push(c.kind);
            c.kind = c.next();
            if c.kind == Kind::Latest {
                break;
            }
        }
        if kinds.contains(&Kind::Trend) {
            kinds.push(Kind::Xy);
            kinds.extend([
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
                Kind::GpsTrack,
                Kind::Trajectory3d,
            ]);
        }
        kinds
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Widget {
    pub id: Id,
    pub section: Id,
    pub rect: Rect,
    pub title: String,
    pub kind: Kind,
    pub series: Vec<Line>,
    #[serde(default, skip_serializing_if = "InvalidFilters::is_empty")]
    pub invalid: InvalidFilters,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_limits: Option<DisplayLimits>,
    pub transparent: bool,
    #[serde(
        default,
        skip_serializing_if = "super::appearance::CardAppearance::is_default"
    )]
    pub appearance: super::appearance::CardAppearance,
    pub panel: Option<Panel>,
    pub indicator: Option<Indicator>,
    // The single-lamp mode's inactive selection is independent of panel
    // entries. Indicator remains the active-mode marker in legacy V2 boards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lamp_memory: Option<Indicator>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spectrum: Option<super::widgets::SpectrumSettings>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub number_labels: Vec<String>,
    // Legacy row captions fell back to field names when missing/empty. Once a
    // user edits labels, an explicitly empty caption means no visible label.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub number_labels_explicit: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub motion_rate_hz: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation3_mode: Option<Orientation3Mode>,
    #[serde(
        default,
        skip_serializing_if = "super::orientation_model::Model::is_default"
    )]
    pub orientation_model: super::orientation_model::Model,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_gauge: Option<super::widgets::FixedGaugeSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub led_panel: Option<super::widgets::LedPanelSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub histogram: Option<super::widgets::HistogramSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radar: Option<super::widgets::RadarSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<super::widgets::TerminalSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_slot: Option<Id>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation3Mode {
    Euler,
    Acceleration,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Indicator {
    pub bit: u8,
    pub invert: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    pub slot: Id,
    pub task: bool,
}
impl Widget {
    // A freshly created orientation card starts with the built-in watch.
    // The serialized default deliberately stays Cube so old boards missing
    // the model field (and explicitly selected cubes) retain their design.
    fn new_orientation_model(kind: Kind) -> super::orientation_model::Model {
        use super::orientation_model::Model;
        if matches!(kind, Kind::Orientation3 | Kind::Motion6) {
            Model::Watch
        } else {
            Model::Cube
        }
    }
    pub fn uses(&self, slot: Id) -> bool {
        self.terminal_slot == Some(slot)
            || self.panel.is_some_and(|p| p.slot == slot)
            || self.series.iter().any(|l| l.slot == slot)
    }
    pub fn reset_kind(&mut self, kind: Kind) {
        let was_orientation = matches!(self.kind, Kind::Orientation3 | Kind::Motion6);
        self.kind = kind;
        self.invalid.rows.clear();
        if !DisplayLimits::supported(self) {
            self.display_limits = None;
        }
        if !InvalidFilters::supported(self) {
            self.invalid.card = Default::default();
        }
        self.indicator = None;
        self.lamp_memory = None;
        self.spectrum = matches!(kind, Kind::Spectrum | Kind::Waterfall).then(Default::default);
        self.number_labels.clear();
        self.number_labels_explicit = false;
        self.motion_rate_hz.clear();
        self.orientation3_mode = None;
        if !was_orientation || !matches!(kind, Kind::Orientation3 | Kind::Motion6) {
            self.orientation_model = Self::new_orientation_model(kind);
        }
        self.fixed_gauge = (kind == Kind::FixedGauge).then(Default::default);
        self.led_panel = (kind == Kind::LedPanel).then(Default::default);
        self.histogram = (kind == Kind::Histogram).then(Default::default);
        self.radar = (kind == Kind::Radar).then(|| super::widgets::RadarSettings {
            ranges: vec![Default::default(); self.series.len()],
        });
        self.terminal = (kind == Kind::Terminal).then(Default::default);
        if kind != Kind::Terminal {
            self.terminal_slot = None;
        }
    }
    pub fn number_label(&self, index: usize) -> String {
        if let Some(label) = self.number_labels.get(index)
            && (!label.trim().is_empty() || self.number_labels_explicit)
        {
            return label.clone();
        }
        if !self.number_labels_explicit && self.kind == Kind::NumberRows {
            return self
                .series
                .get(index)
                .map(|line| line.field.label())
                .unwrap_or_default();
        }
        String::new()
    }
    pub fn set_number_label(&mut self, index: usize, label: String) {
        if index >= self.series.len() {
            return;
        }
        if !self.number_labels_explicit {
            self.number_labels = (0..self.series.len())
                .map(|i| self.number_label(i))
                .collect();
            self.number_labels_explicit = true;
        }
        self.number_labels.resize(self.series.len(), String::new());
        self.number_labels[index] = label;
    }
    pub fn push_line(&mut self, line: Line) {
        self.series.push(line);
        if let Some(settings) = &mut self.radar {
            settings
                .ranges
                .resize(self.series.len(), Default::default());
        }
    }
    pub fn remove_line(&mut self, index: usize) {
        self.series.remove(index);
        if index == 0 {
            // Single-lamp memory belongs to the former first field.
            self.lamp_memory = None;
        }
        if index < self.invalid.rows.len() {
            self.invalid.rows.remove(index);
        }
        while self.invalid.rows.last().is_some_and(|r| r.is_empty()) {
            self.invalid.rows.pop();
        }
        if !InvalidFilters::supported(self) {
            self.invalid = Default::default();
        }
        if !DisplayLimits::supported(self) {
            self.display_limits = None;
        }
        if index < self.number_labels.len() {
            self.number_labels.remove(index);
        }
        if let Some(settings) = &mut self.radar {
            if index < settings.ranges.len() {
                settings.ranges.remove(index);
            }
        }
        if let Some(settings) = &mut self.led_panel {
            if index < settings.entries.len() {
                settings.entries.remove(index);
            }
        }
    }
    // Waveforms may use independent explicit sources. Grid columns instead
    // represent the very same record: no cross-source/time pairing.
    pub fn supports_series(kind: Kind, series: &[Line]) -> bool {
        let max = match kind {
            Kind::Trend | Kind::Table | Kind::NumberRows | Kind::Spectrum => 4,
            Kind::Xy | Kind::GpsTrack => 2,
            Kind::Orientation3 | Kind::Trajectory3d => 3,
            Kind::Motion6 => 6,
            Kind::Bar | Kind::Radar => 8,
            Kind::LedPanel => 16,
            _ => 1,
        };
        !series.is_empty()
            && series.len() <= max
            && series.iter().all(|line| {
                line.kinds().contains(&kind)
                    && (!matches!(
                        kind,
                        Kind::Table
                            | Kind::Spectrum
                            | Kind::Xy
                            | Kind::GpsTrack
                            | Kind::Trajectory3d
                            | Kind::NumberRows
                            | Kind::Orientation3
                            | Kind::Motion6
                            | Kind::Bar
                            | Kind::Radar
                            | Kind::LedPanel
                    ) || (line.slot == series[0].slot && line.group == series[0].group))
            })
    }
    pub fn accepts_line(&self, line: &Line) -> bool {
        if self.panel.is_some()
            || !matches!(
                super::families::append_kind(self.kind),
                Kind::Trend
                    | Kind::Table
                    | Kind::Spectrum
                    | Kind::Xy
                    | Kind::GpsTrack
                    | Kind::Trajectory3d
                    | Kind::NumberRows
                    | Kind::Orientation3
                    | Kind::Motion6
                    | Kind::Bar
                    | Kind::Radar
                    | Kind::LedPanel
            )
            || self
                .series
                .iter()
                .any(|p| p.slot == line.slot && p.group == line.group && p.field == line.field)
        {
            return false;
        }
        let mut series = self.series.clone();
        series.push(line.clone());
        Self::supports_series(super::families::append_kind(self.kind), &series)
    }
    pub fn min_width(&self) -> f32 {
        if self.panel.is_some() {
            return 352.;
        }
        match self.kind {
            Kind::Trend => 264. + 56. * self.series.len() as f32,
            Kind::Table
            | Kind::Heatmap
            | Kind::Xy
            | Kind::GpsTrack
            | Kind::Trajectory3d
            | Kind::Spectrum
            | Kind::Orientation3
            | Kind::Motion6
            | Kind::Histogram
            | Kind::Waterfall
            | Kind::Radar
            | Kind::Terminal => 320.,
            Kind::Bar | Kind::LedPanel | Kind::Sparkline | Kind::FixedGauge => 240.,
            Kind::NumberRows | Kind::Compass => 240.,
            Kind::Stats | Kind::Bits => 240.,
            _ => 160.,
        }
    }
    pub fn height(kind: Kind) -> u32 {
        match kind {
            Kind::Latest => 4,
            Kind::Bits => 5,
            Kind::Gauge | Kind::FixedGauge | Kind::Sparkline => 6,
            Kind::LedPanel => 8,
            Kind::Compass => 8,
            Kind::Motion6 => 12,
            _ => 9,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub id: Id,
    pub protocol: String,
    pub protocol_version: Option<u16>,
    pub label: String,
    pub max_age_ms: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub key: Line,
    pub op: Comparison,
    pub value: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Eq,
    Ge,
    Le,
}
impl Rule {
    pub fn valid(&self) -> bool {
        self.key.valid()
            && self.key.kinds().contains(&Kind::Trend)
            && self.value.len() <= 32
            && self.value.parse::<f64>().is_ok_and(f64::is_finite)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub id: Id,
    pub title: String,
    pub collapsed: bool,
    pub filter: Option<Id>,
    pub rule: Option<Rule>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Board {
    pub version: u8,
    pub board_id: Uuid,
    pub name: String,
    pub slots: Vec<Slot>,
    pub sections: Vec<Section>,
    pub widgets: Vec<Widget>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acquisitions: Vec<janus_services::acquisition::Definition>,
}
// Units may be ratios. Never flatten slashes before checking for absolute
// paths, drive prefixes, traversal or URL components.
fn valid_unit(unit: &str) -> bool {
    if unit.len() > 32 {
        return false;
    }
    let trimmed = unit.trim();
    !trimmed.contains(":/")
        && trimmed.split('/').all(|part| {
            let s = part.trim();
            (!s.is_empty() || unit.is_empty()) && !matches!(s, "." | "..")
        })
        && safe(&unit.replace('/', " "))
}
pub fn safe(s: &str) -> bool {
    if s.len() > 256 || s.chars().any(char::is_control) || s.contains(['\\', '/']) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.contains("private key")
        || lower.contains("begin certificate")
        || lower.contains("bearer ")
    {
        return false;
    }
    let compact: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
    ![
        "password",
        "passwd",
        "token",
        "secret",
        "api_key",
        "api-key",
        "apikey",
        "authorization",
    ]
    .iter()
    .any(|key| {
        compact
            .match_indices(*key)
            .any(|(i, _)| compact[i + key.len()..].starts_with(['=', ':']))
    })
}
fn unique(it: impl Iterator<Item = u32>) -> bool {
    let mut seen = std::collections::HashSet::new();
    it.into_iter()
        .all(|k| k > 0 && k < 1_000_000 && seen.insert(k))
}
impl Default for Board {
    fn default() -> Self {
        Self {
            version: 2,
            board_id: Uuid::new_v4(),
            name: String::new(),
            slots: vec![],
            sections: vec![Section {
                id: 1,
                title: String::new(),
                collapsed: false,
                filter: None,
                rule: None,
            }],
            widgets: vec![],
            acquisitions: vec![],
        }
    }
}
impl Board {
    pub fn is_blank(&self) -> bool {
        self.acquisitions.is_empty()
            && self.widgets.is_empty()
            && self.name.is_empty()
            && self.slots.is_empty()
            && self.sections.len() == 1
            && self.sections[0].title.is_empty()
            && !self.sections[0].collapsed
    }
    pub fn label(&self, en: bool) -> String {
        if self.name.is_empty() {
            super::word(en, "仪表盘", "Dashboard").to_owned()
        } else {
            self.name.clone()
        }
    }
    pub fn areas(&self, section: Id) -> Areas {
        self.widgets
            .iter()
            .filter(|c| c.section == section)
            .map(|c| (c.id, c.rect))
            .collect()
    }
    pub fn get(&self, id: Id) -> Option<&Widget> {
        self.widgets.iter().find(|c| c.id == id)
    }
    pub fn widget(&mut self, id: Id) -> Option<&mut Widget> {
        self.widgets.iter_mut().find(|c| c.id == id)
    }
    pub fn valid(&self) -> bool {
        if self.version != 2
            || self.board_id.is_nil()
            || !safe(&self.name)
            || self.slots.len() > 16
            || self.sections.is_empty()
            || self.sections.len() > 32
            || self.widgets.len() > 64
        {
            return false;
        }
        let (mesh_bytes, mesh_faces) = self
            .widgets
            .iter()
            .map(|w| w.orientation_model.custom_budget())
            .fold((0, 0), |(ab, af), (b, f)| (ab + b, af + f));
        if mesh_bytes > super::orientation_model::BOARD_MESH_BYTES
            || mesh_faces > super::orientation_model::BOARD_MESH_FACES
        {
            return false;
        }
        let slot = |id| self.slots.iter().any(|s| s.id == id);
        self.acquisitions.len() <= janus_services::acquisition::MAX_DEFINITIONS
            && unique(self.acquisitions.iter().map(|d| d.id))
            && self.acquisitions.iter().enumerate().all(|(i, d)| {
                !self.acquisitions[..i]
                    .iter()
                    .any(|x| x.slot == d.slot && x.action.same(&d.action))
            })
            && self.acquisitions.iter().all(|d| {
                d.valid()
                    && self
                        .slots
                        .iter()
                        .any(|s| s.id == d.slot && d.action.supports(&s.protocol))
            })
            && unique(self.slots.iter().map(|s| s.id))
            && unique(self.sections.iter().map(|s| s.id))
            && unique(self.widgets.iter().map(|w| w.id))
            && self.slots.iter().all(|s| {
                safe(&s.label)
                    && !s.protocol.is_empty()
                    && s.protocol.len() <= 64
                    && s.protocol
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
            && self.slots.iter().all(|s| s.max_age_ms != Some(0))
            && self.sections.iter().all(|s| {
                safe(&s.title)
                    && s.filter.is_none_or(slot)
                    && s.rule
                        .as_ref()
                        .is_none_or(|r| slot(r.key.slot) && r.valid())
                    && layout::valid(&self.areas(s.id))
            })
            && self.widgets.iter().all(|w| {
                safe(&w.title)
                    && w.appearance.valid()
                    && w.invalid.valid_for(w)
                    && w.display_limits
                        .as_ref()
                        .is_none_or(|limits| limits.valid_for(w))
                    && self.sections.iter().any(|s| s.id == w.section)
                    && w.rect.h >= 3
                    && (if w.kind == Kind::Terminal {
                        w.terminal_slot.is_some_and(slot)
                            && w.series.is_empty()
                            && w.panel.is_none()
                    } else {
                        w.terminal_slot.is_none()
                            && w.panel.map_or(!w.series.is_empty(), |p| {
                                slot(p.slot)
                                    && w.kind == Kind::Latest
                                    && w.series.is_empty()
                                    && w.indicator.is_none()
                            })
                    })
                    && (w.kind == Kind::Terminal
                        || w.panel.is_some()
                        || Widget::supports_series(w.kind, &w.series))
                    && w.spectrum
                        .as_ref()
                        .map_or(!matches!(w.kind, Kind::Spectrum | Kind::Waterfall), |s| {
                            matches!(w.kind, Kind::Spectrum | Kind::Waterfall) && s.valid()
                        })
                    && w.fixed_gauge
                        .as_ref()
                        .map_or(w.kind != Kind::FixedGauge, |s| {
                            super::families::family(w.kind) == Kind::Gauge
                                && s.valid_for(w.kind == Kind::FixedGauge)
                        })
                    && w.led_panel.as_ref().map_or(w.kind != Kind::LedPanel, |s| {
                        super::families::family(w.kind) == Kind::Bits
                            && s.valid()
                            && s.entries.len() <= w.series.len()
                            && s.entries.iter().all(|e| safe(&e.label))
                    })
                    && w.histogram.as_ref().map_or(w.kind != Kind::Histogram, |s| {
                        w.kind == Kind::Histogram && s.valid()
                    })
                    && w.radar.as_ref().map_or(w.kind != Kind::Radar, |s| {
                        w.kind == Kind::Radar && s.valid_for(w.series.len())
                    })
                    && w.terminal.as_ref().map_or(w.kind != Kind::Terminal, |s| {
                        w.kind == Kind::Terminal && s.valid()
                    })
                    && (w.motion_rate_hz.is_empty()
                        || (super::families::family(w.kind) == Kind::Orientation3
                            && super::widgets::motion_rate(&w.motion_rate_hz).is_some()))
                    && (w.orientation3_mode.is_none()
                        || super::families::family(w.kind) == Kind::Orientation3)
                    && (w.orientation_model.is_default()
                        || super::families::family(w.kind) == Kind::Orientation3)
                    && (!w.number_labels_explicit || super::families::numeric(w.kind))
                    && (w.number_labels.is_empty()
                        || (super::families::numeric(w.kind)
                            && w.number_labels.len() <= w.series.len()
                            && w.number_labels
                                .iter()
                                .all(|s| safe(s) && s.chars().count() <= 64)))
                    && w.indicator
                        .is_none_or(|lamp| lamp.bit < 32 && w.kind == Kind::Bits)
                    && w.lamp_memory.is_none_or(|lamp| {
                        lamp.bit < 32
                            && super::families::family(w.kind) == Kind::Bits
                            && !w.series.is_empty()
                    })
                    && w.series.iter().enumerate().all(|(i, l)| {
                        slot(l.slot)
                            && l.valid()
                            && l.kinds().contains(&w.kind)
                            && !w.series[..i].iter().any(|p| {
                                p.slot == l.slot && p.group == l.group && p.field == l.field
                            })
                    })
            })
    }
    // Normalize only valid sections at the edit/open boundary. Do not reorder
    // widget storage or alter bindings; undo records retain exact geometry.
    pub fn compact_layout(&mut self) {
        let sections = self.sections.iter().map(|s| s.id).collect::<Vec<_>>();
        for section in sections {
            if let Some(areas) = layout::compact(&self.areas(section)) {
                for (id, rect) in areas {
                    self.widget(id).unwrap().rect = rect;
                }
            }
        }
    }
    pub fn arrange(&mut self, id: Id, section: Id, rect: Rect) -> bool {
        if !self.sections.iter().any(|s| s.id == section) {
            return false;
        }
        let Some(areas) = layout::place(&self.areas(section), id, rect) else {
            return false;
        };
        if self.get(id).is_none() {
            return false;
        }
        for (key, r) in areas {
            let c = self.widget(key).unwrap();
            c.rect = r;
            c.section = section;
        }
        self.compact_layout();
        true
    }
    pub fn append(&mut self, section: Id, slot: Id, c: &Card) -> Id {
        self.insert(Widget {
            id: 0,
            section,
            title: String::new(),
            kind: c.kind,
            transparent: false,
            appearance: Default::default(),
            rect: Rect {
                x: 0,
                y: 0,
                w: c.span as u32,
                h: Widget::height(c.kind),
            },
            series: vec![Line::new(slot, c)],
            invalid: Default::default(),
            display_limits: None,
            indicator: None,
            lamp_memory: None,
            spectrum: matches!(c.kind, Kind::Spectrum | Kind::Waterfall).then(Default::default),
            number_labels: Vec::new(),
            number_labels_explicit: false,
            motion_rate_hz: String::new(),
            orientation3_mode: None,
            orientation_model: Widget::new_orientation_model(c.kind),
            fixed_gauge: (c.kind == Kind::FixedGauge).then(Default::default),
            led_panel: (c.kind == Kind::LedPanel).then(Default::default),
            histogram: (c.kind == Kind::Histogram).then(Default::default),
            radar: (c.kind == Kind::Radar).then(Default::default),
            terminal: None,
            terminal_slot: None,
            panel: None,
        })
    }
    pub fn append_terminal(&mut self, section: Id, slot: Id) -> Id {
        self.insert(Widget {
            id: 0,
            section,
            rect: Rect {
                x: 0,
                y: 0,
                w: 12,
                h: Widget::height(Kind::Terminal),
            },
            title: String::new(),
            kind: Kind::Terminal,
            series: vec![],
            invalid: Default::default(),
            display_limits: None,
            transparent: false,
            appearance: Default::default(),
            panel: None,
            indicator: None,
            lamp_memory: None,
            spectrum: None,
            number_labels: vec![],
            number_labels_explicit: false,
            motion_rate_hz: String::new(),
            orientation3_mode: None,
            orientation_model: Default::default(),
            fixed_gauge: None,
            led_panel: None,
            histogram: None,
            radar: None,
            terminal: Some(Default::default()),
            terminal_slot: Some(slot),
        })
    }
    pub fn insert(&mut self, mut widget: Widget) -> Id {
        let section = widget.section;
        let id = self.widgets.iter().map(|w| w.id).max().unwrap_or(0) + 1;
        let (mut x, mut y, mut bottom) = (0, 0, 0);
        for (_, r) in self.areas(section) {
            bottom = bottom.max(r.y + r.h);
            if r.y > y {
                y = r.y;
                x = 0
            }
            if r.y == y {
                x = x.max(r.x + r.w)
            }
        }
        let w = widget.rect.w;
        if x + w > 24
            || self
                .areas(section)
                .iter()
                .any(|(_, r)| r.y < y && r.y + r.h > y)
        {
            x = 0;
            y = bottom
        }
        widget.id = id;
        widget.rect.x = x;
        widget.rect.y = y;
        self.widgets.push(widget);
        self.compact_layout();
        id
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_paths_and_malformed_units_are_not_exportable() {
        for s in [
            "Authorization : x",
            "Api-Key = x",
            "password : x",
            "SECRET = x",
            "token\u{a0}= x",
            "Bearer abc",
            "-----BEGIN CERTIFICATE-----",
            "x\ny",
        ] {
            assert!(!safe(s), "{s}");
        }
        for unit in [
            " /etc/passwd",
            "C:/Temp",
            "../secret",
            "s/../x",
            "https://host",
            "s//v",
            "A\\s",
            "token = x",
        ] {
            assert!(!valid_unit(unit), "{unit}");
        }
        for unit in ["", "m/s²", "1/s", "°C", "μV / √Hz", "kg/m/s"] {
            assert!(valid_unit(unit), "{unit}");
        }
        assert!(safe("Token count · 采样率"));
    }
    #[test]
    fn grid_columns_are_bounded_and_share_exact_slot_and_channel() {
        let mut b = Board::default();
        b.slots.push(Slot {
            id: 1,
            label: "A".into(),
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            max_age_ms: None,
        });
        b.slots.push(Slot {
            id: 2,
            ..b.slots[0].clone()
        });
        let card = Card {
            source: Source::Signal("CH1".into()),
            kind: Kind::Table,
            span: 12,
            group: Group::Generic,
        };
        let id = b.append(1, 1, &card);
        let new_line = |slot, group, name: &str| Line {
            slot,
            group,
            field: Source::Signal(name.into()),
            axis: None,
            unit: String::new(),
        };
        let w = b.widget(id).unwrap();
        assert!(!w.accepts_line(&new_line(2, Channel::Generic, "CH2")));
        assert!(!w.accepts_line(&new_line(1, Channel::Rpc(Some(1)), "CH2")));
        assert!(!w.accepts_line(&new_line(1, Channel::Generic, "CH1")));
        for k in ["CH2", "CH3", "CH4"] {
            let line = new_line(1, Channel::Generic, k);
            assert!(w.accepts_line(&line));
            w.series.push(line);
        }
        assert!(!w.accepts_line(&new_line(1, Channel::Generic, "CH5")));
        assert!(Widget::supports_series(Kind::Trend, &w.series));
        assert!(b.valid());
        let roundtrip: Board = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!(b, roundtrip);
        b.widget(id).unwrap().series[1].slot = 2;
        assert!(!b.valid());
    }
    #[test]
    fn xy_requires_two_numeric_fields_from_one_source_and_supports_empty_y_draft() {
        let x = Line {
            slot: 1,
            group: Channel::Generic,
            field: Source::Signal("x".into()),
            axis: None,
            unit: "V".into(),
        };
        let y = Line {
            field: Source::Signal("y".into()),
            unit: "mA".into(),
            ..x.clone()
        };
        assert!(Widget::supports_series(Kind::Xy, std::slice::from_ref(&x)));
        assert!(Widget::supports_series(Kind::Xy, &[x.clone(), y.clone()]));
        assert!(!Widget::supports_series(
            Kind::Xy,
            &[
                x.clone(),
                Line {
                    field: Source::Text("state".into()),
                    ..y.clone()
                }
            ]
        ));
        assert!(!Widget::supports_series(
            Kind::Xy,
            &[
                x.clone(),
                Line {
                    slot: 2,
                    ..y.clone()
                }
            ]
        ));
        assert!(!Widget::supports_series(Kind::Xy, &[x.clone(), y, x]));
    }
    #[test]
    fn position_widgets_require_ordered_same_record_numeric_fields_and_roundtrip() {
        let mut board = Board::default();
        for id in [1, 2] {
            board.slots.push(Slot {
                id,
                protocol: "justfloat".into(),
                protocol_version: Some(1),
                label: format!("Source {id}"),
                max_age_ms: None,
            });
        }
        for (kind, n, unit) in [(Kind::GpsTrack, 2, "deg"), (Kind::Trajectory3d, 3, "m")] {
            let mut card = Card {
                group: Group::Generic,
                source: Source::Signal("CH1".into()),
                kind,
                span: 12,
            };
            let id = board.append(1, 1, &card);
            let w = board.widget(id).unwrap();
            w.series[0].unit = unit.into();
            for i in 2..=n {
                card.source = Source::Signal(format!("CH{i}"));
                let mut line = Line::new(1, &card);
                line.unit = unit.into();
                assert!(w.accepts_line(&line));
                assert!(!w.accepts_line(&Line {
                    slot: 2,
                    ..line.clone()
                }));
                assert!(!w.accepts_line(&Line {
                    group: Channel::Rpc(None),
                    ..line.clone()
                }));
                assert!(!w.accepts_line(&Line {
                    field: Source::Text("state".into()),
                    ..line.clone()
                }));
                w.push_line(line);
            }
            card.source = Source::Signal("extra".into());
            assert!(!w.accepts_line(&Line::new(1, &card)));
        }
        assert!(board.valid());
        let encoded = serde_json::to_vec(&board).unwrap();
        let restored: Board = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(restored, board);
        assert!(restored.valid());
    }
    #[test]
    fn spectrum_portable_options_require_positive_rate_and_numeric_field() {
        let mut board = Board::default();
        board.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "A".into(),
            max_age_ms: None,
        });
        let card = Card {
            group: Group::Generic,
            kind: Kind::Spectrum,
            span: 12,
            source: Source::Signal("CH1".into()),
        };
        let id = board.append(1, 1, &card);
        assert!(board.valid()); // unconfigured draft stays portable
        board.widget(id).unwrap().spectrum.as_mut().unwrap().rate_hz = "25".into();
        assert!(board.valid());
        let encoded = serde_json::to_vec(&board).unwrap();
        let restored: Board = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(restored, board);
        board.widget(id).unwrap().spectrum.as_mut().unwrap().rate_hz = "NaN".into();
        assert!(!board.valid());
        board.widget(id).unwrap().spectrum.as_mut().unwrap().rate_hz = "25".into();
        board.widget(id).unwrap().series[0].field = Source::Text("note".into());
        assert!(!board.valid());
        board.widget(id).unwrap().series[0].field = Source::Signal("CH1".into());
        board.widget(id).unwrap().kind = Kind::Gauge;
        assert!(!board.valid()); // unrelated data not retained by other widget kinds
    }
    #[test]
    fn multi_spectrum_is_same_record_bounded_and_portable() {
        let mut board = Board::default();
        board.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "A".into(),
            max_age_ms: None,
        });
        let mut card = Card {
            group: Group::Generic,
            kind: Kind::Spectrum,
            span: 12,
            source: Source::Signal("CH1".into()),
        };
        let id = board.append(1, 1, &card);
        let w = board.widget(id).unwrap();
        w.spectrum.as_mut().unwrap().rate_hz = "32".into();
        for i in 2..=4 {
            card.source = Source::Signal(format!("CH{i}"));
            let mut line = Line::new(1, &card);
            line.unit = if i == 2 { "mA" } else { "V" }.into();
            assert!(!w.accepts_line(&Line {
                slot: 2,
                ..line.clone()
            }));
            assert!(!w.accepts_line(&Line {
                group: Channel::Rpc(None),
                ..line.clone()
            }));
            assert!(!w.accepts_line(&Line {
                field: Source::Text("status".into()),
                ..line.clone()
            }));
            assert!(w.accepts_line(&line));
            w.push_line(line);
        }
        card.source = Source::Signal("CH5".into());
        assert!(!w.accepts_line(&Line::new(1, &card)));
        assert!(!Widget::supports_series(Kind::Waterfall, &w.series));
        assert!(board.valid());
        let restored: Board =
            serde_json::from_str(&serde_json::to_string(&board).unwrap()).unwrap();
        assert_eq!(restored, board);
        assert!(restored.valid());
    }

    #[test]
    fn numeric_labels_and_six_axis_mapping_are_portable_and_bound() {
        let mut board = Board::default();
        board.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "A".into(),
            max_age_ms: None,
        });
        let card = Card {
            group: Group::Generic,
            source: Source::Signal("CH1".into()),
            kind: Kind::NumberRows,
            span: 12,
        };
        let id = board.append(1, 1, &card);
        let line = |i| Line {
            slot: 1,
            group: Channel::Generic,
            field: Source::Signal(format!("CH{i}")),
            axis: None,
            unit: "g".into(),
        };
        for i in 2..=4 {
            board.widget(id).unwrap().series.push(line(i));
        }
        board.widget(id).unwrap().number_labels = vec!["电压".into(), "".into(), "电流".into()];
        assert_eq!(board.get(id).unwrap().number_label(1), "CH2");
        board.widget(id).unwrap().set_number_label(1, String::new());
        assert_eq!(board.get(id).unwrap().number_label(1), "");
        assert_eq!(board.get(id).unwrap().number_label(0), "电压");
        assert_eq!(board.get(id).unwrap().series[1].field.label(), "CH2");
        assert!(board.valid());
        assert_eq!(
            serde_json::from_slice::<Board>(&serde_json::to_vec(&board).unwrap()).unwrap(),
            board
        );
        board
            .widget(id)
            .unwrap()
            .number_labels
            .push("token=x".into());
        assert!(!board.valid());
        let w = board.widget(id).unwrap();
        w.number_labels.clear();
        w.number_labels_explicit = false;
        w.kind = Kind::Motion6;
        w.series.push(line(5));
        w.series.push(line(6));
        w.motion_rate_hz = "50".into();
        assert!(board.valid());
        board.widget(id).unwrap().series.push(line(7));
        assert!(!board.valid());
        board.widget(id).unwrap().series.pop();
        board.widget(id).unwrap().series[5].group = Channel::Rpc(Some(1));
        assert!(!board.valid());
        board.widget(id).unwrap().series[5].group = Channel::Generic;
        board.widget(id).unwrap().motion_rate_hz = "0".into();
        assert!(!board.valid());
    }
    fn widget_expansion_fixture() -> (Board, [Id; 8]) {
        use super::super::widgets::{LampColor, LedEntry};
        let mut board = Board::default();
        board.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "Source A".into(),
            max_age_ms: None,
        });
        board.slots.push(Slot {
            id: 2,
            label: "Source B".into(),
            ..board.slots[0].clone()
        });
        let kinds = [
            Kind::Bar,
            Kind::FixedGauge,
            Kind::LedPanel,
            Kind::Histogram,
            Kind::Waterfall,
            Kind::Radar,
            Kind::Sparkline,
            Kind::Terminal,
        ];
        let ids = kinds.map(|kind| {
            if kind == Kind::Terminal {
                return board.append_terminal(1, 1);
            }
            board.append(
                1,
                1,
                &Card {
                    group: Group::Generic,
                    kind,
                    span: 12,
                    source: Source::Signal("CH1".into()),
                },
            )
        });
        for id in [ids[0], ids[2], ids[5]] {
            let w = board.widget(id).unwrap();
            let extra = Line {
                field: Source::Signal("CH2".into()),
                ..w.series[0].clone()
            };
            assert!(w.accepts_line(&extra));
            w.push_line(extra);
        }
        let gauge = board.widget(ids[1]).unwrap().fixed_gauge.as_mut().unwrap();
        gauge.min = "-5".into();
        gauge.max = "5".into();
        gauge.warning_low = "-4".into();
        gauge.warning_high = "4".into();
        board
            .widget(ids[2])
            .unwrap()
            .led_panel
            .as_mut()
            .unwrap()
            .entries = vec![
            LedEntry {
                label: "Ready".into(),
                color: LampColor::Accent,
                bit: None,
                invert: false,
            },
            LedEntry {
                label: "Error".into(),
                color: LampColor::Red,
                bit: Some(7),
                invert: true,
            },
        ];
        let hist = board.widget(ids[3]).unwrap().histogram.as_mut().unwrap();
        hist.bins = 24;
        hist.history = 64;
        let waterfall = board.widget(ids[4]).unwrap().spectrum.as_mut().unwrap();
        waterfall.rate_hz = "50".into();
        waterfall.samples = 64;
        waterfall.hann = false;
        waterfall.density = true;
        let radar = board.widget(ids[5]).unwrap().radar.as_mut().unwrap();
        radar.ranges[0].min = "-12".into();
        radar.ranges[0].max = "12".into();
        radar.ranges[1].max = "10".into();
        let terminal = board.widget(ids[7]).unwrap().terminal.as_mut().unwrap();
        terminal.hex = true;
        terminal.follow = false;
        terminal.timestamps = false;
        (board, ids)
    }

    #[test]
    fn expanded_widgets_and_settings_roundtrip_one_board() {
        let (board, ids) = widget_expansion_fixture();
        assert!(board.valid());
        assert_eq!(
            serde_json::from_slice::<Board>(&serde_json::to_vec(&board).unwrap()).unwrap(),
            board
        );
        let terminal = board.get(ids[7]).unwrap();
        assert!(terminal.uses(1));
        assert!(!terminal.uses(2));
        assert!(terminal.series.is_empty());

        // Changing kinds must reset irrelevant settings, not accidentally export
        // credentials or stale per-series configuration.
        let mut changed = board.clone();
        changed.widget(ids[1]).unwrap().reset_kind(Kind::Sparkline);
        assert!(changed.widget(ids[1]).unwrap().fixed_gauge.is_none());
        assert!(changed.valid());
        changed.widget(ids[2]).unwrap().remove_line(0);
        let led = changed.get(ids[2]).unwrap();
        assert_eq!(led.led_panel.as_ref().unwrap().entries[0].label, "Error");
        assert_eq!(led.series[0].field, Source::Signal("CH2".into()));
        changed.widget(ids[5]).unwrap().remove_line(0);
        let radar = changed.get(ids[5]).unwrap().radar.as_ref().unwrap();
        assert_eq!(radar.ranges.len(), 1);
        assert_eq!(radar.ranges[0].max, "10");
        assert!(changed.valid());
    }

    fn reject_widget_change(board: &Board, id: Id, mutation: impl FnOnce(&mut Widget)) {
        let mut candidate = board.clone();
        mutation(candidate.widget(id).unwrap());
        assert!(!candidate.valid(), "{:?}", candidate.get(id));
    }

    #[test]
    fn invalid_filters_round_trip_and_follow_number_row_removal() {
        use super::super::invalid_rules::RuleSet;
        let (mut board, ids) = widget_expansion_fixture();
        let old = serde_json::to_string(&board).unwrap();
        assert!(!old.contains("\"invalid\""));
        assert_eq!(serde_json::from_str::<Board>(&old).unwrap(), board);
        let id = ids[0];
        let w = board.widget(id).unwrap();
        w.reset_kind(Kind::NumberRows);
        w.invalid.card = RuleSet {
            enabled: true,
            expression: "-1;[0,1]".into(),
        };
        let saved = RuleSet {
            enabled: false,
            expression: "12".into(),
        };
        w.invalid.rows = vec![
            RuleSet {
                enabled: true,
                expression: "11".into(),
            },
            saved.clone(),
        ];
        assert!(board.valid());
        let bytes = serde_json::to_vec(&board).unwrap();
        assert_eq!(serde_json::from_slice::<Board>(&bytes).unwrap(), board);
        reject_widget_change(&board, id, |w| w.invalid.rows.push(Default::default()));
        reject_widget_change(&board, id, |w| {
            w.invalid.rows[1].expression = "token=secret".into()
        });
        let mut trailing = board.get(id).unwrap().clone();
        trailing.invalid.rows[0] = Default::default();
        trailing.remove_line(1);
        assert!(trailing.invalid.rows.is_empty());
        let w = board.widget(id).unwrap();
        w.remove_line(0);
        assert_eq!(w.invalid.rows, vec![saved]);
        assert_eq!(w.series[0].field, Source::Signal("CH2".into()));
        assert!(w.invalid.card.enabled);
        assert!(board.valid());
        board.widget(id).unwrap().reset_kind(Kind::Latest);
        assert!(board.get(id).unwrap().invalid.rows.is_empty());
        assert!(board.get(id).unwrap().invalid.card.enabled);
        assert!(board.valid());
        board.widget(id).unwrap().reset_kind(Kind::Terminal);
        assert!(board.get(id).unwrap().invalid.is_empty());
    }

    #[test]
    fn invalid_filters_reject_unknown_fields_and_non_numeric_targets() {
        use super::super::invalid_rules::RuleSet;
        let (mut board, ids) = widget_expansion_fixture();
        let rule = RuleSet {
            enabled: true,
            expression: "-1".into(),
        };
        for id in ids[..7].iter().copied() {
            board.widget(id).unwrap().invalid.card = rule.clone();
            if super::super::families::numeric(board.get(id).unwrap().kind) {
                // The single-field numeric modes retain any row rule from
                // their related numeric-rows mode, without changing its scope.
                let mut copy = board.clone();
                copy.widget(id).unwrap().invalid.rows.push(rule.clone());
                assert!(copy.valid());
                reject_widget_change(&copy, id, |w| w.invalid.rows.push(rule.clone()));
            } else {
                reject_widget_change(&board, id, |w| w.invalid.rows.push(rule.clone()));
            }
        }
        assert!(board.valid());
        let mut json = serde_json::to_value(&board).unwrap();
        json["widgets"][0]["invalid"]["card"]["run_id"] = serde_json::json!(42);
        assert!(serde_json::from_value::<Board>(json).is_err());
        reject_widget_change(&board, ids[7], |w| w.invalid.card = rule.clone());
        reject_widget_change(&board, ids[7], |w| w.invalid.rows.push(Default::default()));
        let id = ids[6];
        let w = board.widget(id).unwrap();
        w.series[0].field = Source::Text("description".into());
        w.reset_kind(Kind::Latest);
        assert!(board.valid());
        reject_widget_change(&board, id, |w| w.invalid.card = rule.clone());
        let w = board.widget(id).unwrap();
        w.series.clear();
        w.panel = Some(Panel {
            slot: 1,
            task: false,
        });
        assert!(board.valid());
        reject_widget_change(&board, id, |w| w.invalid.card = rule);
    }

    #[test]
    fn expanded_widget_validation_rejects_invalid_ranges_foreign_fields_and_settings() {
        let (board, ids) = widget_expansion_fixture();
        assert!(board.valid());
        for id in [ids[0], ids[2], ids[5]] {
            reject_widget_change(&board, id, |w| w.series[1].slot = 2);
            reject_widget_change(&board, id, |w| w.series[1].group = Channel::Rpc(Some(2)));
            reject_widget_change(&board, id, |w| w.series[1] = w.series[0].clone());
        }
        for id in ids[..7].iter().copied() {
            reject_widget_change(&board, id, |w| w.series[0].slot = 99);
            reject_widget_change(&board, id, |w| w.terminal_slot = Some(1));
            reject_widget_change(&board, id, |w| {
                w.series[0].field = Source::Text("text".into())
            });
        }
        reject_widget_change(&board, ids[1], |w| {
            w.fixed_gauge.as_mut().unwrap().max = "-6".into()
        });
        reject_widget_change(&board, ids[1], |w| {
            w.fixed_gauge.as_mut().unwrap().warning_high = "6".into()
        });
        reject_widget_change(&board, ids[1], |w| w.fixed_gauge = None);
        reject_widget_change(&board, ids[2], |w| {
            w.led_panel.as_mut().unwrap().entries[0].bit = Some(64)
        });
        reject_widget_change(&board, ids[2], |w| {
            w.led_panel.as_mut().unwrap().entries[0].label = "token=abc".into()
        });
        reject_widget_change(&board, ids[2], |w| {
            w.led_panel
                .as_mut()
                .unwrap()
                .entries
                .push(Default::default())
        });
        reject_widget_change(&board, ids[2], |w| w.kind = Kind::Latest);
        reject_widget_change(&board, ids[3], |w| w.histogram.as_mut().unwrap().bins = 0);
        reject_widget_change(&board, ids[3], |w| {
            w.histogram.as_mut().unwrap().history = 257
        });
        reject_widget_change(&board, ids[4], |w| {
            w.spectrum.as_mut().unwrap().rate_hz = "-25".into()
        });
        reject_widget_change(&board, ids[4], |w| w.spectrum = None);
        reject_widget_change(&board, ids[5], |w| {
            w.radar.as_mut().unwrap().ranges[0].min = "NaN".into()
        });
        reject_widget_change(&board, ids[5], |w| {
            w.radar.as_mut().unwrap().ranges.pop();
        });
        reject_widget_change(&board, ids[6], |w| w.fixed_gauge = Some(Default::default()));
        reject_widget_change(&board, ids[7], |w| w.terminal_slot = Some(99));
        reject_widget_change(&board, ids[7], |w| w.terminal_slot = None);
        reject_widget_change(&board, ids[7], |w| w.terminal = None);
        reject_widget_change(&board, ids[7], |w| {
            w.panel = Some(Panel {
                slot: 1,
                task: false,
            })
        });
        reject_widget_change(&board, ids[7], |w| {
            w.series.push(board.get(ids[0]).unwrap().series[0].clone())
        });
    }
    #[test]
    fn strict_layout() {
        let mut d = Board::default();
        d.slots.push(Slot {
            id: 1,
            label: "A".into(),
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            max_age_ms: None,
        });
        let card = Card {
            source: Source::Signal("CH1".into()),
            kind: Kind::Trend,
            span: 12,
            group: Group::Generic,
        };
        let a = d.append(1, 1, &card);
        let b = d.append(1, 1, &card);
        assert!(d.valid());
        let old = d.clone();
        assert!(!d.arrange(b, 8, old.get(a).unwrap().rect));
        assert_eq!(d, old);
        assert!(d.arrange(b, 1, old.get(a).unwrap().rect));
        assert!(d.valid());
        assert_eq!(d.get(a).unwrap().rect.y, 9);
        d.widget(a).unwrap().rect.y = 0;
        assert!(!d.valid());
        d = old.clone();
        d.widget(a).unwrap().series[0].slot = 8;
        assert!(!d.valid());
        d = old;
        d.name = "token=abc".into();
        assert!(!d.valid());
    }
}

#[test]
fn gatt_layout_serde_and_sync_group_identity() {
    use super::fields::{Card, Source};
    let hr = Group::Gatt {
        service: 0x180d,
        characteristic: 0x2a37,
    };
    let battery = Group::Gatt {
        service: 0x180f,
        characteristic: 0x2a19,
    };
    let card = |group, name: &str| Card {
        group,
        source: Source::Signal(name.into()),
        kind: Kind::Latest,
        span: 8,
    };
    let h = card(hr, "gatt.180d.2a37.heart_rate_bpm");
    let rr = card(hr, "gatt.180d.2a37.rr_interval_ms[0]");
    let b = card(battery, "gatt.180f.2a19.battery_level_percent");
    let lines = [Line::new(1, &h), Line::new(1, &rr), Line::new(1, &b)];
    let bytes = serde_json::to_vec(&lines).unwrap();
    let restored: Vec<Line> = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored, lines);
    assert!(lines[0].matches(&h));
    assert!(!lines[0].matches(&b));
    assert!(Widget::supports_series(Kind::NumberRows, &lines[..2]));
    assert!(!Widget::supports_series(
        Kind::NumberRows,
        &[lines[0].clone(), lines[2].clone()]
    ));
    assert!(Widget::supports_series(Kind::Trend, &lines));
    assert!(lines[0].label().contains("Heart Rate Measurement"));
    assert!(lines[2].label().contains("Battery Level"));
    assert_eq!(
        serde_json::from_str::<Channel>(r#""generic""#).unwrap(),
        Channel::Generic
    );
}
