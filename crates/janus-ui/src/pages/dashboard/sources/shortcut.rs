//! A protocol shortcut holds a bounded, read-only candidate. No slot, file,
//! or undo entry is created until the user chooses a field and confirms.
use super::super::super::choice::select;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Owner {
    board: Uuid,
    revision: u64,
    section: u32,
    intent: Uuid,
}

pub(crate) struct Pending {
    id: Uuid,
    tab: u64,
    live: Live,
    field: Option<Card>,
}

impl Pending {
    fn read(app: &AppService, tab: u64, target: Target) -> Option<Self> {
        if Target::read(app, target.binding).as_ref() != Some(&target) {
            return None;
        }
        let feed = Feed::attach(app, target.binding)?;
        Some(Self {
            id: Uuid::new_v4(),
            tab,
            live: Live::new(target, feed),
            field: None,
        })
    }

    fn owner(&self, w: &Workspace) -> Owner {
        Owner {
            board: w.doc.board_id,
            revision: w.revision,
            section: w.section,
            intent: self.id,
        }
    }

    pub(in super::super) fn origin(&self) -> (u64, StreamBinding) {
        (self.tab, self.live.target.binding)
    }

    pub(in super::super) fn refresh(&mut self, app: &AppService, origin_open: bool) -> bool {
        let before = self.live.catalog.len();
        let invalid = self.live.invalid;
        let had_field = self.field.is_some();
        let retired = self.live.retired.len();
        // A tab close is permanent for this intent even if the same device or
        // caption reappears. A new shortcut must capture its own exact lease.
        if !origin_open {
            self.live.invalid = true;
        } else {
            self.live.update(app, true);
        }
        if self.field.as_ref().is_some_and(|c| !self.live.active(c)) {
            self.field = None;
        }
        invalid != self.live.invalid
            || before != self.live.catalog.len()
            || retired != self.live.retired.len()
            || had_field != self.field.is_some()
    }

    pub fn panel(&self, app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
        let w = &app.dashboard;
        let en = app.language == Language::English;
        let owner = self.owner(w);
        let (tab, binding) = self.origin();
        let valid = app.dashboard_origin_open(tab, binding) && !self.live.invalid;
        let caption = names(app)
            .into_iter()
            .find(|(key, _)| *key == self.live.target)
            .map(|(_, name)| name)
            .unwrap_or_else(|| word(en, "来源失效", "Source unavailable").into());
        let selected = self.field.clone().filter(|c| self.live.active(c));
        let enabled = valid && selected.is_some() && !w.paused && !w.busy;
        let options = self
            .live
            .catalog
            .iter()
            .filter(|c| valid && self.live.active(c))
            .map(|c| (c.clone(), c.label()))
            .collect();
        let sections = w
            .doc
            .sections
            .iter()
            .enumerate()
            .map(|(index, s)| {
                (
                    s.id,
                    if s.title.is_empty() {
                        format!("{} {}", word(en, "分区", "Section"), index + 1)
                    } else {
                        format!("{} · {}", index + 1, s.title)
                    },
                )
            })
            .collect();
        stack()
            .child(ui::section_label(
                &t,
                word(en, "添加到仪表盘", "Add to dashboard"),
            ))
            .child(div().w_full().child(caption))
            .child(ui::section_label(
                &t,
                word(en, "目标仪表盘", "Destination dashboard"),
            ))
            .child(div().w_full().child(w.doc.label(en)))
            .child(select(
                "board-intent-section",
                word(en, "分区", "Section"),
                word(en, "分区", "Section"),
                Some(w.section),
                sections,
                move |a, section, _, cx| {
                    let w = &mut a.dashboard;
                    if !w.busy
                        && w.pending_add.as_ref().is_some_and(|p| p.owner(w) == owner)
                        && w.doc.sections.iter().any(|s| s.id == section)
                    {
                        w.section = section;
                        cx.notify();
                    }
                },
                cx,
            ))
            .child(select(
                "board-intent-field",
                word(en, "字段", "Field"),
                word(en, "字段", "Field"),
                selected.clone(),
                options,
                move |a, c, _, cx| {
                    if !a.dashboard_origin_open(tab, binding) {
                        return;
                    }
                    let w = &mut a.dashboard;
                    if !w.busy
                        && w.pending_add.as_ref().is_some_and(|p| p.owner(w) == owner)
                        && let Some(p) = &mut w.pending_add
                        && p.live.active(&c)
                        && p.live.catalog.contains(&c)
                    {
                        p.field = Some(c);
                        cx.notify();
                    }
                },
                cx,
            ))
            .when(!valid, |r| {
                r.child(word(
                    en,
                    "来源失效，请重新打开协议标签",
                    "Source unavailable; reopen the protocol tab",
                ))
            })
            .child(
                ui::regular_button(Button::new("board-intent-add"))
                    .label(word(en, "添加卡片", "Add widget"))
                    .disabled(!enabled)
                    .on_click(cx.listener(move |a, _, _, cx| {
                        let origin_open = a.dashboard_origin_open(tab, binding);
                        let w = &mut a.dashboard;
                        if w.pending_add
                            .as_ref()
                            .is_some_and(|p| p.owner(w) == owner && p.field == selected)
                        {
                            w.confirm_add(&a.service, origin_open);
                            cx.notify();
                        }
                    })),
            )
            .child(action(
                "board-intent-cancel",
                word(en, "取消", "Cancel"),
                cx,
                move |w| {
                    if w.pending_add.as_ref().is_some_and(|p| p.owner(w) == owner) {
                        w.pending_add = None;
                    }
                },
            ))
    }
}

