//! Bound projections are indexed by card and (only for independent displays)
//! input. No decoded value is written back or converted into a synthetic row.
use super::*;
use invalid_rules::Compiled;
use janus_services::{
    ProtocolRecord,
    dashboard::{Feed, Group, Value},
};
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

// Exact values displayed by the heatmap renderer, not inferred channels.
// Keep its bounded family identity, and first duplicate (even a missing/
// nonfinite first value) rather than accidentally accepting a second copy.
// The projection/filter already owns the exact source slot and group.
pub(super) fn heatmap_values(
    source: &fields::Source,
    row: &ProtocolRecord,
) -> impl Iterator<Item = (usize, f64)> {
    let mut values = [None; 32];
    if let Some((family, _)) = source.channels() {
        if matches!(source, fields::Source::Algo(_)) {
            if let Some(sample) = row.rpc.as_ref() {
                for (i, n) in sample.algo.iter().take(values.len()).enumerate() {
                    values[i] = Some(f64::from(*n));
                }
            }
        } else {
            for (key, n) in &row.fields {
                if let Some((name, i)) = fields::channel(key)
                    && name == family
                    && values[i].is_none()
                {
                    values[i] = Some(*n);
                }
            }
        }
    }
    values
        .into_iter()
        .enumerate()
        .filter_map(|(i, v)| v.map(|n| (i, n)))
}

