use super::super::choice::{select, select_with_menu_width};
use super::*;
use gpui_kit::{
    App, AppContext, RenderOnce, WeakEntity, base::input::InputState,
    component::button::ButtonVariants,
};

// Unknown or conflicting units require a deliberate choice. Changing axis
// groups never rescales samples or changes the user's unit strings.
fn axis_review(lines: &[Line], index: usize) -> Option<String> {
    let selected = lines.get(index)?;
    let group = selected.axis?;
    let members = lines
        .iter()
        .filter(|l| l.axis == Some(group))
        .collect::<Vec<_>>();
    if members.len() < 2
        || (!selected.unit.trim().is_empty()
            && members
                .iter()
                .all(|l| l.unit.trim() == selected.unit.trim()))
    {
        return None;
    }
    Some(
        members
            .iter()
            .map(|l| {
                if l.unit.trim().is_empty() {
                    format!("{} [—]", l.caption())
                } else {
                    l.caption()
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
#[test]
fn sharing_requires_review_for_unknown_or_mixed_units_only() {
    let mut lines = [1, 2, 3].map(|slot| Line {
        slot,
        group: Channel::Generic,
        field: fields::Source::Signal("CH1".into()),
        axis: None,
        unit: String::new(),
    });
    lines[0].axis = Some(0);
    assert!(axis_review(&lines, 0).is_none());
    lines[1].axis = Some(0);
    assert!(axis_review(&lines, 1).unwrap().contains("[—]"));
    lines[0].unit = "V".into();
    lines[1].unit = "mV".into();
    assert!(axis_review(&lines, 1).unwrap().contains("[mV]"));
    lines[1].unit = "V".into();
    assert!(axis_review(&lines, 1).is_none());
    lines[1].axis = None;
    assert!(axis_review(&lines, 1).is_none());
}
fn tr(app: &JanusApp) -> impl Fn(&'static str, &'static str) -> &'static str + use<> {
    let en = app.language == Language::English;
    move |z, e| word(en, z, e)
}
// The open-library picker uses exact UUID values, including when multiple
// copies share an identical display title. Prefix duplicates so the identity
// remains visible even if a very long title is ellipsized.
fn board_picker(b: &Workspace, en: bool) -> (Option<Uuid>, Vec<(Uuid, String)>) {
    let selected = b.tabs.id(b.doc.board_id).map(|_| b.doc.board_id);
    if !b.can_switch_tabs() {
        return (selected, Vec::new());
    }
    let mut boards = std::iter::once(&b.doc)
        .chain(&b.others)
        .filter(|v| v.board_id != b.doc.board_id || selected.is_some())
        .map(|v| (v.board_id, v.label(en)))
        .collect::<Vec<_>>();
    boards.sort_by_key(|(id, _)| *id);
    let mut counts = HashMap::new();
    for (_, title) in &boards {
        *counts.entry(title.clone()).or_insert(0usize) += 1;
    }
    let choices = boards
        .into_iter()
        .map(|(id, title)| {
            let title = if counts[&title] > 1 {
                format!("{} · {title}", &id.simple().to_string()[..8])
            } else {
                title
            };
            (
                id,
                format!("{title}{}", if b.board_dirty(id) { " *" } else { "" }),
            )
        })
        .collect();
    (selected, choices)
}

#[test]
fn duplicate_board_picker_titles_keep_exact_uuid_selection() {
    let mut w = Workspace::default();
    let first = presets::HealthPreset::Gh3036.board(true);
    let second = presets::HealthPreset::Gh3036.board(true);
    let unique = presets::HealthPreset::Gh3220.board(true);
    let first_id = first.board_id;
    let second_id = second.board_id;
    let unique_id = unique.board_id;
    w.others
        .extend([first.clone(), second.clone(), unique.clone()]);
    let (pinned, entries) = board_picker(&w, true);
    assert_eq!(pinned, None);
    assert_eq!(entries.len(), 3);
    for id in [first_id, second_id] {
        let label = &entries.iter().find(|(key, _)| *key == id).unwrap().1;
        assert_eq!(
            label,
            &format!("{} · {}", &id.simple().to_string()[..8], first.label(true))
        );
    }
    assert_eq!(
        entries.iter().find(|(key, _)| *key == unique_id).unwrap().1,
        unique.label(true)
    );
    w.focus_board(second_id, &janus_services::AppService::new());
    let (selected, entries) = board_picker(&w, true);
    assert_eq!(selected, Some(second_id));
    assert_eq!(w.doc.board_id, second_id);
    assert_eq!(entries.len(), 3);
    assert!(
        entries
            .iter()
            .find(|(key, _)| *key == second_id)
            .unwrap()
            .1
            .ends_with(" *")
    );
    assert!(
        !entries
            .iter()
            .find(|(key, _)| *key == first_id)
            .unwrap()
            .1
            .ends_with(" *")
    );
    assert_eq!(w.shell_tabs(true).items.len(), 1);
}

pub(super) fn toolbar(
    app: &JanusApp,
    window: &Window,
    l: bool,
    r: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let b = &app.dashboard;
    let say = tr(app);
    let en = app.language == Language::English;
    let (selected, boards) = board_picker(b, en);
    let menu_width =
        (super::super::workspace_width(app, window) - 2. * space::MD).clamp(240., 400.);
    let switch = select_with_menu_width(
        menu_width,
        "board-picker",
        say("打开仪表盘", "Open dashboard"),
        say("打开仪表盘", "Open dashboard"),
        selected,
        boards,
        |a, id, _, cx| {
            a.dashboard.focus_board(id, &a.service);
            cx.notify();
        },
        cx,
    );
    let preset_picker = div().w(px(180.)).child(select_with_menu_width(
        menu_width,
        "board-preset-picker",
        say("模板", "Templates"),
        say("模板", "Templates"),
        None,
        if b.busy || b.recording.is_some() {
            Vec::new()
        } else {
            presets::HealthPreset::ALL
                .into_iter()
                .map(|kind| {
                    (
                        presets::Template::BuiltIn(kind),
                        format!("{} · {}", say("内置", "Built-in"), kind.label(en)),
                    )
                })
                .chain(
                    sources::names(app)
                        .into_iter()
                        .filter_map(|(target, name)| {
                            (target.binding.protocol.id == "ble-gatt"
                                && app.service.standard_gatt_binding(target.session.session_id)
                                    == Some(target.binding))
                            .then(|| {
                                (
                                    presets::Template::GattLive(target.binding, target.session),
                                    format!(
                                        "{} · {} · {name}",
                                        say("内置", "Built-in"),
                                        say("标准 BLE 仪表盘", "Standard BLE dashboard")
                                    ),
                                )
                            })
                        }),
                )
                .chain(b.saved_templates(en))
                .collect()
        },
        |a, template, _, cx| {
            let en = a.language == Language::English;
            match template {
                presets::Template::GattLive(binding, session) => {
                    a.dashboard
                        .open_gatt_template(&a.service, binding, session, en);
                }
                _ => {
                    a.dashboard.open_template(template, en);
                }
            }
            cx.notify();
        },
        cx,
    ));
    let file =
        |id: &'static str, label: &'static str, f: fn(&mut Workspace, &mut Context<JanusApp>)| {
            ui::regular_button(Button::new(id))
                .label(label)
                .disabled(b.busy || b.root.is_none())
                .on_click(cx.listener(move |a, _, _, cx| {
                    f(&mut a.dashboard, cx);
                    cx.notify()
                }))
        };
    let mut bar = row()
        .flex_wrap()
        .justify_end()
        .flex_none()
        .child(
            row()
                .min_w(px(PANEL.min(
                    (super::super::workspace_width(app, window) - 2. * space::MD).max(0.),
                )))
                .flex_1()
                .child(div().flex_1().min_w_0().max_w(px(PANEL)).child(switch))
                .child(
                    action(
                        "edit",
                        if b.editing {
                            say("完成", "Done")
                        } else {
                            say("编辑", "Edit")
                        },
                        cx,
                        |w| {
                            if w.editing {
                                w.finish_edit()
                            } else {
                                w.enlarged = None;
                                w.editing = true
                            }
                        },
                    )
                    .selected(b.editing)
                    .disabled(b.recording.is_some()),
                ),
        )
        .child(
            action("new", say("新建", "New"), cx, |w| {
                if !w.busy {
                    w.open(Board::default());
                    w.editing = true
                }
            })
            .disabled(b.busy),
        )
        .child(preset_picker)
        .child(file("board-save", say("保存", "Save"), Workspace::persist))
        .child(file(
            "board-copy",
            say("另存为", "Save as"),
            Workspace::save_as,
        ))
        .child(file("board-in", say("导入", "Import"), |w, cx| {
            w.choose(false, cx)
        }))
        .child(storage::export_button(app, cx))
        .child(
            action(
                "pause",
                if b.paused {
                    say("恢复", "Resume")
                } else {
                    say("暂停", "Pause")
                },
                cx,
                |w| {
                    w.paused = !w.paused;
                    if w.paused {
                        w.stop_acquisition();
                    }
                    w.hub.pause(w.paused)
                },
            )
            .selected(b.paused)
            .disabled(b.recording.is_some()),
        );
    if b.editing {
        bar = bar
            .child(
                action("sources", say("数据源", "Sources"), cx, |w| {
                    w.toggle(false)
                })
                .selected(l),
            )
            .child(action("props", say("属性", "Properties"), cx, |w| w.toggle(true)).selected(r))
            .child(
                action("undo", say("撤销", "Undo"), cx, |w| w.history(false))
                    .disabled(b.undo.is_empty() || b.busy),
            )
            .child(
                action("redo", say("重做", "Redo"), cx, |w| w.history(true))
                    .disabled(b.redo.is_empty() || b.busy),
            )
    }
    bar.child(
        ui::regular_button(Button::new("board-full"))
            .label(if window.is_fullscreen() {
                say("退出全屏", "Exit full screen")
            } else {
                say("全屏", "Full screen")
            })
            .on_click(cx.listener(|a, _, win, cx| {
                if a.dashboard.editing {
                    a.dashboard.finish_edit();
                }
                a.dashboard.cancel_drag();
                win.toggle_fullscreen();
                cx.notify()
            })),
    )
}
fn form_row(t: Tokens, label: &str, field: impl IntoElement) -> Div {
    row()
        .w_full()
        .flex_none()
        .child(
            div()
                .w(px(control::FORM * 2.))
                .flex_none()
                .text_size(px(crate::theme::typography::FONT_SIZE_SM))
                .text_color(rgb(t.ink_muted))
                .truncate()
                .child(label.to_owned()),
        )
        .child(div().flex_1().min_w_0().child(field))
}

fn field_label(t: Tokens, label: &str) -> Div {
    div()
        .text_size(px(crate::theme::typography::FONT_SIZE_SM))
        .text_color(rgb(t.ink_muted))
        .child(label.to_owned())
}
fn compact_field(t: Tokens, label: &str, field: impl IntoElement) -> Div {
    stack()
        .w_full()
        .flex_none()
        .min_w_0()
        .gap(px(space::XS))
        .child(field_label(t, label))
        .child(field)
}

pub(super) fn sources_panel(app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    if let Some(p) = &app.dashboard.pending_add {
        return p.panel(app, t, cx);
    }
    let w = &app.dashboard;
    let say = tr(app);
    let rev = w.revision;
    let slot = w.slot;
    let live = slot
        .and_then(|id| w.hub.slots.get(&id))
        .filter(|s| !s.invalid);
    let names = sources::names(app);
    let mut result = stack()
        .child(ui::section_label(&t, say("连接绑定", "Connection binding")))
        .child(field_label(t, say("逻辑数据源", "Source slot")))
        .child(select(
            "board-slot",
            say("数据源", "Sources"),
            say("新建数据源", "New source"),
            Some(slot),
            std::iter::once((None, say("新建数据源", "New source").into()))
                .chain(
                    w.doc
                        .slots
                        .iter()
                        .map(|s| (Some(s.id), format!("{} · {}", s.label, s.protocol))),
                )
                .collect(),
            move |a, s, _, cx| {
                if a.dashboard.revision == rev {
                    a.dashboard.slot = s;
                    a.dashboard.candidate = None;
                    a.dashboard.candidate_group = None;
                    cx.notify()
                }
            },
            cx,
        ))
        .child(field_label(t, say("连接", "Connection")))
        .child(select(
            "board-stream",
            say("绑定", "Bind"),
            say("绑定", "Bind"),
            live.map(|s| s.target.clone()),
            names
                .into_iter()
                .filter(|(target, _)| {
                    slot.is_none_or(|id| w.doc.slots.iter().any(|s| s.id == id && target.fits(s)))
                })
                .collect(),
            move |a, t, _, cx| {
                let w = &mut a.dashboard;
                if w.revision == rev && w.slot == slot {
                    w.candidate = None;
                    w.attach(&a.service, t, slot);
                    cx.notify()
                }
            },
            cx,
        ));
    let Some(id) = slot else { return result };
    result = result.child(replay::launch_button(app, id, cx));
    if let Some(s) = w.doc.slots.iter().find(|s| s.id == id) {
        result = result
            .child(field_label(t, say("源名称", "Source name")))
            .child(Name {
                field: NameField::Slot(id),
                view: cx.weak_entity(),
                owner: w.doc.board_id,
                value: s.label.clone(),
            })
            .child(form_row(
                t,
                say("有效期 ms", "Age ms"),
                Name {
                    field: NameField::Age(id),
                    view: cx.weak_entity(),
                    owner: w.doc.board_id,
                    value: s.max_age_ms.map(|v| v.to_string()).unwrap_or_default(),
                },
            ));
    }
    if !w.doc.widgets.iter().any(|c| c.uses(id)) {
        result = result.child(action("forget", say("删除", "Delete"), cx, move |w| {
            let mut b = w.doc.clone();
            b.slots.retain(|s| s.id != id);
            for s in &mut b.sections {
                if s.filter == Some(id) {
                    s.filter = None
                }
                if s.rule.as_ref().is_some_and(|r| r.key.slot == id) {
                    s.rule = None
                }
            }
            w.commit(b);
        }))
    }
    let Some(live) = live else { return result };
    let target = live.target.clone();
    if let Some(warning) = live.warning(app.language == Language::English) {
        result = result.child(
            ui::regular_button(Button::new("board-recover"))
                .label(say("重新绑定", "Rebind"))
                .tooltip(warning)
                .on_click(cx.listener({
                    let t = target.clone();
                    move |a, _, _, cx| {
                        if a.dashboard.revision == rev {
                            a.dashboard.attach(&a.service, t.clone(), Some(id));
                            cx.notify()
                        }
                    }
                })),
        )
    }
    let mut extras = stack()
        .flex_none()
        .child(ui::section_label(&t, say("其他组件", "Other widgets")));
    let mut has_extras = false;
    for task in [false, true] {
        if task && !cfg!(feature = "factory-engineering") {
            continue;
        }
        let p = Panel { slot: id, task };
        if fields::Projection::available(app, target.binding, task) {
            has_extras = true;
            extras = extras.child(
                ui::regular_button(Button::new(format!("board-capture-{task}")))
                    .label(Workspace::panel_title(p, app.language == Language::English))
                    .disabled(w.busy || w.paused)
                    .on_click(cx.listener(move |a, _, _, cx| {
                        a.capture_projection(p, None, rev);
                        cx.notify()
                    })),
            )
        }
    }
    if live.feed.raw_supported() {
        has_extras = true;
        extras = extras.child(action(
            "add-terminal",
            say("添加只读终端", "Add read-only terminal"),
            cx,
            move |w| {
                if w.revision != rev
                    || !w.editing
                    || w.paused
                    || w.busy
                    || w.doc.widgets.len() >= 64
                    || !w
                        .hub
                        .slots
                        .get(&id)
                        .is_some_and(|s| !s.invalid && s.feed.raw_supported())
                {
                    return;
                }
                let mut b = w.doc.clone();
                let key = b.append_terminal(w.section, id);
                if w.commit(b) {
                    w.select_widget(key);
                }
            },
        ));
    }
    result = result.child(ui::section_label(&t, say("数据字段", "Data fields")));
    // Keep the full stream revision in the menu key. Display labels alone
    // cannot distinguish RPC without an ID from RPC 0, or a retired GH mask.
    use janus_services::dashboard::Group;
    let mut groups = Vec::new();
    for card in live.catalog.iter().filter(|c| live.active(c)) {
        if !groups.contains(&card.group) {
            groups.push(card.group);
        }
    }
    let group = w.candidate_group.filter(|v| groups.contains(v));
    if groups.len() > 1 {
        result = result.child(select(
            "board-group",
            say("筛选", "Filter"),
            "",
            Some(group),
            std::iter::once((None, say("全部", "All").to_owned()))
                .chain(groups.into_iter().map(|g| {
                    (
                        Some(g),
                        match g {
                            Group::Generic => target.binding.protocol.id.to_owned(),
                            Group::Rpc(None) => "RPC".into(),
                            Group::Rpc(Some(n)) => format!("RPC {n}"),
                            Group::Gh { function, .. } => format!("F{function}"),
                            Group::Gatt {
                                service,
                                characteristic,
                            } => fields::gatt_group_label(
                                service,
                                characteristic,
                                app.language == Language::English,
                            ),
                        },
                    )
                }))
                .collect(),
            move |a, g, _, cx| {
                let w = &mut a.dashboard;
                if w.slot == Some(id) && w.revision == rev {
                    w.candidate_group = g;
                    w.candidate = None;
                    cx.notify();
                }
            },
            cx,
        ));
    }
    result = result.child(select(
        "board-field",
        say("字段", "Field"),
        say("字段", "Field"),
        w.candidate.clone(),
        live.catalog
            .iter()
            .filter(|c| live.active(c) && group.is_none_or(|g| g == c.group))
            .map(|c| (c.clone(), c.label()))
            .collect(),
        move |a, c, _, cx| {
            let w = &mut a.dashboard;
            if w.slot == Some(id) && w.revision == rev && group.is_none_or(|g| g == c.group) {
                w.candidate = Some(c);
                cx.notify()
            }
        },
        cx,
    ));
    let Some(card) = w.candidate.as_ref().filter(|c| live.active(c)) else {
        return result.when(has_extras, |d| d.child(extras));
    };
    let selected = w.selected.and_then(|widget_id| w.doc.get(widget_id));
    let grid_selected = selected.is_some_and(|c| c.kind == Kind::Table);
    let xy_selected = selected.is_some_and(|c| c.kind == Kind::Xy);
    let multi_selected = selected.is_some_and(|c| {
        matches!(
            families::append_kind(c.kind),
            Kind::NumberRows
                | Kind::Spectrum
                | Kind::Orientation3
                | Kind::Motion6
                | Kind::Bar
                | Kind::Radar
                | Kind::LedPanel
                | Kind::GpsTrack
                | Kind::Trajectory3d
        )
    });
    let add = |append: bool| {
        let target = target.clone();
        let card = card.clone();
        ui::regular_button(Button::new(if append {
            "board-append"
        } else {
            "board-add"
        }))
        .label(if append && xy_selected {
            say("添加 Y 字段", "Add Y field")
        } else if append && grid_selected {
            say("添加列", "Add column")
        } else if append && multi_selected {
            say("添加字段", "Add field")
        } else if append {
            say("添加曲线", "Add trace")
        } else {
            say("添加卡片", "Add widget")
        })
        .disabled(w.paused || w.busy)
        .on_click(cx.listener(move |a, _, _, cx| {
            if a.dashboard.revision == rev
                && sources::Target::read(&a.service, target.binding).as_ref() == Some(&target)
            {
                let unit = match &card.source {
                    fields::Source::Signal(key) if matches!(card.group, Group::Gatt { .. }) => {
                        a.service.protocol_field_unit(target.binding, key)
                    }
                    _ => None,
                };
                a.dashboard
                    .add_field_with_unit(id, &target, &card, append, unit);
                cx.notify()
            }
        }))
    };
    let can_append = selected.is_some_and(|c| c.accepts_line(&Line::new(id, card)));
    let actions = row()
        .w_full()
        .flex_wrap()
        .child(add(false))
        .when(can_append, |d| d.child(add(true)));
    result = result.child(actions);
    let key = Line::new(id, card);
    if key.kinds().contains(&Kind::Trend) {
        result = result.child(action(
            "add-filter",
            say("筛选", "Filter"),
            cx,
            move |w| {
                if w.revision == rev {
                    let mut b = w.doc.clone();
                    if let Some(s) = b.sections.iter_mut().find(|s| s.id == w.section) {
                        s.rule = Some(Rule {
                            key: key.clone(),
                            op: Comparison::Ge,
                            value: "0".into(),
                        });
                        if w.commit(b) {
                            w.right = true;
                            w.last_right = true;
                            w.layout_properties = true
                        }
                    }
                }
            },
        ))
    }
    result.when(has_extras, |d| d.child(extras))
}

#[derive(IntoElement)]
struct Name {
    view: WeakEntity<JanusApp>,
    owner: Uuid,
    field: NameField,
    value: String,
}

// The revision is part of both the draft key and the confirmation guard.
// Removing a row can put a different signal at the very same index.
#[derive(Debug, Clone, Copy)]
struct FilterTarget {
    id: u32,
    row: Option<usize>,
    revision: u64,
}
enum FilterEdit<'a> {
    Apply(&'a str),
    Toggle,
}

impl FilterTarget {
    fn edit(self, w: &mut Workspace, edit: FilterEdit<'_>) -> bool {
        if !w.editing || w.busy || w.revision != self.revision || w.selected != Some(self.id) {
            return false;
        }
        let mut board = w.doc.clone();
        let Some(card) = board.widget(self.id) else {
            return false;
        };
        if !InvalidFilters::supported(card) {
            return false;
        }
        let rule = if let Some(i) = self.row {
            if !families::numeric(card.kind) || i >= card.series.len() {
                return false;
            }
            card.invalid
                .rows
                .resize(card.series.len(), RuleSet::default());
            &mut card.invalid.rows[i]
        } else {
            &mut card.invalid.card
        };
        match edit {
            FilterEdit::Apply(s) => {
                rule.expression = s.trim().to_owned();
                rule.enabled = !rule.expression.is_empty();
            }
            FilterEdit::Toggle => rule.enabled = !rule.enabled,
        }
        if !rule.valid() {
            return false;
        }
        while card
            .invalid
            .rows
            .last()
            .is_some_and(|r| !r.enabled && r.expression.is_empty())
        {
            card.invalid.rows.pop();
        }
        // Correcting an invalid draft back to the current rule is a success
        // without creating an undo entry.
        board == w.doc || w.commit(board)
    }
}

fn filter_help(en: bool) -> &'static str {
    word(
        en,
        "用 ; 分隔无效值或区间。方括号包含端点，圆括号不含。\n0;[-10,-1);(100,200]\n确认即启用，清空后确认即关闭。",
        "Separate invalid values or ranges with ;. Brackets include endpoints, parentheses exclude them.\n0;[-10,-1);(100,200]\nApply to enable. Clear and apply to disable.",
    )
}

fn filter_editor(
    app: &JanusApp,
    card: &Widget,
    index: Option<usize>,
    cx: &Context<JanusApp>,
) -> Div {
    let w = &app.dashboard;
    let en = app.language == Language::English;
    let target = FilterTarget {
        id: card.id,
        row: index,
        revision: w.revision,
    };
    let (label, rule) = match index {
        Some(i) => (word(en, "本行过滤", "Row filter"), card.invalid.rows.get(i)),
        None => (
            word(en, "无效值过滤", "Invalid values"),
            Some(&card.invalid.card),
        ),
    };
    let enabled = rule.is_some_and(|r| r.enabled);
    let value = rule.map(|r| r.expression.clone()).unwrap_or_default();
    let state = if enabled {
        word(en, "开启", "On")
    } else {
        word(en, "关闭", "Off")
    };
    let help = filter_help(en);
    stack()
        .flex_none()
        .child(
            row()
                .flex_none()
                .child(
                    div()
                        .id(format!("invalid-label-{}-{index:?}", card.id))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(label)
                        .tooltip(move |win, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(help).build(win, cx)
                        }),
                )
                .child(
                    action(
                        format!("invalid-toggle-{}-{index:?}", card.id),
                        state,
                        cx,
                        move |w| {
                            target.edit(w, FilterEdit::Toggle);
                        },
                    )
                    .selected(enabled)
                    .disabled(value.is_empty() || w.busy)
                    .accessibility_label(format!("{label} · {state}")),
                ),
        )
        .child(Name {
            field: NameField::Invalid(target),
            owner: w.doc.board_id,
            view: cx.weak_entity(),
            value,
        })
}

#[cfg(test)]
mod filter_tests {
    use super::*;

    fn workspace() -> Workspace {
        let mut w = Workspace::default();
        w.editing = true;
        w.doc.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "A".into(),
            max_age_ms: None,
        });
        let card = Card {
            group: janus_services::dashboard::Group::Generic,
            source: fields::Source::Signal("CH1".into()),
            kind: Kind::NumberRows,
            span: 12,
        };
        let id = w.doc.append(1, 1, &card);
        let c = w.doc.widget(id).unwrap();
        let mut second = c.series[0].clone();
        second.field = fields::Source::Signal("CH2".into());
        c.push_line(second);
        w.selected = Some(id);
        assert!(w.doc.valid());
        w
    }
    fn target(w: &Workspace, row: Option<usize>) -> FilterTarget {
        FilterTarget {
            id: w.selected.unwrap(),
            row,
            revision: w.revision,
        }
    }

    #[test]
    fn apply_toggle_clear_and_undo_keep_rejected_drafts_out_of_history() {
        let mut w = workspace();
        let original = target(&w, None);
        assert!(!original.edit(&mut w, FilterEdit::Toggle));
        assert!(!original.edit(&mut w, FilterEdit::Apply("[8,2]")));
        assert!(w.undo.is_empty());
        let rule = "0;[-10,-1);(100,200]";
        assert!(original.edit(&mut w, FilterEdit::Apply(rule)));
        assert!(w.doc.widgets[0].invalid.card.enabled);
        assert!(target(&w, None).edit(&mut w, FilterEdit::Apply(rule)));
        assert_eq!(w.undo.len(), 1);
        assert!(target(&w, None).edit(&mut w, FilterEdit::Toggle));
        assert!(!w.doc.widgets[0].invalid.card.enabled);
        assert_eq!(w.doc.widgets[0].invalid.card.expression, rule);
        assert!(target(&w, None).edit(&mut w, FilterEdit::Apply("  ")));
        assert!(w.doc.widgets[0].invalid.is_empty());
        w.history(false);
        assert_eq!(w.doc.widgets[0].invalid.card.expression, rule);
        w.history(false);
        assert!(w.doc.widgets[0].invalid.card.enabled);
        w.history(true);
        assert!(!w.doc.widgets[0].invalid.card.enabled);
    }

    #[test]
    fn display_clamp_rejects_stale_same_id_card_and_selection() {
        let mut w = workspace();
        let target = |w: &Workspace| ClampTarget {
            board: w.doc.board_id,
            revision: w.revision,
            id: w.selected.unwrap(),
        };
        let old = target(&w);
        let old_id = old.id;
        let mut removed = w.doc.clone();
        removed.widgets.retain(|c| c.id != old_id);
        assert!(w.commit(removed));
        let mut replacement = w.doc.clone();
        let id = replacement.append(
            1,
            1,
            &Card {
                group: janus_services::dashboard::Group::Generic,
                source: fields::Source::Signal("CH3".into()),
                kind: Kind::Latest,
                span: 12,
            },
        );
        assert_eq!(id, old_id);
        assert!(w.commit(replacement));
        w.selected = Some(id);
        let history = w.undo.len();
        assert_eq!(clamp_text(w.doc.get(id).unwrap()), Some(String::new()));
        assert!(!old.edit(&mut w, "", "-10,100"));
        assert_eq!(w.undo.len(), history);
        assert!(w.doc.get(id).unwrap().display_limits.is_none());

        let fresh = target(&w);
        assert!(!fresh.edit(&mut w, "", "100,-10"));
        assert_eq!(w.undo.len(), history);
        assert!(w.doc.get(id).unwrap().display_limits.is_none());
        assert!(fresh.edit(&mut w, "", "-10,100"));
        assert_eq!(
            clamp_text(w.doc.get(id).unwrap()).as_deref(),
            Some("-10,100")
        );

        let clear = target(&w);
        w.selected = None;
        assert!(!clear.edit(&mut w, "-10,100", ""));
        w.selected = Some(id);
        assert!(clear.edit(&mut w, "-10,100", ""));
        assert!(w.doc.get(id).unwrap().display_limits.is_none());
    }

    #[test]
    fn row_filter_follows_the_signal_and_rejects_stale_confirmation() {
        let mut w = workspace();
        assert!(target(&w, None).edit(&mut w, FilterEdit::Apply("0")));
        assert!(target(&w, Some(1)).edit(&mut w, FilterEdit::Apply("-1")));
        let old = target(&w, Some(0));
        let mut next = w.doc.clone();
        let c = next.widget(old.id).unwrap();
        c.remove_line(0);
        let mut replacement = c.series[0].clone();
        replacement.field = fields::Source::Signal("CH3".into());
        c.push_line(replacement);
        assert!(w.commit(next));
        assert!(!old.edit(&mut w, FilterEdit::Apply("99")));
        let filters = &w.doc.widgets[0].invalid;
        assert_eq!(filters.card.expression, "0");
        assert_eq!(filters.rows[0].expression, "-1");
        assert_eq!(filters.rows.len(), 1);
        assert!(target(&w, Some(0)).edit(&mut w, FilterEdit::Apply("")));
        assert!(w.doc.widgets[0].invalid.rows.is_empty());
        assert!(w.doc.widgets[0].invalid.card.enabled);
    }
}

