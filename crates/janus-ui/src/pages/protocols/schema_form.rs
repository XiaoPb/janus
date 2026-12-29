//! Data-only form adapter. Executable capabilities are resolved from the bound
//! profile; wire labels, free text and file paths are never interpreted as commands.
use super::*;
use gpui_kit::{Anchor, component::popover::Popover};

const SELECT_MAX_WIDTH: f32 = 136.;
const COMBO_MAX_WIDTH: f32 = 170.;
const ENGLISH_OPTION_EXTRA: f32 = 32.;
const COMMAND_TITLE_WIDTH: f32 = 138.;
const COMMAND_TITLE_EN_WIDTH: f32 = 178.;
const SELECT_MIN_WIDTH: f32 = 108.;
const COMBO_MIN_WIDTH: f32 = 128.;
const FIELD_MIN_WIDTH: f32 = 132.;
const INPUT_MIN_WIDTH: f32 = 62.;
const COMMAND_MIN_WIDTH: f32 = 144.;
const HELP_WIDTH: f32 = 280.;
const ACTION_MIN_WIDTH: f32 = 84.;
#[path = "device_form.rs"]
mod device_form;
#[path = "factory_form.rs"]
mod factory_form;
#[path = "function_picker.rs"]
mod function_picker;
#[path = "local_readout.rs"]
mod local_readout;
#[path = "register_form.rs"]
mod register_form;
#[path = "rpc_clock.rs"]
mod rpc_clock;
#[path = "rpc_form.rs"]
mod rpc_form;
#[path = "sampling_form.rs"]
mod sampling_form;
use janus_services::command_schema::{self, CommandRow, Control, Page, RowState, Widget};

fn tr(en: bool, zh: &str, english: &str) -> String {
    if en { english } else { zh }.to_owned()
}
fn key(r: &CommandRow, c: &Control) -> String {
    format!("{}.{}", r.id, c.id)
}
impl Queries {
    fn select_page(&mut self, index: usize) {
        self.reset();
        self.page = index;
    }
    fn set_choice(&mut self, key: String, value: u32) {
        self.reset();
        self.choices.insert(key, value);
    }
    fn choice(&self, r: &CommandRow, c: &Control) -> Option<u32> {
        self.choices
            .get(&key(r, c))
            .copied()
            .or_else(|| c.options.first().map(|o| o.value))
    }
    fn kind(&self, r: &CommandRow) -> Option<u8> {
        let c = r
            .controls
            .iter()
            .find(|c| c.bind.as_deref() == Some("kind"))?;
        let v = self.choice(r, c)?;
        c.options
            .iter()
            .any(|o| o.value == v)
            .then_some(v)?
            .try_into()
            .ok()
    }
    fn eligible(&self, r: &CommandRow, p: &Profile) -> bool {
        matches!(r.state, RowState::Query | RowState::Preview)
            && p.commands.iter().any(|cmd| {
                Some(&cmd.id) == r.capability.as_ref()
                    && cmd.disabled_reason.is_none()
                    && self
                        .kind(r)
                        .map_or_else(|| cmd.options.is_empty(), |n| cmd.options.contains(&n))
            })
    }
    fn may_send(&self, r: &CommandRow, p: &Profile) -> bool {
        r.state == RowState::Query && p.protocol == "gh-uprotocol" && self.eligible(r, p)
    }
}
fn current(tab: &Tab) -> Option<&'static Page> {
    command_schema::builtin(tab.lease.binding.protocol.id)
        .ok()?
        .pages
        .get(tab.queries.page)
}
pub(in crate::pages::protocols::live::workspace) fn initialize(
    tab: &mut Tab,
    win: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    let Some(page) = current(tab) else { return };
    let id = tab.id;
    let binding = tab.lease.binding;
    for r in &page.rows {
        for c in &r.controls {
            if c.widget == Widget::DateTime {
                rpc_clock::init(tab, r, win, cx);
            }
            if c.widget != Widget::Input {
                continue;
            }
            tab.queries.inputs.entry(key(r, c)).or_insert_with(|| {
                let state = cx.new(|cx| InputState::new(win, cx));
                if (r.state == RowState::Register && c.id == "count")
                    || (r.state == RowState::RpcAction && c.id == "read_len")
                {
                    state.update(cx, |input, cx| input.set_value("1", win, cx));
                }
                if r.state == RowState::DeviceAction
                    && matches!(c.id.as_str(), "slot" | "extra" | "thr")
                {
                    state.update(cx, |input, cx| {
                        input.set_value(if c.id == "thr" { "3" } else { "0" }, win, cx)
                    });
                }
                cx.subscribe(&state, move |app, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change)
                        && let Some(tab) = app
                            .protocol_panel
                            .live
                            .desk
                            .lookup(id)
                            .filter(|tab| tab.lease.binding == binding)
                    {
                        tab.queries.reset();
                        tab.queries.output.remove(&r.id);
                        cx.notify();
                    }
                })
                .detach();
                state
            });
        }
    }
}