impl Workspace {
    pub(in super::super) fn begin_add(&mut self, pending: Pending) {
        if self.recording.is_some() {
            self.error = Some(Problem::Unavailable);
            return;
        }
        self.register_active_tab();
        self.cancel_drag();
        self.editing = true;
        self.left = true;
        self.last_right = false;
        self.enlarged = None;
        if !self.doc.sections.iter().any(|s| s.id == self.section) {
            self.section = self.doc.sections[0].id;
        }
        self.pending_add = Some(pending);
    }

    fn confirm_add(&mut self, app: &AppService, origin_open: bool) {
        if self.busy
            || self.paused
            || !self.editing
            || self.recording.is_some()
            || self.doc.widgets.len() >= 64
        {
            return;
        }
        let Some(p) = &mut self.pending_add else {
            return;
        };
        p.refresh(app, origin_open);
        let Some(card) = p
            .field
            .clone()
            .filter(|c| p.live.active(c) && p.live.catalog.contains(c))
        else {
            return;
        };
        let target = &p.live.target;
        let b = target.binding;
        let unit = match &card.source {
            fields::Source::Signal(key)
                if matches!(card.group, janus_services::dashboard::Group::Gatt { .. }) =>
            {
                app.protocol_field_unit(b, key)
            }
            _ => None,
        };
        if Target::read(app, b).as_ref() != Some(target) {
            return;
        }
        let existing = self
            .hub
            .slots
            .iter()
            .find(|(_, l)| l.target == *target && !l.invalid)
            .map(|(id, _)| *id);
        if let Some(slot) = existing {
            let target = target.clone();
            // The candidate can be ahead of the active board's UI refresh.
            // Check its existing source against current service data first.
            if let Some(live) = self.hub.slots.get_mut(&slot) {
                live.update(app, true);
            }
            let before = self.revision;
            self.add_field_with_unit(slot, &target, &card, false, unit);
            if before != self.revision {
                self.pending_add = None;
                self.slot = Some(slot);
                self.candidate = None;
                self.candidate_group = None;
            }
            return;
        }
        if self.doc.slots.len() >= 16 {
            return;
        }
        let id = self.next_slot.max(1);
        let mut doc = self.doc.clone();
        doc.slots.push(Slot {
            id,
            protocol: b.protocol.id.into(),
            protocol_version: Some(b.protocol.version),
            label: format!("S{id}"),
            max_age_ms: None,
        });
        let key = doc.append(self.section, id, &card);
        if let Some(unit) = unit {
            if let Some(w) = doc.widget(key) {
                w.series[0].unit = unit.to_owned();
            }
        }
        let Some(section) = doc.sections.iter_mut().find(|s| s.id == self.section) else {
            return;
        };
        section.collapsed = false;
        section.filter = None;
        if self.commit(doc) {
            let pending = self.pending_add.take().unwrap();
            self.next_slot = id + 1;
            self.hub.slots.insert(id, pending.live);
            self.hub.filtered.refresh(&self.doc, &self.hub.slots, true);
            self.slot = Some(id);
            self.candidate = None;
            self.candidate_group = None;
            self.select_widget(key);
        }
    }
}

