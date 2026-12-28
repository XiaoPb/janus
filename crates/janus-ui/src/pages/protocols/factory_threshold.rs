//! Global fallback threshold drafts. Only Save As writes a new local file;
//! no operation here changes the loaded plan or reaches device transport.
use super::*;
use janus_services::factory::{
    Threshold,
    threshold_edit::{Edit, apply_threshold_edits},
};
use std::rc::Rc;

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

pub(super) struct Editor {
    pub(super) item: Item,
    token: Rc<()>,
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
    let editor = Editor {
        item,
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
            "Edit global threshold"
        } else {
            "编辑全局阈值"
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
    let Some(threshold) = editor
        .operator
        .and_then(|op| op.threshold(&value, &upper).ok())
    else {
        protocol_operation_error(
            app,
            window.window_handle(),
            if en {
                "Select an operator and enter valid finite values; lower must not exceed upper."
            } else {
                "请选择运算符并输入有效有限数值；下限不能大于上限。"
            },
        );
        cx.notify();
        return;
    };
    let Ok(bytes) = apply_threshold_edits(
        &input.bytes,
        input.plan.chip,
        &[Edit::SetGlobal { item, threshold }],
    ) else {
        protocol_operation_error(
            app,
            window.window_handle(),
            if en {
                "Cannot validate the new threshold configuration."
            } else {
                "无法验证新的阈值配置。"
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
        tr("新全局阈值", "New global threshold")
    )));
    body = body.child(hint(tr("仅设置全局回退阈值，已有通道规则和载入计划不变。另存会规范 YAML 格式，可能丢失注释。重新导入后才生效；若依赖寄存器文件，建议另存到原目录。", "Only the global fallback changes; overrides and the loaded plan stay unchanged. Save As normalizes YAML and may omit comments. Reimport to apply; keep required register files beside the new YAML."), t));
    if d.pending {
        return body.child(hint(tr("正在另存…", "Saving…"), t));
    }
    let option_lease = lease.clone();
    let option_token = token.clone();
    let mut fields = row().flex_wrap().child(
        div().w(px(150.)).child(crate::pages::choice::select(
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
    if editor.operator.is_some_and(|op| op != Operator::Present) {
        let label = if editor.operator == Some(Operator::Range) {
            tr("下限", "Lower")
        } else {
            tr("数值", "Value")
        };
        fields = fields.child(
            row().child(hint(label, t)).child(
                div()
                    .w(px(100.))
                    .child(regular_input(&editor.value).aria_label(label)),
            ),
        );
        if editor.operator == Some(Operator::Range) {
            let label = tr("上限", "Upper");
            fields = fields.child(
                row().child(hint(label, t)).child(
                    div()
                        .w(px(100.))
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
            .disabled(editor.operator.is_none() || !editable(app, id, &lease, item, Some(&token)))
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
