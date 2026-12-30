use super::*;
use janus_services::{
    AppService, SessionKey, StreamBinding,
    dashboard::{Feed, Group, group},
};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub binding: StreamBinding,
    pub session: SessionKey,
    pub route: String,
}
impl Target {
    pub fn read(app: &AppService, binding: StreamBinding) -> Option<Self> {
        if binding.protocol.id == "raw" {
            return None;
        }
        let session = app.session_key(binding.device_id)?;
        if !app
            .live_session(session)
            .is_some_and(|s| s.state == janus_services::TransportState::Open)
            || app.stream_binding(binding.device_id).ok() != Some(binding)
        {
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
    retired: Vec<Channel>,
    catalog_len: usize,
}
pub(super) struct Live {
    pub feed: Feed,
    frozen: Option<Frozen>,
    pub catalog: Vec<Card>,
    pub target: Target,
    pub invalid: bool,
    stale: bool,
    lost: bool,
    decode_error: bool,
    retired: Vec<Channel>,
}
impl Live {
    pub fn active(&self, c: &Card) -> bool {
        !self.invalid && !self.retired.contains(&c.group.into())
    }
    pub fn shown(&self) -> Option<&Feed> {
        match &self.frozen {
            Some(f) => (!f.stale).then_some(&f.feed),
            None => (!self.invalid && !self.stale).then_some(&self.feed),
        }
    }
    pub fn warning(&self, en: bool) -> Option<&'static str> {
        if self.invalid {
            return Some(word(en, "已断开", "Disconnected"));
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
    fn update(&mut self, service: &AppService, _editing: bool) -> bool {
        if self.invalid {
            return false;
        }
        let before = self.feed.watermark();
        if !self.feed.refresh(service) {
            self.invalid = true;
            return true;
        }
        let after = self.feed.watermark();
        if before == after {
            return false;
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
            if matches!(g, Group::Gh { .. })
                && self
                    .catalog
                    .iter()
                    .any(|c| Channel::from(c.group) == Channel::from(g) && c.group != g)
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
}
impl Hub {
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
            changed |= l.stale != stale;
            l.stale = stale;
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
        for s in self.slots.values_mut() {
            if !paused {
                s.frozen = None;
            } else if !s.invalid && s.frozen.is_none() {
                s.frozen = Some(Frozen {
                    feed: s.feed.clone(),
                    stale: s.stale,
                    retired: s.retired.clone(),
                    catalog_len: s.catalog.len(),
                });
            }
        }
    }
}
impl Workspace {
    pub(super) fn attach(&mut self, app: &AppService, target: Target, slot: Option<u32>) {
        if self.busy || self.paused || !self.editing {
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
        let catalog = fields::collect_choices(&feed, true);
        self.projections
            .retain(|key, _| self.doc.get(*key).is_some_and(|c| !c.uses(id)));
        self.charts
            .retain_views(|key| self.doc.get(key).is_some_and(|c| !c.uses(id)));
        self.drag = None;
        self.error = None;
        self.hub.slots.insert(
            id,
            Live {
                feed,
                frozen: None,
                catalog,
                target,
                invalid: false,
                stale: false,
                lost: false,
                decode_error: false,
                retired: vec![],
            },
        );
        self.slot = Some(id);
        self.candidate = None;
        self.candidate_group = None;
        self.revision += 1;
    }
    pub(super) fn add_field(&mut self, id: u32, target: &Target, card: &Card, append: bool) {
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
            let line = Line::new(id, card);
            if !w.accepts_line(&line) {
                return;
            }
            w.series.push(line);
            w.id
        } else {
            doc.append(self.section, id, card)
        };
        if let Some(s) = doc.sections.iter_mut().find(|s| s.id == self.section) {
            s.collapsed = false;
            if s.filter.is_some_and(|n| n != id) {
                s.filter = None
            }
        }
        if self.commit(doc) {
            self.selected = Some(key)
        }
    }
}
pub(crate) fn shortcut(app: &JanusApp, b: StreamBinding, cx: &Context<JanusApp>) -> Option<Button> {
    let target = Target::read(&app.service, b)?;
    let label = word(
        app.language == Language::English,
        "添加到仪表盘",
        "Add to dashboard",
    );
    Some(
        ui::regular_button(Button::new("board-from-protocol"))
            .label(label)
            .disabled(app.dashboard.busy || app.dashboard.paused)
            .on_click(JanusApp::window_listener(cx, move |a, _, _, cx| {
                if Target::read(&a.service, b).as_ref() != Some(&target)
                    || a.dashboard.busy
                    || a.dashboard.paused
                {
                    return;
                }
                a.goto(crate::Route::Dashboard);
                let w = &mut a.dashboard;
                w.editing = true;
                w.left = true;
                w.last_right = false;
                if w.section == 0 {
                    w.section = w.doc.sections[0].id
                }
                w.attach(&a.service, target.clone(), None);
                cx.notify()
            })),
    )
}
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
