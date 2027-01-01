use super::*;
use janus_services::{
    AppService, SessionKey, StreamBinding,
    dashboard::{Feed, Group, group},
};
use std::collections::HashMap;

/// Session-only identity and continuity fences. Never keep a Feed, a record,
/// a raw RX buffer or a display snapshot for a board that is not active.
pub(super) struct Parked {
    pub slot: Slot,
    target: Target,
    seen: u64,
    errors: u64,
    lost: bool,
    decode_error: bool,
    gh: HashMap<u8, u64>,
}

impl Parked {
    pub(super) fn acquisition_source(
        &self,
        app: &AppService,
        slot: &Slot,
    ) -> Option<janus_services::acquisition::Source> {
        let b = self.target.binding;
        if self.slot != *slot
            || !self.target.fits(slot)
            || Target::read(app, b).as_ref() != Some(&self.target)
        {
            return None;
        }
        if !self.gh.is_empty()
            && app.gh_groups(b).ok()?.iter().any(|g| {
                self.gh.get(&g.function_id).is_some_and(|rev| {
                    *rev != g.revision
                        || g.session != self.target.session
                        || g.route != self.target.route
                })
            })
        {
            return None;
        }
        Some(janus_services::acquisition::Source {
            session: self.target.session,
            binding: b,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub binding: StreamBinding,
    pub session: SessionKey,
    pub route: String,
}
impl Target {
    pub fn read(app: &AppService, binding: StreamBinding) -> Option<Self> {
        let session = app.session_key(binding.device_id)?;
        if !app
            .live_session(session)
            .is_some_and(|s| s.state == janus_services::TransportState::Open)
            || !app.binding_is_current(binding)
        {
            return None;
        }
        if binding.protocol.id == "raw" && !app.dashboard_raw_supported(binding) {
            return None;
        }
        Some(Self {
            binding,
            session,
            route: app.protocol_route(binding).ok()?,
        })
    }
    pub fn fits(&self, s: &Slot) -> bool {
        self.binding.protocol.id == s.protocol
            && s.protocol_version
                .is_none_or(|v| v == self.binding.protocol.version)
    }
}
// A pause captures the eligibility of each channel as well as its rows.
// The live catalog only appends entries until a rebind replaces Live.
struct Frozen {
    feed: Feed,
    stale: bool,
    raw_stale: bool,
    retired: Vec<Channel>,
    catalog_len: usize,
}
pub(super) struct Live {
    pub feed: Feed,
    frozen: Option<Frozen>,
    pub catalog: Vec<Card>,
    pub target: Target,
    pub invalid: bool,
    // Terminal exact-session snapshot, never a live or rebindable source.
    pub disconnected: bool,
    stale: bool,
    raw_stale: bool,
    lost: bool,
    decode_error: bool,
    retired: Vec<Channel>,
    // Revisions observed before parking can outlive their last row in L2.
    prior_gh: HashMap<u8, u64>,
}
impl Live {
    fn new(target: Target, feed: Feed) -> Self {
        Self {
            catalog: fields::collect_choices(&feed, true),
            feed,
            frozen: None,
            target,
            invalid: false,
            disconnected: false,
            stale: false,
            raw_stale: false,
            lost: false,
            decode_error: false,
            retired: vec![],
            prior_gh: HashMap::new(),
        }
    }
    pub fn active(&self, c: &Card) -> bool {
        !self.invalid && !self.retired.contains(&c.group.into())
    }
    pub fn shown(&self) -> Option<&Feed> {
        match &self.frozen {
            Some(f) => (!f.stale).then_some(&f.feed),
            None => ((!self.invalid || self.disconnected) && !self.stale).then_some(&self.feed),
        }
    }
    pub fn terminal_feed(&self) -> Option<&Feed> {
        match &self.frozen {
            Some(f) => (!f.raw_stale).then_some(&f.feed),
            None => ((!self.invalid || self.disconnected) && !self.raw_stale).then_some(&self.feed),
        }
    }
    pub fn terminal_status(&self, paused: bool) -> widgets::TerminalStatus {
        use widgets::TerminalStatus as Status;
        if self.invalid && !self.disconnected && self.frozen.is_none() {
            return Status::Missing;
        }
        if self.frozen.as_ref().map_or(self.raw_stale, |f| f.raw_stale) {
            return Status::Stale;
        }
        if self.disconnected {
            return Status::Disconnected;
        }
        if paused && self.frozen.is_some() {
            return Status::Paused;
        }
        Status::Live
    }
    /// The terminal consumes exact transport bytes, not decoded records. A
    /// parser failure or dropped numeric sample does not invalidate its RX log.
    pub fn terminal_warning(&self, en: bool, paused: bool) -> Option<&'static str> {
        use widgets::TerminalStatus as Status;
        match self.terminal_status(paused) {
            Status::Live if self.feed.raw_supported() => None,
            Status::Live => Some(word(en, "不支持原始日志", "RX log unavailable")),
            Status::Paused => Some(word(en, "暂停", "Paused")),
            Status::Stale => Some(word(en, "数据过期", "Source stale")),
            Status::Disconnected if paused => {
                Some(word(en, "暂停 · 已断开", "Paused · Disconnected"))
            }
            Status::Disconnected => Some(word(en, "已断开", "Disconnected")),
            Status::Missing => Some(word(en, "来源失效", "Source unavailable")),
        }
    }

    pub fn warning(&self, en: bool) -> Option<&'static str> {
        if self.disconnected {
            return Some(word(en, "已断开", "Disconnected"));
        }
        if self.invalid {
            return Some(word(en, "来源失效", "Source unavailable"));
        }
        if self.lost {
            return Some(word(en, "丢帧", "Frames lost"));
        }
        if self.decode_error {
            return Some(word(en, "解析错误", "Decode error"));
        }
        if !self.retired.is_empty() {
            return Some(word(en, "来源失效", "Source unavailable"));
        }
        self.stale.then(|| word(en, "来源已过期", "Source stale"))
    }
    pub fn query(&self, line: &Line, kind: Kind) -> Option<(&Feed, Card)> {
        let feed = self.shown()?;
        let (retired, catalog) = match &self.frozen {
            Some(f) => (&f.retired, self.catalog.get(..f.catalog_len)?),
            None => (&self.retired, self.catalog.as_slice()),
        };
        if retired.contains(&line.group) {
            return None;
        }
        let mut card = catalog.iter().find(|c| line.matches(c))?.clone();
        card.kind = kind;
        Some((feed, card))
    }
    pub fn projection_source(&self, line: &Line, paused: bool) -> Option<(&Feed, Group)> {
        if paused {
            let (feed, card) = self.query(line, Kind::Latest)?;
            return Some((feed, card.group));
        }
        if self.invalid && !self.disconnected || self.retired.contains(&line.group) {
            return None;
        }
        let card = self.catalog.iter().find(|c| line.matches(c))?;
        Some((&self.feed, card.group))
    }
    fn update(&mut self, service: &AppService, _editing: bool) -> bool {
        if self.invalid {
            return false;
        }
        let before = self.feed.watermark();
        let raw_before = self.feed.raw_watermark();
        if !self.feed.refresh(service) {
            // A transport ending leaves the last displayed immutable exact
            // feed available for inspection. A live binding/route change has
            // different schema meaning and must not expose retired samples.
            let same_session =
                service.session_key(self.target.binding.device_id) == Some(self.target.session);
            let route_closed = !same_session
                || service
                    .live_session(self.target.session)
                    .is_none_or(|s| s.state != janus_services::TransportState::Open);
            let known_mismatch = same_session
                && (!service.binding_is_current(self.target.binding)
                    || service
                        .protocol_route(self.target.binding)
                        .is_ok_and(|r| r != self.target.route));
            self.disconnected = route_closed && !known_mismatch;
            self.invalid = true;
            return true;
        }
        let after = self.feed.watermark();
        let raw_changed = raw_before != self.feed.raw_watermark();
        if before == after {
            return raw_changed && self.frozen.is_none();
        }
        self.decode_error |= before.1 != after.1;
        self.lost |= before.2 != after.2;
        let old = self.retired.len();
        for g in self
            .feed
            .rows()
            .rev()
            .take_while(|r| r.seq > before.0)
            .map(group)
        {
            if let Group::Gh { function, revision } = g
                && (self
                    .prior_gh
                    .get(&function)
                    .is_some_and(|old| *old != revision)
                    || self
                        .catalog
                        .iter()
                        .any(|c| Channel::from(c.group) == Channel::from(g) && c.group != g))
                && !self.retired.contains(&g.into())
            {
                self.retired.push(g.into())
            }
        }
        if self.catalog.len() < 1024 {
            for c in fields::collect_after(&self.feed, true, Some(before.0)) {
                if self.catalog.len() < 1024
                    && !self.retired.contains(&c.group.into())
                    && !self.catalog.contains(&c)
                {
                    self.catalog.push(c)
                }
            }
        }
        self.frozen.is_none()
            || old != self.retired.len()
            || before.1 != after.1
            || before.2 != after.2
    }
}
#[derive(Default)]
pub(super) struct Hub {
    pub slots: HashMap<u32, Live>,
    pub filtered: invalid::Views,
}
impl Hub {
    pub(super) fn park(&self, doc: &Board) -> HashMap<u32, Parked> {
        let mut targets = HashMap::new();
        for slot in &doc.slots {
            let Some(live) = self.slots.get(&slot.id) else {
                continue;
            };
            if live.invalid
                || live.disconnected
                || !live.retired.is_empty()
                || !live.target.fits(slot)
            {
                continue;
            }
            let (seen, errors, _) = live.feed.watermark();
            let mut gh = live.prior_gh.clone();
            for card in &live.catalog {
                if let Group::Gh { function, revision } = card.group {
                    gh.insert(function, revision);
                }
            }
            targets.insert(
                slot.id,
                Parked {
                    slot: slot.clone(),
                    target: live.target.clone(),
                    seen,
                    errors,
                    lost: live.lost,
                    decode_error: live.decode_error,
                    gh,
                },
            );
        }
        targets
    }
    pub(super) fn resume(
        &mut self,
        app: &AppService,
        doc: &Board,
        mut parked: HashMap<u32, Parked>,
    ) {
        for slot in &doc.slots {
            let Some(p) = parked.remove(&slot.id) else {
                continue;
            };
            let b = p.target.binding;
            if p.slot != *slot
                || !p.target.fits(slot)
                || Target::read(app, b).as_ref() != Some(&p.target)
                || self.slots.values().any(|live| live.target == p.target)
            {
                continue;
            }
            if !p.gh.is_empty() {
                let Ok(groups) = app.gh_groups(b) else {
                    continue;
                };
                if groups.iter().any(|g| {
                    p.gh.get(&g.function_id).is_some_and(|rev| {
                        *rev != g.revision
                            || g.session != p.target.session
                            || g.route != p.target.route
                    })
                }) {
                    continue;
                }
            }
            let Some(feed) = Feed::attach(app, b) else {
                continue;
            };
            let (seen, errors, evicted) = feed.watermark();
            if seen < p.seen || errors < p.errors {
                continue;
            }
            let mut live = Live::new(p.target, feed);
            // A freshly attached feed counts *all* previous evictions. Only
            // records after the parked cursor could have been missed here.
            live.lost = p.lost || evicted > p.seen;
            live.decode_error = p.decode_error || errors > p.errors;
            live.prior_gh = p.gh;
            self.slots.insert(slot.id, live);
        }
        self.check_expiry(doc);
        self.filtered.refresh(doc, &self.slots, true);
    }
    pub fn check_expiry(&mut self, doc: &Board) -> bool {
        let mut changed = false;
        for slot in &doc.slots {
            let Some(l) = self.slots.get_mut(&slot.id) else {
                continue;
            };
            let stale = slot.max_age_ms.is_some_and(|limit| {
                l.feed
                    .rows()
                    .next_back()
                    .and_then(|r| l.feed.host_time(r.time_ms))
                    .is_some_and(|t| t.elapsed().as_millis() >= u128::from(limit))
            });
            let raw_stale = slot.max_age_ms.is_some_and(|limit| {
                l.feed
                    .raw_last_time_ms()
                    .and_then(|ms| l.feed.host_time(ms))
                    .is_some_and(|t| t.elapsed().as_millis() >= u128::from(limit))
            });
            changed |= l.stale != stale || l.raw_stale != raw_stale;
            l.stale = stale;
            l.raw_stale = raw_stale;
        }
        changed
    }
    pub fn refresh(&mut self, service: &AppService, editing: bool) -> bool {
        let mut changed = false;
        for s in self.slots.values_mut() {
            changed |= s.update(service, editing)
        }
        changed
    }
    pub fn pause(&mut self, paused: bool) {
        self.filtered.pause(paused);
        for s in self.slots.values_mut() {
            if !paused {
                s.frozen = None;
            } else if (!s.invalid || s.disconnected) && s.frozen.is_none() {
                s.frozen = Some(Frozen {
                    feed: s.feed.clone(),
                    stale: s.stale,
                    raw_stale: s.raw_stale,
                    retired: s.retired.clone(),
                    catalog_len: s.catalog.len(),
                });
            }
        }
    }
}
impl Workspace {
    pub(super) fn attach(&mut self, app: &AppService, target: Target, slot: Option<u32>) {
        if self.busy || self.paused || !self.editing || self.recording.is_some() {
            return;
        }
        let b = target.binding;
        if Target::read(app, b).as_ref() != Some(&target) {
            return;
        }
        if let Some((&id, _)) = self
            .hub
            .slots
            .iter()
            .find(|(_, s)| !s.invalid && s.target == target)
        {
            if slot.is_none() {
                self.slot = Some(id);
                self.candidate = None;
                self.candidate_group = None;
                return;
            }
            if slot != Some(id) {
                self.error = Some(Problem::Unavailable);
                return;
            }
        }
        let Some(feed) = Feed::attach(app, b) else {
            return;
        };
        let id = if let Some(id) = slot {
            if !self.doc.slots.iter().any(|s| s.id == id && target.fits(s)) {
                return;
            }
            id
        } else {
            if self.doc.slots.len() >= 16 {
                return;
            }
            let id = self.next_slot.max(1);
            self.next_slot = id + 1;
            let mut doc = self.doc.clone();
            doc.slots.push(Slot {
                id,
                protocol: b.protocol.id.into(),
                protocol_version: Some(b.protocol.version),
                label: format!("S{id}"),
                max_age_ms: None,
            });
            if !self.commit(doc) {
                return;
            }
            id
        };
        self.projections
            .retain(|key, _| self.doc.get(*key).is_some_and(|c| !c.uses(id)));
        self.charts
            .retain_views(|key| self.doc.get(key).is_some_and(|c| !c.uses(id)));
        self.drag = None;
        self.error = None;
        if self
            .hub
            .slots
            .get(&id)
            .is_some_and(|old| old.invalid || old.disconnected || old.target != target)
        {
            self.stop_acquisition_slot(id);
        }
        self.hub.slots.insert(id, Live::new(target, feed));
        self.hub.filtered.forget(id);
        self.hub.filtered.refresh(&self.doc, &self.hub.slots, true);
        self.slot = Some(id);
        self.candidate = None;
        self.candidate_group = None;
        self.revision += 1;
    }
    #[cfg(test)]
    pub(super) fn add_field(&mut self, id: u32, target: &Target, card: &Card, append: bool) {
        self.add_field_with_unit(id, target, card, append, None)
    }
    pub(super) fn add_field_with_unit(
        &mut self,
        id: u32,
        target: &Target,
        card: &Card,
        append: bool,
        unit: Option<&str>,
    ) {
        if self.paused
            || !self.editing
            || self.busy
            || !self.hub.slots.get(&id).is_some_and(|s| {
                !s.invalid
                    && s.target == *target
                    && !s.retired.contains(&card.group.into())
                    && s.catalog.contains(card)
            })
        {
            return;
        }
        let mut doc = self.doc.clone();
        let key = if append {
            let Some(w) = self.selected.and_then(|n| doc.widget(n)) else {
                return;
            };
            let mut line = Line::new(id, card);
            if let Some(unit) = unit {
                line.unit = unit.to_owned();
            }
            if !families::append(w, line) {
                return;
            }
            let key = w.id;
            let section = w.section;
            let mut rect = w.rect;
            rect.h = rect.h.max(w.min_rows());
            if !doc.arrange(key, section, rect) {
                return;
            }
            key
        } else {
            let key = doc.append(self.section, id, card);
            if let Some(unit) = unit {
                if let Some(w) = doc.widget(key) {
                    w.series[0].unit = unit.to_owned();
                }
            }
            key
        };
        if let Some(s) = doc.sections.iter_mut().find(|s| s.id == self.section) {
            s.collapsed = false;
            if s.filter.is_some_and(|n| n != id) {
                s.filter = None
            }
        }
        if self.commit(doc) {
            self.select_widget(key)
        }
    }
}
mod shortcut;
pub(crate) use shortcut::{Pending, shortcut};
pub(super) fn names(app: &JanusApp) -> Vec<(Target, String)> {
    let captions = super::super::protocols::target_captions(app);
    let mut options = app
        .service
        .protocol_bindings()
        .into_iter()
        .filter_map(|b| {
            let target = Target::read(&app.service, b)?;
            let name = captions
                .iter()
                .find(|(a, _)| *a == b)
                .map(|(_, c)| c.render(app.language))
                .or_else(|| {
                    app.devices_ui
                        .tabs("rtt", app.language)
                        .into_iter()
                        .find(|(id, _)| *id == b.device_id)
                        .map(|(_, name)| name)
                })
                .unwrap_or_default();
            let protocol = super::super::protocols::protocol_display_name(b.protocol, app.language);
            let mut parts = vec![name, protocol.to_string(), target.route.clone()];
            parts.retain(|s| !s.is_empty());
            let label = parts.join(" · ");
            Some((target, label))
        })
        .collect::<Vec<_>>();
    distinguish_names(&mut options);
    options
}

// protocol_bindings() is ordered by connection. If captions collide, prefix
// the entire list so even a user-supplied numbered name stays unambiguous.
// These ordinals are presentation only. Selection still carries the exact Target.
fn distinguish_names(options: &mut [(Target, String)]) {
    let mut seen = std::collections::HashSet::new();
    if options
        .iter()
        .any(|(_, label)| !seen.insert(label.as_str()))
    {
        for (index, (_, label)) in options.iter_mut().enumerate() {
            *label = format!("{} · {label}", index + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    fn connect(service: &mut AppService) -> (Target, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        let binding = service
            .bind_protocol(service.stream_binding(id).unwrap(), "wave-text", 1, None)
            .unwrap();
        (Target::read(service, binding).unwrap(), peer)
    }

    // Use the production feed and inject the channel states at the catalog
    // boundary. The tests exercise pause ordering, independent of decoder timing.
    fn with_channels(run: impl FnOnce(&mut Hub, &Line, &Line)) {
        let mut service = AppService::new();
        let (target, _peer) = connect(&mut service);
        let mut w = Workspace {
            editing: true,
            ..Workspace::default()
        };
        w.attach(&service, target, None);
        let live = w.hub.slots.get_mut(&1).unwrap();
        let mut add = |function| {
            let card = Card {
                group: Group::Gh {
                    function,
                    revision: 1,
                },
                source: fields::Source::Frame,
                kind: Kind::Latest,
                span: 8,
            };
            let line = Line::new(1, &card);
            live.catalog.push(card);
            line
        };
        let (first, second) = (add(0), add(1));
        run(&mut w.hub, &first, &second);
    }

    fn visible(hub: &Hub, line: &Line) -> bool {
        hub.slots[&line.slot].query(line, Kind::Latest).is_some()
    }

    #[test]
    fn parked_board_switch_rechecks_exact_owner_and_builds_fresh_feeds() {
        use std::{
            io::Write,
            time::{Duration, Instant},
        };
        let mut app = AppService::new();
        let (left, mut tx) = connect(&mut app);
        let (right, _peer) = connect(&mut app);
        let mut w = Workspace {
            editing: true,
            ..Default::default()
        };
        w.attach(&app, left.clone(), None);
        w.attach(&app, right.clone(), None);
        let send = |app: &mut AppService, tx: &mut TcpStream, bytes: &[u8], n| {
            tx.write_all(bytes).unwrap();
            let end = Instant::now() + Duration::from_secs(5);
            while app.protocol_summary(left.binding).unwrap().records < n {
                app.pump();
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        send(&mut app, &mut tx, b"x=3\n", 1);
        w.present(&app, Instant::now(), true);
        let x = w.hub.slots[&1].catalog[0].clone();
        w.add_field(1, &left, &x, false);
        w.paused = true;
        w.hub.pause(true);
        let old = w.doc.clone();
        let mut imported = old.clone();
        imported.board_id = Uuid::new_v4();
        w.open(imported.clone());
        assert!(w.hub.slots.is_empty() && !w.paused && !w.editing);
        send(&mut app, &mut tx, &b"x=9\n".repeat(300), 301);
        let bindings = app.protocol_bindings();
        let next = w.others.remove(0);
        w.switch_open_board(next, &app);
        assert_eq!(w.doc, old);
        assert_eq!(w.hub.slots.len(), 2);
        assert_eq!(w.hub.slots[&1].target, left);
        assert_eq!(w.hub.slots[&2].target, right);
        assert!(w.hub.slots[&1].lost);
        assert_eq!(w.hub.slots[&1].shown().unwrap().watermark().0, 301);
        assert_eq!(w.hub.slots[&1].feed.rows().last().unwrap().fields[0].1, 9.);
        assert_eq!(app.protocol_bindings(), bindings);
        assert!(app.protocol_csv_status(left.binding).is_none());
        assert!(!w.paused && w.editing && !w.undo.is_empty());
        let next = w.others.remove(0);
        w.switch_open_board(next, &app);
        assert_eq!(w.doc, imported);
        assert!(w.hub.slots.is_empty());
        let rebound = app
            .bind_protocol(left.binding, "wave-text", 1, None)
            .unwrap();
        assert_ne!(rebound.generation, left.binding.generation);
        let next = w.others.remove(0);
        w.switch_open_board(next, &app);
        assert!(!w.hub.slots.contains_key(&1));
        assert_eq!(w.hub.slots[&2].target, right);
        let next = w.others.remove(0);
        w.switch_open_board(next, &app);
        app.disconnect(right.binding.device_id).unwrap();
        let next = w.others.remove(0);
        w.switch_open_board(next, &app);
        assert!(w.hub.slots.is_empty());
        assert!(Target::read(&app, rebound).is_some());
        app.disconnect(rebound.device_id).unwrap();
    }

    #[test]
    fn dashboard_shell_tabs_isolate_different_live_sources_and_same_source_layouts() {
        let mut app = AppService::new();
        let (left, _tx) = connect(&mut app);
        let (right, _peer) = connect(&mut app);
        let mut w = Workspace::default();
        w.editing = true;
        w.attach(&app, left.clone(), None);
        let a = w.shell_tabs(true).selected.unwrap();
        assert_eq!(w.hub.slots[&1].target, left);
        assert!(w.open(Board::default()));
        w.editing = true;
        w.attach(&app, right.clone(), None);
        let b = w.shell_tabs(true).selected.unwrap();
        assert_eq!(w.hub.slots[&1].target, right);
        assert_ne!(a, b);
        w.select_shell_tab(Some(a), &app);
        assert_eq!(w.hub.slots[&1].target, left);
        assert!(w.open(Board::default()));
        w.editing = true;
        w.attach(&app, left.clone(), None);
        let c = w.shell_tabs(true).selected.unwrap();
        w.select_shell_tab(Some(b), &app);
        assert_eq!(w.hub.slots[&1].target, right);
        w.select_shell_tab(Some(c), &app);
        assert_eq!(w.hub.slots[&1].target, left);
        assert!(w.finish_tab_close(a, &app, true));
        assert_eq!(w.hub.slots[&1].target, left);
        assert_eq!(w.shell_tabs(true).items.len(), 2);
        assert!(app.protocol_summary(left.binding).is_ok());
        assert!(app.protocol_summary(right.binding).is_ok());
    }

    #[test]
    fn parked_board_does_not_revive_stale_rows_or_charge_earlier_evictions() {
        use std::{
            io::Write,
            time::{Duration, Instant},
        };
        let mut app = AppService::new();
        let (target, mut tx) = connect(&mut app);
        tx.write_all(&b"x=1\n".repeat(300)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.protocol_summary(target.binding).unwrap().records < 300 {
            app.pump();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut w = Workspace {
            editing: true,
            ..Default::default()
        };
        w.attach(&app, target.clone(), None);
        w.doc.slots[0].max_age_ms = Some(1);
        let id = w.doc.board_id;
        w.open(Board::default());
        std::thread::sleep(Duration::from_millis(3));
        let i = w.others.iter().position(|v| v.board_id == id).unwrap();
        let next = w.others.remove(i);
        w.switch_open_board(next, &app);
        let live = &w.hub.slots[&1];
        assert!(live.feed.lost() > 0 && !live.lost);
        assert!(live.stale && live.shown().is_none());
        assert!(!w.parked.contains_key(&id));
        w.open(Board::default());
        let p = w.parked.get_mut(&id).unwrap().get_mut(&1).unwrap();
        p.target.route.push_str("-changed");
        let i = w.others.iter().position(|v| v.board_id == id).unwrap();
        let next = w.others.remove(i);
        w.switch_open_board(next, &app);
        assert!(w.hub.slots.is_empty());
        assert!(!w.parked.contains_key(&id));
        app.disconnect(target.binding.device_id).unwrap();
    }

    #[test]
    fn parked_board_copy_releases_runtime_and_restores_only_unchanged_slots() {
        let mut app = AppService::new();
        let (left, _a) = connect(&mut app);
        let (right, _b) = connect(&mut app);
        let mut w = Workspace {
            editing: true,
            ..Default::default()
        };
        w.attach(&app, left.clone(), None);
        w.attach(&app, right.clone(), None);
        let mut archived = w.doc.clone();
        archived.slots[1].label = "Different".into();
        w.detach_for_copy(Some(&archived));
        w.doc.board_id = Uuid::new_v4();
        assert!(w.hub.slots.is_empty());
        w.switch_open_board(archived, &app);
        assert_eq!(w.hub.slots.len(), 1);
        assert_eq!(w.hub.slots[&1].target, left);
        let copy = w.others.remove(0);
        w.switch_open_board(copy, &app);
        assert!(w.hub.slots.is_empty());
        app.disconnect(left.binding.device_id).unwrap();
        app.disconnect(right.binding.device_id).unwrap();
    }

    #[test]
    fn terminal_warning_is_independent_of_parser_diagnostics() {
        with_channels(|hub, _, _| {
            let live = hub.slots.get_mut(&1).unwrap();
            assert!(live.feed.raw_supported());
            live.decode_error = true;
            assert_eq!(live.warning(true), Some("Decode error"));
            assert_eq!(live.terminal_warning(true, false), None);
            live.lost = true;
            assert_eq!(live.warning(true), Some("Frames lost"));
            assert_eq!(live.terminal_warning(true, false), None);
            live.raw_stale = true;
            assert_eq!(live.terminal_warning(true, false), Some("Source stale"));
            live.raw_stale = false;
            live.invalid = true;
            live.disconnected = true;
            assert_eq!(live.terminal_warning(true, false), Some("Disconnected"));
        });
    }

    #[test]
    fn terminal_only_footer_does_not_hide_mixed_source_diagnostics() {
        let mut service = AppService::new();
        let (target, _peer) = connect(&mut service);
        let mut w = Workspace {
            editing: true,
            ..Workspace::default()
        };
        w.attach(&service, target, None);
        let section = w.doc.sections[0].id;
        w.doc.append_terminal(section, 1);
        w.hub.slots.get_mut(&1).unwrap().decode_error = true;
        assert!(!w.status(true).contains("Decode error"));
        let card = Card {
            group: Group::Generic,
            source: fields::Source::Frame,
            kind: Kind::Latest,
            span: 8,
        };
        w.doc.append(section, 1, &card);
        assert!(w.status(true).contains("Decode error"));
        let live = w.hub.slots.get_mut(&1).unwrap();
        live.invalid = true;
        live.disconnected = true;
        assert_eq!(w.status(true), "Disconnected · 1");
    }

    #[test]
    fn pause_never_revives_expired_or_retired_channels() {
        with_channels(|hub, first, second| {
            hub.slots
                .get_mut(&1)
                .unwrap()
                .retired
                .push(first.group.clone());
            assert!(!visible(hub, first));
            hub.pause(true);
            assert!(!visible(hub, first));
            assert!(visible(hub, second));
            hub.pause(false);
            hub.slots.get_mut(&1).unwrap().stale = true;
            assert!(!visible(hub, second));
            hub.pause(true);
            hub.slots.get_mut(&1).unwrap().stale = false;
            assert!(!visible(hub, second));
            hub.pause(false);
            assert!(visible(hub, second));
            assert!(!visible(hub, first));
        });
    }

    #[test]
    fn pause_keeps_valid_channels_until_resume_when_source_changes() {
        with_channels(|hub, first, second| {
            assert!(visible(hub, first));
            hub.pause(true);
            let live = hub.slots.get_mut(&1).unwrap();
            live.retired.push(first.group.clone());
            live.stale = true;
            assert!(live.warning(true).is_some());
            hub.pause(true);
            assert!(visible(hub, first));
            assert!(visible(hub, second));
            hub.pause(false);
            assert!(!visible(hub, first));
            assert!(!visible(hub, second));
            hub.slots.get_mut(&1).unwrap().stale = false;
            assert!(!visible(hub, first));
            assert!(visible(hub, second));
        });
    }

    #[test]
    fn filtered_cards_advance_only_new_samples_across_masked_batches() {
        use janus_services::dashboard::{Field, Value};
        use std::{
            io::Write,
            time::{Duration, Instant},
        };
        let mut app = AppService::new();
        let (target, mut tx) = connect(&mut app);
        let mut feed = Feed::attach(&app, target.binding).unwrap();
        let mut push = |bytes: &[u8], n: u64| {
            tx.write_all(bytes).unwrap();
            let end = Instant::now() + Duration::from_secs(5);
            while app.protocol_summary(target.binding).unwrap().records < n {
                app.pump();
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(feed.refresh(&app));
            feed.select_rows(Group::Generic, Field::Signal("x"), |v| {
                v == Some(Value::Number(1.))
            })
        };
        let project = |source: &Feed, prior: Option<&Feed>, expected| {
            let mut calls = 0;
            let result = source.project_values(Group::Generic, &[Field::Signal("y")], prior, |v| {
                calls += 1;
                v == Value::Number(0.)
            });
            assert_eq!(calls, expected);
            result
        };
        let (first, held) = project(&push(b"x=1,y=9\nx=1,y=0\n", 2), None, 2);
        assert!(held);
        let masked = push(b"x=0,y=8\n", 3);
        let (second, held) = project(&masked, Some(&first), 0);
        assert!(held);
        let (third, held) = project(&push(b"x=1,y=9\nx=1,y=7\n", 5), Some(&second), 2);
        assert!(!held);
        let shape = |f: &Feed| {
            f.points(Group::Generic, Field::Signal("y"))
                .map(|p| (p.seq, p.gap_before))
                .collect::<Vec<_>>()
        };
        assert_eq!(shape(&third), [(1, true), (4, true), (5, false)]);
        let (fourth, held) = project(&push(b"x=0,y=0\nx=1,y=6\n", 7), Some(&third), 1);
        assert!(!held);
        assert_eq!(
            shape(&fourth),
            [(1, true), (4, true), (5, false), (7, true)]
        );
        let (mut prev, _) = project(&push(&b"x=1,y=0\n".repeat(100), 107), Some(&fourth), 100);
        for n in [207, 307, 407] {
            let (next, held) = project(&push(&b"x=1,y=0\n".repeat(100), n), Some(&prev), 100);
            assert!(held);
            prev = next;
        }
        assert_eq!(shape(&prev), [(7, true)]);
        let (next, held) = project(&push(b"x=1,y=6\n", 408), Some(&prev), 1);
        assert!(!held);
        assert_eq!(shape(&next), [(408, true)]);
        let (after_loss, held) = project(&push(&b"x=1,y=0\n".repeat(300), 708), Some(&next), 256);
        assert!(held && after_loss.lost() > 0);
        assert!(shape(&after_loss).is_empty());
    }

    #[test]
    fn filtered_cards_keep_exact_rows_across_batches_pause_and_rebind() {
        use std::{
            io::Write,
            time::{Duration, Instant},
        };
        let mut app = AppService::new();
        let (target, mut tx) = connect(&mut app);
        let mut w = Workspace {
            editing: true,
            ..Default::default()
        };
        w.attach(&app, target.clone(), None);
        let pump = |w: &mut Workspace, app: &mut AppService, b: StreamBinding, n: u64| {
            let end = Instant::now() + Duration::from_secs(5);
            while app.protocol_summary(b).unwrap().records < n {
                app.pump();
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(2));
            }
            w.present(app, Instant::now(), true);
        };
        tx.write_all(b"x=0,y=0\n").unwrap();
        pump(&mut w, &mut app, target.binding, 1);
        let card = |name: &str| {
            w.hub.slots[&1]
                .catalog
                .iter()
                .find(|c| c.source == fields::Source::Signal(name.into()))
                .unwrap()
                .clone()
        };
        let mut x = card("x");
        let y = Line::new(1, &card("y"));
        x.kind = Kind::Latest;
        let mut b = w.doc.clone();
        let id = b.append(1, 1, &x);
        let zero = RuleSet {
            enabled: true,
            expression: "0".into(),
        };
        b.widget(id).unwrap().invalid.card = zero.clone();
        let plain = b.append(1, 1, &x);
        x.kind = Kind::NumberRows;
        let rows = b.append(1, 1, &x);
        b.widget(rows).unwrap().push_line(y.clone());
        b.widget(rows).unwrap().invalid.rows = vec![
            zero.clone(),
            RuleSet {
                enabled: true,
                expression: "[-3,0)".into(),
            },
        ];
        x.kind = Kind::Xy;
        let xy = b.append(1, 1, &x);
        b.widget(xy).unwrap().push_line(y);
        b.widget(xy).unwrap().invalid.card = zero;
        assert!(w.commit(b));
        let values = |w: &Workspace, id: u32, i: usize| {
            let c = w.doc.get(id).unwrap();
            let f = w
                .hub
                .filtered
                .feed(c, i, w.hub.slots[&1].shown().unwrap())
                .unwrap();
            f.points(Group::Generic, c.series[i].field.key())
                .map(|p| (p.seq, fields::numeric(p.value), p.gap_before))
                .collect::<Vec<_>>()
        };
        assert!(values(&w, id, 0).is_empty());
        assert_eq!(
            w.hub
                .filtered
                .status(w.doc.get(id).unwrap(), 0, true)
                .as_deref(),
            Some("No valid value")
        );
        assert_eq!(values(&w, plain, 0)[0].1, Some(0.));
        tx.write_all(b"x=72,y=8\nx=0,y=7\nx=0,y=-2\n").unwrap();
        pump(&mut w, &mut app, target.binding, 4);
        assert_eq!(values(&w, id, 0), [(2, Some(72.), true)]);
        assert_eq!(values(&w, rows, 1).last().unwrap().0, 3);
        assert_eq!(values(&w, xy, 1), [(2, Some(8.), true)]);
        w.paused = true;
        w.hub.pause(true);
        tx.write_all(b"x=73,y=0\nx=0,y=-3\n").unwrap();
        pump(&mut w, &mut app, target.binding, 6);
        assert_eq!(values(&w, id, 0), [(2, Some(72.), true)]);
        w.paused = false;
        w.hub.pause(false);
        assert_eq!(
            values(&w, id, 0),
            [(2, Some(72.), true), (5, Some(73.), true)]
        );
        assert_eq!(
            values(&w, plain, 0)
                .iter()
                .map(|p| p.1.unwrap())
                .collect::<Vec<_>>(),
            [0., 72., 0., 0., 73., 0.]
        );
        assert_eq!(values(&w, xy, 0), [(2, Some(72.), true)]);
        let row = w.doc.get(rows).unwrap();
        let cells = w
            .hub
            .filtered
            .numbers(row, Some((&w.hub.slots[&1].feed, &x)), true);
        assert_eq!(fields::numeric(cells[0].0), Some(73.));
        assert_eq!(fields::numeric(cells[1].0), Some(0.));
        assert!(cells.iter().all(|v| v.1.as_ref().unwrap().contains("#5")));
        let mut b = w.doc.clone();
        b.widget(id).unwrap().invalid.card.expression = "[-1,80]".into();
        assert!(w.commit(b));
        assert!(values(&w, id, 0).is_empty());
        w.history(false);
        assert_eq!(values(&w, id, 0).last().unwrap().1, Some(73.));
        for n in 1..=12 {
            tx.write_all(&b"x=0,y=2\n".repeat(100)).unwrap();
            pump(&mut w, &mut app, target.binding, 6 + n * 100);
        }
        assert_eq!(values(&w, id, 0).last().unwrap().1, Some(73.));
        assert_eq!(app.protocol_summary(target.binding).unwrap().records, 1206);
        for n in 1..=4 {
            tx.write_all(&b"x=0,y=-2\n".repeat(100)).unwrap();
            pump(&mut w, &mut app, target.binding, 1206 + n * 100);
        }
        let held_y = [(1206, Some(2.), true)];
        assert_eq!(values(&w, rows, 1), held_y);
        w.paused = true;
        w.hub.pause(true);
        let mut b = w.doc.clone();
        b.widget(rows).unwrap().remove_line(0);
        assert!(w.commit(b));
        assert_eq!(values(&w, rows, 0), held_y);
        w.history(false);
        assert_eq!(values(&w, rows, 1), held_y);
        w.history(true);
        assert_eq!(values(&w, rows, 0), held_y);
        w.paused = false;
        w.hub.pause(false);
        assert_eq!(values(&w, rows, 0), held_y);
        let mut b = w.doc.clone();
        b.widget(rows).unwrap().series[0].unit = "mV".into();
        assert!(w.commit(b));
        assert_eq!(values(&w, rows, 0), held_y);
        assert!(
            w.hub
                .filtered
                .status(w.doc.get(rows).unwrap(), 0, true)
                .unwrap()
                .contains("#1206")
        );
        app.disconnect(target.binding.device_id).unwrap();
        w.present(&app, Instant::now(), true);
        assert_eq!(values(&w, id, 0).last().unwrap().1, Some(73.));
        let (other, mut tx2) = connect(&mut app);
        w.attach(&app, other.clone(), Some(1));
        tx2.write_all(b"x=0,y=42\n").unwrap();
        pump(&mut w, &mut app, other.binding, 1);
        assert!(values(&w, id, 0).is_empty());
        assert_eq!(values(&w, plain, 0)[0].1, Some(0.));
    }
    #[test]
    fn filtered_equal_value_recovery_advances_sample_and_clears_held() {
        use std::{
            io::Write,
            time::{Duration, Instant},
        };
        let mut app = AppService::new();
        let (target, mut tx) = connect(&mut app);
        let root = tempfile::tempdir().unwrap();
        app.start_simple_protocol_csv(target.binding, root.path(), "Equal-value")
            .unwrap();
        let mut w = Workspace {
            editing: true,
            ..Default::default()
        };
        w.attach(&app, target.clone(), None);
        let pump = |w: &mut Workspace, app: &mut AppService, n: u64| {
            let end = Instant::now() + Duration::from_secs(5);
            while app.protocol_summary(target.binding).unwrap().records < n {
                app.pump();
                assert!(Instant::now() < end, "equal-value TCP timeout");
                std::thread::sleep(Duration::from_millis(2));
            }
            w.present(app, Instant::now(), true);
        };
        tx.write_all(b"x=42,y=1\n").unwrap();
        pump(&mut w, &mut app, 1);
        let mut x = w.hub.slots[&1]
            .catalog
            .iter()
            .find(|c| c.source == fields::Source::Signal("x".into()))
            .unwrap()
            .clone();
        x.kind = Kind::Latest;
        let mut b = w.doc.clone();
        let filtered = b.append(1, 1, &x);
        b.widget(filtered).unwrap().invalid.card = RuleSet {
            enabled: true,
            expression: "0".into(),
        };
        let plain = b.append(1, 1, &x);
        assert!(w.commit(b));
        let point = |w: &Workspace, id: u32| {
            let source = w.hub.slots[&1].shown().unwrap();
            let card = w.doc.get(id).unwrap();
            let view = w.hub.filtered.feed(card, 0, source).unwrap();
            let p = view
                .points(Group::Generic, card.series[0].field.key())
                .last()
                .unwrap();
            (p.seq, p.time_ms, fields::numeric(p.value), p.gap_before)
        };
        let first = point(&w, filtered);
        assert_eq!((first.0, first.2), (1, Some(42.)));
        assert_eq!(
            w.hub.filtered.status(w.doc.get(filtered).unwrap(), 0, true),
            None
        );

        std::thread::sleep(Duration::from_millis(20));
        tx.write_all(b"x=0,y=2\n").unwrap();
        pump(&mut w, &mut app, 2);
        assert_eq!(point(&w, filtered), first);
        let held = w
            .hub
            .filtered
            .status(w.doc.get(filtered).unwrap(), 0, true)
            .unwrap();
        assert!(held.contains("Held") && held.contains("#1"));
        assert_eq!(
            w.hub
                .filtered
                .status_short(w.doc.get(filtered).unwrap(), 0, true),
            Some("Held")
        );
        let rejected = point(&w, plain);
        assert_eq!((rejected.0, rejected.2), (2, Some(0.)));

        std::thread::sleep(Duration::from_millis(20));
        tx.write_all(b"x=42,y=3\n").unwrap();
        pump(&mut w, &mut app, 3);
        let actual = point(&w, filtered);
        assert_eq!((actual.0, actual.2, actual.3), (3, Some(42.), true));
        assert!(actual.1 > first.1);
        assert_eq!(
            w.hub.filtered.status(w.doc.get(filtered).unwrap(), 0, true),
            None
        );
        assert_eq!((point(&w, plain).0, point(&w, plain).2), (3, Some(42.)));
        assert_eq!(
            w.hub
                .filtered
                .status_short(w.doc.get(filtered).unwrap(), 0, true),
            None
        );

        // Display-only projection must not alter either the source or CSV.
        let raw = w.hub.slots[&1].feed.recent_samples(
            Group::Generic,
            &[janus_services::dashboard::Field::Signal("x")],
            3,
        );
        assert_eq!(
            raw.iter()
                .map(|r| fields::numeric(r.values[0]))
                .collect::<Vec<_>>(),
            [Some(42.), Some(0.), Some(42.)]
        );
        app.stop_protocol_csv(target.binding).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            app.pump();
            if app.protocol_csv_status(target.binding).unwrap().finished {
                break;
            }
            assert!(Instant::now() < end, "equal-value CSV timeout");
            std::thread::sleep(Duration::from_millis(2));
        }
        let status = app.protocol_csv_status(target.binding).unwrap();
        assert!(status.error.is_none() && !status.publish_failed);
        assert_eq!((status.queued, status.written, status.synced), (6, 6, 6));
        assert_eq!(status.files.len(), 1);
        let csv = std::fs::read_to_string(&status.files[0]).unwrap();
        let mut lines = csv.lines();
        assert_eq!(lines.next(), Some("TimeMs,Field,Value,Text"));
        assert_eq!(
            lines
                .map(|l| l.split_once(',').unwrap().1)
                .collect::<Vec<_>>(),
            ["x,42,", "y,1,", "x,0,", "y,2,", "x,42,", "y,3,"]
        );
        app.disconnect(target.binding.device_id).unwrap();
    }
    #[test]
    fn family_switch_retains_pinned_value_and_add_promotes_real_tcp_numeric_card() {
        use std::{
            io::Write,
            time::{Duration, Instant},
        };
        let mut app = AppService::new();
        let (target, mut tx) = connect(&mut app);
        let mut w = Workspace {
            editing: true,
            ..Default::default()
        };
        w.attach(&app, target.clone(), None);
        let pump = |w: &mut Workspace, app: &mut AppService, count: u64| {
            let end = Instant::now() + Duration::from_secs(5);
            while app.protocol_summary(target.binding).unwrap().records < count {
                app.pump();
                assert!(Instant::now() < end, "family switch TCP timeout");
                std::thread::sleep(Duration::from_millis(2));
            }
            w.present(app, Instant::now(), true);
        };
        tx.write_all(b"x=42,y=1\n").unwrap();
        pump(&mut w, &mut app, 1);
        let pick = |w: &Workspace, name: &str| {
            w.hub.slots[&1]
                .catalog
                .iter()
                .find(|c| c.source == fields::Source::Signal(name.into()))
                .unwrap()
                .clone()
        };
        let mut x = pick(&w, "x");
        x.kind = Kind::Latest;
        let y = pick(&w, "y");
        let mut b = w.doc.clone();
        let id = b.append(1, 1, &x);
        b.widget(id).unwrap().invalid.card = RuleSet {
            enabled: true,
            expression: "0".into(),
        };
        assert!(w.commit(b));
        w.selected = Some(id);
        let held = |w: &Workspace, i| {
            let card = w.doc.get(id).unwrap();
            let original = w.hub.slots[&1].shown().unwrap();
            let p = w
                .hub
                .filtered
                .feed(card, i, original)
                .unwrap()
                .points(Group::Generic, card.series[i].field.key())
                .last()
                .unwrap();
            (p.seq, fields::numeric(p.value))
        };
        for n in 1..=4 {
            tx.write_all(&b"x=0,y=2\n".repeat(100)).unwrap();
            pump(&mut w, &mut app, 1 + n * 100);
        }
        // The prior valid sample is older than the feed's bounded history.
        assert_eq!(held(&w, 0), (1, Some(42.)));
        assert_eq!(w.hub.slots[&1].feed.lost(), 0);
        let mut b = w.doc.clone();
        assert!(families::set_mode(
            b.widget(id).unwrap(),
            families::Mode::Kind(Kind::Sparkline)
        ));
        assert!(w.commit(b));
        assert_eq!(held(&w, 0), (1, Some(42.)));
        assert!(
            w.hub
                .filtered
                .status(w.doc.get(id).unwrap(), 0, true)
                .unwrap()
                .contains("#1")
        );

        // Actual Add-field command path, not merely a model fixture.
        w.add_field(1, &target, &y, true);
        let card = w.doc.get(id).unwrap();
        assert_eq!(card.kind, Kind::NumberRows);
        assert_eq!(card.series.len(), 2);
        assert!(card.rect.h >= card.min_rows());
        assert_eq!(held(&w, 0), (1, Some(42.)));
        assert_eq!(held(&w, 1), (401, Some(2.)));
        w.add_field(1, &target, &y, true);
        assert_eq!(w.doc.get(id).unwrap().series.len(), 2);
        w.history(false);
        assert_eq!(w.doc.get(id).unwrap().kind, Kind::Sparkline);
        assert_eq!(held(&w, 0), (1, Some(42.)));
        w.history(true);
        assert_eq!(w.doc.get(id).unwrap().kind, Kind::NumberRows);
        assert_eq!(held(&w, 0), (1, Some(42.)));
        tx.write_all(b"x=42,y=3\n").unwrap();
        pump(&mut w, &mut app, 402);
        assert_eq!(held(&w, 0), (402, Some(42.)));
        assert_eq!(held(&w, 1), (402, Some(3.)));
        assert!(
            w.hub
                .filtered
                .status(w.doc.get(id).unwrap(), 0, true)
                .is_none()
        );
        app.disconnect(target.binding.device_id).unwrap();
    }
    #[test]
    fn filtered_missing_rows_hold_without_synthetic_pairs_and_clear_retires_projection() {
        use std::{
            io::Write,
            time::{Duration, Instant},
        };
        let mut app = AppService::new();
        let (target, mut tx) = connect(&mut app);
        let mut w = Workspace {
            editing: true,
            ..Default::default()
        };
        w.attach(&app, target.clone(), None);
        let pump = |w: &mut Workspace, app: &mut AppService, binding: StreamBinding, count: u64| {
            let end = Instant::now() + Duration::from_secs(5);
            while app.protocol_summary(binding).unwrap().records < count {
                app.pump();
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(2));
            }
            w.present(app, Instant::now(), true);
        };
        tx.write_all(b"x=5,y=10\n").unwrap();
        pump(&mut w, &mut app, target.binding, 1);
        let card = |name: &str| {
            w.hub.slots[&1]
                .catalog
                .iter()
                .find(|c| c.source == fields::Source::Signal(name.into()))
                .unwrap()
                .clone()
        };
        let mut x = card("x");
        let y = Line::new(1, &card("y"));
        let zero = RuleSet {
            enabled: true,
            expression: "0".into(),
        };
        let mut b = w.doc.clone();
        x.kind = Kind::Latest;
        let scalar = b.append(1, 1, &x);
        b.widget(scalar).unwrap().invalid.card = zero.clone();
        x.kind = Kind::NumberRows;
        let numbers = b.append(1, 1, &x);
        b.widget(numbers).unwrap().push_line(y.clone());
        b.widget(numbers).unwrap().invalid.card = zero.clone();
        x.kind = Kind::Xy;
        let xy = b.append(1, 1, &x);
        b.widget(xy).unwrap().push_line(y);
        b.widget(xy).unwrap().invalid.card = zero.clone();
        assert!(w.commit(b));
        let items = |w: &Workspace, id: u32, i: usize| {
            let c = w.doc.get(id).unwrap();
            let source = w.hub.slots[&1].shown().unwrap();
            let view = w.hub.filtered.feed(c, i, source).unwrap();
            view.points(Group::Generic, c.series[i].field.key())
                .map(|p| (p.seq, fields::numeric(p.value), p.gap_before))
                .collect::<Vec<_>>()
        };
        // No x on row 2: hold x=5. Independent y updates to 11.
        // No y on row 3: independent x updates, XY still holds row 1.
        tx.write_all(b"y=11\nx=6\n").unwrap();
        pump(&mut w, &mut app, target.binding, 3);
        assert_eq!(items(&w, scalar, 0).last().unwrap(), &(3, Some(6.), true));
        assert_eq!(items(&w, numbers, 0).last().unwrap().1, Some(6.));
        assert_eq!(items(&w, numbers, 1).last().unwrap().1, Some(11.));
        assert_eq!(items(&w, xy, 0), [(1, Some(5.), true)]);
        assert_eq!(items(&w, xy, 1), [(1, Some(10.), true)]);
        assert!(
            w.hub
                .filtered
                .status(w.doc.get(xy).unwrap(), 0, true)
                .unwrap()
                .contains("#1")
        );
        // A complete tuple resumes with an explicit gap. The original feed
        // still contains both partial rows with no generated values.
        tx.write_all(b"x=7,y=12\n").unwrap();
        pump(&mut w, &mut app, target.binding, 4);
        assert_eq!(items(&w, xy, 0), [(1, Some(5.), true), (4, Some(7.), true)]);
        assert_eq!(
            w.hub.slots[&1].feed.recent_samples(
                Group::Generic,
                &[janus_services::dashboard::Field::Signal("x")],
                4
            )[1]
            .values[0],
            None
        );
        // Simulate a period without dashboard materialization: a single
        // batch exceeds the service's history ring. The skipped records may
        // have contained a newer valid position, so never pin pre-loss data.
        tx.write_all(&b"x=0,y=13\n".repeat(300)).unwrap();
        pump(&mut w, &mut app, target.binding, 304);
        assert!(w.hub.slots[&1].feed.lost() > 0);
        assert!(items(&w, scalar, 0).is_empty());
        assert!(items(&w, xy, 0).is_empty());
        assert_eq!(
            w.hub
                .filtered
                .status(w.doc.get(xy).unwrap(), 0, true)
                .as_deref(),
            Some("No valid value")
        );
        tx.write_all(b"x=8,y=14\n").unwrap();
        pump(&mut w, &mut app, target.binding, 305);
        assert_eq!(items(&w, xy, 0), [(305, Some(8.), true)]);
        // Clear increments the exact binding generation. The old projection
        // cannot be reused, even if a new epoch starts with identical fields.
        app.clear_plot(target.binding.device_id).unwrap();
        w.present(&app, Instant::now(), true);
        assert!(w.hub.slots[&1].invalid);
        assert!(
            w.hub
                .filtered
                .status(w.doc.get(xy).unwrap(), 0, true)
                .is_none()
        );
        let new =
            Target::read(&app, app.stream_binding(target.binding.device_id).unwrap()).unwrap();
        w.attach(&app, new.clone(), Some(1));
        tx.write_all(b"x=0,y=13\n").unwrap();
        pump(&mut w, &mut app, new.binding, 1);
        assert!(items(&w, scalar, 0).is_empty());
        assert!(items(&w, xy, 0).is_empty());
        assert_eq!(
            w.hub
                .filtered
                .status(w.doc.get(xy).unwrap(), 0, true)
                .as_deref(),
            Some("No valid value")
        );
    }
    #[test]
    fn disconnect_retains_exact_feed_but_revision_retirement_hides_it() {
        use std::{
            io::Write,
            time::{Duration, Instant},
        };
        let mut service = AppService::new();
        let (target, mut peer) = connect(&mut service);
        let (changed, mut other) = connect(&mut service);
        let mut w = Workspace {
            editing: true,
            ..Workspace::default()
        };
        w.attach(&service, target.clone(), None);
        w.attach(&service, changed.clone(), None);
        let pump = |service: &mut AppService, b: StreamBinding, count: u64| {
            let until = Instant::now() + Duration::from_secs(3);
            while service.protocol_summary(b).unwrap().records < count {
                service.pump();
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        peer.write_all(b"x=1\n").unwrap();
        other.write_all(b"x=9\n").unwrap();
        pump(&mut service, target.binding, 1);
        pump(&mut service, changed.binding, 1);
        w.hub.refresh(&service, false);
        let c = w.hub.slots[&1]
            .catalog
            .iter()
            .find(|c| c.source == fields::Source::Signal("x".into()))
            .unwrap()
            .clone();
        let line = Line::new(1, &c);
        let line_changed = Line::new(2, &c);
        assert!(visible(&w.hub, &line));
        w.hub.pause(true);
        peer.write_all(b"x=2\n").unwrap();
        pump(&mut service, target.binding, 2);
        w.hub.refresh(&service, false);
        assert_eq!(w.hub.slots[&1].shown().unwrap().watermark().0, 1);
        service.disconnect(target.binding.device_id).unwrap();
        w.hub.refresh(&service, false);
        assert!(w.hub.slots[&1].invalid && w.hub.slots[&1].disconnected);
        assert!(!w.hub.slots[&1].active(&c));
        assert_eq!(w.hub.slots[&1].warning(true), Some("Disconnected"));
        assert_eq!(w.hub.slots[&1].shown().unwrap().watermark().0, 1);
        service.unbind_protocol(changed.binding).unwrap();
        w.hub.refresh(&service, false);
        assert!(w.hub.slots[&2].invalid && !w.hub.slots[&2].disconnected);
        assert!(visible(&w.hub, &line_changed)); // frozen snapshot, not current
        w.hub.pause(false);
        assert!(!visible(&w.hub, &line_changed));
        assert_eq!(w.hub.slots[&1].shown().unwrap().watermark().0, 2);
        assert!(visible(&w.hub, &line));
        w.attach(&service, target, Some(1));
        assert!(w.hub.slots[&1].invalid);
        w.hub.slots.get_mut(&1).unwrap().stale = true;
        assert!(!visible(&w.hub, &line));
        w.hub.pause(true);
        assert!(!visible(&w.hub, &line));
    }

    #[test]
    fn raw_terminal_only_updates_pauses_and_expires_independently() {
        use std::{
            io::Write,
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut service = AppService::new();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        // Explicitly select raw; no decoder is required for the exact RX log.
        let b = service
            .unbind_protocol(service.stream_binding(id).unwrap())
            .unwrap();
        let target = Target::read(&service, b).unwrap();
        let mut w = Workspace {
            editing: true,
            ..Workspace::default()
        };
        w.attach(&service, target, None);
        let before = w.hub.slots[&1].feed.raw_watermark();
        peer.write_all(b"raw-only\0").unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while service.dashboard_raw_watermark(b) == Some(before) {
            service.pump();
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(w.hub.refresh(&service, false));
        let live = &w.hub.slots[&1];
        let mark = live.terminal_feed().unwrap().raw_watermark();
        assert_ne!(mark, before);
        assert_eq!(live.terminal_status(false), widgets::TerminalStatus::Live);
        w.hub.pause(true);
        assert_eq!(
            w.hub.slots[&1].terminal_status(true),
            widgets::TerminalStatus::Paused
        );
        service.disconnect(id).unwrap();
        w.hub.refresh(&service, false);
        let live = &w.hub.slots[&1];
        assert_eq!(
            live.terminal_status(true),
            widgets::TerminalStatus::Disconnected
        );
        assert_eq!(live.terminal_feed().unwrap().raw_watermark(), mark);
        w.hub.pause(false);
        w.doc.slots[0].max_age_ms = Some(1);
        std::thread::sleep(Duration::from_millis(3));
        assert!(w.hub.check_expiry(&w.doc));
        let live = &w.hub.slots[&1];
        assert_eq!(live.terminal_status(false), widgets::TerminalStatus::Stale);
        assert!(live.terminal_feed().is_none());
    }

    #[test]
    fn duplicate_source_names_keep_distinct_exact_targets() {
        let mut service = AppService::new();
        let (a, _left) = connect(&mut service);
        let (b, _right) = connect(&mut service);
        assert_ne!(a.session, b.session);
        let mut choices = [(a.clone(), "传感器".into()), (b.clone(), "Sensor".into())];
        distinguish_names(&mut choices);
        assert_eq!(choices[0].1, "传感器");
        assert_eq!(choices[1].1, "Sensor");
        choices[1].1 = "传感器".into();
        distinguish_names(&mut choices);
        assert_eq!(
            choices,
            [(a, "1 · 传感器".into()), (b, "2 · 传感器".into())]
        );
    }
}