// The input's keyed state and callback must both include the board
// revision. Widget IDs can be reused after deletion, even when both cards
// have the same initially blank clamp setting.
#[derive(Debug, Clone, Copy)]
struct ClampTarget {
    board: Uuid,
    revision: u64,
    id: u32,
}
fn clamp_text(card: &Widget) -> Option<String> {
    DisplayLimits::supported(card).then(|| {
        card.display_limits
            .as_ref()
            .map(|s| format!("{},{}", s.min, s.max))
            .unwrap_or_default()
    })
}
impl ClampTarget {
    fn edit(self, w: &mut Workspace, expected: &str, text: &str) -> bool {
        if !w.editing
            || w.busy
            || w.doc.board_id != self.board
            || w.revision != self.revision
            || w.selected != Some(self.id)
        {
            return false;
        }
        let mut board = w.doc.clone();
        let Some(card) = board.widget(self.id) else {
            return false;
        };
        if clamp_text(card).as_deref() != Some(expected) {
            return false;
        }
        let Some(limits) = DisplayLimits::parse(text) else {
            w.error = Some(Problem::Invalid);
            return false;
        };
        card.display_limits = limits;
        board == w.doc || w.commit(board)
    }
}

fn set_gauge_style(card: &mut Widget, style: Option<widgets::GaugeStyle>) -> bool {
    if families::family(card.kind) != Kind::Gauge {
        return false;
    }
    if let Some(style) = style {
        card.fixed_gauge
            .get_or_insert_with(Default::default)
            .visual
            .get_or_insert_with(Default::default)
            .style = style;
    } else if let Some(v) = card.fixed_gauge.as_mut().and_then(|s| s.visual.as_mut()) {
        v.style = widgets::GaugeStyle::LegacyAdaptive;
    }
    true
}

