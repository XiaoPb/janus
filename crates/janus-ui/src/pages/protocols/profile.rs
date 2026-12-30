//! One explicitly saved draft per transport. Loading does not open or bind a session.
use super::*;
use gpui_kit::AppContext;
use janus_services::TransportType;

fn storage_paths() -> Option<(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)> {
    crate::platform_paths::config_dir().map(|dir| {
        (
            dir.join("protocol-profiles-v3.json"),
            dir.join("protocol-profiles-v2.json"),
            dir.join("protocol-profiles-v1.json"),
        )
    })
}

// A present but corrupt/unreadable v2 is not a reason to fall back silently.
// Pass it through to the catalog validator, which will refuse to overwrite it.
fn previous_catalog(v2: &std::path::Path, v1: &std::path::Path) -> std::path::PathBuf {
    match std::fs::symlink_metadata(v2) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => v1.to_owned(),
        _ => v2.to_owned(),
    }
}

fn editor_values(config: &ProtocolConfig) -> Option<(String, String, Options)> {
    let mut options = Options::default();
    let from_selector = |selector: &PayloadSelector| match selector {
        PayloadSelector::Whole => (Prefix::None, String::new()),
        PayloadSelector::AfterLiteral(marker) => (Prefix::Literal, marker.clone()),
        PayloadSelector::RegexCapture(pattern) => (Prefix::Regex, pattern.clone()),
    };
    let delimiter_text = |delimiter: &str| {
        if delimiter == "\t" {
            r"\t".into()
        } else {
            delimiter.to_owned()
        }
    };

    let Some(line) = config.line.as_ref() else {
        let (pattern, mapping) = defaults(&config.id);
        return Some((pattern, mapping, options));
    };
    let (pattern, fields) = match line {
        LineRule::WaveRegex { pattern } => return Some((pattern.clone(), String::new(), options)),
        LineRule::WaveBinary { layout, sync } => {
            return Some((layout.clone(), sync.clone(), options));
        }
        LineRule::NativeFrame { framing, mapping } => {
            return checked_values(config, framing.clone(), mapping.clone(), options);
        }
        LineRule::Delimited { delimiter, fields } => (delimiter_text(delimiter), fields),
        LineRule::Regex { pattern, fields } => (pattern.clone(), fields),
        LineRule::LogDelimited { selector, format } => {
            (options.prefix, options.parameter) = from_selector(selector);
            match format {
                DelimitedFormat::Columns { delimiter, fields } => {
                    (delimiter_text(delimiter), fields)
                }
                DelimitedFormat::Named { fields } => {
                    options.named = true;
                    let mapping = fields
                        .iter()
                        .map(|f| {
                            let kind = if f.kind == LineKind::Text {
                                ":text"
                            } else {
                                ""
                            };
                            format!("{}:{}:{}{kind}", f.key, f.alias, f.count)
                        })
                        .collect::<Vec<_>>()
                        .join(",");
                    return checked_values(config, String::new(), mapping, options);
                }
            }
        }
        LineRule::TextPayload { selector, base } => {
            (options.prefix, options.parameter) = from_selector(selector);
            let (pattern, mapping) = match base {
                TextPayloadBase::Plain | TextPayloadBase::WaveText => {
                    (String::new(), String::new())
                }
                TextPayloadBase::Json { pointer, channel } => (pointer.clone(), channel.clone()),
            };
            return checked_values(config, pattern, mapping, options);
        }
    };
    let mut items = vec![];
    for field in fields {
        let src = match &field.source {
            LineSource::Column(n) => n.checked_add(1)?.to_string(),
            LineSource::Group(n) => n.to_string(),
            LineSource::Name(name) => name.clone(),
        };
        let kind = if field.kind == LineKind::Text {
            ":text"
        } else {
            ""
        };
        items.push(format!("{src}:{}{kind}", field.alias));
    }
    let mapping = items.join(",");
    checked_values(config, pattern, mapping, options)
}

fn checked_values(
    config: &ProtocolConfig,
    pattern: String,
    mapping: String,
    options: Options,
) -> Option<(String, String, Options)> {
    let check = config_with_options(&config.id, &pattern, &mapping, &options).ok()?;
    (check.line == config.line).then_some((pattern, mapping, options))
}