fn heatmap_rejects(source: &fields::Source, row: &ProtocolRecord, rules: &[Compiled]) -> bool {
    let mut present = false;
    for (_, n) in heatmap_values(source, row).filter(|(_, n)| n.is_finite()) {
        present = true;
        if rules.iter().any(|r| r.matches(Value::Number(n))) {
            return true;
        }
    }
    // A column without any actual finite family value cannot replace a
    // previously accepted column. Missing optional indices alone do not reject.
    !present
}
fn independent(w: &Widget) -> bool {
    matches!(w.kind, Kind::Trend | Kind::NumberRows)
}
// Units and axis assignments do not change which samples were accepted.
fn same_field(a: &Line, b: &Line) -> bool {
    a.slot == b.slot && a.group == b.group && a.field == b.field
}
fn same_fields(a: &[Line], b: &[Line]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_field(x, y))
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
        if edited {
            Self::remap(&mut self.live, doc);
        }
        Self::update(&mut self.live, doc, slots, None, false);
        if edited && let Some(view) = &mut self.frozen {
            Self::remap(view, doc);
            Self::update(view, doc, slots, None, true);
        }
    }
    pub(super) fn refresh_recording(&mut self, doc: &Board, replay: &replay::Runtime) {
        // Playback pause already owns a frozen display window. Do not retain
        // another copy or mix the invalid-filter cache with parked live slots.
        self.frozen = None;
        Self::update(&mut self.live, doc, &HashMap::new(), Some(replay), false);
    }
    // Reindex before pruning. A surviving row may be holding the only Arc
    // left for an accepted sample that has aged out of the protocol ring.
    // Board validation forbids duplicate signal identities within a widget.
    fn remap(entries: &mut Projections, doc: &Board) {
        *entries = entries
            .drain()
            .filter_map(|((id, i), entry)| {
                let widget = doc.get(id)?;
                let index = if independent(widget) && entry.lines.len() == 1 {
                    widget
                        .series
                        .iter()
                        .position(|line| same_field(line, &entry.lines[0]))?
                } else {
                    i
                };
                Some(((id, index), entry))
            })
            .collect();
    }
    fn update(
        entries: &mut Projections,
        doc: &Board,
        slots: &HashMap<u32, Live>,
        replay: Option<&replay::Runtime>,
        paused: bool,
    ) {
        entries.retain(|&(id, i), _| {
            doc.get(id)
                .is_some_and(|w| i < w.series.len() && (i == 0 || independent(w)) && enabled(w, i))
        });
        let mut masks = HashMap::new();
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
                let source = match replay {
                    Some(r) => lines
                        .iter()
                        .find_map(|l| r.query(l, w.kind).map(|(f, c)| (f, c.group))),
                    None => slots.get(&line.slot).and_then(|live| {
                        lines.iter().find_map(|l| live.projection_source(l, paused))
                    }),
                };
                let Some((feed, group)) = source else {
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
                let old = entries.get_mut(&key).filter(|e| {
                    e.group == group
                        && e.kind == families::family(w.kind)
                        && e.feed.same_origin(feed)
                        && same_fields(&e.lines, lines)
                        && e.mask.as_ref() == mask
                        && e.card == w.invalid.card
                        && row.map_or(e.row.is_empty(), |r| r == &e.row)
                });
                if old.as_ref().is_some_and(|e| e.seen == seen) {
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
                // Each section has at most one rule for one exact slot/group.
                let source = match mask {
                    Some(rule) => &*masks
                        .entry(w.section)
                        .or_insert_with(|| query::section_feed(feed, group, rule)),
                    None => feed,
                };
                if let Some(e) = old {
                    let rules = &e.rules;
                    e.held = if w.kind == Kind::Heatmap {
                        e.feed.advance_record_projection(source, group, |row| {
                            heatmap_rejects(&line.field, row, rules)
                        })
                    } else {
                        e.feed.advance_projection(source, group, &keys, |v| {
                            rules.iter().any(|r| r.matches(v))
                        })
                    };
                    e.seen = seen;
                } else {
                    let rules = w
                        .invalid
                        .card
                        .compile()
                        .into_iter()
                        .chain(row.and_then(RuleSet::compile))
                        .collect::<Vec<_>>();
                    let (view, held) = if w.kind == Kind::Heatmap {
                        source.project_records(group, None, |row| {
                            heatmap_rejects(&line.field, row, &rules)
                        })
                    } else {
                        source.project_values(group, &keys, None, |v| {
                            rules.iter().any(|r| r.matches(v))
                        })
                    };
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
            && same_fields(&entry.lines, lines)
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

#[cfg(test)]
mod tests {
    use super::*;
    use janus_services::{
        AppService, ProtocolConfig,
        dashboard::Field,
        line_rules::{LineField, LineKind, LineRule, LineSource},
    };
    use std::{
        io::Write,
        net::TcpListener,
        time::{Duration, Instant},
    };

    #[test]
    fn heatmap_family_uses_first_actual_cell_and_distinguishes_rpc_algo() {
        let mut row = ProtocolRecord {
            rpc: None,
            gh: None,
            metadata: vec![("temp[3]".into(), 0.)],
            seq: 1,
            time_ms: 0,
            route: String::new(),
            text: vec![("temp[4]".into(), "0".into())],
            fields: vec![
                ("temp[0]".into(), f64::NAN),
                ("temp[0]".into(), 0.), // hidden duplicate, not a displayed value
                ("temp[1]".into(), 7.),
                ("temp[32]".into(), 0.),
                ("temp[01]".into(), 0.),
                ("other[0]".into(), 0.),
                ("algo[0]".into(), 0.),
            ],
        };
        let rule = RuleSet {
            enabled: true,
            expression: "0".into(),
        }
        .compile()
        .unwrap();
        let rules = [rule];
        let source = fields::Source::Signal("temp[0]".into());
        let present = heatmap_values(&source, &row).collect::<Vec<_>>();
        assert_eq!(present.len(), 2);
        assert!(present[0].1.is_nan());
        assert_eq!(present[1], (1, 7.));
        assert!(!heatmap_rejects(&source, &row, &rules));
        row.fields.push(("temp[2]".into(), 0.));
        assert!(heatmap_rejects(&source, &row, &rules));

        // Projected signal aliases named algo and real RPC algorithm words
        // are separate families even when their textual names look identical.
        row.rpc = Some(std::sync::Arc::new(Default::default()));
        std::sync::Arc::get_mut(row.rpc.as_mut().unwrap())
            .unwrap()
            .algo = vec![5, 8];
        let algo = fields::Source::Algo(0);
        assert_eq!(
            heatmap_values(&algo, &row).collect::<Vec<_>>(),
            [(0, 5.), (1, 8.)]
        );
        assert!(!heatmap_rejects(&algo, &row, &rules));
        assert!(heatmap_rejects(
            &fields::Source::Signal("algo[0]".into()),
            &row,
            &rules
        ));
        std::sync::Arc::get_mut(row.rpc.as_mut().unwrap())
            .unwrap()
            .algo[1] = 0;
        assert!(heatmap_rejects(&algo, &row, &rules));
    }
    #[test]
    fn heatmap_invalid_rules_apply_to_present_family_not_only_anchor() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut app = AppService::new();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let binding = app
            .bind_protocol_config(
                app.stream_binding(id).unwrap(),
                ProtocolConfig {
                    id: "line-delimited".into(),
                    version: 1,
                    line: Some(LineRule::Delimited {
                        delimiter: ",".into(),
                        fields: ["temp[0]", "temp[1]", "other[0]"]
                            .into_iter()
                            .enumerate()
                            .map(|(i, alias)| LineField {
                                source: LineSource::Column(i),
                                alias: alias.into(),
                                kind: LineKind::Number,
                            })
                            .collect(),
                    }),
                },
            )
            .unwrap();
        let target = sources::Target::read(&app, binding).unwrap();
        let mut w = Workspace {
            editing: true,
            ..Default::default()
        };
        w.attach(&app, target, None);
        let push = |w: &mut Workspace,
                    app: &mut AppService,
                    peer: &mut std::net::TcpStream,
                    bytes: &[u8],
                    count: u64| {
            peer.write_all(bytes).unwrap();
            let end = Instant::now() + Duration::from_secs(5);
            while app.protocol_summary(binding).unwrap().records < count {
                app.pump();
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(2));
            }
            w.present(app, Instant::now(), true);
        };
        push(&mut w, &mut app, &mut peer, b"5,9,0\n", 1);
        let mut card = w.hub.slots[&1]
            .catalog
            .iter()
            .find(|c| c.source == fields::Source::Signal("temp[0]".into()))
            .unwrap()
            .clone();
        card.kind = Kind::Heatmap;
        let mut b = w.doc.clone();
        let widget = b.append(1, 1, &card);
        b.widget(widget).unwrap().invalid.card = RuleSet {
            enabled: true,
            expression: "0".into(),
        };
        assert!(w.commit(b));
        let rows = |w: &Workspace| {
            let c = w.doc.get(widget).unwrap();
            let original = w.hub.slots[&1].shown().unwrap();
            let view = w.hub.filtered.feed(c, 0, original).unwrap();
            view.recent_samples(
                Group::Generic,
                &[Field::Signal("temp[0]"), Field::Signal("temp[1]")],
                128,
            )
            .into_iter()
            .map(|r| {
                (
                    r.seq,
                    r.values
                        .iter()
                        .map(|v| fields::numeric(*v))
                        .collect::<Vec<_>>(),
                    r.gap_before,
                )
            })
            .collect::<Vec<_>>()
        };
        // Unrelated zero not an invalid heatmap value.
        assert_eq!(rows(&w), [(1, vec![Some(5.), Some(9.)], true)]);
        // Same anchor value, invalid sibling: reject the entire column.
        push(&mut w, &mut app, &mut peer, b"5,0,4\n", 2);
        assert_eq!(rows(&w), [(1, vec![Some(5.), Some(9.)], true)]);
        assert_eq!(
            w.hub
                .filtered
                .status_short(w.doc.get(widget).unwrap(), 0, true),
            Some("Held")
        );
        // Optional anchor missing, sibling valid; no fabricated zero.
        push(&mut w, &mut app, &mut peer, b"ld,9,0\n", 3);
        assert_eq!(rows(&w).last(), Some(&(3, vec![None, Some(9.)], true)));
        // Optional sibling missing, same-family anchor valid.
        push(&mut w, &mut app, &mut peer, b"5,ld,0\n", 4);
        assert_eq!(rows(&w).last(), Some(&(4, vec![Some(5.), None], false)));
        // No actual family value: do not replace last valid column.
        push(&mut w, &mut app, &mut peer, b"ld,ld,1\n", 5);
        assert_eq!(rows(&w).last(), Some(&(4, vec![Some(5.), None], false)));
        // Same value after invalid data is a new accepted record and a gap.
        push(&mut w, &mut app, &mut peer, b"5,ld,0\n", 6);
        assert_eq!(rows(&w).last(), Some(&(6, vec![Some(5.), None], true)));
        assert_eq!(
            rows(&w).iter().map(|p| p.0).collect::<Vec<_>>(),
            [1, 3, 4, 6]
        );
        assert_eq!(
            w.hub.slots[&1]
                .shown()
                .unwrap()
                .rows()
                .map(|r| r.seq)
                .collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6]
        );
        app.disconnect(id).unwrap();
    }
}