// Pickers stage locally; applying one colour or a full preset is a single
// board transaction, tied to the selected card, owner and exact revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GaugeColorRole {
    Accent,
    Warning,
    Band(usize),
}
#[derive(Clone, Copy)]
struct GaugeColorTarget {
    owner: Uuid,
    id: u32,
    revision: u64,
}
enum GaugeColorChange {
    One(GaugeColorRole, Option<u32>),
    Palette(Vec<Option<u32>>),
}
impl GaugeColorTarget {
    fn apply(self, w: &mut Workspace, change: GaugeColorChange) -> bool {
        if !w.editing
            || w.busy
            || w.recording.is_some()
            || w.selected != Some(self.id)
            || w.doc.board_id != self.owner
            || w.revision != self.revision
        {
            return false;
        }
        let mut doc = w.doc.clone();
        let Some(card) = doc
            .widget(self.id)
            .filter(|c| families::family(c.kind) == Kind::Gauge)
        else {
            return false;
        };
        let Some(v) = card.fixed_gauge.as_mut().and_then(|s| s.visual.as_mut()) else {
            return false;
        };
        if v.style == widgets::GaugeStyle::LegacyAdaptive {
            return false;
        }
        let segmented = matches!(
            v.style,
            widgets::GaugeStyle::SegmentedBar | widgets::GaugeStyle::SegmentedArc
        );
        if !match change {
            GaugeColorChange::One(GaugeColorRole::Accent, c) => {
                v.accent = c;
                true
            }
            GaugeColorChange::One(GaugeColorRole::Warning, c) => {
                v.warning = c;
                true
            }
            GaugeColorChange::One(GaugeColorRole::Band(i), c) if segmented => {
                v.set_band_color(i, c)
            }
            GaugeColorChange::Palette(colors) if segmented => v.set_band_colors(colors),
            _ => false,
        } || !doc.valid()
        {
            return false;
        }
        doc == w.doc || w.commit(doc)
    }
}

#[derive(Clone, Copy)]
enum GaugePalette {
    Theme,
    Contrast,
    Cool,
    Warm,
}
impl GaugePalette {
    const ALL: [Self; 4] = [Self::Theme, Self::Contrast, Self::Cool, Self::Warm];
    fn label(self, en: bool) -> &'static str {
        match self {
            Self::Theme => word(en, "跟随主题", "Theme"),
            Self::Contrast => word(en, "高区分度", "High distinction"),
            Self::Cool => word(en, "冷色渐变", "Cool gradient"),
            Self::Warm => word(en, "暖色渐变", "Warm gradient"),
        }
    }
    fn colors(self, n: usize, t: Tokens) -> Vec<Option<u32>> {
        if matches!(self, Self::Theme) {
            return vec![];
        }
        let palette = t.chart_colors();
        let stops = match self {
            Self::Cool => [0x4066D2, 0x269DC1, 0x44AD87],
            Self::Warm => [0xD36B3D, 0xE7B74C, 0xD65B78],
            _ => [0, 0, 0],
        };
        (0..n)
            .map(|i| {
                Some(match self {
                    Self::Contrast => palette[i % palette.len()],
                    _ => {
                        let q = (i as f32 / (n.saturating_sub(1).max(1)) as f32) * 2.;
                        let j = (q.floor() as usize).min(1);
                        ui::mix_rgb(
                            stops[j],
                            stops[j + 1],
                            ((q - j as f32) * 100.).round().clamp(0., 100.) as u32,
                        )
                    }
                })
            })
            .collect()
    }
}