use janus_services::command_schema::{OutputEncoding, OutputSource};

/// Slice only the already-matched L2 reply value, never arbitrary transport bytes.
fn result_value(source: Option<&OutputSource>, bytes: &[u8]) -> Option<String> {
    let source = source?;
    let data = bound_slice(source, bytes)?;
    Some(match &source.encoding {
        OutputEncoding::U8 => u8::from_be_bytes(data.try_into().ok()?).to_string(),
        OutputEncoding::BeU32 => format!("0x{:08X}", u32::from_be_bytes(data.try_into().ok()?)),
        OutputEncoding::Utf8OrHex => std::str::from_utf8(data)
            .ok()
            .filter(|s| {
                !s.chars().any(|c| {
                    c.is_control() || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
            })
            .map(str::to_owned)
            .unwrap_or_else(|| hex(data)),
        OutputEncoding::Hex => hex(data),
    })
}
fn bound_slice<'a>(source: &OutputSource, bytes: &'a [u8]) -> Option<&'a [u8]> {
    let tail = bytes.get(source.offset..)?;
    let data = tail.get(..source.length.unwrap_or(tail.len()))?;
    (!data.is_empty()).then_some(data)
}
fn readout(
    q: &Queries,
    r: &CommandRow,
    c: &Control,
    last: Option<&TypedStatus>,
    protocol: &str,
    en: bool,
) -> Option<String> {
    let (rid, kind) = q.output.get(&r.id)?;
    if *kind != q.kind(r) {
        return None;
    }
    let s = last
        .into_iter()
        .chain(q.previous.iter().map(|(s, _)| s))
        .find(|s| {
            s.request_id == *rid
                && if s.id == "gh3220.conn_status" {
                    matches!(
                        (&s.phase, s.value.as_deref()),
                        (TypedPhase::Matched, Some([0])) | (TypedPhase::Rejected, Some([1]))
                    )
                } else {
                    s.phase == TypedPhase::Matched
                }
                && Some(&s.id) == r.capability.as_ref()
        })?;
    if r.state == RowState::RpcAction {
        return rpc_form::output(&r.id, s.value.as_deref()?, en);
    }
    if r.state == RowState::Factory {
        return factory_form::output(&r.id, &c.id, s.value.as_deref()?, en);
    }
    if c.format.as_deref() == Some("function_mask") {
        let source = c.source.as_ref()?;
        if source.encoding != OutputEncoding::BeU32 {
            return None;
        }
        let data = bound_slice(source, s.value.as_deref()?)?;
        return Some(function_picker::summary(
            protocol,
            u32::from_be_bytes(data.try_into().ok()?),
            en,
        ));
    }
    result_value(c.source.as_ref(), s.value.as_deref()?)
}
fn activate(
    app: &mut JanusApp,
    id: u64,
    binding: StreamBinding,
    r: &'static CommandRow,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    let desk = &app.protocol_panel.live.desk;
    let Some(tab) = desk.current().filter(|tab| {
        app.route == Route::Protocols
            && tab.id == id
            && tab.lease.binding == binding
            && tab.lease.valid(app)
    }) else {
        return;
    };
    if !current(tab).is_some_and(|page| page.rows.iter().any(|other| std::ptr::eq(other, r))) {
        return;
    }
    let b = tab.lease.binding;
    if app.service.gh_rpc_config_requires_reconnect(b) {
        return;
    }
    let Ok(profile) = app.service.bound_profile(b) else {
        return;
    };
    let Some(command) = r.capability.as_deref() else {
        return;
    };
    let count = app.service.gh_rpc_config_count(b);
    let rpc = rpc_form::allowed(
        &tab.queries,
        r,
        &profile,
        app.service.can_prepare_gh_rpc(b),
        count,
    );
    let gate = app.service.can_prepare_gh3220(b);
    let started = app.service.gh3220_started_mask(b);
    let factory = app.service.gh3220_factory_active(b);
    let register = factory_form::allowed(r, &profile, gate, started, factory)
        || (!factory
            && (register_form::allowed(r, &profile, gate)
                || sampling_form::allowed(r, &profile, gate)
                || device_form::allowed(r, &profile, gate, started, || {
                    app.service.gh3220_idle_confirmed(b)
                })));
    let en = app.language == Language::English;
    let Some(tab) = app.protocol_panel.live.desk.lookup(id) else {
        return;
    };
    let q = &mut tab.queries;
    if !(rpc || register || (count.is_none() && q.eligible(r, &profile)))
        || app.service.capabilities(b.device_id).is_none()
    {
        return;
    }
    q.reset();
    q.focus = Some(&r.id);
    q.output.remove(&r.id);
    let prepared = if rpc {
        let draft = rpc_form::draft(q, r, en, cx, count, |ids| {
            app.service.protocol_function_mask(b, ids).ok()
        });
        let cmd = match draft {
            Ok(cmd) => cmd,
            Err(detail) => {
                protocol_operation_error(app, window.window_handle(), detail);
                cx.notify();
                return;
            }
        };
        app.service
            .prepare_gh_rpc(b, &cmd)
            .map_err(|e| e.to_string())
    } else if register {
        let draft = if r.state == RowState::Factory {
            factory_form::draft(q, r, en)
        } else if r.state == RowState::DeviceAction {
            device_form::draft(q, r, en, cx, |ids| {
                app.service.protocol_function_mask(b, ids).ok()
            })
        } else if r.state == RowState::Sampling {
            sampling_form::draft(q, r, en, |ids| {
                app.service.protocol_function_mask(b, ids).ok()
            })
        } else {
            register_form::draft(q, r, en, cx)
        };
        draft.and_then(|cmd| {
            app.service
                .prepare_gh3220(b, &cmd)
                .map_err(|e| e.to_string())
        })
    } else {
        app.service
            .prepare_typed(b, command, q.kind(r))
            .map_err(|e| e.to_string())
    };
    match prepared {
        Err(_)
            if rpc
                && app
                    .service
                    .typed_status(b)
                    .is_some_and(|s| s.phase == TypedPhase::TimedOut) =>
        {
            protocol_operation_error(
                app,
                window.window_handle(),
                tr(
                    en,
                    "请求超时，请重新连接",
                    "Request timed out. Reconnect the device",
                ),
            )
        }
        Err(_) => protocol_operation_error(
            app,
            window.window_handle(),
            tr(
                en,
                "无法准备命令，请检查参数及设备状态",
                "Cannot prepare the command; check parameters and device state",
            ),
        ),
        Ok(ticket) if !(rpc || register || q.may_send(r, &profile)) => q.ticket = Some(ticket),
        Ok(ticket) if rpc && r.id == "work_mode" => {
            rpc_form::confirm_work_mode(app, id, r, ticket, window, cx)
        }
        Ok(ticket) => submit(app, id, r, ticket, window.window_handle()),
    }
    cx.notify();
}
fn submit(
    app: &mut JanusApp,
    id: u64,
    r: &CommandRow,
    ticket: TypedPreview,
    window: gpui_kit::AnyWindowHandle,
) {
    let b = ticket.binding();
    let Some(tab) = app
        .protocol_panel
        .live
        .desk
        .lookup(id)
        .filter(|tab| tab.lease.binding == b)
    else {
        return;
    };
    let q = &mut tab.queries;
    // The service revalidates the original, single-use ticket at submission.
    let bytes = hex(ticket.bytes());
    if let Some(s) = app.service.typed_status(b) {
        q.remember(s);
    }
    match app.service.submit_typed(ticket) {
        Ok(rid) => {
            q.sent = Some((rid, bytes));
            q.output.insert(r.id.clone(), (rid, q.kind(r)));
        }
        Err(_) => protocol_operation_error(
            app,
            window,
            tr(
                app.language == Language::English,
                "发送失败，请检查连接",
                "Send failed; check the connection",
            ),
        ),
    }
}
struct Form<'a> {
    app: &'a JanusApp,
    tab: &'a Tab,
    p: &'a Profile,
    last: Option<TypedStatus>,
    en: bool,
    t: Tokens,
    blocked: bool,
    register_allowed: bool,
    started: Option<u32>,
}
impl Form<'_> {
    fn control(
        &self,
        r: &'static CommandRow,
        c: &'static Control,
        cx: &mut Context<JanusApp>,
    ) -> Div {
        let q = &self.tab.queries;
        let id = self.tab.id;
        let binding = self.tab.lease.binding;
        let k = key(r, c);
        let label = tr(self.en, &c.label, &c.label_en);
        let field = match c.widget {
            Widget::Select => div().flex_1().min_w(px(SELECT_MIN_WIDTH)).max_w(px(
                SELECT_MAX_WIDTH + if self.en { ENGLISH_OPTION_EXTRA } else { 0. },
            )),
            Widget::Combobox => div().flex_1().min_w(px(COMBO_MIN_WIDTH)).max_w(px(
                COMBO_MAX_WIDTH + if self.en { ENGLISH_OPTION_EXTRA } else { 0. },
            )),
            _ => div().flex_1().min_w(px(FIELD_MIN_WIDTH)),
        };
        let ident = format!("schema-{id}-{}-{k}", binding.generation);
        if c.widget == Widget::Combobox
            && (c.options_from.as_deref() == Some("protocol_functions")
                || (r.state == RowState::DeviceAction && r.id == "report_event")
                || (r.state == RowState::Sampling && c.id == "slot_en"))
        {
            return field.child(function_picker::picker(self.tab, r, c, self.en, cx));
        }
        match c.widget {
            Widget::Label if r.state == RowState::RpcAction && r.id == "download" => {
                field.child(hint(
                    match self.app.service.gh_rpc_config_count(binding) {
                        _ if self.app.service.gh_rpc_config_requires_reconnect(binding) => tr(
                            self.en,
                            "配置中断，请重连",
                            "Transfer interrupted; reconnect",
                        ),
                        Some(n) => format!("{label} · {n}/300"),
                        None => tr(self.en, "未开始", "Not started"),
                    },
                    self.t,
                ))
            }
            Widget::DateTime => field.child(rpc_clock::render(q, r, self.en, self.t, cx)),
            // The Kit's shared Select disables its trigger when there are no
            // selectable options. Keep that field visible rather than using text.
            Widget::Select | Widget::Combobox => {
                let opts = c
                    .options
                    .iter()
                    .map(|o| (o.value, tr(self.en, &o.label, &o.label_en)))
                    .collect();
                let change = move |app: &mut JanusApp,
                                   v: u32,
                                   _: &mut Window,
                                   cx: &mut Context<JanusApp>| {
                    if let Some(tab) = app
                        .protocol_panel
                        .live
                        .desk
                        .lookup(id)
                        .filter(|tab| tab.lease.binding == binding)
                        && current(tab)
                            .is_some_and(|page| page.rows.iter().any(|row| std::ptr::eq(row, r)))
                    {
                        tab.queries.output.remove(&r.id);
                        tab.queries.set_choice(k.clone(), v);
                        cx.notify();
                    }
                };
                field.child(if c.widget == Widget::Combobox {
                    crate::pages::choice::searchable_select(
                        ident,
                        label.clone(),
                        label,
                        q.choice(r, c),
                        opts,
                        change,
                        cx,
                    )
                } else {
                    select(
                        ident,
                        label.clone(),
                        label,
                        q.choice(r, c),
                        opts,
                        change,
                        cx,
                    )
                })
            }
            Widget::Input if q.inputs.contains_key(&k) => field.child(
                row()
                    .child(hint(label.clone(), self.t).flex_shrink_0())
                    .child(
                        div().flex_1().min_w(px(INPUT_MIN_WIDTH)).child(
                            regular_input(&q.inputs[&k])
                                .aria_label(label)
                                .disabled(c.format.as_deref() == Some("path")),
                        ),
                    ),
            ),
            Widget::ReadOnly => {
                let value = if local_readout::supported(binding.protocol.id, r) {
                    local_readout::value(self.app, self.tab, r, self.en)
                } else {
                    readout(q, r, c, self.last.as_ref(), self.p.protocol, self.en)
                };
                if let Some(value) = value {
                    let text = format!("{label} · {value}");
                    field.child(
                        regular_button(Button::new(ident))
                            .neutral_outline()
                            .w_full()
                            .tooltip(format!(
                                "{} · {}",
                                tr(self.en, "复制结果", "Copy result"),
                                value
                            ))
                            .child(plain(text).truncate())
                            .on_click(crate::JanusApp::window_listener(cx, move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))
                            })),
                    )
                } else {
                    field.child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(space::MD))
                            .min_h(px(control::FORM))
                            .rounded(crate::ui::design::corner::MD)
                            .bg(rgb(self.t.surface_hover))
                            .child(hint(label, self.t).min_w_0().truncate()),
                    )
                }
            }
            _ => field.child(hint(label, self.t)),
        }
    }
    fn row(&self, r: &'static CommandRow, cx: &mut Context<JanusApp>) -> Div {
        let id = self.tab.id;
        let binding = self.tab.lease.binding;
        let q = &self.tab.queries;
        let factory = self.app.service.gh3220_factory_active(binding);
        let register =
            factory_form::allowed(r, self.p, self.register_allowed, self.started, factory)
                || (!factory
                    && (register_form::allowed(r, self.p, self.register_allowed)
                        || sampling_form::allowed(r, self.p, self.register_allowed)
                        || device_form::allowed(
                            r,
                            self.p,
                            self.register_allowed,
                            self.started,
                            || self.app.service.gh3220_idle_confirmed(binding),
                        )));
        let count = self.app.service.gh_rpc_config_count(binding);
        let rpc = rpc_form::allowed(
            q,
            r,
            self.p,
            self.app.service.can_prepare_gh_rpc(binding),
            count,
        );
        let enabled = !self.app.service.gh_rpc_config_requires_reconnect(binding)
            && (rpc || register || (count.is_none() && q.eligible(r, self.p)));
        use crate::ui::grid::{Columns, Grid};
        let grid = Grid::new(q.grid_width.get(), Columns::TwentyFour);
        let title_min = if self.en {
            COMMAND_TITLE_EN_WIDTH
        } else {
            COMMAND_TITLE_WIDTH
        };
        let wide = grid.fits(&[
            (5, title_min),
            (15, COMMAND_MIN_WIDTH),
            (4, if self.en { 128. } else { ACTION_MIN_WIDTH }),
        ]);
        let mut middle = row().flex_wrap().min_w_0();
        if let Some(status) = factory_form::feedback(q, r, self.last.as_ref(), self.app.language) {
            middle = middle.child(plain(status).text_color(rgb(self.t.warn)));
        }
        let mut actions = row().flex_wrap().justify_end().min_w_0();
        let note = if r.capability.as_deref() == Some("gh3220.work_mode") {
            let selected = |key: &str| {
                q.functions
                    .get(key)
                    .and_then(|ids| self.app.service.protocol_function_mask(binding, ids).ok())
                    .unwrap_or_default()
            };
            let draft = q
                .choice(r, &r.controls[0])
                .map(|mode| (mode as u8, selected("work_mode.func_mask")));
            Some(sampling_form::guidance(
                r,
                self.app.service.gh3220_acknowledged_mode(binding),
                draft,
                selected("start.func_mask"),
                self.last
                    .as_ref()
                    .is_some_and(|s| s.id == "gh3220.start" && s.phase == TypedPhase::Rejected),
                self.en,
            ))
        } else if matches!(
            r.capability.as_deref(),
            Some("gh3220.conn_status" | "gh3220.load_reg_list")
        ) {
            if self.en {
                r.note_en.clone()
            } else {
                r.note.clone()
            }
        } else {
            None
        };
        let name = tr(self.en, &r.label, &r.label_en);
        let mut title = row()
            .gap(px(space::XS))
            .min_w_0()
            .flex_shrink_0()
            .child(plain(name.clone()).min_w_0());
        if let Some(note) = &note {
            title = title.child(
                Popover::new(format!("schema-info-{id}-{}", r.id))
                    .anchor(Anchor::TopLeft)
                    .trigger(
                        Button::new(format!("schema-help-{id}-{}", r.id))
                            .ghost()
                            .w(px(control::ICON_COMPACT))
                            .h(px(control::ICON_COMPACT))
                            .p_0()
                            .flex_shrink_0()
                            .child(Icon::new(IconId::Info).size(px(control::INLINE_ICON)))
                            .tooltip(note.clone())
                            .accessibility_label(format!("{name} · {note}")),
                    )
                    .child(
                        stack()
                            .p(px(space::MD))
                            .w(px(HELP_WIDTH))
                            .child(plain(name))
                            .child(hint(note.clone(), self.t)),
                    ),
            );
        }
        for c in &r.controls {
            if c.widget == Widget::Button {
                if let Some(action) = local_readout::local_action(self, r, c, cx) {
                    actions = actions.child(action);
                    continue;
                }
                let label = if !rpc && r.state == RowState::Preview {
                    tr(self.en, "预览", "Preview")
                } else if r.state == RowState::RpcAction && r.id == "download" && count.is_some() {
                    tr(self.en, "结束下载", "Finish transfer")
                } else {
                    tr(self.en, &c.label, &c.label_en)
                };
                let action = regular_button(Button::new(format!("run-{id}-{}", key(r, c))))
                    .label(label.clone())
                    .min_w(px(ACTION_MIN_WIDTH))
                    .disabled(!enabled || self.blocked)
                    .tooltip(note.clone().unwrap_or_else(|| label.clone()))
                    .on_click(crate::JanusApp::window_listener(
                        cx,
                        move |app, _, window, cx| activate(app, id, binding, r, window, cx),
                    ));
                actions = actions.child(if enabled {
                    action.neutral_outline()
                } else {
                    action
                });
            } else {
                middle = middle.child(self.control(r, c, cx));
            }
        }
        let fields = if wide {
            row()
                .gap(px(grid.gutter()))
                .child(title.w(px(grid.span(5))).flex_none())
                .child(middle.w(px(grid.span(15))).flex_none())
                .child(actions.w(px(grid.span(4))).flex_none())
        } else {
            stack()
                .gap(px(space::SM))
                .child(title.w_full())
                .child(middle.w_full())
                .child(actions.w_full())
        };
        let mut line = stack()
            .gap(px(space::XS))
            .py(px(space::SM))
            .border_t_1()
            .border_color(rgb(self.t.line))
            .child(fields);
        if q.focus == Some(r.id.as_str()) {
            if let Some(ticket) = &q.ticket {
                let caption = format!("TX · {}", hex(ticket.bytes()));
                let mut preview = row()
                    .flex_wrap()
                    .child(hint(caption, self.t))
                    .child(div().flex_1());
                if ticket.is_expired() {
                    preview = preview.child(hint(
                        tr(self.en, "已过期，请重新预览", "Expired. Preview again."),
                        self.t,
                    ));
                }
                line = line.child(preview);
            }
        }
        line
    }
}
pub(in crate::pages::protocols::live::workspace) fn render(
    app: &JanusApp,
    tab: &Tab,
    p: &Profile,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    let en = app.language == Language::English;
    let mut card = panel(t);
    let Ok(schema) = command_schema::builtin(p.protocol) else {
        return card;
    };
    let id = tab.id;
    let binding = tab.lease.binding;
    let mut sections = row().flex_wrap();
    for (i, page) in schema.pages.iter().enumerate() {
        let button = regular_button(Button::new(format!("schema-page-{id}-{}", page.id)))
            .label(tr(en, &page.title, &page.title_en))
            .on_click(crate::JanusApp::window_listener(
                cx,
                move |app, _, win, cx| {
                    if let Some(tab) = app
                        .protocol_panel
                        .live
                        .desk
                        .lookup(id)
                        .filter(|tab| tab.lease.binding == binding)
                        && tab.queries.page != i
                    {
                        tab.queries.select_page(i);
                        initialize(tab, win, cx);
                        cx.notify();
                    }
                },
            ));
        sections = sections.child(if i == tab.queries.page {
            button.primary()
        } else {
            button.ghost()
        });
    }
    let measured = tab.queries.grid_width.clone();
    card = card
        .child(sections.w_full())
        .on_children_prepainted(move |children, window, _| {
            if let Some(bounds) = children.first() {
                let width = f32::from(bounds.size.width);
                if (measured.replace(width) - width).abs() >= 0.5 {
                    window.refresh();
                }
            }
        });
    let last = app.service.typed_status(tab.lease.binding);
    let blocked = factory_job::running(app, tab)
        || app
            .service
            .capabilities(tab.lease.binding.device_id)
            .is_none()
        || last
            .as_ref()
            .is_some_and(|s| matches!(s.phase, TypedPhase::Queued | TypedPhase::Transmitted));
    let form = Form {
        app,
        tab,
        p,
        last,
        en,
        t,
        blocked,
        register_allowed: app.service.can_prepare_gh3220(binding),
        started: app.service.gh3220_started_mask(binding),
    };
    if let Some(page) = schema.pages.get(tab.queries.page) {
        if page.id == "factory" && matches!(p.protocol, "gh-uprotocol" | "gh-rpc") && !app.is_mock()
        {
            card = card.child(factory_job::render(app, tab, t, cx));
        }
        for r in &page.rows {
            card = card.child(form.row(r, cx));
        }
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;
    fn find(protocol: &str, id: &str) -> &'static CommandRow {
        command_schema::builtin(protocol)
            .unwrap()
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .find(|r| r.id == id)
            .unwrap()
    }
    #[test]
    fn empty_options_leave_a_disabled_field_with_no_executable_value() {
        let mut row = find("gh-uprotocol", "version").clone();
        let mut q = Queries::default();
        let k = key(&row, &row.controls[0]);
        row.controls[0].options.clear();
        assert_eq!(q.choice(&row, &row.controls[0]), None);
        q.set_choice(k, 1);
        let profile = janus_services::profile::builtin("gh-uprotocol").unwrap();
        assert!(!q.eligible(&row, &profile));
    }
    #[test]
    fn only_registered_gh_queries_dispatch_directly() {
        for protocol in ["gh-uprotocol", "gh-rpc"] {
            let profile = janus_services::profile::builtin(protocol).unwrap();
            let schema = command_schema::builtin(protocol).unwrap();
            let q = Queries::default();
            let mut enabled = vec![];
            for r in schema.pages.iter().flat_map(|p| &p.rows) {
                if q.may_send(r, &profile) {
                    enabled.push(r.capability.as_deref().unwrap());
                }
                if matches!(
                    r.state,
                    RowState::Unavailable | RowState::Receive | RowState::Local
                ) {
                    assert!(!q.eligible(r, &profile));
                }
            }
            enabled.sort_unstable();
            if protocol == "gh-uprotocol" {
                assert_eq!(
                    enabled,
                    [
                        "gh3220.debug_status",
                        "gh3220.max_len",
                        "gh3220.opened_func",
                        "gh3220.version"
                    ]
                );
            } else {
                assert!(enabled.is_empty());
                assert!(q.eligible(find(protocol, "version"), &profile));
            }
        }
    }
    #[test]
    fn idle_only_actions_require_current_confirmation_at_both_gates() {
        let profile = janus_services::profile::builtin("gh-uprotocol").unwrap();
        for id in ["conn_status", "load_reg_list"] {
            let row = find("gh-uprotocol", id);
            assert!(!Queries::default().eligible(row, &profile));
            assert!(!device_form::allowed(row, &profile, true, None, || false));
            assert!(!device_form::allowed(row, &profile, true, Some(1), || true));
            assert!(!device_form::allowed(row, &profile, false, None, || true));
            assert!(device_form::allowed(row, &profile, true, None, || true));
        }
    }
    #[test]
    fn choices_and_page_switches_scope_preview_to_one_device() {
        let r = find("gh-uprotocol", "version");
        let c = r
            .controls
            .iter()
            .find(|c| c.bind.as_deref() == Some("kind"))
            .unwrap();
        let mut a = Queries::default();
        let other = Queries::default();
        a.focus = Some(&r.id);
        a.set_choice(key(r, c), 10);
        assert!(a.focus.is_none());
        assert_eq!(a.kind(r), Some(10));
        assert_eq!(other.kind(r), Some(1));
        a.focus = Some(&r.id);
        a.select_page(1);
        assert!(a.focus.is_none());
        assert_eq!(a.kind(r), Some(10));
        let mut profile = janus_services::profile::builtin("gh-uprotocol").unwrap();
        a.set_choice(key(r, c), 257);
        assert!(!a.eligible(r, &profile));
        profile.commands.clear();
        assert!(!other.may_send(r, &profile));
    }
    #[test]
    fn readout_requires_matching_request_command_and_argument() {
        let r = find("gh-uprotocol", "version");
        let output = r
            .controls
            .iter()
            .find(|c| c.widget == Widget::ReadOnly)
            .unwrap();
        let mut q = Queries::default();
        q.output.insert(r.id.clone(), (12, Some(1)));
        let mut s = TypedStatus {
            id: "gh3220.version".into(),
            request_id: 12,
            phase: TypedPhase::Matched,
            elapsed_ms: 9,
            value: Some(b"v2".to_vec()),
        };
        assert_eq!(
            readout(&q, r, output, Some(&s), "gh-uprotocol", true).as_deref(),
            Some("v2")
        );
        s.request_id = 13;
        assert!(readout(&q, r, output, Some(&s), "gh-uprotocol", true).is_none());
        s.request_id = 12;
        s.phase = TypedPhase::Failed;
        assert!(readout(&q, r, output, Some(&s), "gh-uprotocol", true).is_none());
        s.phase = TypedPhase::Matched;
        s.id = "gh3036.version".into();
        assert!(readout(&q, r, output, Some(&s), "gh-uprotocol", true).is_none());
        s.id = "gh3220.version".into();
        q.output.insert(r.id.clone(), (12, Some(10)));
        assert!(readout(&q, r, output, Some(&s), "gh-uprotocol", true).is_none());
    }

    #[test]
    fn link_readout_requires_exact_status_and_request() {
        let row = find("gh-uprotocol", "conn_status");
        let mut q = Queries::default();
        q.output.insert(row.id.clone(), (12, None));
        let mut status = TypedStatus {
            id: "gh3220.conn_status".into(),
            request_id: 12,
            phase: TypedPhase::Matched,
            elapsed_ms: 9,
            value: Some(vec![0]),
        };
        let output =
            |s: &TypedStatus| readout(&q, row, &row.controls[0], Some(s), "gh-uprotocol", true);
        assert_eq!(output(&status).as_deref(), Some("00"));
        status.phase = TypedPhase::Rejected;
        status.value = Some(vec![1]);
        assert_eq!(output(&status).as_deref(), Some("01"));
        status.request_id = 13;
        assert!(output(&status).is_none());
        status.request_id = 12;
        status.value = Some(vec![0xff]);
        assert!(output(&status).is_none());
    }

    #[test]
    fn output_schema_requires_exact_bounds_and_safe_text() {
        let decode = |offset, length, encoding, bytes: &[u8]| {
            result_value(
                Some(&OutputSource {
                    offset,
                    length,
                    encoding,
                }),
                bytes,
            )
        };
        use OutputEncoding::*;
        assert_eq!(
            decode(1, Some(4), BeU32, &[36, 1, 2, 3, 4]).as_deref(),
            Some("0x01020304")
        );
        assert_eq!(
            decode(0, Some(1), U8, &[36, 1, 2, 3, 4]).as_deref(),
            Some("36")
        );
        assert_eq!(
            decode(1, None, Hex, &[0, 0xab, 0xff]).as_deref(),
            Some("AB FF")
        );
        assert_eq!(decode(0, None, Utf8OrHex, b"A\n").as_deref(), Some("41 0A"));
        assert_eq!(decode(0, None, Utf8OrHex, &[255]).as_deref(), Some("FF"));
        assert_eq!(
            decode(0, None, Utf8OrHex, "固件".as_bytes()).as_deref(),
            Some("固件")
        );
        assert!(decode(1, Some(4), BeU32, &[1, 2, 3, 4]).is_none());
        assert!(decode(0, None, U8, &[1, 2]).is_none());
        assert!(decode(1, Some(usize::MAX), Hex, &[1]).is_none());
        assert!(decode(usize::MAX, None, Hex, &[1]).is_none());
        assert!(decode(0, Some(0), Hex, &[1]).is_none());
        assert!(result_value(None, &[1]).is_none());
    }
}
