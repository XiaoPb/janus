//! Global fallback and ordered channel threshold drafts. Only Save As writes a new local file;
//! no operation here changes the loaded plan or reaches device transport.
use super::*;
use janus_services::factory::{
    Threshold,
    profile::{ChannelRuleView, Profile},
    threshold_edit::{Edit, apply_threshold_edits},
};
use std::rc::Rc;

// Rule labels include channel selectors and bounds. The shorter operator
// and operand fields share a row, including both bounds for a range.
const RULE_SELECTOR_MAX_WIDTH: f32 = 560.;
const CHANNEL_LIST_WIDTH: f32 = 220.;
const OPERATOR_WIDTH: f32 = 150.;
const OPERAND_WIDTH: f32 = 100.;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operator {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    Range,
    Present,
}

impl Operator {
    const ALL: [Self; 8] = [
        Self::Lt,
        Self::Le,
        Self::Gt,
        Self::Ge,
        Self::Eq,
        Self::Ne,
        Self::Range,
        Self::Present,
    ];

    fn label(self, en: bool) -> &'static str {
        match self {
            Self::Lt => "<",
            Self::Le => "≤",
            Self::Gt => ">",
            Self::Ge => "≥",
            Self::Eq => "=",
            Self::Ne => "≠",
            Self::Range => {
                if en {
                    "Range (inclusive)"
                } else {
                    "区间（含端点）"
                }
            }
            Self::Present => {
                if en {
                    "Present"
                } else {
                    "有有效值"
                }
            }
        }
    }

    fn threshold(self, value: &str, upper: &str) -> Result<Threshold, ()> {
        let number = |s: &str| {
            s.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or(())
        };
        if self == Self::Present {
            return Ok(Threshold::Present);
        }
        let value = number(value)?;
        Ok(match self {
            Self::Lt => Threshold::Lt(value),
            Self::Le => Threshold::Le(value),
            Self::Gt => Threshold::Gt(value),
            Self::Ge => Threshold::Ge(value),
            Self::Eq => Threshold::Eq(value),
            Self::Ne => Threshold::Ne(value),
            Self::Range => {
                let upper = number(upper)?;
                if value > upper {
                    return Err(());
                }
                Threshold::Range([value, upper])
            }
            Self::Present => unreachable!(),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Scope {
    Global,
    Append,
    Replace(usize),
    Remove(usize),
}

fn parse_channels(value: &str, count: usize) -> Result<Vec<usize>, ()> {
    let mut seen = std::collections::BTreeSet::new();
    value
        .split(',')
        .map(|part| {
            let index = part.trim().parse::<usize>().map_err(|_| ())?;
            if index >= count || !seen.insert(index) {
                return Err(());
            }
            Ok(index)
        })
        .collect()
}

fn make_edit(
    item: Item,
    scope: Scope,
    operator: Option<Operator>,
    value: &str,
    upper: &str,
    channels: &str,
    count: usize,
) -> Result<Edit, ()> {
    if let Scope::Remove(index) = scope {
        return Ok(Edit::RemoveChannelRule { item, index });
    }
    let threshold = operator.ok_or(())?.threshold(value, upper)?;
    Ok(match scope {
        Scope::Global => Edit::SetGlobal { item, threshold },
        Scope::Append => Edit::AddChannelRule {
            item,
            channels: parse_channels(channels, count)?,
            threshold,
        },
        Scope::Replace(index) => Edit::ReplaceChannelRule {
            item,
            index,
            threshold,
        },
        Scope::Remove(_) => unreachable!(),
    })
}

fn selector(rule: &ChannelRuleView) -> String {
    rule.channels
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

pub(in super::super::super) fn threshold_text(value: Threshold, en: bool) -> String {
    let (op, value, upper) = operands(value);
    if op == Operator::Present {
        op.label(en).to_owned()
    } else if op == Operator::Range {
        format!("[{value}, {upper}]")
    } else {
        format!("{} {value}", op.label(en))
    }
}

fn operands(threshold: Threshold) -> (Operator, String, String) {
    let (operator, value) = match threshold {
        Threshold::Lt(v) => (Operator::Lt, v),
        Threshold::Le(v) => (Operator::Le, v),
        Threshold::Gt(v) => (Operator::Gt, v),
        Threshold::Ge(v) => (Operator::Ge, v),
        Threshold::Eq(v) => (Operator::Eq, v),
        Threshold::Ne(v) => (Operator::Ne, v),
        Threshold::Range([l, u]) => return (Operator::Range, l.to_string(), u.to_string()),
        Threshold::Present => return (Operator::Present, String::new(), String::new()),
    };
    (operator, value.to_string(), String::new())
}

pub(super) struct Editor {
    pub(super) item: Item,
    token: Rc<()>,
    scope: Scope,
    rules: Vec<ChannelRuleView>,
    channels: Entity<InputState>,
    count: usize,
    operator: Option<Operator>,
    value: Entity<InputState>,
    upper: Entity<InputState>,
}

// Check the same current binding, page and edit token at every callback.
// An earlier rendered control cannot act on a later imported configuration.
fn editable(app: &JanusApp, id: u64, lease: &Lease, item: Item, token: Option<&Rc<()>>) -> bool {
    app.protocol_panel.live.desk.current().is_some_and(|tab| {
        let d = &tab.queries.factory;
        edit_gate(
            selected(app, id, lease),
            d.pending,
            running(app, tab),
            d.threshold.as_ref().map(|e| (e.item, &e.token)),
            item,
            token,
        ) && d
            .input
            .as_ref()
            .is_some_and(|input| input.plan.steps.iter().any(|s| s.item == item))
    })
}

fn edit_gate(
    selected: bool,
    pending: bool,
    running: bool,
    editor: Option<(Item, &Rc<()>)>,
    item: Item,
    token: Option<&Rc<()>>,
) -> bool {
    selected
        && !pending
        && !running
        && match (editor, token) {
            (None, None) => true,
            (Some((current_item, current_token)), Some(token)) => {
                current_item == item && Rc::ptr_eq(current_token, token)
            }
            _ => false,
        }
}

fn begin(
    app: &mut JanusApp,
    id: u64,
    lease: &Lease,
    item: Item,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    if !editable(app, id, lease, item, None) {
        return;
    }
    let input = app
        .protocol_panel
        .live
        .desk
        .current()
        .unwrap()
        .queries
        .factory
        .input
        .as_ref()
        .unwrap();
    let Ok(rules) = Profile::channel_rule_views(&input.bytes, input.plan.chip, item) else {
        return;
    };
    let count = input
        .plan
        .steps
        .iter()
        .find(|s| s.item == item)
        .unwrap()
        .thresholds
        .len();
    let editor = Editor {
        item,
        scope: Scope::Global,
        rules,
        channels: cx.new(|cx| InputState::new(window, cx)),
        count,
        token: Rc::new(()),
        // Global thresholds cannot be inferred from effective channel values
        // (overrides can cover every channel). Require explicit entry.
        operator: None,
        value: cx.new(|cx| InputState::new(window, cx)),
        upper: cx.new(|cx| InputState::new(window, cx)),
    };
    let d = &mut app
        .protocol_panel
        .live
        .desk
        .lookup(id)
        .unwrap()
        .queries
        .factory;
    d.threshold = Some(editor);
    d.threshold_saved = false;
    cx.notify();
}

pub(super) fn edit_button(
    app: &JanusApp,
    tab: &Tab,
    item: Item,
    cx: &mut Context<JanusApp>,
) -> Button {
    let en = app.language == Language::English;
    let id = tab.id;
    let lease = tab.lease.clone();
    regular_button(Button::new(format!("factory-edit-threshold-{id}-{item:?}")))
        .label(if en {
            "Edit thresholds"
        } else {
            "编辑阈值"
        })
        .disabled(!editable(app, id, &lease, item, None))
        .on_click(JanusApp::window_listener(cx, move |app, _, win, cx| {
            begin(app, id, &lease, item, win, cx)
        }))
}

fn write_yaml(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| s.eq_ignore_ascii_case("yaml") || s.eq_ignore_ascii_case("yml"))
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    publish_local(path, bytes, extension)
}

fn save(
    app: &mut JanusApp,
    id: u64,
    lease: Lease,
    item: Item,
    token: Rc<()>,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    if !editable(app, id, &lease, item, Some(&token)) {
        return;
    }
    let en = app.language == Language::English;
    let d = &app
        .protocol_panel
        .live
        .desk
        .current()
        .unwrap()
        .queries
        .factory;
    let editor = d.threshold.as_ref().unwrap();
    let input = d.input.as_ref().unwrap();
    let value = editor.value.read(cx).value().to_string();
    let upper = editor.upper.read(cx).value().to_string();
    let Ok(edit) = make_edit(
        item,
        editor.scope,
        editor.operator,
        &value,
        &upper,
        &editor.channels.read(cx).value().to_string(),
        editor.count,
    ) else {
        protocol_operation_error(
            app,
            window.window_handle(),
            if en {
                "Select an operator and enter finite values with lower <= upper; new rules require unique, in-range channel indices."
            } else {
                "请选择操作符并输入有效有限数值，下限不得大于上限；新规则通道编号须唯一且在范围内。"
            },
        );
        cx.notify();
        return;
    };
    let Ok(bytes) = apply_threshold_edits(&input.bytes, input.plan.chip, &[edit]) else {
        protocol_operation_error(
            app,
            window.window_handle(),
            if en {
                "Cannot validate the draft: check channel overlap, valid selectors and fallback coverage."
            } else {
                "无法验证草稿：请检查通道重叠、选择器及兜底阈值覆盖。"
            },
        );
        cx.notify();
        return;
    };
    // Snapshot bytes and choose a separate local name. Existing files,
    // including the source configuration, are never overwritten.
    let name = format!(
        "factory-threshold-draft-{}.yaml",
        janus_core::time::unix_now_ms()
    );
    let picker = cx.prompt_for_new_path(&input.directory, Some(&name));
    let window = window.window_handle();
    app.protocol_panel
        .live
        .desk
        .lookup(id)
        .unwrap()
        .queries
        .factory
        .pending = true;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let result = match picker.await {
            Ok(Ok(Some(path))) => {
                // The picker may have been open across a tab close, rebind, or
                // route change. Revalidate the originating edit before any IO.
                let valid = this
                    .update(cx, |app, _| {
                        selected(app, id, &lease)
                            && app.protocol_panel.live.desk.current().is_some_and(|tab| {
                                let d = &tab.queries.factory;
                                d.pending
                                    && !running(app, tab)
                                    && d.threshold.as_ref().is_some_and(|editor| {
                                        editor.item == item && Rc::ptr_eq(&editor.token, &token)
                                    })
                            })
                    })
                    .unwrap_or(false);
                if valid {
                    Some(
                        cx.background_spawn(async move { write_yaml(&path, &bytes).is_ok() })
                            .await,
                    )
                } else {
                    None
                }
            }
            Ok(Ok(None)) => None,
            _ => Some(false),
        };
        let _ = this.update(cx, |app, cx| {
            let valid = lease.valid(app);
            let Some(tab) = app
                .protocol_panel
                .live
                .desk
                .lookup(id)
                .filter(|tab| tab.lease == lease)
            else {
                return;
            };
            let d = &mut tab.queries.factory;
            if !d.pending
                || !d
                    .threshold
                    .as_ref()
                    .is_some_and(|editor| Rc::ptr_eq(&editor.token, &token))
            {
                return;
            }
            d.pending = false;
            if valid && result == Some(true) {
                d.threshold = None;
                d.threshold_saved = true;
            }
            if valid && result == Some(false) {
                protocol_operation_error(
                    app,
                    window,
                    if en {
                        "Cannot save the YAML draft. Choose a new local .yaml or .yml file."
                    } else {
                        "无法另存 YAML 草稿，请选择新的本地 .yaml 或 .yml 文件。"
                    },
                );
            }
            cx.notify();
        });
    })
    .detach();
}

pub(super) fn render(
    app: &JanusApp,
    tab: &Tab,
    editor: &Editor,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    let en = app.language == Language::English;
    let tr = |zh: &'static str, eng: &'static str| if en { eng } else { zh };
    let id = tab.id;
    let item = editor.item;
    let token = editor.token.clone();
    let lease = tab.lease.clone();
    let d = &tab.queries.factory;
    let unit = d
        .input
        .as_ref()
        .and_then(|input| input.plan.steps.iter().find(|s| s.item == item))
        .map(|step| step.unit.as_str())
        .unwrap_or_default();
    let mut body = stack().gap(px(space::SM)).child(plain(format!(
        "{} · {}",
        name(item, en),
        tr("阈值草稿", "Threshold draft")
    )));
    body = body.child(hint(tr("单次编辑全局阈值或一条通道规则。按原顺序首个匹配优先。当前计划不变，另存可能丢失注释，需重新导入并保留配套寄存器文件。", "Edit the global fallback or a single ordered channel rule. Earlier matching rules take precedence. The loaded plan stays unchanged. Save As normalizes YAML and may omit comments. Reimport to apply; keep required register files beside the new YAML."), t));
    if d.pending {
        return body.child(hint(tr("正在另存…", "Saving…"), t));
    }
    let mut choices = vec![
        (Scope::Global, tr("全局兜底", "Global fallback").to_owned()),
        (
            Scope::Append,
            tr("追加通道规则", "Append channel rule").to_owned(),
        ),
    ];
    for (index, rule) in editor.rules.iter().enumerate() {
        let detail = format!(
            "#{} CH {}: {}",
            index + 1,
            selector(rule),
            threshold_text(rule.threshold, en)
        );
        choices.push((
            Scope::Replace(index),
            format!("{} {detail}", tr("替换", "Replace")),
        ));
        choices.push((
            Scope::Remove(index),
            format!("{} {detail}", tr("移除", "Remove")),
        ));
    }
    let scope_lease = lease.clone();
    let scope_token = token.clone();
    body = body.child(div().max_w(px(RULE_SELECTOR_MAX_WIDTH)).child(
        crate::pages::choice::select(
            format!("factory-threshold-scope-{id}-{item:?}"),
            tr("规则", "Rule"),
            tr("选择规则", "Choose rule"),
            Some(editor.scope),
            choices,
            move |app, scope, win, cx| {
                if !editable(app, id, &scope_lease, item, Some(&scope_token)) {
                    return;
                }
                let e = app
                    .protocol_panel
                    .live
                    .desk
                    .lookup(id)
                    .unwrap()
                    .queries
                    .factory
                    .threshold
                    .as_mut()
                    .unwrap();
                let (op, value, upper) = match scope {
                    Scope::Replace(index) => {
                        let Some(rule) = e.rules.get(index) else {
                            return;
                        };
                        let (op, value, upper) = operands(rule.threshold);
                        (Some(op), value, upper)
                    }
                    Scope::Remove(index) => {
                        if index >= e.rules.len() {
                            return;
                        }
                        (None, String::new(), String::new())
                    }
                    _ => (None, String::new(), String::new()),
                };
                e.scope = scope;
                // Invalidate callbacks rendered for the previous action.
                e.token = Rc::new(());
                e.operator = op;
                e.value
                    .update(cx, |input, cx| input.set_value(value, win, cx));
                e.upper
                    .update(cx, |input, cx| input.set_value(upper, win, cx));
                e.channels
                    .update(cx, |input, cx| input.set_value("", win, cx));
                cx.notify();
            },
            cx,
        ),
    ));
    if editor.scope == Scope::Append {
        body = body.child(
            row()
                .child(hint(
                    format!(
                        "{} (0..{})",
                        tr("通道，逗号分隔", "Channels, comma separated"),
                        editor.count - 1
                    ),
                    t,
                ))
                .child(
                    div()
                        .w(px(CHANNEL_LIST_WIDTH))
                        .child(regular_input(&editor.channels).aria_label(tr("通道", "Channels"))),
                ),
        );
    }
    if let Scope::Replace(index) | Scope::Remove(index) = editor.scope {
        if let Some(rule) = editor.rules.get(index) {
            body = body.child(hint(
                format!(
                    "CH {}: {} {}",
                    selector(rule),
                    threshold_text(rule.threshold, en),
                    unit
                ),
                t,
            ));
        }
    }
    if matches!(editor.scope, Scope::Remove(_)) {
        body = body.child(hint(tr("移除后使用余下规则或全局阈值，重叠或缺失覆盖时禁止保存。", "Removal uses remaining rules or global fallback; overlap or uncovered channels reject the draft."), t));
    }
    let option_lease = lease.clone();
    let option_token = token.clone();
    let mut fields = row().flex_wrap();
    if !matches!(editor.scope, Scope::Remove(_)) {
        fields = fields.child(
            div()
                .w(px(OPERATOR_WIDTH))
                .child(crate::pages::choice::select(
                    format!("factory-threshold-op-{id}-{item:?}"),
                    tr("运算符", "Operator"),
                    tr("选择运算符", "Choose operator"),
                    editor.operator,
                    Operator::ALL
                        .into_iter()
                        .map(|op| (op, op.label(en).to_string()))
                        .collect(),
                    move |app, op, _, cx| {
                        if editable(app, id, &option_lease, item, Some(&option_token)) {
                            app.protocol_panel
                                .live
                                .desk
                                .lookup(id)
                                .unwrap()
                                .queries
                                .factory
                                .threshold
                                .as_mut()
                                .unwrap()
                                .operator = Some(op);
                            cx.notify();
                        }
                    },
                    cx,
                )),
        );
    }
    if !matches!(editor.scope, Scope::Remove(_))
        && editor.operator.is_some_and(|op| op != Operator::Present)
    {
        let label = if editor.operator == Some(Operator::Range) {
            tr("下限", "Lower")
        } else {
            tr("数值", "Value")
        };
        fields = fields.child(
            row().child(hint(label, t)).child(
                div()
                    .w(px(OPERAND_WIDTH))
                    .child(regular_input(&editor.value).aria_label(label)),
            ),
        );
        if editor.operator == Some(Operator::Range) {
            let label = tr("上限", "Upper");
            fields = fields.child(
                row().child(hint(label, t)).child(
                    div()
                        .w(px(OPERAND_WIDTH))
                        .child(regular_input(&editor.upper).aria_label(label)),
                ),
            );
        }
        if !unit.is_empty() {
            fields = fields.child(hint(unit.to_owned(), t));
        }
    }
    let save_lease = lease.clone();
    let save_token = token.clone();
    fields = fields.child(
        regular_button(Button::new(format!("factory-threshold-save-{id}")))
            .label(tr("另存 YAML", "Save As YAML"))
            .primary()
            .disabled(
                (editor.operator.is_none() && !matches!(editor.scope, Scope::Remove(_)))
                    || !editable(app, id, &lease, item, Some(&token)),
            )
            .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                save(
                    app,
                    id,
                    save_lease.clone(),
                    item,
                    save_token.clone(),
                    window,
                    cx,
                )
            })),
    );
    fields = fields.child(
        regular_button(Button::new(format!("factory-threshold-cancel-{id}")))
            .label(tr("取消", "Cancel"))
            .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                if editable(app, id, &lease, item, Some(&token)) {
                    app.protocol_panel
                        .live
                        .desk
                        .lookup(id)
                        .unwrap()
                        .queries
                        .factory
                        .threshold = None;
                    cx.notify();
                }
            })),
    );
    body.child(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_actions_preserve_original_order_and_validate_selectors() {
        let source = b"project: station
version: '1'
chip: gh3220
compute_mode: mcu
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
  base_noise: {enabled: true, mode: 4, channels: 4, unit: uV, global_threshold: {value: 80}, channel_rules: [{channels: [2, 0], value: 5}, {channels: [1], operator: present}]}
";
        let item = Item::BaseNoise;
        let rules = Profile::channel_rule_views(source, Chip::Gh3220, item).unwrap();
        assert_eq!(rules[0].channels, vec![2, 0]);
        assert_eq!(rules[0].threshold, Threshold::Lt(5.));
        assert_eq!(rules[1].threshold, Threshold::Present);
        for rule in rules {
            let (op, value, upper) = operands(rule.threshold);
            assert_eq!(op.threshold(&value, &upper).unwrap(), rule.threshold);
        }
        for bad in ["", "0,0", "0,", "4", "-1", "a", "1.0"] {
            assert!(parse_channels(bad, 4).is_err(), "{bad}");
        }
        let edit = |scope, channels| {
            make_edit(item, scope, Some(Operator::Eq), "9", "", channels, 4).unwrap()
        };
        assert!(apply_threshold_edits(source, Chip::Gh3220, &[edit(Scope::Append, "0")]).is_err());
        let bytes = apply_threshold_edits(
            source,
            Chip::Gh3220,
            &[
                edit(Scope::Append, "3"),
                edit(Scope::Replace(0), ""),
                make_edit(item, Scope::Remove(1), None, "", "", "", 4).unwrap(),
            ],
        )
        .unwrap();
        let rules = Profile::channel_rule_views(&bytes, Chip::Gh3220, item).unwrap();
        assert_eq!(
            rules.iter().map(|r| r.channels.clone()).collect::<Vec<_>>(),
            vec![vec![2, 0], vec![3]]
        );
        let plan = Profile::parse(&bytes, Chip::Gh3220).unwrap();
        assert_eq!(
            plan.steps[2].thresholds,
            [
                Threshold::Eq(9.),
                Threshold::Lt(80.),
                Threshold::Eq(9.),
                Threshold::Eq(9.)
            ]
        );
    }

    #[test]
    fn legacy_overlap_visible_but_not_editable() {
        let source = b"project: station
version: '1'
chip: gh3220
compute_mode: mcu
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
  base_noise: {enabled: true, mode: 4, channels: 4, global_threshold: {value: 80}, channel_rules: [{channels: [0], value: 5}, {channels: [0, 1], value: 10}]}
";
        let rules = Profile::channel_rule_views(source, Chip::Gh3220, Item::BaseNoise).unwrap();
        assert_eq!(rules[1].threshold, Threshold::Lt(10.));
        assert_eq!(rules[1].channels, vec![0, 1]);
        assert!(
            apply_threshold_edits(
                source,
                Chip::Gh3220,
                &[Edit::RemoveChannelRule {
                    item: Item::BaseNoise,
                    index: 1
                }]
            )
            .is_err()
        );
        assert!(Profile::channel_rule_views(source, Chip::Gh3036, Item::BaseNoise).is_err());
        assert!(Profile::channel_rule_views(source, Chip::Gh3220, Item::PpgNoise).is_err());
    }

    #[test]
    fn threshold_operator_parser_uses_only_explicit_active_operands() {
        for (op, expected) in [
            (Operator::Lt, Threshold::Lt(-1.2)),
            (Operator::Le, Threshold::Le(-1.2)),
            (Operator::Gt, Threshold::Gt(-1.2)),
            (Operator::Ge, Threshold::Ge(-1.2)),
            (Operator::Eq, Threshold::Eq(-1.2)),
            (Operator::Ne, Threshold::Ne(-1.2)),
            (Operator::Range, Threshold::Range([-1.2, 3.])),
            (Operator::Present, Threshold::Present),
        ] {
            assert_eq!(op.threshold(" -1.2 ", "3").unwrap(), expected);
        }
        assert_eq!(
            Operator::Present.threshold("", "").unwrap(),
            Threshold::Present
        );
        assert_eq!(
            Operator::Range.threshold("0", "0").unwrap(),
            Threshold::Range([0., 0.])
        );
        for op in Operator::ALL
            .into_iter()
            .filter(|op| *op != Operator::Present)
        {
            for bad in ["", "NaN", "inf", "-inf", "1e999", "12 uV", "abc"] {
                assert!(op.threshold(bad, "4").is_err());
            }
        }
        for bad in ["", "NaN", "inf", "-2"] {
            assert!(Operator::Range.threshold("1", bad).is_err());
        }
    }

    #[test]
    fn threshold_editor_gate_denies_stale_lease_running_pending_and_replaced_draft() {
        let one = Rc::new(());
        let two = Rc::new(());
        let item = Item::BaseNoise;
        assert!(edit_gate(true, false, false, None, item, None));
        assert!(!edit_gate(false, false, false, None, item, None));
        assert!(!edit_gate(true, true, false, None, item, None));
        assert!(!edit_gate(true, false, true, None, item, None));
        let editor = Some((item, &one));
        assert!(edit_gate(true, false, false, editor, item, Some(&one)));
        assert!(!edit_gate(false, false, false, editor, item, Some(&one)));
        assert!(!edit_gate(true, true, false, editor, item, Some(&one)));
        assert!(!edit_gate(true, false, true, editor, item, Some(&one)));
        assert!(!edit_gate(true, false, false, editor, item, Some(&two)));
        assert!(!edit_gate(
            true,
            false,
            false,
            editor,
            Item::Lpctr,
            Some(&one)
        ));
        assert!(!edit_gate(true, false, false, editor, item, None));
        assert!(!edit_gate(true, false, false, None, item, Some(&one)));
    }

    #[test]
    fn threshold_save_is_new_yaml_and_reimport_is_required() {
        const SOURCE: &str = "project: station\nversion: '1'\nchip: gh3220\ncompute_mode: mcu\nglobal: {default_operator: lt, fail_action: stop}\ntests:\n  chip_init: {enabled: true, mode: 1}\n  chip_uid: {enabled: true, mode: 2}\n  base_noise: {enabled: true, mode: 4, channels: 4, unit: uV, global_threshold: {value: 80}, channel_rules: [{channels: [0], operator: eq, value: 5}]}\n";
        let dir = tempfile::tempdir().unwrap();
        let source_path = dir.path().join("original.yaml");
        let draft_path = dir.path().join("draft.YML");
        std::fs::write(&source_path, SOURCE).unwrap();
        let original = load(&source_path, Chip::Gh3220).ok().unwrap();
        let before = original.plan.steps[2].thresholds.clone();
        let bytes = apply_threshold_edits(
            &original.bytes,
            original.plan.chip,
            &[Edit::SetGlobal {
                item: Item::BaseNoise,
                threshold: Operator::Range.threshold("10", "20").unwrap(),
            }],
        )
        .unwrap();
        assert!(write_yaml(&source_path, &bytes).is_err());
        assert!(write_yaml(&draft_path.with_extension("json"), &bytes).is_err());
        assert!(write_yaml(Path::new("relative.yaml"), &bytes).is_err());
        write_yaml(&draft_path, &bytes).unwrap();
        assert!(write_yaml(&draft_path, &bytes).is_err());
        assert_eq!(std::fs::read(&source_path).unwrap(), SOURCE.as_bytes());
        assert_eq!(original.bytes, SOURCE.as_bytes());
        assert_eq!(original.plan.steps[2].thresholds, before);
        let reimported = load(&draft_path, Chip::Gh3220).ok().unwrap();
        assert_eq!(reimported.plan.steps[2].unit, "uV");
        assert_eq!(
            reimported.plan.steps[2].thresholds,
            [
                Threshold::Eq(5.),
                Threshold::Range([10., 20.]),
                Threshold::Range([10., 20.]),
                Threshold::Range([10., 20.])
            ]
        );
        assert_ne!(reimported.plan.sha256, original.plan.sha256);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
