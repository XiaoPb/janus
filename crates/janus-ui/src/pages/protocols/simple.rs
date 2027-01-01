//! Per-binding drafts; preview never reads from or writes to a device.
use super::*;
use gpui_kit::{InteractiveElement, StatefulInteractiveElement};
pub(super) struct Draft {
    pattern: Entity<InputState>,
    mapping: Entity<InputState>,
    prefix: Prefix,
    named: bool,
    parameter: Entity<InputState>,
    sample: Entity<InputState>,
    result: Option<Result<Vec<String>, Notice>>,
    field: Option<(String, String)>,
}
pub(super) fn initialize(
    tab: &mut Tab,
    applied: Option<AppliedDraft>,
    win: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    let b = tab.lease.binding;
    if tab.simple.is_some() || simple_schema::builtin(b.protocol.id).is_none() {
        return;
    }
    let id = tab.id;
    let (p, m, options) = applied
        .filter(|(old, _, _, _)| *old == b)
        .map(|(_, p, m, options)| (p, m, options))
        .unwrap_or_else(|| {
            let (p, m) = defaults(b.protocol.id);
            (p, m, Options::default())
        });
    let mut input = |value: String| {
        let state = cx.new(|cx| InputState::new(win, cx).default_value(value));
        cx.subscribe(&state, move |app, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(d) = app
                    .protocol_panel
                    .live
                    .desk
                    .lookup(id)
                    .filter(|tab| tab.lease.binding == b)
                    .and_then(|tab| tab.simple.as_mut())
            {
                d.result = None;
                cx.notify();
            }
        })
        .detach();
        state
    };
    tab.simple = Some(Draft {
        pattern: input(p),
        mapping: input(m),
        prefix: options.prefix,
        named: options.named,
        parameter: input(options.parameter),
        sample: input(String::new()),
        result: None,
        field: None,
    });
}
fn draft(app: &mut JanusApp, id: u64, b: StreamBinding) -> Option<&mut Draft> {
    let tab = app.protocol_panel.live.desk.current()?;
    if app.route != Route::Protocols
        || tab.id != id
        || tab.lease.binding != b
        || !tab.lease.valid(app)
    {
        return None;
    }
    app.protocol_panel.live.desk.lookup(id)?.simple.as_mut()
}
pub(in crate::pages::protocols::live) fn fields(
    form: &'static simple_schema::Form,
    pattern: &Entity<InputState>,
    mapping: &Entity<InputState>,
    named: bool,
    lang: Language,
    t: Tokens,
) -> Div {
    let mut controls = row().flex_wrap();
    for field in &form.fields {
        if named && field.id == "pattern" {
            continue;
        }
        let label = if named && field.id == "mapping" {
            wf(lang, "字段映射", "Field mapping")
        } else if lang == Language::English {
            field.label_en.as_str()
        } else {
            field.label.as_str()
        };
        let state = if field.id == "pattern" {
            pattern
        } else {
            mapping
        };
        let control = labeled(label, regular_input(state).aria_label(label), t);
        if form.id == "native-frame" {
            let help = if field.id == "pattern" {
                "cobs / slip / line (JSON)"
            } else {
                wf(
                    lang,
                    "先映射源字段，再按顺序派生；JSON 指针需双引号。\nmsgpack;ax:x;ay:y;x>scaled:0.5:1\ntlv-le;1/i16:x;2/f32:y\ntlv-be;1/i16:x;2/f32:y\njson;\"/x\":x;\"/y\":y;x>avg:1:0:mean:8;x>mv:unit:V:mV\nline 模式试解仍输入 HEX（包含 0A）。",
                    "Map source fields first, then derive. Quote JSON pointers.\nmsgpack;ax:x;ay:y;x>scaled:0.5:1\ntlv-le;1/i16:x;2/f32:y\ntlv-be;1/i16:x;2/f32:y\njson;\"/x\":x;\"/y\":y;x>avg:1:0:mean:8;x>mv:unit:V:mV\nLine-mode preview still accepts HEX, including 0A.",
                )
            };
            controls = controls.child(
                control
                    .id(("native-frame-field", state.entity_id()))
                    .tooltip(move |win, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(help).build(win, cx)
                    }),
            );
        } else {
            controls = controls.child(control);
        }
    }
    controls
}
impl Draft {
    fn options(&self, cx: &Context<JanusApp>) -> Options {
        Options {
            named: self.named,
            prefix: self.prefix,
            parameter: self.parameter.read(cx).value().to_string(),
        }
    }
}
fn apply(
    app: &mut JanusApp,
    id: u64,
    b: StreamBinding,
    win: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    if matches!(b.protocol.id, "ble-gatt" | "modbus-read")
        || b.transport == janus_services::TransportType::Mqtt
    {
        return;
    }
    if app
        .service
        .protocol_csv_status(b)
        .is_some_and(|s| !s.finished)
    {
        return;
    }
    let Some(d) = draft(app, id, b) else { return };
    let p = d.pattern.read(cx).value().to_string();
    let m = d.mapping.read(cx).value().to_string();
    let options = d.options(cx);
    let request = BindingRequest {
        id: b.protocol.id,
        pattern: p.clone(),
        mapping: m.clone(),
        options: options.clone(),
        paths: app.service.protocol_ble_paths(b),
        declaration: None,
    };
    match request.bind(&mut app.service, b, false) {
        Err(_) => {
            if let Some(d) = draft(app, id, b) {
                d.result = Some(Err(Notice::Apply));
            }
        }
        Ok(next) => {
            let e = &mut app.protocol_panel.live;
            e.applied.insert(b.device_id, (next, p, m, options));
            if e.target == Some(b) {
                e.target = Some(next);
                e.invalidate();
                e.field = None;
                if e.id == next.protocol.id {
                    e.choose(next.protocol.id, win, cx);
                }
            }
            if let Some(v) = app.views.get_mut(&b.device_id) {
                v.plot_generation = next.generation;
                v.channels.clear();
                v.latest_plot = None;
                v.plot_samples = 0;
                v.plot_points.clear();
            }
            open_after_binding(app, next, win, cx);
        }
    }
    cx.notify();
}
pub(super) fn render(
    app: &JanusApp,
    tab: &Tab,
    form: &'static simple_schema::Form,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    let lang = app.language;
    let w = |z, e| wf(lang, z, e);
    let b = tab.lease.binding;
    let id = tab.id;
    let Some(d) = &tab.simple else { return stack() };
    let mut card = panel(t)
        .gap(px(space::SM))
        .child(heading(if lang == Language::English {
            form.title_en.as_str()
        } else {
            form.title.as_str()
        }));
    let monitor = matches!(b.protocol.id, "ble-gatt" | "modbus-read")
        || b.transport == janus_services::TransportType::Mqtt;
    if !monitor {
        card = card.child(advanced::controls(
            fields(form, &d.pattern, &d.mapping, d.named, lang, t),
            b.protocol.id,
            "session",
            d.named,
            d.prefix,
            &d.parameter,
            lang,
            t,
            cx,
            move |app, named| {
                if let Some(d) = draft(app, id, b) {
                    d.named = named;
                    d.result = None;
                }
            },
            move |app, prefix| {
                if let Some(d) = draft(app, id, b) {
                    d.prefix = prefix;
                    d.result = None;
                }
            },
        ));
        let sample = if binary(b.protocol.id) {
            "HEX"
        } else {
            w("样本行", "Sample line")
        };
        let mut actions = row()
            .flex_wrap()
            .child(labeled(
                sample,
                regular_input(&d.sample).aria_label(sample),
                t,
            ))
            .child(
                regular_button(Button::new("simple-preview"))
                    .label(w("试解", "Decode"))
                    .on_click(crate::JanusApp::window_listener(
                        cx,
                        move |app, _, _, cx| {
                            if let Some(d) = draft(app, id, b) {
                                d.result = Some(
                                    preview_with_options(
                                        b.protocol.id,
                                        &d.pattern.read(cx).value(),
                                        &d.mapping.read(cx).value(),
                                        &d.sample.read(cx).value(),
                                        &d.options(cx),
                                    )
                                    .map(|s| preview_lines(&s, lang)),
                                );
                                cx.notify();
                            }
                        },
                    )),
            );
        if !form.fields.is_empty() || advanced::supported(b.protocol.id) {
            let busy = app
                .service
                .protocol_csv_status(b)
                .is_some_and(|s| !s.finished);
            actions = actions.child(
                regular_button(Button::new("simple-apply"))
                    .primary()
                    .label(w("应用规则", "Apply rule"))
                    .disabled(busy)
                    .on_click(crate::JanusApp::window_listener(
                        cx,
                        move |app, _, win, cx| apply(app, id, b, win, cx),
                    )),
            );
        }
        card = render_preview(card.child(actions), d.result.as_ref(), lang);
    }
    if let Ok(s) = app.service.protocol_snapshot(b, 0) {
        if monitor {
            if s.records.is_empty() {
                card = card.child(hint(
                    w(
                        "等待已选特征的读取或通知结果",
                        "Waiting for selected characteristic reads or notifications",
                    ),
                    t,
                ));
            } else {
                for r in s.records.iter().rev().take(8) {
                    let values = r
                        .fields
                        .iter()
                        .map(|(k, v)| {
                            let unit = app.service.protocol_field_unit(b, k).unwrap_or("");
                            format!("{k}: {v} {unit}")
                        })
                        .chain(r.text.iter().map(|(k, v)| format!("{k}: {v}")))
                        .collect::<Vec<_>>()
                        .join(" · ");
                    card = card.child(
                        stack()
                            .gap(px(space::XS))
                            .child(hint(r.route.clone(), t).truncate())
                            .child(hint(values, t).truncate()),
                    );
                }
            }
        }
        let fields = route_fields(&s);
        let selected = d.field.clone().filter(|f| fields.contains(f)).or_else(|| {
            if janus_services::is_waveform(b.protocol.id) {
                fields.first().cloned()
            } else {
                None
            }
        });
        let name = tab.title(lang);
        if !fields.is_empty() {
            let chooser = select(
                "simple-field",
                w("绘图字段", "Plot field"),
                "",
                selected.clone(),
                fields
                    .into_iter()
                    .map(|f| {
                        let name = f.1.clone();
                        (f, name)
                    })
                    .collect(),
                move |app, f, _, _| {
                    if let Some(d) = draft(app, id, b) {
                        d.field = Some(f);
                    }
                },
                cx,
            );
            card = card.child(
                row().child(div().flex_1().min_w_0().child(chooser)).child(
                    regular_button(Button::new("simple-plot"))
                        .label(w("打开绘图", "Open plot"))
                        .disabled(selected.is_none())
                        .on_click(crate::JanusApp::window_listener(
                            cx,
                            move |app, _, _, cx| {
                                if let Some((route, field)) = selected.clone()
                                    && draft(app, id, b).is_some()
                                {
                                    app.open_protocol_plot(b, name.clone(), route, field);
                                    cx.notify();
                                }
                            },
                        )),
                ),
            );
        }
    }
    card
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_native_json_preview_includes_fractions_and_exponents() {
        // Real UI dependency graph enables serde_json arbitrary_precision.
        let hex = b"{\"x\":1.25}\n{\"x\":275e-2}\n"
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        let snap = preview_line(
            "native-frame",
            "line",
            r#"json;"/x":x;x>avg:1:0:mean:2"#,
            &hex,
        )
        .unwrap();
        assert_eq!(snap.errors, 0);
        assert_eq!(snap.records.len(), 2);
        assert_eq!(snap.records[0].fields, vec![("x".into(), 1.25)]);
        assert_eq!(
            snap.records[1].fields,
            vec![("x".into(), 2.75), ("avg".into(), 2.)]
        );
    }

    #[test]
    fn native_frame_preview_uses_complete_hex_frames_and_an_explicit_schema() {
        let id = "native-frame";
        let (p, m) = defaults(id);
        assert_eq!(p, "cobs");
        assert_eq!(m, "msgpack;ax:x;ay:y");
        let wire = "0A 82 A2 61 78 01 A2 61 79 02 00";
        let snap = preview_line(id, &p, &m, wire).unwrap();
        assert_eq!(snap.errors, 0);
        assert_eq!(snap.records.len(), 1);
        assert_eq!(
            snap.records[0].fields,
            vec![("x".into(), 1.), ("y".into(), 2.)]
        );
        let slip = preview_line(id, "slip", "tlv-le;1/i16:temp", "01 02 F6 FF C0").unwrap();
        assert_eq!(slip.errors, 0);
        assert_eq!(slip.records[0].fields, vec![("temp".into(), -10.)]);
        // JSON line preview is still HEX: use actual UTF-8 bytes plus LF.
        let json = preview_line(
            id,
            "line",
            r#"json;"/x":x;"/y":y;x>mv:unit:V:mV;x>avg:1:0:mean:3"#,
            "7B 22 78 22 3A 31 2C 22 79 22 3A 32 7D 0A",
        )
        .unwrap();
        assert_eq!(json.errors, 0);
        assert_eq!(json.records.len(), 1);
        assert_eq!(
            json.records[0].fields,
            vec![("x".into(), 1.), ("y".into(), 2.), ("mv".into(), 1000.)]
        );
        assert_eq!(
            preview_line(id, &p, &m, "GG").unwrap_err(),
            Notice::HexBytes
        );
        assert_eq!(
            preview_line(id, &p, "", wire).unwrap_err(),
            Notice::InvalidRule
        );
        assert!(binary(id) && janus_services::is_waveform(id));
    }
    #[test]
    fn defaults_preview_all_registered_forms() {
        for (id, sample) in [
            ("wave-text", "42"),
            ("wave-regex", "T=42C"),
            ("wave-binary", "2A 00 00 00 00 00 00 00 00 00"),
            ("justfloat", "00 00 80 7F 00 00 28 42 00 00 80 7F"),
            ("plain-text", "abc"),
            ("line-delimited", "42"),
            ("line-regex", "42"),
            ("json-lines", r#"{"value":42}"#),
        ] {
            let (p, m) = defaults(id);
            let snap = preview_line(id, &p, &m, sample).unwrap();
            assert_eq!(snap.records.len(), 1, "{id}");
            if id != "plain-text" {
                assert_eq!(snap.records[0].fields[0].1, 42.);
            }
        }
    }
    #[test]
    fn preview_notice_follows_locale_without_translating_data() {
        let failed = preview_line("line-regex", "(", "1:reading", "42").unwrap_err();
        assert_eq!(failed, Notice::InvalidRule);
        assert_eq!(failed.label(Language::English), "Invalid parsing rule");
        assert_eq!(failed.label(Language::SimplifiedChinese), "解析规则无效");
        assert_eq!(Notice::Submitted.label(Language::English), "Send submitted");
        assert_eq!(
            Notice::Submitted.label(Language::SimplifiedChinese),
            "已提交发送"
        );
        let packet = preview_line("plain-text", "", "", "串口 · COM6").unwrap();
        for lang in [Language::English, Language::SimplifiedChinese] {
            assert_eq!(preview_lines(&packet, lang), ["text = 串口 · COM6"]);
        }
    }

    #[test]
    fn pointer_and_channel_are_applied() {
        let snap = preview_line(
            "json-lines",
            "/a/b",
            "speed",
            r#"{"a":{"b":3},"note":"\n"}"#,
        )
        .unwrap();
        assert_eq!(snap.records[0].fields, vec![("speed".to_owned(), 3.)]);
    }
}