impl JanusApp {
    pub(super) fn protocol_profile(
        &mut self,
        b: StreamBinding,
        save: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.binding_open(b) {
            return;
        }
        let lang = self.language;
        let e = &mut self.protocol_panel.live;
        if e.target != Some(b) || e.busy {
            return;
        }
        let route = match b.transport {
            TransportType::BleNative => "ble",
            TransportType::Tcp => "tcp",
            TransportType::Udp => "udp",
            TransportType::Serial => "uart",
            _ => return,
        };
        let Some((path, v2, v1)) = storage_paths() else {
            protocol_operation_error(
                self,
                w.window_handle(),
                wf(lang, "未找到设置目录", "Settings directory unavailable"),
            );
            cx.notify();
            return;
        };
        let draft = e.draft(cx);
        e.invalidate();
        e.busy = true;
        let revision = e.revision;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    // Keep the UDP rule file separate: a downgrade must not
                    // make older versions reject otherwise valid TCP profiles.
                    if route == "udp" {
                        let path = path.with_file_name("protocol-profiles-udp-v1.json");
                        if save {
                            janus_services::save_protocol_profile(&path, route, route, &draft?)
                                .map_err(|e| e.to_string())?;
                            return Ok(None);
                        }
                        let (saved, cfg) = janus_services::load_protocol_profile(&path, route)
                            .map_err(|e| e.to_string())?;
                        if saved != route || !janus_services::MessageProtocol::supports(&cfg.id) {
                            return Err(wf(
                                lang,
                                "UDP 协议草稿不兼容",
                                "Incompatible UDP protocol draft",
                            )
                            .to_owned());
                        }
                        return Ok(Some(cfg));
                    }
                    let legacy = previous_catalog(&v2, &v1);
                    if save {
                        janus_services::save_protocol_profile_with_legacy(
                            &path, &legacy, route, route, &draft?,
                        )
                        .map_err(|e| e.to_string())?;
                        Ok(None)
                    } else {
                        let (saved, config) = janus_services::load_protocol_profile_with_legacy(
                            &path, &legacy, route,
                        )
                        .map_err(|e| e.to_string())?;
                        if saved != route {
                            return Err(wf(lang, "传输类型不匹配", "Transport mismatch").to_owned());
                        }
                        Ok(Some(config))
                    }
                })
                .await;
            let _ = this.update_in(cx, move |app, w, cx| {
                let valid = app.binding_open(b);
                let catalog = app.service.protocol_catalog();
                let e = &mut app.protocol_panel.live;
                e.busy = false;
                cx.notify();
                if e.target != Some(b) || !valid || e.revision != revision {
                    return;
                }
                let msg = match result {
                    Ok(None) => wf(lang, "草稿已保存", "Draft saved").to_owned(),
                    Err(_) => {
                        protocol_operation_error(
                            app,
                            w.window_handle(),
                            if save {
                                wf(lang, "无法保存协议草稿", "Cannot save protocol draft")
                            } else {
                                wf(lang, "无法读取协议草稿", "Cannot load protocol draft")
                            },
                        );
                        return;
                    }
                    Ok(Some(cfg)) => {
                        if let Some(desc) = catalog
                            .iter()
                            .find(|d| d.id == cfg.id && d.version == cfg.version)
                            && let Some((pattern, mapping, options)) = editor_values(&cfg)
                        {
                            e.choose(desc.id, w, cx);
                            e.named = options.named;
                            e.prefix = options.prefix;
                            e.parameter
                                .update(cx, |i, cx| i.set_value(options.parameter, w, cx));
                            e.pattern.update(cx, |i, cx| i.set_value(pattern, w, cx));
                            e.mapping.update(cx, |i, cx| i.set_value(mapping, w, cx));
                            wf(lang, "已读入草稿，未应用", "Draft loaded, not applied").to_owned()
                        } else {
                            protocol_operation_error(
                                app,
                                w.window_handle(),
                                wf(lang, "草稿不兼容", "Incompatible draft"),
                            );
                            return;
                        }
                    }
                };
                e.feedback = Some(msg);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_catalog_path_prefers_previous_v2_without_rewriting_it() {
        let dir = tempfile::tempdir().unwrap();
        let v2 = dir.path().join("v2.json");
        let v1 = dir.path().join("v1.json");
        std::fs::write(&v1, "{}").unwrap();
        assert_eq!(previous_catalog(&v2, &v1), v1);
        std::fs::write(&v2, "not json").unwrap();
        assert_eq!(previous_catalog(&v2, &v1), v2);
        assert_eq!(std::fs::read_to_string(&v2).unwrap(), "not json");
    }
    #[test]
    fn profiles_round_trip_without_changing_field_types_or_order() {
        for (id, pattern, mapping) in [
            ("line-delimited", r"\t", "2:value,1:id:text"),
            ("line-regex", "(?<name>.*)", "name:alias:text"),
        ] {
            let cfg = config(id, pattern, mapping).unwrap();
            assert_eq!(
                editor_values(&cfg).unwrap(),
                (pattern.into(), mapping.into(), Options::default())
            );
        }
    }

    #[test]
    fn native_frame_editor_restores_explicit_framing_and_mapping() {
        for (framing, mapping) in [
            ("cobs", "msgpack;ax:x;ay:y;x>scaled:0.5:1"),
            ("slip", "tlv-le;1/i16:temperature;2/text:label"),
        ] {
            let cfg = config("native-frame", framing, mapping).unwrap();
            let (p, m, options) = editor_values(&cfg).unwrap();
            assert_eq!((p.as_str(), m.as_str()), (framing, mapping));
            assert_eq!(options, Options::default());
            assert_eq!(
                config_with_options(&cfg.id, &p, &m, &options).unwrap().line,
                cfg.line
            );
        }
    }
    #[test]
    fn mixed_log_editor_round_trips_mode_prefix_and_mapping() {
        for (id, pattern, mapping, options) in [
            (
                "line-delimited",
                r"\t",
                "2:sample,1:tag:text",
                Options {
                    prefix: Prefix::Literal,
                    parameter: "] ".into(),
                    ..Options::default()
                },
            ),
            (
                "line-delimited",
                "",
                "raw:ADC:2,tag:source:text",
                Options {
                    named: true,
                    prefix: Prefix::Regex,
                    parameter: r"(?P<payload>raw=.*)".into(),
                },
            ),
            (
                "json-lines",
                "/measurement",
                "data",
                Options {
                    prefix: Prefix::Literal,
                    parameter: "JSON ".into(),
                    ..Options::default()
                },
            ),
        ] {
            let expected = config_with_options(id, pattern, mapping, &options).unwrap();
            let (p, m, restored) = editor_values(&expected).unwrap();
            assert_eq!(restored, options);
            assert_eq!(p, pattern);
            let actual = config_with_options(id, &p, &m, &restored).unwrap();
            assert_eq!(actual.line, expected.line);
        }
    }
}
