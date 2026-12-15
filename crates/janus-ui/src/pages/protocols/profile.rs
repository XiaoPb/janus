//! One explicitly saved draft per transport. Loading does not open or bind a session.
use super::*;
use gpui_kit::AppContext;
use janus_services::TransportType;

fn storage_path() -> Option<std::path::PathBuf> {
    crate::platform_paths::config_dir().map(|dir| dir.join("protocol-profiles-v1.json"))
}

fn editor_values(config: &ProtocolConfig) -> Option<(String, String)> {
    let Some(line) = config.line.as_ref() else {
        return Some(defaults(&config.id));
    };
    let (pattern, fields) = match line {
        LineRule::WaveRegex { pattern } => return Some((pattern.clone(), String::new())),
        LineRule::WaveBinary { layout, sync } => return Some((layout.clone(), sync.clone())),
        LineRule::Delimited { delimiter, fields } => (
            if delimiter == "\t" {
                r"\t".into()
            } else {
                delimiter.clone()
            },
            fields,
        ),
        LineRule::Regex { pattern, fields } => (pattern.clone(), fields),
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
    let check = super::config(&config.id, &pattern, &mapping).ok()?;
    (check.line == config.line).then_some((pattern, mapping))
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
            TransportType::Serial => "uart",
            _ => return,
        };
        let Some(path) = storage_path() else {
            e.feedback = Some(wf(lang, "未找到设置目录", "Settings directory unavailable").into());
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
                    if save {
                        janus_services::save_protocol_profile(&path, route, route, &draft?)
                            .map_err(|e| e.to_string())?;
                        Ok(None)
                    } else {
                        let (saved, config) = janus_services::load_protocol_profile(&path, route)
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
                    Err(err) => err,
                    Ok(Some(cfg)) => {
                        if let Some(desc) = catalog
                            .iter()
                            .find(|d| d.id == cfg.id && d.version == cfg.version)
                            && let Some((pattern, mapping)) = editor_values(&cfg)
                        {
                            e.choose(desc.id, w, cx);
                            e.pattern.update(cx, |i, cx| i.set_value(pattern, w, cx));
                            e.mapping.update(cx, |i, cx| i.set_value(mapping, w, cx));
                            wf(lang, "已读入草稿，未应用", "Draft loaded, not applied").to_owned()
                        } else {
                            wf(lang, "草稿不兼容", "Incompatible draft").to_owned()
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
    fn profiles_round_trip_without_changing_field_types_or_order() {
        for (id, pattern, mapping) in [
            ("line-delimited", r"\t", "2:value,1:id:text"),
            ("line-regex", "(?<name>.*)", "name:alias:text"),
        ] {
            let cfg = config(id, pattern, mapping).unwrap();
            assert_eq!(
                editor_values(&cfg).unwrap(),
                (pattern.into(), mapping.into())
            );
        }
    }
}
