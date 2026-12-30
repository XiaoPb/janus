//! Bound projections are indexed by card and (only for independent displays)
//! input. No decoded value is written back or converted into a synthetic row.
use super::*;
use invalid_rules::Compiled;
use janus_services::dashboard::{Feed, Group, Value};
use sources::Live;

type Index = (u32, usize);
type Projections = HashMap<Index, Entry>;
#[derive(Default)]
pub(super) struct Views {
    live: Projections,
    frozen: Option<Projections>,
}
#[derive(Clone)]
struct Entry {
    lines: Vec<Line>,
    kind: Kind,
    card: RuleSet,
    row: RuleSet,
    mask: Option<Rule>,
    group: Group,
    rules: Vec<Compiled>,
    seen: (u64, u64, u64),
    feed: Feed,
    held: bool,
}

fn independent(w: &Widget) -> bool {
    matches!(w.kind, Kind::Trend | Kind::NumberRows)
}
fn enabled(w: &Widget, i: usize) -> bool {
    w.invalid.card.enabled || w.invalid.rows.get(i).is_some_and(|r| r.enabled)
}

impl Views {
    pub fn pause(&mut self, paused: bool) {
        if paused {
            self.frozen.get_or_insert_with(|| self.live.clone());
        } else {
            self.frozen = None;
        }
    }
    pub fn forget(&mut self, slot: u32) {
        self.live.retain(|_, e| e.lines[0].slot != slot);
    }
    pub fn refresh(&mut self, doc: &Board, slots: &HashMap<u32, Live>, edited: bool) {
        if self.live.is_empty()
            && self.frozen.as_ref().is_none_or(HashMap::is_empty)
            && doc.widgets.iter().all(|w| w.invalid.is_empty())
        {
            return;
        }
        Self::update(&mut self.live, doc, slots, false);
        if edited && let Some(view) = &mut self.frozen {
            Self::update(view, doc, slots, true);
        }
    }
    fn update(entries: &mut Projections, doc: &Board, slots: &HashMap<u32, Live>, paused: bool) {
        entries.retain(|&(id, i), _| {
            doc.get(id)
                .is_some_and(|w| i < w.series.len() && (i == 0 || independent(w)) && enabled(w, i))
        });
        for w in &doc.widgets {
            if w.invalid.is_empty() {
                continue;
            }
            for (i, line) in w.series.iter().enumerate() {
                if i > 0 && !independent(w) {
                    break;
                }
                if !enabled(w, i) {
                    continue;
                }
                let key = (w.id, i);
                let lines = if independent(w) {
                    std::slice::from_ref(line)
                } else {
                    &w.series[..]
                };
                let Some((feed, group)) = slots
                    .get(&line.slot)
                    .and_then(|live| lines.iter().find_map(|l| live.projection_source(l, paused)))
                else {
                    entries.remove(&key);
                    continue;
                };
                let mask = doc
                    .sections
                    .iter()
                    .find(|s| s.id == w.section)
                    .and_then(|s| s.rule.as_ref())
                    .filter(|r| r.key.slot == line.slot && r.key.group == line.group);
                let row = w.invalid.rows.get(i);
                let seen = feed.watermark();
                let old = entries.get(&key).filter(|e| {
                    e.group == group
                        && e.kind == families::family(w.kind)
                        && e.feed.same_origin(feed)
                        && e.lines == lines
                        && e.mask.as_ref() == mask
                        && e.card == w.invalid.card
                        && row.map_or(e.row.is_empty(), |r| r == &e.row)
                });
                if old.is_some_and(|e| e.seen == seen) {
                    continue;
                }
                // Mixed data grids may include optional text/packed AGC
                // columns. Numeric rules concern the selected numeric fields;
                // keep optional metadata on their original accepted rows.
                let keys = lines
                    .iter()
                    .filter(|l| {
                        !matches!(l.field, fields::Source::Text(_) | fields::Source::Agc(_))
                    })
                    .map(|l| l.field.key())
                    .collect::<Vec<_>>();
                let masked = mask.map(|r| query::section_feed(feed, group, r));
                let source = masked.as_ref().unwrap_or(feed);
                if let Some(e) = old {
                    let (view, held) = source.project_values(group, &keys, Some(&e.feed), |v| {
                        e.rules.iter().any(|r| r.matches(v))
                    });
                    let entry = entries.get_mut(&key).unwrap();
                    entry.feed = view;
                    entry.held = held;
                    entry.seen = seen;
                } else {
                    let rules = w
                        .invalid
                        .card
                        .compile()
                        .into_iter()
                        .chain(row.and_then(RuleSet::compile))
                        .collect::<Vec<_>>();
                    let (view, held) = source
                        .project_values(group, &keys, None, |v| rules.iter().any(|r| r.matches(v)));
                    entries.insert(
                        key,
                        Entry {
                            lines: lines.to_vec(),
                            kind: families::family(w.kind),
                            card: w.invalid.card.clone(),
                            row: row.cloned().unwrap_or_default(),
                            mask: mask.cloned(),
                            group,
                            rules,
                            seen,
                            feed: view,
                            held,
                        },
                    );
                }
            }
        }
    }
    fn shown(&self) -> &Projections {
        self.frozen.as_ref().unwrap_or(&self.live)
    }
    pub fn feed<'a>(&'a self, w: &Widget, i: usize, original: &'a Feed) -> Option<&'a Feed> {
        let i = if independent(w) { i } else { 0 };
        if !enabled(w, i) {
            return Some(original);
        }
        let line = w.series.get(i)?;
        let entry = self.shown().get(&(w.id, i))?;
        // Card IDs are reusable and cannot authorize a cached projection.
        // Also reject stale revisions immediately, independently of refresh.
        let group: Channel = entry.group.into();
        let lines = if independent(w) {
            std::slice::from_ref(line)
        } else {
            &w.series[..]
        };
        let row = w.invalid.rows.get(i);
        (entry.feed.same_origin(original)
            && entry.seen == original.watermark()
            && entry.kind == families::family(w.kind)
            && group == line.group
            && entry.lines == lines
            && entry.card == w.invalid.card
            && row.map_or(entry.row.is_empty(), |r| r == &entry.row))
        .then_some(&entry.feed)
    }
    /// Compact header state, with original sequence and timestamp retained by
    /// status() for the tooltip. No additional line in the card body.
    pub fn status_short(&self, w: &Widget, i: usize, en: bool) -> Option<&'static str> {
        let e = self.shown().get(&(w.id, i))?;
        e.held.then(|| {
            if e.feed.rows().next_back().is_some() {
                word(en, "保持", "Held")
            } else {
                word(en, "暂无有效值", "No valid value")
            }
        })
    }

    pub fn status(&self, w: &Widget, i: usize, en: bool) -> Option<String> {
        let e = self.shown().get(&(w.id, i))?;
        if !e.held {
            return None;
        }
        Some(match e.feed.rows().next_back() {
            Some(row) => format!(
                "{} · #{} · {} ms",
                word(en, "保持", "Held"),
                row.seq,
                row.time_ms
            ),
            None => word(en, "暂无有效值", "No valid value").to_owned(),
        })
    }
    pub fn numbers<'a>(
        &'a self,
        w: &Widget,
        original: Option<(&'a Feed, &Card)>,
        en: bool,
    ) -> Vec<(Option<Value<'a>>, Option<String>)> {
        w.series
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let value = original.and_then(|(f, c)| {
                    let feed = self.feed(w, i, f)?;
                    if !widgets::current(feed, c) {
                        return None;
                    }
                    feed.recent_samples(c.group, &[l.field.key()], 1)
                        .pop()?
                        .values[0]
                });
                (value, self.status(w, i, en))
            })
            .collect()
    }
}
