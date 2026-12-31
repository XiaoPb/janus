//! A section mask is computed once per draw, shared by every affected view.
//! Numeric samples keep host timestamps and real gaps. Displays never own an RX cursor.
use super::*;
use janus_services::dashboard::Feed;
use std::time::Instant;

pub(super) fn section_feed(
    feed: &Feed,
    group: janus_services::dashboard::Group,
    rule: &Rule,
) -> Feed {
    let limit = rule.value.parse::<f64>().ok();
    feed.select_rows(group, rule.key.field.key(), |v| {
        fields::numeric(v)
            .zip(limit)
            .is_some_and(|(v, limit)| match rule.op {
                Comparison::Eq => v == limit,
                Comparison::Le => v <= limit,
                Comparison::Ge => v >= limit,
            })
    })
}
type Sample = (Instant, Option<f64>, bool, u64);
pub(super) struct Query<'a> {
    workspace: &'a Workspace,
    mask: Option<(&'a Rule, Option<Feed>)>,
    active: Option<&'a Widget>,
    traces: Vec<(&'a Line, Vec<Sample>)>,
}
impl<'a> Query<'a> {
    pub fn new(w: &'a Workspace, s: &'a Section) -> Self {
        let mask = s.rule.as_ref().map(|rule| {
            let line = &rule.key;
            let filtered = w
                .display_source(line, Kind::Latest)
                .map(|(feed, c)| section_feed(feed, c.group, rule));
            (rule, filtered)
        });
        Self {
            workspace: w,
            mask,
            active: None,
            traces: vec![],
        }
    }
    pub fn select(&mut self, w: &'a Widget) {
        self.active = (!w.invalid.is_empty()).then_some(w);
    }
    pub fn field(&self, line: &Line, kind: Kind) -> Option<(&Feed, Card)> {
        let (feed, c) = self.workspace.display_source(line, kind)?;
        if let Some(w) = self.active
            && w.kind != Kind::NumberRows
        {
            let i = w.series.iter().position(|l| l == line)?;
            let view = self.workspace.hub.filtered.feed(w, i, feed)?;
            if !std::ptr::eq(view, feed) {
                return Some((view, c));
            }
        }
        if let Some((rule, masked)) = &self.mask
            && rule.key.slot == line.slot
            && rule.key.group == line.group
        {
            return masked.as_ref().map(|m| (m, c));
        }
        Some((feed, c))
    }
    pub fn trace(&mut self, line: &'a Line) -> Vec<Sample> {
        if self.active.is_none()
            && let Some((_, cached)) = self.traces.iter().find(|(k, _)| {
                k.slot == line.slot && k.group == line.group && k.field == line.field
            })
        {
            return cached.clone();
        }
        let points = self
            .field(line, Kind::Trend)
            .map(|(feed, c)| {
                feed.points(c.group, c.source.key())
                    .filter_map(|p| {
                        Some((
                            feed.host_time(p.time_ms)?,
                            fields::numeric(p.value),
                            p.gap_before,
                            p.seq,
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if self.active.is_none() {
            self.traces.push((line, points.clone()));
        }
        points
    }
    pub fn spectrum(
        &self,
        c: &Widget,
        t: Tokens,
        language: Language,
        height: f32,
        cx: &mut Context<JanusApp>,
    ) -> Div {
        let en = language == Language::English;
        let line = &c.series[0];
        // A newly restored template may describe a missing first channel.
        // Available channels in the same exact group can still be evaluated;
        // the absent channel remains missing in its own FFT window.
        let Some((feed, card)) = c.series.iter().find_map(|l| self.field(l, c.kind)) else {
            self.workspace.spectra.borrow_mut().forget(c.id);
            return widgets::empty(t, en);
        };
        self.workspace.spectra.borrow_mut().view(
            self.workspace,
            c,
            line,
            feed,
            &card,
            t,
            en,
            height,
            cx,
        )
    }

    pub fn trajectory(
        &self,
        c: &Widget,
        t: Tokens,
        language: Language,
        width: f32,
        height: f32,
        cx: &mut Context<JanusApp>,
    ) -> Div {
        let rows = c
            .series
            .iter()
            .find_map(|line| self.field(line, c.kind))
            .filter(|(feed, card)| widgets::current(feed, card))
            .map(|(feed, card)| {
                let keys = c
                    .series
                    .iter()
                    .map(|line| line.field.key())
                    .collect::<Vec<_>>();
                feed.recent_samples(card.group, &keys, 128)
            })
            .unwrap_or_default();
        widgets::trajectory_render(
            &rows,
            c,
            t,
            language == Language::English,
            width,
            height,
            self.workspace,
            cx,
        )
    }

    pub fn table_source(&self, c: &Widget) -> Option<(&Feed, Card)> {
        if c.kind != Kind::Table {
            return None;
        }
        // Preserve the stable schema when the first selected field has not
        // appeared yet. Every column still comes from one exact group.
        c.series.iter().find_map(|line| self.field(line, c.kind))
    }
    pub fn terminal(&self, c: &Widget, t: Tokens, language: Language) -> Div {
        let en = language == Language::English;
        let settings = c.terminal.clone().unwrap_or_default();
        let live = c
            .terminal_slot
            .and_then(|slot| self.workspace.hub.slots.get(&slot));
        let status = live.map_or(widgets::TerminalStatus::Missing, |l| {
            l.terminal_status(self.workspace.paused)
        });
        let feed = live.and_then(|l| l.terminal_feed());
        let mark = feed.map_or((0, 0), Feed::raw_watermark);
        let mut views = self.workspace.terminal_views.borrow_mut();
        let view = views.entry(c.id).or_default();
        if settings.follow && (mark != view.mark || !view.following) {
            view.scroll.scroll_to_bottom();
        }
        view.mark = mark;
        view.following = settings.follow;
        widgets::terminal_render(feed, &settings, status, c.id, t, en, Some(&view.scroll))
    }

    pub fn value(
        &self,
        c: &Widget,
        line: &Line,
        t: Tokens,
        language: Language,
        width: f32,
        height: f32,
    ) -> Div {
        let en = language == Language::English;
        let expanded = self.workspace.enlarged == Some(c.id) && !self.workspace.editing;
        if c.kind == Kind::Motion6 {
            if let Some((feed, card)) = c.series.iter().find_map(|line| self.field(line, c.kind)) {
                return self.workspace.motion.borrow_mut().view(
                    self.workspace,
                    c,
                    feed,
                    &card,
                    t,
                    en,
                    width,
                    height,
                );
            }
            self.workspace.motion.borrow_mut().forget(c.id);
            return widgets::multiview(None, c, t, en, width, height, expanded);
        }
        if matches!(
            c.kind,
            Kind::NumberRows
                | Kind::Compass
                | Kind::Orientation3
                | Kind::Bar
                | Kind::Radar
                | Kind::LedPanel
                | Kind::GpsTrack
                | Kind::Trajectory3d
        ) {
            let anchor = c.series.iter().find_map(|line| self.field(line, c.kind));
            let source = anchor.as_ref().map(|(feed, card)| (*feed, card));
            if c.kind == Kind::NumberRows
                && (c.invalid.card.enabled || c.invalid.rows.iter().any(|r| r.enabled))
            {
                let values = self.workspace.hub.filtered.numbers(c, source, en);
                return widgets::filtered_numbers(&values, c, t, en, width, height);
            }
            return widgets::multiview(source, c, t, en, width, height, expanded);
        }
        if c.kind == Kind::Xy {
            if c.series.len() < 2 {
                return widgets::xy_waiting(t, en);
            }
            let Some((feed, card)) = c.series.iter().find_map(|line| self.field(line, c.kind))
            else {
                return widgets::empty(t, en);
            };
            return widgets::xy(feed, &card, c, t, en, height);
        }
        if c.kind == Kind::Table {
            let Some((feed, card)) = self.table_source(c) else {
                return widgets::empty(t, en);
            };
            return widgets::grid(feed, &card, c, t, en, width);
        }
        let Some((feed, card)) = self.field(line, c.kind) else {
            return widgets::empty(t, en);
        };
        widgets::view(feed, &card, c, line, t, en, width, height)
    }
}

impl Workspace {
    pub(super) fn panel_title(p: Panel, en: bool) -> &'static str {
        if p.task {
            word(en, "产测步骤", "Factory steps")
        } else {
            word(en, "参考对比", "Reference comparison")
        }
    }
}
impl JanusApp {
    pub(super) fn capture_projection(&mut self, p: Panel, existing: Option<u32>, rev: u64) {
        let w = &self.dashboard;
        if w.revision != rev
            || !w.editing
            || w.busy
            || w.paused
            || p.task && !cfg!(feature = "factory-engineering")
        {
            return;
        }
        let Some(l) = w.hub.slots.get(&p.slot).filter(|l| !l.invalid) else {
            return;
        };
        let Some(projection) = fields::Projection::capture(self, l.target.binding, p.task) else {
            self.dashboard.error = Some(Problem::Unavailable);
            return;
        };
        let w = &mut self.dashboard;
        let id = if let Some(id) = existing {
            if w.doc.get(id).and_then(|c| c.panel) != Some(p) {
                return;
            }
            id
        } else {
            let mut doc = w.doc.clone();
            let id = doc.insert(Widget {
                id: 0,
                section: w.section,
                rect: layout::Rect {
                    x: 0,
                    y: 0,
                    w: 12,
                    h: if p.task { 9 } else { 6 },
                },
                title: String::new(),
                kind: Kind::Latest,
                series: Vec::new(),
                transparent: false,
                appearance: Default::default(),
                panel: Some(p),
                indicator: None,
                lamp_memory: None,
                spectrum: None,
                number_labels: Vec::new(),
                number_labels_explicit: false,
                invalid: Default::default(),
                display_limits: None,
                motion_rate_hz: String::new(),
                orientation3_mode: None,
                orientation_model: Default::default(),
                fixed_gauge: None,
                led_panel: None,
                histogram: None,
                radar: None,
                terminal: None,
                terminal_slot: None,
            });
            if !w.commit(doc) {
                return;
            }
            id
        };
        w.projections.insert(id, projection);
        w.select_widget(id);
        w.error = None;
    }
}