#[derive(IntoElement)]
struct GaugeColorEditor {
    target: GaugeColorTarget,
    view: WeakEntity<JanusApp>,
    visual: widgets::GaugeVisual,
    t: Tokens,
    en: bool,
    advanced: Div,
    fixed_bounds: Option<(String, String)>,
}
impl GaugeColorEditor {
    fn new(
        app: &JanusApp,
        c: &Widget,
        v: &widgets::GaugeVisual,
        t: Tokens,
        cx: &Context<JanusApp>,
        advanced: Div,
    ) -> Self {
        Self {
            target: GaugeColorTarget {
                owner: app.dashboard.doc.board_id,
                id: c.id,
                revision: app.dashboard.revision,
            },
            view: cx.weak_entity(),
            visual: v.clone(),
            t,
            en: app.language == Language::English,
            advanced,
            fixed_bounds: if c.kind == Kind::FixedGauge {
                c.fixed_gauge
                    .as_ref()
                    .map(|s| (s.min.clone(), s.max.clone()))
            } else {
                None
            },
        }
    }
}
impl RenderOnce for GaugeColorEditor {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use gpui_kit::component::color_picker::{ColorPickerState, ColorSelect};
        let Self {
            target,
            view,
            visual,
            t,
            en,
            advanced,
            fixed_bounds,
        } = self;
        let label = |z, e| word(en, z, e);
        let draft_epoch = window.use_keyed_state(
            format!("gauge-color-epoch-{}-{}", target.owner, target.id),
            cx,
            |_, _| 0u64,
        );
        let scope = format!(
            "{}-{}-{}-{}",
            target.owner,
            target.id,
            target.revision,
            *draft_epoch.read(cx)
        );
        let featured = t
            .chart_colors()
            .into_iter()
            .chain([t.accent, t.warn, t.danger, t.ok])
            .map(|c| rgb(c).into())
            .collect::<Vec<_>>();
        let mut picker_row = |role: GaugeColorRole, label: String, current: Option<u32>| {
            let cid = format!("{scope}-{role:?}");
            let picker =
                window.use_keyed_state(format!("gauge-color-pick-{cid}"), cx, |win, cx| {
                    let state = ColorPickerState::new(win, cx);
                    if let Some(c) = current {
                        state.default_value(rgb(c))
                    } else {
                        state
                    }
                });
            let panel_view = view.clone();
            let theme_view = view.clone();
            let picker_apply = picker.clone();
            let picker_reset = picker.clone();
            stack()
                .w_full()
                .flex_none()
                .gap(px(space::XXS))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .child(field_label(t, &label))
                        .child(
                            div()
                                .size(px(14.))
                                .flex_none()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(rgb(t.line))
                                .bg(rgb(current.unwrap_or(match role {
                                    GaugeColorRole::Accent => t.accent,
                                    GaugeColorRole::Warning => t.warn,
                                    GaugeColorRole::Band(i) => {
                                        t.chart_colors()[i % t.chart_colors().len()]
                                    }
                                }))),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(px(space::XS))
                        .flex_wrap()
                        .flex_none()
                        .child(
                            div().flex_1().min_w(px(96.)).child(
                                ColorSelect::new(&picker)
                                    .w_full()
                                    .featured_colors(featured.clone())
                                    .placeholder(word(en, "跟随主题", "Theme color"))
                                    .accessibility_label(label),
                            ),
                        )
                        .child(
                            ui::regular_button(Button::new(format!("gauge-apply-{cid}")))
                                .label(word(en, "应用", "Apply"))
                                .on_click(move |_, _, cx| {
                                    let color = picker_apply.read(cx).value().map(|color| {
                                        let c: gpui_kit::Rgba = color.into();
                                        let channel =
                                            |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
                                        (channel(c.r) << 16) | (channel(c.g) << 8) | channel(c.b)
                                    });
                                    let _ = panel_view.update(cx, |app, cx| {
                                        target.apply(
                                            &mut app.dashboard,
                                            GaugeColorChange::One(role, color),
                                        );
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(
                            ui::regular_button(Button::new(format!("gauge-theme-{cid}")))
                                .label(word(en, "主题", "Theme"))
                                .on_click(move |_, window, cx| {
                                    let changed = theme_view
                                        .update(cx, |a, cx| {
                                            let ok = target.apply(
                                                &mut a.dashboard,
                                                GaugeColorChange::One(role, None),
                                            );
                                            cx.notify();
                                            ok
                                        })
                                        .unwrap_or(false);
                                    if changed {
                                        picker_reset.update(cx, |s, cx| s.clear_value(window, cx));
                                    }
                                }),
                        ),
                )
        };
        let mut panel = stack()
            .w_full()
            .flex_none()
            .gap(px(space::XS))
            .child(ui::section_label(&t, label("仪表配色", "Gauge colors")))
            .child(picker_row(
                GaugeColorRole::Accent,
                label("主色", "Accent color").into(),
                visual.accent,
            ))
            .child(picker_row(
                GaugeColorRole::Warning,
                label("告警色", "Warning color").into(),
                visual.warning,
            ));
        if matches!(
            visual.style,
            widgets::GaugeStyle::SegmentedBar | widgets::GaugeStyle::SegmentedArc
        ) && let Some((boundaries, colors)) = visual.bands()
            && !boundaries.is_empty()
        {
            let n = boundaries.len() + 1;
            panel = panel.child(field_label(t, label("推荐色带", "Recommended bands")));
            for (i, scheme) in GaugePalette::ALL.into_iter().enumerate() {
                let colors = scheme.colors(n, t);
                let preview = if colors.is_empty() {
                    t.chart_colors()
                        .into_iter()
                        .take(n.min(5))
                        .collect::<Vec<_>>()
                } else {
                    let p = n.min(5);
                    (0..p)
                        .filter_map(|j| colors[j * (n - 1) / p.saturating_sub(1).max(1)])
                        .collect::<Vec<_>>()
                };
                let mut swatches = row().gap(px(space::XXS)).flex_none();
                for c in preview {
                    swatches =
                        swatches.child(div().flex_none().size(px(12.)).rounded(px(3.)).bg(rgb(c)));
                }
                let apply_view = view.clone();
                let palette_epoch = draft_epoch.clone();
                let name = scheme.label(en);
                panel = panel.child(
                    row()
                        .w_full()
                        .flex_none()
                        .justify_between()
                        .items_center()
                        .child(
                            ui::regular_button(Button::new(format!("gauge-palette-{scope}-{i}")))
                                .label(name)
                                .on_click(move |_, _, cx| {
                                    let ok = apply_view
                                        .update(cx, |app, cx| {
                                            let ok = target.apply(
                                                &mut app.dashboard,
                                                GaugeColorChange::Palette(colors.clone()),
                                            );
                                            cx.notify();
                                            ok
                                        })
                                        .unwrap_or(false);
                                    if ok {
                                        palette_epoch.update(cx, |n, cx| {
                                            *n = n.wrapping_add(1);
                                            cx.notify();
                                        });
                                    }
                                }),
                        )
                        .child(swatches),
                );
            }
            panel = panel.child(field_label(
                t,
                label("各区间颜色", "Individual zone colors"),
            ));
            for i in 0..n {
                let low = boundaries
                    .get(i.wrapping_sub(1))
                    .map(|v| widgets::compact_number(*v))
                    .unwrap_or_else(|| {
                        fixed_bounds
                            .as_ref()
                            .map(|b| b.0.clone())
                            .unwrap_or_else(|| "−∞".into())
                    });
                let high = boundaries
                    .get(i)
                    .map(|v| widgets::compact_number(*v))
                    .unwrap_or_else(|| {
                        fixed_bounds
                            .as_ref()
                            .map(|b| b.1.clone())
                            .unwrap_or_else(|| "+∞".into())
                    });
                panel = panel.child(picker_row(
                    GaugeColorRole::Band(i),
                    format!("{} {} · {}–{}", label("区间", "Zone"), i + 1, low, high),
                    colors.get(i).copied().flatten(),
                ));
            }
        }
        // Keep manual HEX available without requiring it for ordinary use.
        let opened = window.use_keyed_state(
            format!("gauge-color-advanced-{}-{}", target.owner, target.id),
            cx,
            |_, _| false,
        );
        let expanded = *opened.read(cx);
        let notify_view = view;
        panel
            .child(
                ui::regular_button(Button::new("gauge-advanced-color"))
                    .label(if expanded {
                        label("收起高级输入", "Hide advanced input")
                    } else {
                        label("高级输入 (HEX)", "Advanced input (HEX)")
                    })
                    .on_click(move |_, _, cx| {
                        opened.update(cx, |v, cx| {
                            *v = !*v;
                            cx.notify();
                        });
                        let _ = notify_view.update(cx, |_, cx| cx.notify());
                    }),
            )
            .when(expanded, |d| d.child(advanced))
    }
}

#[cfg(test)]
mod gauge_palette_tests {
    use super::*;
    use janus_services::dashboard::Group;
    #[test]
    fn color_apply_is_atomic_undoable_and_stale_safe() {
        let mut doc = Board::default();
        doc.slots.push(Slot {
            id: 1,
            label: "A".into(),
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            max_age_ms: None,
        });
        let card = Card {
            source: fields::Source::Signal("CH1".into()),
            kind: Kind::FixedGauge,
            span: 12,
            group: Group::Generic,
        };
        let id = doc.append(1, 1, &card);
        let other = doc.append(1, 1, &card);
        let c = doc.widget(id).unwrap();
        assert!(set_gauge_style(c, Some(widgets::GaugeStyle::SegmentedArc)));
        c.fixed_gauge
            .as_mut()
            .unwrap()
            .visual
            .as_mut()
            .unwrap()
            .zones = "20,60".into();
        let mut w = Workspace {
            doc,
            editing: true,
            selected: Some(id),
            ..Default::default()
        };
        let target = GaugeColorTarget {
            owner: w.doc.board_id,
            id,
            revision: w.revision,
        };
        let colors = GaugePalette::Cool.colors(3, Tokens::LIGHT);
        assert_eq!(colors.len(), 3);
        assert_eq!(colors[0], Some(0x4066D2));
        assert_eq!(colors[2], Some(0x44AD87));
        assert!(target.apply(&mut w, GaugeColorChange::Palette(colors.clone())));
        assert_eq!(
            w.doc
                .get(id)
                .unwrap()
                .fixed_gauge
                .as_ref()
                .unwrap()
                .visual
                .as_ref()
                .unwrap()
                .bands()
                .unwrap()
                .1,
            colors
        );
        assert!(
            w.doc
                .get(other)
                .unwrap()
                .fixed_gauge
                .as_ref()
                .unwrap()
                .visual
                .is_none()
        );
        assert!(!target.apply(
            &mut w,
            GaugeColorChange::One(GaugeColorRole::Accent, Some(0x123456))
        ));
        w.history(false);
        assert!(
            w.doc
                .get(id)
                .unwrap()
                .fixed_gauge
                .as_ref()
                .unwrap()
                .visual
                .as_ref()
                .unwrap()
                .zone_colors
                .is_empty()
        );
        w.history(true);
        assert_eq!(
            w.doc
                .get(id)
                .unwrap()
                .fixed_gauge
                .as_ref()
                .unwrap()
                .visual
                .as_ref()
                .unwrap()
                .bands()
                .unwrap()
                .1,
            colors
        );
        let mut c = w.doc.get(id).unwrap().clone();
        let stored = c
            .fixed_gauge
            .as_ref()
            .unwrap()
            .visual
            .as_ref()
            .unwrap()
            .zone_colors
            .clone();
        assert!(set_gauge_style(&mut c, None));
        assert!(set_gauge_style(&mut c, Some(widgets::GaugeStyle::Ring)));
        assert!(set_gauge_style(
            &mut c,
            Some(widgets::GaugeStyle::SegmentedArc)
        ));
        assert_eq!(
            c.fixed_gauge
                .as_ref()
                .unwrap()
                .visual
                .as_ref()
                .unwrap()
                .zone_colors,
            stored
        );
    }
}

#[derive(Debug, Clone, Copy)]
enum ExtraField {
    FixedRange,
    GaugeLabel,
    GaugeTarget,
    GaugeGoalBase,
    GaugeAutoWarnings,
    GaugeBands,
    GaugeBoundaries,
    GaugeSegments,
    GaugeColors,
    HistogramBins,
    HistogramHistory,
    RadarRange(usize),
    LedLabel(usize),
    LedBit(usize),
}

fn led_entry(card: &mut Widget, i: usize) -> Option<&mut widgets::LedEntry> {
    if card.kind != Kind::LedPanel || i >= card.series.len() {
        return None;
    }
    let s = card.led_panel.as_mut()?;
    s.entries.resize(card.series.len(), Default::default());
    s.entries.get_mut(i)
}
fn extra_value(card: &Widget, field: ExtraField) -> Option<String> {
    match field {
        ExtraField::GaugeLabel
        | ExtraField::GaugeTarget
        | ExtraField::GaugeGoalBase
        | ExtraField::GaugeAutoWarnings
        | ExtraField::GaugeBands
        | ExtraField::GaugeBoundaries
        | ExtraField::GaugeSegments
        | ExtraField::GaugeColors
            if families::family(card.kind) == Kind::Gauge =>
        {
            let v = card
                .fixed_gauge
                .as_ref()
                .and_then(|s| s.visual.as_ref())
                .cloned()
                .unwrap_or_default();
            Some(match field {
                ExtraField::GaugeLabel => v.label,
                ExtraField::GaugeTarget => v.target,
                ExtraField::GaugeGoalBase => v.goal_base,
                ExtraField::GaugeBands => format!("{};{}", v.zones, v.zone_colors),
                ExtraField::GaugeBoundaries => v.zones,
                ExtraField::GaugeAutoWarnings => format!("{},{}", v.auto_low, v.auto_high),
                ExtraField::GaugeSegments => v.segments.to_string(),
                _ => format!(
                    "{},{}",
                    v.accent.map(|n| format!("#{n:06X}")).unwrap_or_default(),
                    v.warning.map(|n| format!("#{n:06X}")).unwrap_or_default()
                ),
            })
        }
        ExtraField::FixedRange => card
            .fixed_gauge
            .as_ref()
            .map(|s| format!("{},{},{},{}", s.min, s.max, s.warning_low, s.warning_high))
            .or_else(|| (families::family(card.kind) == Kind::Gauge).then(|| "0,100,,".into())),
        ExtraField::HistogramBins => card.histogram.as_ref().map(|s| s.bins.to_string()),
        ExtraField::HistogramHistory => card.histogram.as_ref().map(|s| s.history.to_string()),
        ExtraField::RadarRange(i) if i < card.series.len() => card.radar.as_ref().map(|s| {
            let r = s.ranges.get(i).cloned().unwrap_or_default();
            format!("{},{}", r.min, r.max)
        }),
        ExtraField::LedLabel(i) if i < card.series.len() => card.led_panel.as_ref().map(|s| {
            s.entries
                .get(i)
                .map(|e| e.label.clone())
                .unwrap_or_default()
        }),
        ExtraField::LedBit(i) if i < card.series.len() => card.led_panel.as_ref().map(|s| {
            s.entries
                .get(i)
                .and_then(|e| e.bit)
                .map(|n| n.to_string())
                .unwrap_or_default()
        }),
        _ => None,
    }
}
fn apply_extra(card: &mut Widget, field: ExtraField, text: &str) -> bool {
    match field {
        ExtraField::GaugeLabel
        | ExtraField::GaugeTarget
        | ExtraField::GaugeGoalBase
        | ExtraField::GaugeAutoWarnings
        | ExtraField::GaugeBands
        | ExtraField::GaugeBoundaries
        | ExtraField::GaugeSegments
        | ExtraField::GaugeColors => {
            if families::family(card.kind) != Kind::Gauge {
                return false;
            }
            let s = card.fixed_gauge.get_or_insert_with(Default::default);
            let v = s.visual.get_or_insert_with(Default::default);
            match field {
                ExtraField::GaugeLabel => v.label = text.into(),
                ExtraField::GaugeTarget => v.target = text.into(),
                ExtraField::GaugeGoalBase => v.goal_base = text.into(),
                ExtraField::GaugeBoundaries => {
                    if !v.set_boundaries(text) {
                        return false;
                    }
                }
                ExtraField::GaugeBands => {
                    let Some((a, b)) = text.split_once(';') else {
                        return false;
                    };
                    v.zones = a.trim().into();
                    v.zone_colors = b.trim().into();
                }
                ExtraField::GaugeAutoWarnings => {
                    let Some((a, b)) = text.split_once(',') else {
                        return false;
                    };
                    v.auto_low = a.trim().into();
                    v.auto_high = b.trim().into();
                }
                ExtraField::GaugeSegments => {
                    let Ok(n) = text.parse() else {
                        return false;
                    };
                    v.segments = n;
                }
                ExtraField::GaugeColors => {
                    let Some((a, b)) = text.split_once(',') else {
                        return false;
                    };
                    let parse = |x: &str| {
                        let x = x.trim();
                        if x.is_empty() {
                            Some(None)
                        } else {
                            let x = x.strip_prefix('#').unwrap_or(x);
                            if x.len() != 6 {
                                return None;
                            }
                            u32::from_str_radix(x, 16).ok().map(Some)
                        }
                    };
                    let (Some(a), Some(b)) = (parse(a), parse(b)) else {
                        return false;
                    };
                    v.accent = a;
                    v.warning = b;
                }
                _ => unreachable!(),
            }
            s.valid()
        }
        ExtraField::FixedRange => {
            if families::family(card.kind) != Kind::Gauge {
                return false;
            }
            let s = card.fixed_gauge.get_or_insert_with(Default::default);
            let parts = text.split(',').map(str::trim).collect::<Vec<_>>();
            if parts.len() != 2 && parts.len() != 4 {
                return false;
            }
            s.min = parts[0].into();
            s.max = parts[1].into();
            s.warning_low = parts.get(2).copied().unwrap_or_default().into();
            s.warning_high = parts.get(3).copied().unwrap_or_default().into();
            s.valid()
        }
        ExtraField::HistogramBins | ExtraField::HistogramHistory => {
            let (Some(s), Ok(n)) = (card.histogram.as_mut(), text.parse::<u16>()) else {
                return false;
            };
            if matches!(field, ExtraField::HistogramBins) {
                s.bins = n;
            } else {
                s.history = n;
            }
            s.valid()
        }
        ExtraField::RadarRange(i) => {
            let Some(s) = card.radar.as_mut() else {
                return false;
            };
            if i >= card.series.len() {
                return false;
            }
            let Some((min, max)) = text.split_once(',') else {
                return false;
            };
            s.ranges.resize(card.series.len(), Default::default());
            s.ranges[i] = widgets::RadarRange {
                min: min.trim().into(),
                max: max.trim().into(),
            };
            s.valid_for(card.series.len())
        }
        ExtraField::LedLabel(i) => {
            if let Some(e) = led_entry(card, i) {
                e.label = text.into();
                e.valid()
            } else {
                false
            }
        }
        ExtraField::LedBit(i) => {
            if let Some(e) = led_entry(card, i) {
                e.bit = if text.is_empty() {
                    None
                } else {
                    let Ok(bit) = text.parse::<u8>() else {
                        return false;
                    };
                    Some(bit)
                };
                e.valid()
            } else {
                false
            }
        }
    }
}
#[derive(Debug, Clone, Copy)]
enum NameField {
    Board,
    Section(u32),
    Widget(u32),
    Slot(u32),
    Unit(u32, usize),
    Age(u32),
    Threshold(u32),
    SpectrumRate(u32),
    NumberLabel(u32, usize),
    Invalid(FilterTarget),
    DisplayLimits(ClampTarget),
    MotionRate(u32),
    Extra(u32, ExtraField),
}
impl RenderOnce for Name {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            view,
            owner,
            field,
            value,
        } = self;
        let en = view
            .read_with(cx, |a, _| a.language == Language::English)
            .unwrap_or(false);
        let apply = word(en, "确定", "OK");
        let rejected = matches!(field, NameField::Invalid(_)).then(|| {
            window.use_keyed_state(format!("board-invalid-{owner}-{field:?}"), cx, |_, _| {
                std::cell::Cell::new(false)
            })
        });
        let invalid = rejected.as_ref().is_some_and(|state| state.read(cx).get());
        let input = window.use_keyed_state(
            format!("board-name-{owner}-{field:?}-{value}"),
            cx,
            |window, cx| InputState::new(window, cx).default_value(value.clone()),
        );
        row()
            .flex_none()
            .child(div().flex_1().min_w_0().child(ui::regular_input(&input)))
            .child(
                ui::regular_button(Button::new(format!("board-rename-{field:?}")))
                    .label("✓")
                    .accessibility_label(apply)
                    .when(rejected.is_some(), |b| b.tooltip(filter_help(en)))
                    .when(invalid, |b| b.danger())
                    .on_click(move |_, _, cx| {
                        let text = input.read(cx).value().trim().to_string();
                        let _ = view.update(cx, |app, cx| {
                            let w = &mut app.dashboard;
                            if !w.editing || w.doc.board_id != owner {
                                return;
                            }
                            if let NameField::Invalid(target) = field {
                                let accepted = target.edit(w, FilterEdit::Apply(&text));
                                if let Some(state) = &rejected {
                                    state.read(cx).set(!accepted);
                                }
                                cx.notify();
                                return;
                            }
                            if let NameField::DisplayLimits(target) = field {
                                target.edit(w, &value, &text);
                                cx.notify();
                                return;
                            }
                            let mut b = w.doc.clone();
                            let target = match field {
                                NameField::Invalid(_) | NameField::DisplayLimits(_) => {
                                    unreachable!()
                                }
                                NameField::Board => Some(&mut b.name),
                                NameField::Section(id) => b
                                    .sections
                                    .iter_mut()
                                    .find(|s| s.id == id)
                                    .map(|s| &mut s.title),
                                NameField::Widget(id) => b.widget(id).map(|c| &mut c.title),
                                NameField::Slot(id) => b
                                    .slots
                                    .iter_mut()
                                    .find(|s| s.id == id)
                                    .map(|s| &mut s.label),
                                NameField::Unit(id, i) => b
                                    .widget(id)
                                    .and_then(|c| c.series.get_mut(i))
                                    .map(|l| &mut l.unit),
                                NameField::Threshold(id) => b
                                    .sections
                                    .iter_mut()
                                    .find(|s| s.id == id)
                                    .and_then(|s| s.rule.as_mut())
                                    .map(|r| &mut r.value),
                                NameField::NumberLabel(id, index) => {
                                    if let Some(card) = b.widget(id).filter(|c| {
                                        matches!(c.kind, Kind::Latest | Kind::NumberRows)
                                            && index < c.series.len()
                                    }) {
                                        if card.number_label(index) != value {
                                            return;
                                        }
                                        card.set_number_label(index, text);
                                        w.commit(b);
                                        cx.notify();
                                    }
                                    return;
                                }
                                NameField::MotionRate(id) => {
                                    if let Some(card) =
                                        b.widget(id).filter(|c| c.kind == Kind::Motion6)
                                    {
                                        if card.motion_rate_hz != value {
                                            return;
                                        }
                                        if !text.is_empty() && widgets::motion_rate(&text).is_none()
                                        {
                                            w.error = Some(Problem::Invalid);
                                        } else {
                                            card.motion_rate_hz = text;
                                            w.commit(b);
                                        }
                                        cx.notify();
                                    }
                                    return;
                                }
                                NameField::SpectrumRate(id) => {
                                    if let Some(settings) =
                                        b.widget(id).and_then(|w| w.spectrum.as_mut())
                                    {
                                        if settings.rate_hz != value {
                                            return;
                                        }
                                        settings.rate_hz = text;
                                        if !settings.valid() {
                                            w.error = Some(Problem::Invalid);
                                        } else {
                                            w.commit(b);
                                        }
                                        cx.notify();
                                    }
                                    return;
                                }
                                NameField::Extra(id, extra) => {
                                    if let Some(card) = b.widget(id) {
                                        if extra_value(card, extra).as_deref()
                                            != Some(value.as_str())
                                        {
                                            return;
                                        }
                                        if apply_extra(card, extra, &text) && b.valid() {
                                            w.commit(b);
                                        } else {
                                            w.error = Some(Problem::Invalid);
                                        }
                                        cx.notify();
                                    }
                                    return;
                                }
                                NameField::Age(id) => {
                                    if let Some(slot) = b.slots.iter_mut().find(|s| s.id == id) {
                                        if text.is_empty() {
                                            slot.max_age_ms = None
                                        } else if let Ok(ms) = text.parse::<u32>() {
                                            slot.max_age_ms = Some(ms)
                                        } else {
                                            w.error = Some(Problem::Invalid);
                                            cx.notify();
                                            return;
                                        }
                                        w.commit(b);
                                        cx.notify()
                                    }
                                    return;
                                }
                            };
                            if let Some(s) = target
                                && *s == value
                            {
                                *s = text;
                                w.commit(b);
                                cx.notify()
                            }
                        });
                    }),
            )
    }
}
fn kind(k: Kind, en: bool) -> &'static str {
    let w = |z, e| word(en, z, e);
    match k {
        Kind::Latest => w("数值卡", "Numeric card"),
        Kind::Trend => w("趋势", "Trend"),
        Kind::Bits => w("状态面板", "Status panel"),
        Kind::Stats => w("统计", "Statistics"),
        Kind::Gauge => w("仪表", "Gauge"),
        Kind::Table => w("表格", "Table"),
        Kind::Heatmap => w("热力图", "Heatmap"),
        Kind::Xy => w("XY 散点", "XY scatter"),
        Kind::Spectrum => w("频谱分析", "Spectral analysis"),
        Kind::NumberRows => w("多行数字", "Numeric rows"),
        Kind::Compass => w("指南针", "Compass"),
        Kind::Orientation3 => w("姿态仪表", "Orientation"),
        Kind::Motion6 => w("六轴运动", "6-axis motion"),
        Kind::Bar => w("柱状图", "Bar chart"),
        Kind::FixedGauge => w("固定量程仪表", "Fixed gauge"),
        Kind::LedPanel => w("LED 面板", "LED panel"),
        Kind::Histogram => w("直方图", "Histogram"),
        Kind::Waterfall => w("频谱瀑布", "Waterfall"),
        Kind::Radar => w("雷达图", "Radar"),
        Kind::Sparkline => w("趋势数字", "Trend value"),
        Kind::Terminal => w("只读终端", "Read-only terminal"),
        Kind::GpsTrack => w("离线定位轨迹", "Offline GPS track"),
        Kind::Trajectory3d => w("三维轨迹", "3D trajectory"),
    }
}
fn mode_label(mode: families::Mode, en: bool) -> &'static str {
    use families::Mode;
    match mode {
        Mode::Numeric => word(en, "数值", "Values"),
        Mode::Kind(Kind::Latest) => word(en, "大数字", "Large number"),
        Mode::Kind(Kind::NumberRows) => word(en, "单行/多行数字", "Numeric rows"),
        Mode::Kind(Kind::Sparkline) => word(en, "迷你趋势", "Mini trend"),
        Mode::Kind(Kind::Gauge) => word(en, "自动量程", "Auto range"),
        Mode::Kind(Kind::FixedGauge) => word(en, "固定量程", "Fixed range"),
        Mode::Kind(Kind::Bits) => word(en, "位图", "Bit grid"),
        Mode::SingleLamp => word(en, "单灯", "Single lamp"),
        Mode::Kind(Kind::LedPanel) => word(en, "多灯", "LED panel"),
        Mode::Kind(Kind::Spectrum) => word(en, "实时频谱", "Live spectrum"),
        Mode::Kind(Kind::Waterfall) => word(en, "历史瀑布", "Waterfall"),
        Mode::OrientationEuler => word(en, "欧拉角", "Euler angles"),
        Mode::OrientationAcceleration => word(en, "三轴加速度", "Gravity tilt"),
        Mode::Kind(Kind::Motion6) => word(en, "六轴融合", "6-axis fusion"),
        Mode::Kind(other) => kind(other, en),
    }
}