pub(crate) fn shortcut(
    app: &JanusApp,
    tab: u64,
    b: StreamBinding,
    cx: &Context<JanusApp>,
) -> Option<Button> {
    let target = Target::read(&app.service, b)?;
    Some(
        ui::regular_button(Button::new("board-from-protocol"))
            .label(word(
                app.language == Language::English,
                "添加到仪表盘",
                "Add to dashboard",
            ))
            .disabled(app.dashboard.busy || app.dashboard.paused)
            .on_click(JanusApp::window_listener(cx, move |a, _, _, cx| {
                if a.dashboard.busy || a.dashboard.paused || !a.dashboard_origin_open(tab, b) {
                    return;
                }
                let Some(p) = Pending::read(&a.service, tab, target.clone()) else {
                    return;
                };
                a.goto(crate::Route::Dashboard);
                a.dashboard.begin_add(p);
                cx.notify();
            })),
    )
}

#[test]
fn shortcut_cancellation_stale_source_and_one_step_undo() {
    use std::{
        io::Write,
        net::TcpListener,
        time::{Duration, Instant},
    };
    let mut app = AppService::new();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let binding = app
        .bind_protocol(app.stream_binding(id).unwrap(), "wave-text", 1, None)
        .unwrap();
    let target = Target::read(&app, binding).unwrap();
    peer.write_all(b"rpm=1200\n").unwrap();
    let end = Instant::now() + Duration::from_secs(3);
    while app.protocol_summary(binding).unwrap().records == 0 {
        app.pump();
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(2));
    }
    let select = |app: &AppService| {
        let mut p = Pending::read(app, 42, target.clone()).unwrap();
        p.field = Some(p.live.catalog[0].clone());
        p
    };
    let mut w = Workspace::default();
    let before = w.doc.clone();
    w.begin_add(select(&app));
    w.finish_edit();
    assert_eq!(w.doc, before);
    assert!(!w.dirty && w.hub.slots.is_empty() && w.pending_add.is_none());

    // A distinct intent invalidates old click handlers, even on the same
    // board, section, origin tab and revision without a document mutation.
    w.begin_add(select(&app));
    let owner = w.pending_add.as_ref().unwrap().owner(&w);
    w.begin_add(select(&app));
    assert_ne!(owner, w.pending_add.as_ref().unwrap().owner(&w));

    // Closing the origin tab invalidates this intent even before its device
    // disconnects. A later identical-looking open cannot reuse it.
    w.confirm_add(&app, false);
    w.confirm_add(&app, true);
    assert_eq!(w.doc, before);
    assert!(!w.dirty && w.undo.is_empty() && w.hub.slots.is_empty());

    w.begin_add(select(&app));
    w.confirm_add(&app, true);
    assert_eq!(
        (w.doc.slots.len(), w.doc.widgets.len(), w.undo.len()),
        (1, 1, 1)
    );
    w.begin_add(select(&app));
    w.confirm_add(&app, true);
    assert_eq!(
        (w.doc.slots.len(), w.doc.widgets.len(), w.undo.len()),
        (1, 2, 2)
    );
    w.history(false);
    w.history(false);
    assert_eq!(w.doc, before);
    assert!(w.hub.slots.is_empty());

    // Destination switch preserves only the pending intent and discards no
    // board data on cancel. Confirm targets the newly chosen board/section.
    let other = Board {
        name: "Other".into(),
        ..Board::default()
    };
    w.begin_add(select(&app));
    w.others.push(other.clone());
    let carry = w.pending_add.take().unwrap();
    let destination = w.others.pop().unwrap();
    w.switch_open_board(destination, &app);
    w.begin_add(carry);
    w.finish_edit();
    assert_eq!(w.doc, other);
    assert!(w.hub.slots.is_empty() && w.undo.is_empty());

    w.begin_add(select(&app));
    w.confirm_add(&app, true);
    assert_eq!(w.doc.board_id, other.board_id);
    assert_eq!(
        (w.doc.slots.len(), w.doc.widgets.len(), w.undo.len()),
        (1, 1, 1)
    );
    w.history(false);
    assert_eq!(w.doc, other);
    w.begin_add(select(&app));
    app.unbind_protocol(binding).unwrap();
    w.confirm_add(&app, true);
    assert_eq!(w.doc, other);
    assert!(w.hub.slots.is_empty());
}