// Keep the operation revision fenced and preserve user allocation unless the
// new mode actually needs more height. No selection silently drops fields.
fn change_mode(w: &mut Workspace, id: u32, revision: u64, mode: families::Mode) -> bool {
    if w.revision != revision || w.selected != Some(id) || !w.editing || w.busy {
        return false;
    }
    let mut b = w.doc.clone();
    let Some(card) = b.widget(id) else {
        return false;
    };
    if !families::set_mode(card, mode) {
        return false;
    }
    let section = card.section;
    let mut rect = card.rect;
    rect.h = rect.h.max(card.min_rows());
    b.arrange(id, section, rect) && w.commit(b)
}

pub(super) fn property_tabs(app: &JanusApp, cx: &Context<JanusApp>) -> Div {
    let w = &app.dashboard;
    let say = tr(app);
    let has_selected = w.selected.is_some_and(|id| w.doc.get(id).is_some());
    let component = w.widget_properties();
    row().w_full().flex_none().child(
        row()
            .w_full()
            .flex_1()
            .child(
                div().flex_1().min_w_0().child(
                    action("props-component", say("组件", "Component"), cx, |w| {
                        w.layout_properties = false;
                    })
                    .selected(component)
                    .disabled(!has_selected)
                    .w_full(),
                ),
            )
            .child(
                div().flex_1().min_w_0().child(
                    action("props-layout", say("布局", "Layout"), cx, |w| {
                        w.layout_properties = true;
                    })
                    .selected(!component)
                    .w_full(),
                ),
            ),
    )
}

fn apply_column_preset(w: &mut Workspace, section: u32, revision: u64, columns: u32) -> bool {
    if !w.editing || w.busy || w.revision != revision || w.section != section {
        return false;
    }
    let mut doc = w.doc.clone();
    let Some(areas) = layout::preset(&doc.areas(section), columns) else {
        return false;
    };
    if areas.is_empty() {
        return false;
    }
    for (id, rect) in areas {
        let Some(card) = doc.widget(id) else {
            return false;
        };
        card.rect = rect;
    }
    w.commit(doc)
}

#[test]
fn section_preset_is_one_layout_edit_and_fences_stale_actions() {
    let mut w = Workspace::default();
    w.editing = true;
    w.section = 1;
    w.doc.slots.push(Slot {
        id: 1,
        protocol: "justfloat".into(),
        protocol_version: Some(1),
        label: "A".into(),
        max_age_ms: None,
    });
    let section = w.section;
    w.doc.sections.push(Section {
        id: section + 1,
        title: String::new(),
        collapsed: false,
        filter: None,
        rule: None,
    });
    let mut card = Card {
        group: janus_services::dashboard::Group::Generic,
        kind: Kind::Trend,
        span: 12,
        source: fields::Source::Signal("CH1".into()),
    };
    let one = w.doc.append(section, 1, &card);
    card.source = fields::Source::Signal("CH2".into());
    let two = w.doc.append(section, 1, &card);
    let other = w.doc.append(section + 1, 1, &card);
    let before = w.doc.clone();
    let rev = w.revision;
    assert!(apply_column_preset(&mut w, section, rev, 1));
    assert_eq!(w.undo.len(), 1);
    assert_eq!(w.doc.get(one).unwrap().rect.w, 24);
    assert_eq!(w.doc.get(two).unwrap().rect.w, 24);
    assert_eq!(w.doc.get(other), before.get(other));
    assert_eq!(w.doc.slots, before.slots);
    let after = w.doc.clone();
    assert!(!apply_column_preset(&mut w, section, rev, 2));
    let rev = w.revision;
    assert!(!apply_column_preset(&mut w, section, rev, 1));
    w.history(false);
    assert_eq!(w.doc, before);
    w.history(true);
    assert_eq!(w.doc, after);
}

// Explicit file selection is the only external model read. The worker
// parses and normalizes off the GUI thread; the result is committed only to
// the unchanged owning board/card/revision and participates in normal undo.
fn choose_orientation_model(
    app: &mut JanusApp,
    id: u32,
    revision: u64,
    _window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    let w = &mut app.dashboard;
    if w.busy
        || w.recording.is_some()
        || w.revision != revision
        || !w
            .doc
            .get(id)
            .is_some_and(|w| families::family(w.kind) == Kind::Orientation3)
    {
        return;
    }
    let owner = w.doc.board_id;
    let en = app.language == Language::English;
    w.busy = true;
    #[cfg(windows)]
    let picker = crate::pages::file_picker::pick(_window, crate::pages::file_picker::Filter::Obj);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let picker = async {
        let selected = rfd::AsyncFileDialog::new()
            .add_filter(
                "OBJ",
                &["obj", "obJ", "oBj", "oBJ", "Obj", "ObJ", "OBj", "OBJ"],
            )
            .pick_file()
            .await;
        Ok::<_, ()>(Ok::<_, ()>(
            selected.map(|file| vec![file.path().to_path_buf()]),
        ))
    };
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let picker = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.notify();
    cx.spawn(async move |this, cx| {
        let result = match picker.await {
            Ok(Ok(Some(paths))) if paths.len() == 1 => {
                cx.background_spawn(async move {
                    orientation_model::load(&paths[0]).map(Some)
                }).await
            }
            Ok(Ok(None)) => Ok(None),
            _ => Err("File selection failed"),
        };
        let _ = this.update(cx, |app, cx| {
            let w = &mut app.dashboard;
            w.busy = false;
            if w.doc.board_id != owner || w.revision != revision
                || !w.doc.get(id).is_some_and(|w| families::family(w.kind) == Kind::Orientation3) {
                cx.notify(); return;
            }
            let rejected = match result {
                Ok(Some(model)) => {
                    let mut b = w.doc.clone();
                    b.widget(id).unwrap().orientation_model = model;
                    if storage::encode(&b).is_ok() {
                        w.commit(b);
                        false
                    } else { true }
                }
                Ok(None) => false,
                Err(_) => true,
            };
            if rejected {
                use crate::operation_notice::{Notice, NoticeKind};
                app.enqueue_notice(Notice::new(
                    NoticeKind::Error,
                    word(en, "模型加载失败", "Could not load model"),
                    word(en,
                        "请选择有效的本地低多边形 OBJ（Z 轴朝上，≤1 MiB；2048 顶点、1024 面以内），并检查仪表盘容量。不会读取外部材质或纹理。",
                        "Choose a valid local low-poly OBJ (Z-up; ≤1 MiB, 2048 vertices and 1024 faces), and check dashboard capacity. External materials and textures are not loaded."),
                ));
            }
            cx.notify();
        });
    }).detach();
}

pub(super) fn properties(app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = &app.dashboard;
    let say = tr(app);
    let en = app.language == Language::English;
    let rev = w.revision;
    let section = w.section;
    let view = cx.weak_entity();
    let name = |field, value: &str| Name {
        field,
        value: value.into(),
        owner: w.doc.board_id,
        view: view.clone(),
    };
    let component = w.widget_properties();
    let mut panel = stack().w_full();
    if !component {
        panel = panel
            .child(ui::section_label(&t, say("仪表盘", "Dashboard")))
            .child(compact_field(
                t,
                say("名称", "Name"),
                name(NameField::Board, &w.doc.name),
            ))
            .child(
                action(
                    "section",
                    format!("+ {}", say("分区", "Section")),
                    cx,
                    |w| {
                        let mut b = w.doc.clone();
                        let id = b.sections.iter().map(|s| s.id).max().unwrap_or_default() + 1;
                        b.sections.push(Section {
                            id,
                            title: String::new(),
                            collapsed: false,
                            filter: None,
                            rule: None,
                        });
                        if w.commit(b) {
                            w.section = id;
                            w.selected = None
                        }
                    },
                )
                .disabled(w.doc.sections.len() >= 32),
            );
        if let Some(s) = w.doc.sections.iter().find(|s| s.id == section) {
            panel = panel
                .child(ui::section_label(
                    &t,
                    format!("{} {section}", say("分区", "Section")),
                ))
                .child(compact_field(
                    t,
                    say("名称", "Name"),
                    name(NameField::Section(section), &s.title),
                ))
                .child(select(
                    "board-filter",
                    say("筛选", "Filter"),
                    "",
                    Some(s.filter),
                    std::iter::once((None, say("全部", "All").to_string()))
                        .chain(w.doc.slots.iter().map(|s| (Some(s.id), s.label.clone())))
                        .collect(),
                    move |a, v, _, cx| {
                        let w = &mut a.dashboard;
                        let mut b = w.doc.clone();
                        if w.revision == rev
                            && let Some(s) = b.sections.iter_mut().find(|s| s.id == section)
                        {
                            s.filter = v;
                            w.commit(b);
                            cx.notify()
                        }
                    },
                    cx,
                ));
            // The preset is an explicit section geometry edit, not a
            // template replacement: all fields, sources and settings remain.
            if !w.doc.areas(section).is_empty() {
                let mut presets = row().w_full().flex_none();
                for columns in 1..=4u32 {
                    presets = presets.child(
                        div().flex_1().min_w_0().child(
                            action(
                                format!("section-columns-{columns}"),
                                columns.to_string(),
                                cx,
                                move |w| {
                                    apply_column_preset(w, section, rev, columns);
                                },
                            )
                            .w_full()
                            .disabled(w.busy),
                        ),
                    );
                }
                panel = panel.child(compact_field(
                    t,
                    say("分区列数预设", "Section column presets"),
                    presets,
                ));
            }
            if let Some(rule) = &s.rule {
                panel = panel
                    .child(field_label(t, &rule.key.caption()))
                    .child(select(
                        "board-op",
                        say("筛选", "Filter"),
                        "",
                        Some(rule.op),
                        vec![
                            (Comparison::Ge, "≥".into()),
                            (Comparison::Le, "≤".into()),
                            (Comparison::Eq, "=".into()),
                        ],
                        move |a, op, _, cx| {
                            let w = &mut a.dashboard;
                            let mut b = w.doc.clone();
                            if w.revision == rev
                                && let Some(r) = b
                                    .sections
                                    .iter_mut()
                                    .find(|s| s.id == section)
                                    .and_then(|s| s.rule.as_mut())
                            {
                                r.op = op;
                                w.commit(b);
                                cx.notify()
                            }
                        },
                        cx,
                    ))
                    .child(form_row(
                        t,
                        say("阈值", "Threshold"),
                        name(NameField::Threshold(section), &rule.value),
                    ))
                    .child(action(
                        "clear-filter",
                        say("清空", "Clear"),
                        cx,
                        move |w| {
                            let mut b = w.doc.clone();
                            if let Some(s) = b.sections.iter_mut().find(|s| s.id == section) {
                                s.rule = None;
                                w.commit(b);
                            }
                        },
                    ))
            }
            if w.doc.sections.len() > 1 {
                let mut moves = row().flex_none();
                for (label, step) in [("↑", -1isize), ("↓", 1)] {
                    moves = moves.child(
                        action(format!("move-section-{step}"), label, cx, move |w| {
                            let mut b = w.doc.clone();
                            if let Some(i) = b.sections.iter().position(|s| s.id == section)
                                && let Some(j) = i.checked_add_signed(step)
                                && j < b.sections.len()
                            {
                                b.sections.swap(i, j);
                                w.commit(b);
                            }
                        })
                        .accessibility_label(say("位置", "Position")),
                    )
                }
                panel = panel.child(moves)
            }
            if w.doc.sections.len() > 1 && w.doc.areas(section).is_empty() {
                panel = panel.child(action(
                    "remove-section",
                    say("删除", "Delete"),
                    cx,
                    move |w| {
                        let mut b = w.doc.clone();
                        b.sections.retain(|s| s.id != section);
                        w.commit(b);
                    },
                ))
            }
        }
        return panel;
    }
    let Some(c) = w.selected.and_then(|id| w.doc.get(id)) else {
        return panel;
    };
    let id = c.id;
    panel = panel
        .child(ui::section_label(&t, say("基本设置", "General")))
        .child(compact_field(
            t,
            say("标题", "Title"),
            name(NameField::Widget(id), &c.title),
        ));
    if let Some(p) = c.panel {
        if !p.task || cfg!(feature = "factory-engineering") {
            panel = panel.child(
                ui::regular_button(Button::new("board-link-panel"))
                    .label(say("绑定", "Bind"))
                    .disabled(w.paused || w.busy)
                    .on_click(cx.listener(move |a, _, _, cx| {
                        a.capture_projection(p, Some(id), rev);
                        cx.notify()
                    })),
            )
        }
    } else if c.kind != Kind::Terminal {
        panel = panel.child(field_label(t, say("组件类型", "Widget type")));
        let group = families::family(c.kind);
        let available = families::options(&c.series);
        panel = panel.child(select(
            "board-kind",
            say("组件", "Widget"),
            "",
            Some(group),
            available
                .into_iter()
                .map(|f| (f, kind(f, en).into()))
                .collect(),
            move |a, group, _, cx| {
                let w = &mut a.dashboard;
                if let Some(c) = w.doc.get(id) {
                    if families::family(c.kind) == group {
                        return;
                    }
                    if let Some(mode) = families::modes(group, &c.series).first().copied()
                        && change_mode(w, id, rev, mode)
                    {
                        cx.notify();
                    }
                }
            },
            cx,
        ));
        let modes = families::modes(group, &c.series);
        if modes.len() > 1 {
            panel = panel
                .child(field_label(t, say("显示模式", "Display mode")))
                .child(select(
                    "board-display-mode",
                    say("显示模式", "Display mode"),
                    "",
                    Some(families::Mode::of(c)),
                    modes
                        .into_iter()
                        .map(|m| (m, mode_label(m, en).into()))
                        .collect(),
                    move |a, mode, _, cx| {
                        if change_mode(&mut a.dashboard, id, rev, mode) {
                            cx.notify();
                        }
                    },
                    cx,
                ));
        }
    }
    panel = panel
        .child(ui::section_label(&t, say("外观", "Appearance")))
        .child(appearance::Editor::new(app, c, t, cx));
    panel = panel
        .child(ui::section_label(&t, say("布局", "Layout")))
        .child(field_label(t, say("所属分区", "Section")))
        .child(select(
            "board-section",
            say("分区", "Section"),
            "",
            Some(section),
            w.doc
                .sections
                .iter()
                .map(|s| {
                    (
                        s.id,
                        if s.title.is_empty() {
                            format!("{} {}", say("分区", "Section"), s.id)
                        } else {
                            s.title.clone()
                        },
                    )
                })
                .collect(),
            move |a, to, _, cx| {
                let w = &mut a.dashboard;
                let mut b = w.doc.clone();
                if w.revision == rev
                    && let Some(c) = b.get(id)
                    && b.arrange(id, to, c.rect)
                    && w.commit(b)
                {
                    w.section = to;
                    cx.notify()
                }
            },
            cx,
        ));
    let mut first_dimension: Option<Div> = None;
    for (idx, label, n, end) in [
        (0, say("宽度", "Width"), c.rect.w, 24),
        (1, say("高度", "Height"), c.rect.h, 48),
        (2, "X", c.rect.x, 24 - c.rect.w),
        (3, "Y", c.rect.y, layout::BOTTOM - c.rect.h),
    ] {
        let start = match idx {
            0 => 1,
            1 => c.min_rows(),
            _ => 0,
        };
        let n = n.max(start);
        let key = format!("board-size-{idx}");
        let numbers = if idx == 3 {
            (n.saturating_sub(24)..=end.min(n + 24)).collect::<Vec<_>>()
        } else {
            (start..=end.max(n)).collect()
        };
        let field = compact_field(
            t,
            label,
            select(
                key,
                label,
                "",
                Some(n),
                numbers.into_iter().map(|i| (i, i.to_string())).collect(),
                move |a, v, _, cx| {
                    let w = &mut a.dashboard;
                    let mut b = w.doc.clone();
                    if w.revision != rev {
                        return;
                    }
                    if let Some(c) = b.get(id) {
                        let mut r = c.rect;
                        match idx {
                            0 => {
                                r.w = v;
                                r.x = r.x.min(24 - v)
                            }
                            1 => r.h = v,
                            2 => r.x = v,
                            _ => r.y = v,
                        }
                        if b.arrange(id, c.section, r) {
                            w.commit(b);
                            cx.notify()
                        }
                    }
                },
                cx,
            ),
        );
        if let Some(first) = first_dimension.take() {
            panel = panel.child(
                row()
                    .w_full()
                    .child(div().flex_1().min_w_0().child(first))
                    .child(div().flex_1().min_w_0().child(field)),
            );
        } else {
            first_dimension = Some(field);
        }
    }
    if c.panel.is_none() && c.kind != Kind::Terminal {
        panel = panel.child(ui::section_label(&t, say("显示设置", "Display settings")));
    }
    if InvalidFilters::supported(c) {
        panel = panel.child(filter_editor(app, c, None, cx));
    }
    if let Some(text) = clamp_text(c) {
        panel = panel.child(compact_field(
            t,
            say(
                "显示限幅（最小, 最大；空=关闭）",
                "Display clamp (min, max; blank=off)",
            ),
            name(
                NameField::DisplayLimits(ClampTarget {
                    board: w.doc.board_id,
                    revision: rev,
                    id,
                }),
                &text,
            ),
        ));
    }
    if families::family(c.kind) == Kind::Gauge {
        let visual = c.fixed_gauge.as_ref().and_then(|s| s.visual.as_ref());
        panel = panel
            .child(field_label(t, say("仪表样式", "Gauge style")))
            .child(select(
                "board-meter-style",
                say("仪表样式", "Gauge style"),
                "",
                Some(
                    visual
                        .filter(|v| v.style != widgets::GaugeStyle::LegacyAdaptive)
                        .map(|v| v.style),
                ),
                std::iter::once((None, say("传统自适应", "Legacy adaptive").into()))
                    .chain(
                        widgets::GaugeStyle::ALL
                            .into_iter()
                            .map(|style| (Some(style), style.label(en).into())),
                    )
                    .collect(),
                move |a, style, _, cx| {
                    let w = &mut a.dashboard;
                    if w.revision != rev || !w.editing || w.busy || w.selected != Some(id) {
                        return;
                    }
                    let mut b = w.doc.clone();
                    if let Some(c) = b
                        .widget(id)
                        .filter(|c| families::family(c.kind) == Kind::Gauge)
                    {
                        if !set_gauge_style(c, style) {
                            return;
                        }
                        if b.valid() {
                            w.commit(b);
                            cx.notify();
                        }
                    }
                },
                cx,
            ));
        if c.kind == Kind::FixedGauge {
            if let Some(text) = extra_value(c, ExtraField::FixedRange) {
                panel = panel
                    .child(compact_field(
                        t,
                        say(
                            "最小, 最大, 低警告, 高警告",
                            "Min, max, low warn, high warn",
                        ),
                        name(NameField::Extra(id, ExtraField::FixedRange), &text),
                    ))
                    .child(say(
                        "告警可留空；自动量程仅用观测范围",
                        "Warnings optional; auto uses observed range",
                    ));
            }
        }
        if let Some(visual) = visual.filter(|v| v.style != widgets::GaugeStyle::LegacyAdaptive) {
            if c.kind == Kind::Gauge {
                if let Some(text) = extra_value(c, ExtraField::GaugeAutoWarnings) {
                    panel = panel.child(compact_field(
                        t,
                        say("低, 高告警（可选）", "Low, high warn (optional)"),
                        name(NameField::Extra(id, ExtraField::GaugeAutoWarnings), &text),
                    ));
                }
            }
            if visual.style == widgets::GaugeStyle::GoalRing {
                if let Some(text) = extra_value(c, ExtraField::GaugeGoalBase) {
                    panel = panel.child(compact_field(
                        t,
                        say("目标起点", "Goal baseline"),
                        name(NameField::Extra(id, ExtraField::GaugeGoalBase), &text),
                    ));
                }
            }
            if matches!(
                visual.style,
                widgets::GaugeStyle::SegmentedBar | widgets::GaugeStyle::SegmentedArc
            ) {
                if let Some(text) = extra_value(c, ExtraField::GaugeBoundaries) {
                    panel = panel
                        .child(compact_field(
                            t,
                            say("区间边界（可选）", "Zone boundaries (optional)"),
                            name(NameField::Extra(id, ExtraField::GaugeBoundaries), &text),
                        ))
                        .child(say(
                            "例如 20,60；留空为等宽分段",
                            "Example: 20,60; blank for equal segments",
                        ));
                }
            }
            for (field, label) in [
                (
                    ExtraField::GaugeLabel,
                    say("读数标签（可选）", "Reading label (optional)"),
                ),
                (
                    ExtraField::GaugeTarget,
                    say("目标值（可选）", "Target (optional)"),
                ),
                (
                    ExtraField::GaugeSegments,
                    say("分段数 2–48", "Segments 2–48"),
                ),
            ] {
                if matches!(field, ExtraField::GaugeSegments)
                    && !matches!(
                        visual.style,
                        widgets::GaugeStyle::SegmentedBar
                            | widgets::GaugeStyle::DigitalBar
                            | widgets::GaugeStyle::SegmentedArc
                    )
                {
                    continue;
                }
                if let Some(text) = extra_value(c, field) {
                    panel = panel.child(compact_field(
                        t,
                        label,
                        name(NameField::Extra(id, field), &text),
                    ));
                }
            }
            let mut advanced = stack().w_full().flex_none().gap(px(space::XS));
            if let Some(text) = extra_value(c, ExtraField::GaugeColors) {
                advanced = advanced.child(compact_field(
                    t,
                    say(
                        "主色, 告警色 (HEX，可选)",
                        "Accent, warning (HEX; optional)",
                    ),
                    name(NameField::Extra(id, ExtraField::GaugeColors), &text),
                ));
            }
            if matches!(
                visual.style,
                widgets::GaugeStyle::SegmentedBar | widgets::GaugeStyle::SegmentedArc
            ) {
                if let Some(text) = extra_value(c, ExtraField::GaugeBands) {
                    advanced = advanced.child(compact_field(
                        t,
                        say(
                            "边界; 色带 (HEX，可选)",
                            "Boundaries; colors (HEX; optional)",
                        ),
                        name(NameField::Extra(id, ExtraField::GaugeBands), &text),
                    ));
                }
            }
            panel = panel.child(GaugeColorEditor::new(app, c, visual, t, cx, advanced));
        }
    }
    if c.kind == Kind::Histogram {
        for (field, label) in [
            (
                ExtraField::HistogramBins,
                say("分箱数 (4–64)", "Bins (4–64)"),
            ),
            (
                ExtraField::HistogramHistory,
                say("历史条数 (16–256)", "History (16–256)"),
            ),
        ] {
            if let Some(text) = extra_value(c, field) {
                panel = panel
                    .child(label)
                    .child(name(NameField::Extra(id, field), &text));
            }
        }
    }
    if c.kind == Kind::Terminal {
        for (idx, label, selected) in [
            (0, "HEX", c.terminal.as_ref().is_some_and(|s| s.hex)),
            (
                1,
                say("时间戳", "Timestamp"),
                c.terminal.as_ref().is_some_and(|s| s.timestamps),
            ),
            (
                2,
                say("自动滚动", "Follow"),
                c.terminal.as_ref().is_some_and(|s| s.follow),
            ),
        ] {
            panel = panel.child(
                action(format!("terminal-option-{idx}"), label, cx, move |w| {
                    if w.revision != rev {
                        return;
                    }
                    let mut b = w.doc.clone();
                    if let Some(s) = b.widget(id).and_then(|c| c.terminal.as_mut()) {
                        match idx {
                            0 => s.hex = !s.hex,
                            1 => s.timestamps = !s.timestamps,
                            _ => s.follow = !s.follow,
                        }
                        w.commit(b);
                    }
                })
                .selected(selected),
            );
        }
    }
    if families::family(c.kind) == Kind::Orientation3 {
        use orientation_model::Model;
        let selection = match &c.orientation_model {
            Model::Cube => 0u8,
            Model::Watch => 1,
            Model::Custom(_) => 2,
        };
        panel = panel.child(compact_field(
            t,
            say("姿态模型", "Pose model"),
            select(
                "board-orientation-model",
                say("姿态模型", "Pose model"),
                "",
                Some(selection),
                vec![
                    (0u8, say("几何立方体", "Geometry cube").into()),
                    (1, say("智能腕表", "Smartwatch").into()),
                    (2, say("自定义 OBJ", "Custom OBJ").into()),
                ],
                move |app, mode, window, cx| {
                    if mode == 2 {
                        choose_orientation_model(app, id, rev, window, cx);
                        return;
                    }
                    let w = &mut app.dashboard;
                    if w.revision != rev {
                        return;
                    }
                    let mut b = w.doc.clone();
                    if let Some(c) = b
                        .widget(id)
                        .filter(|w| families::family(w.kind) == Kind::Orientation3)
                    {
                        c.orientation_model = if mode == 1 { Model::Watch } else { Model::Cube };
                        w.commit(b);
                        cx.notify();
                    }
                },
                cx,
            ),
        ));
        if selection == 2 {
            panel = panel.child(
                ui::regular_button(Button::new("board-replace-orientation-obj"))
                    .label(say("更换 OBJ 模型", "Replace OBJ model"))
                    .disabled(w.busy)
                    .on_click(cx.listener(move |app, _, window, cx| {
                        choose_orientation_model(app, id, rev, window, cx)
                    })),
            );
        }
    }
    if c.kind == Kind::Orientation3 {
        let acceleration = families::Mode::of(c) == families::Mode::OrientationAcceleration;
        panel = panel.child(if acceleration {
            say(
                "加速度单位，如 g、512LSB/G",
                "Acceleration units: g or 512LSB/G",
            )
        } else {
            say("角度单位，如 deg", "Angle units: deg")
        });
    }
    if c.kind == Kind::Motion6 {
        panel = panel
            .child(say("采样率 Hz", "Sample rate Hz"))
            .child(name(NameField::MotionRate(id), &c.motion_rate_hz))
            .child(say(
                "校准六轴；相对航向会漂移",
                "Calibrated axes; relative yaw drifts",
            ))
            .child(say("单位例：512LSB/G", "Unit example: 512LSB/G"));
    }
    if matches!(c.kind, Kind::Spectrum | Kind::Waterfall) {
        let settings = c.spectrum.clone().unwrap_or_default();
        panel = panel
            .child(say("采样率 Hz", "Sample rate Hz"))
            .child(name(NameField::SpectrumRate(id), &settings.rate_hz))
            .child(say("样本数", "Samples"))
            .child(select(
                "board-fft-size",
                say("样本数", "Samples"),
                "",
                Some(settings.samples),
                [16u16, 32, 64, 128]
                    .into_iter()
                    .map(|n| (n, n.to_string()))
                    .collect(),
                move |a, n, _, cx| {
                    let w = &mut a.dashboard;
                    let mut b = w.doc.clone();
                    if w.revision == rev
                        && let Some(s) = b.widget(id).and_then(|c| c.spectrum.as_mut())
                    {
                        s.samples = n;
                        w.commit(b);
                        cx.notify();
                    }
                },
                cx,
            ))
            .child(select(
                "board-fft-window",
                say("窗函数", "Window"),
                "",
                Some(settings.hann),
                vec![
                    (true, "Hann".into()),
                    (false, say("矩形窗", "Rectangular").into()),
                ],
                move |a, hann, _, cx| {
                    let w = &mut a.dashboard;
                    let mut b = w.doc.clone();
                    if w.revision == rev
                        && let Some(s) = b.widget(id).and_then(|c| c.spectrum.as_mut())
                    {
                        s.hann = hann;
                        w.commit(b);
                        cx.notify();
                    }
                },
                cx,
            ))
            .child(select(
                "board-fft-mode",
                say("频谱", "Spectrum"),
                "",
                Some(settings.density),
                vec![
                    (false, say("幅值", "Amplitude").into()),
                    (true, say("功率谱密度", "PSD").into()),
                ],
                move |a, density, _, cx| {
                    let w = &mut a.dashboard;
                    let mut b = w.doc.clone();
                    if w.revision == rev
                        && let Some(s) = b.widget(id).and_then(|c| c.spectrum.as_mut())
                    {
                        s.density = density;
                        w.commit(b);
                        cx.notify();
                    }
                },
                cx,
            ));
    }
    if c.kind == Kind::Bits {
        if let Some(lamp) = c.indicator {
            panel = panel
                .child(select(
                    "board-bit",
                    say("位", "Bit"),
                    "",
                    Some(lamp.bit),
                    (0..32)
                        .map(|n| (n, format!("{} {n}", say("位", "Bit"))))
                        .collect(),
                    move |a, n, _, cx| {
                        let w = &mut a.dashboard;
                        let mut b = w.doc.clone();
                        if w.revision == rev
                            && let Some(p) = b.widget(id).and_then(|c| c.indicator.as_mut())
                        {
                            p.bit = n;
                            w.commit(b);
                            cx.notify()
                        }
                    },
                    cx,
                ))
                .child(
                    action("invert", say("反相", "Invert"), cx, move |w| {
                        let mut b = w.doc.clone();
                        if let Some(p) = b.widget(id).and_then(|c| c.indicator.as_mut()) {
                            p.invert = !p.invert;
                            w.commit(b);
                        }
                    })
                    .selected(lamp.invert),
                );
        }
    }
    if c.series.len() == 1
        && !matches!(
            c.kind,
            Kind::Trend
                | Kind::Xy
                | Kind::NumberRows
                | Kind::Orientation3
                | Kind::Motion6
                | Kind::Bar
                | Kind::Radar
                | Kind::LedPanel
                | Kind::GpsTrack
                | Kind::Trajectory3d
        )
    {
        panel = panel.child(form_row(
            t,
            say("单位", "Unit"),
            name(NameField::Unit(id, 0), &c.series[0].unit),
        ));
    }
    if c.kind == Kind::Latest && c.series.len() == 1 {
        panel = panel.child(form_row(
            t,
            say("标签（可选）", "Label (optional)"),
            name(NameField::NumberLabel(id, 0), &c.number_label(0)),
        ));
    }
    if c.kind != Kind::NumberRows && families::numeric(c.kind) && !c.invalid.rows.is_empty() {
        panel = panel.child(filter_editor(app, c, Some(0), cx));
    }
    if (c.kind == Kind::Table && c.series.len() > 1)
        || matches!(
            c.kind,
            Kind::Xy
                | Kind::NumberRows
                | Kind::Orientation3
                | Kind::Motion6
                | Kind::Bar
                | Kind::Radar
                | Kind::LedPanel
                | Kind::GpsTrack
                | Kind::Trajectory3d
        )
    {
        if c.kind == Kind::GpsTrack {
            panel = panel.child(say(
                "按纬度、经度顺序添加；单位明确设为 deg（度），不加载在线地图。",
                "Add latitude, longitude in order; set both units to deg (degrees). No online map.",
            ));
        } else if c.kind == Kind::Trajectory3d {
            panel = panel.child(say("按 X/Y/Z 顺序添加同一帧位置字段；单位相同或全部留空，不从加速度推算位移。", "Add same-record X/Y/Z position fields; use the same unit or leave all blank. No acceleration-derived position."));
        }
        panel = panel.child(ui::section_label(&t, say("绑定字段", "Bound fields")));
        for (i, line) in c.series.iter().enumerate() {
            panel =
                panel
                    .child(
                        row()
                            .flex_none()
                            .child(div().flex_1().min_w_0().truncate().child(
                                if c.kind == Kind::Xy {
                                    format!("{} · {}", if i == 0 { "X" } else { "Y" }, line.label())
                                } else if c.kind == Kind::GpsTrack {
                                    format!(
                                        "{} · {}",
                                        if i == 0 {
                                            say("纬度", "Latitude")
                                        } else {
                                            say("经度", "Longitude")
                                        },
                                        line.label()
                                    )
                                } else if c.kind == Kind::Trajectory3d {
                                    format!("{} · {}", ["X", "Y", "Z"][i], line.label())
                                } else if c.kind == Kind::Orientation3 {
                                    let axes = if families::Mode::of(c)
                                        == families::Mode::OrientationAcceleration
                                    {
                                        ["AX", "AY", "AZ"]
                                    } else {
                                        ["Roll", "Pitch", "Yaw"]
                                    };
                                    format!("{} · {}", axes[i], line.label())
                                } else if c.kind == Kind::Motion6 {
                                    format!(
                                        "{} · {}",
                                        ["AX", "AY", "AZ", "GX", "GY", "GZ"][i],
                                        line.label()
                                    )
                                } else {
                                    line.label()
                                },
                            ))
                            .child(
                                action(format!("remove-column-{i}"), "×", cx, move |w| {
                                    if w.revision == rev {
                                        let mut b = w.doc.clone();
                                        if let Some(c) = b.widget(id) {
                                            c.remove_line(i);
                                            w.commit(b);
                                        }
                                    }
                                })
                                .accessibility_label(say("删除", "Delete"))
                                .disabled(
                                    c.series.len() <= 1
                                        || (matches!(
                                            c.kind,
                                            Kind::Orientation3
                                                | Kind::Motion6
                                                | Kind::GpsTrack
                                                | Kind::Trajectory3d
                                        ) && i + 1 != c.series.len()),
                                ),
                            ),
                    )
                    .child(form_row(
                        t,
                        say("单位", "Unit"),
                        name(NameField::Unit(id, i), &line.unit),
                    ));
            if c.kind == Kind::NumberRows {
                panel = panel
                    .child(say("标签（可选）", "Label (optional)"))
                    .child(name(NameField::NumberLabel(id, i), &c.number_label(i)));
                if InvalidFilters::supported(c) {
                    panel = panel.child(filter_editor(app, c, Some(i), cx));
                }
            }
            if c.kind == Kind::Radar {
                let field = ExtraField::RadarRange(i);
                if let Some(text) = extra_value(c, field) {
                    panel = panel
                        .child(say("轴量程 (最小, 最大)", "Axis range (min, max)"))
                        .child(name(NameField::Extra(id, field), &text));
                }
            }
            if c.kind == Kind::LedPanel {
                let e = c
                    .led_panel
                    .as_ref()
                    .and_then(|s| s.entries.get(i))
                    .cloned()
                    .unwrap_or_default();
                let bit = e.bit.map(|bit| bit.to_string()).unwrap_or_default();
                panel = panel
                    .child(say("标签", "Label"))
                    .child(name(
                        NameField::Extra(id, ExtraField::LedLabel(i)),
                        &e.label,
                    ))
                    .child(say("位号 (空=非零判断)", "Bit (blank = nonzero)"))
                    .child(name(NameField::Extra(id, ExtraField::LedBit(i)), &bit))
                    .child(select(
                        format!("board-led-color-{i}"),
                        say("颜色", "Color"),
                        "",
                        Some(e.color),
                        vec![
                            (widgets::LampColor::Green, say("绿色", "Green").into()),
                            (widgets::LampColor::Accent, say("主题色", "Accent").into()),
                            (widgets::LampColor::Amber, say("黄色", "Amber").into()),
                            (widgets::LampColor::Red, say("红色", "Red").into()),
                        ],
                        move |a, color, _, cx| {
                            let w = &mut a.dashboard;
                            if w.revision != rev {
                                return;
                            }
                            let mut b = w.doc.clone();
                            if let Some(e) = b.widget(id).and_then(|c| led_entry(c, i)) {
                                e.color = color;
                                w.commit(b);
                                cx.notify();
                            }
                        },
                        cx,
                    ))
                    .child(
                        action(
                            format!("board-led-invert-{i}"),
                            say("反相", "Invert"),
                            cx,
                            move |w| {
                                if w.revision != rev {
                                    return;
                                }
                                let mut b = w.doc.clone();
                                if let Some(e) = b.widget(id).and_then(|c| led_entry(c, i)) {
                                    e.invert = !e.invert;
                                    w.commit(b);
                                }
                            },
                        )
                        .selected(e.invert),
                    );
            }
        }
    }
    if c.kind == Kind::Trend {
        panel = panel.child(ui::section_label(&t, say("曲线字段", "Traces")));
        panel = panel.child(
            action(
                "legend",
                say("透明图例", "Transparent legend"),
                cx,
                move |w| {
                    let mut b = w.doc.clone();
                    if let Some(c) = b.widget(id) {
                        c.transparent = !c.transparent;
                        w.commit(b);
                    }
                },
            )
            .selected(c.transparent),
        );
        for (i, line) in c.series.iter().enumerate() {
            let mut tools = row().flex_none().child(
                div().flex_1().child(select(
                    format!("board-axis-{i}"),
                    "Y",
                    "",
                    Some(line.axis),
                    std::iter::once((None, say("独立", "Own").to_string()))
                        .chain(
                            (0..4)
                                .map(|n| (Some(n), format!("{} {}", say("共享", "Shared"), n + 1))),
                        )
                        .collect(),
                    move |a, v, window, cx| {
                        let w = &mut a.dashboard;
                        let mut b = w.doc.clone();
                        if w.revision == rev
                            && let Some(l) = b.widget(id).and_then(|c| c.series.get_mut(i))
                        {
                            if l.axis == v {
                                return;
                            }
                            l.axis = v;
                            if let Some(detail) =
                                b.get(id).and_then(|widget| axis_review(&widget.series, i))
                            {
                                let en = a.language == Language::English;
                                let choice = window.prompt(
                                    crate::gpui::PromptLevel::Info,
                                    word(en, "共享 Y 轴", "Share Y axis"),
                                    Some(&detail),
                                    &[word(en, "取消", "Cancel"), word(en, "确定", "OK")],
                                    cx,
                                );
                                cx.spawn(async move |this, cx| {
                                    let accepted = choice.await.ok() == Some(1);
                                    let _ = this.update(cx, |a, cx| {
                                        let w = &mut a.dashboard;
                                        if accepted
                                            && a.route == crate::Route::Dashboard
                                            && w.editing
                                            && w.revision == rev
                                            && w.doc.board_id == b.board_id
                                            && w.selected == Some(id)
                                        {
                                            w.commit(b);
                                        }
                                        cx.notify();
                                    });
                                })
                                .detach();
                                return;
                            }
                            w.commit(b);
                            cx.notify()
                        }
                    },
                    cx,
                )),
            );
            if c.series.len() > 1 {
                tools = tools.child(
                    action(format!("remove-{i}"), "−", cx, move |w| {
                        if w.revision == rev {
                            let mut b = w.doc.clone();
                            b.widget(id).unwrap().remove_line(i);
                            w.commit(b);
                        }
                    })
                    .accessibility_label(say("删除", "Delete")),
                )
            }
            panel = panel
                .child(format!("S{} · {}", line.slot, line.label()))
                .child(tools)
                .child(form_row(
                    t,
                    say("单位", "Unit"),
                    name(NameField::Unit(id, i), &line.unit),
                ))
        }
    }
    panel
        .child(
            action("duplicate", say("复制", "Duplicate"), cx, move |w| {
                let mut b = w.doc.clone();
                if let Some(c) = b.get(id).cloned() {
                    let next = b.insert(c);
                    if w.commit(b) {
                        w.select_widget(next)
                    }
                }
            })
            .disabled(w.doc.widgets.len() >= 64),
        )
        .child(action("remove", say("删除", "Delete"), cx, move |w| {
            let mut b = w.doc.clone();
            b.widgets.retain(|x| x.id != id);
            w.commit(b);
        }))
}
