//! JSON exchange excludes scripts, session state, routes and credentials.
use super::*;
use std::path::Path;

fn json(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
}

fn merge(base: &Library, mut incoming: Library, replace: bool) -> Result<(Library, usize), String> {
    incoming.validate()?;
    if !incoming.scripts.is_empty() {
        return Err("scripts require separate import".into());
    }
    let mut lib = base.clone();
    let mut conflicts = 0;
    let prefix = jiff::Timestamp::now().as_nanosecond();
    for r in &mut incoming.rules {
        r.enabled = false;
    }
    macro_rules! merge_group {
        ($collection:ident) => {
            for mut item in incoming.$collection {
                item.binding = None;
                let entries = &mut lib.$collection;
                if item.name.trim().is_empty() {
                    return Err("blank name".into());
                }
                if let Some(old) = entries
                    .iter_mut()
                    .find(|e| e.id == item.id || (e.name == item.name && e.group == item.group))
                {
                    conflicts += 1;
                    if replace {
                        item.id = old.id.clone();
                        item.revision = old.revision.saturating_add(1);
                        *old = item;
                        continue;
                    }
                    let orig = item.name.clone();
                    let mut n = 2;
                    while entries
                        .iter()
                        .any(|e| e.name == item.name && e.group == item.group)
                    {
                        item.name = format!("{orig} ({n})");
                        n += 1;
                    }
                    item.id = format!("{}-{prefix}-{}", stringify!($collection), entries.len());
                    item.revision = 1;
                }
                entries.push(item);
            }
        };
    }
    for mut item in incoming.timers {
        item.binding = None;
        if let Some(old) = lib
            .timers
            .iter_mut()
            .find(|old| old.id == item.id || old.name == item.name)
        {
            conflicts += 1;
            if replace {
                item.id = old.id.clone();
                item.revision = old.revision.saturating_add(1);
                *old = item;
                continue;
            }
            let original = item.name.clone();
            let mut n = 2;
            while lib.timers.iter().any(|old| old.name == item.name) {
                item.name = format!("{original} ({n})");
                n += 1;
            }
            item.id = format!("timer-{prefix}-{}", lib.timers.len());
            item.revision = 1;
        }
        lib.timers.push(item);
    }
    merge_group!(commands);
    merge_group!(sequences);
    merge_group!(rules);
    lib.validate()?;
    Ok((lib, conflicts))
}

fn import(_w: &Window, root: Option<std::path::PathBuf>, cx: &mut Ctx<'_>) {
    #[cfg(windows)]
    let picker = crate::pages::file_picker::pick(_w, crate::pages::file_picker::Filter::Json);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let picker = async {
        let path = rfd::AsyncFileDialog::new()
            .add_filter("JSON", &["json"])
            .pick_file()
            .await;
        Ok::<_, ()>(Ok::<_, ()>(path.map(|x| vec![x.path().to_path_buf()])))
    };
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = picker.await else {
            return;
        };
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        let incoming = cx
            .background_spawn(async move {
                if !json(&path) || !path.is_file() {
                    return None;
                }
                Library::load(&path).ok().filter(|x| {
                    x.scripts.is_empty()
                        && !(x.timers.is_empty()
                            && x.commands.is_empty()
                            && x.rules.is_empty()
                            && x.sequences.is_empty())
                })
            })
            .await;
        let _ = this.update(cx, |app, cx| {
            if let Some(ws) = app.toolbox.automation.as_mut().filter(|ws| ws.file == root) {
                ws.import = incoming.and_then(|x| {
                    merge(&ws.library, x.clone(), false)
                        .map(|(_, n)| (x, n))
                        .ok()
                });
                ws.notice = ws.import.is_none().then_some(("导入失败", "Import failed"));
                cx.notify();
            }
        });
    })
    .detach()
}
fn export(app: &mut JanusApp, cx: &mut Ctx<'_>) {
    let Some(ws) = app.toolbox.automation.as_ref() else {
        return;
    };
    let mut lib = ws.library.clone();
    lib.scripts.clear();
    lib.timers.iter_mut().for_each(|x| x.binding = None);
    lib.commands.iter_mut().for_each(|i| i.binding = None);
    lib.sequences.iter_mut().for_each(|i| i.binding = None);
    lib.rules.iter_mut().for_each(|i| {
        i.binding = None;
        i.enabled = false;
    });
    let picker = cx.prompt_for_new_path(Path::new("."), Some("automation.json"));
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(mut path))) = picker.await else {
            return;
        };
        let ok = cx
            .background_spawn(async move {
                use std::io::Write;
                if path.extension().is_none() {
                    path.set_extension("json");
                }
                if !json(&path) {
                    return false;
                }
                let Ok(raw) = serde_json::to_vec_pretty(&lib) else {
                    return false;
                };
                std::fs::File::create_new(&path)
                    .and_then(|mut file| {
                        file.write_all(&raw)?;
                        file.sync_all()
                    })
                    .is_ok()
            })
            .await;
        let _ = this.update(cx, |app, cx| {
            if let Some(ws) = app.toolbox.automation.as_mut() {
                ws.notice = Some(if ok {
                    ("已导出", "Exported")
                } else {
                    ("导出失败", "Export failed")
                });
                cx.notify()
            }
        });
    })
    .detach()
}
pub(super) fn controls(ws: &Workspace, en: bool, cx: &mut Ctx<'_>) -> Div {
    let mut row = line().justify_end();
    if let Some((x, n)) = &ws.import {
        let counts = format!(
            "{} {} · {} {} · {} {} · {} {}",
            tr(en, "命令", "Commands"),
            x.commands.len(),
            tr(en, "序列", "Sequences"),
            x.sequences.len(),
            tr(en, "规则", "Rules"),
            x.rules.len(),
            tr(en, "冲突", "Conflicts"),
            n
        );
        row = row.child(counts);
        for (id, label) in [
            tr(en, "取消", "Cancel"),
            tr(en, "复制", "Copy"),
            tr(en, "替换", "Replace"),
        ]
        .into_iter()
        .enumerate()
        {
            if id == 2 && *n == 0 {
                continue;
            }
            row = row.child(
                regular_button(Button::new(("auto-merge", id)))
                    .outline()
                    .label(label)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let ws = app.toolbox.automation.as_mut().unwrap();
                        if let Some((input, _)) = ws.import.take()
                            && id != 0
                        {
                            match merge(&ws.library, input, id == 2) {
                                Ok((lib, _)) => {
                                    ws.save(lib);
                                }
                                Err(_) => ws.notice = Some(("导入失败", "Import failed")),
                            }
                        }
                        cx.notify()
                    })),
            );
        }
        row
    } else {
        row.child(
            regular_button(Button::new("auto-import"))
                .outline()
                .label(tr(en, "导入", "Import"))
                .disabled(ws.file.is_none())
                .on_click(cx.listener(|app, _, w, cx| {
                    let root = app
                        .toolbox
                        .automation
                        .as_ref()
                        .and_then(|ws| ws.file.clone());
                    import(w, root, cx)
                })),
        )
        .child(
            regular_button(Button::new("auto-export"))
                .outline()
                .label(tr(en, "导出", "Export"))
                .disabled(ws.file.is_none())
                .on_click(cx.listener(|app, _, _, cx| export(app, cx))),
        )
        .when(ws.section != 0, |row| row.child(factory_button(ws, en, cx)))
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn imported_command_never_adopts_the_source_device() {
        use janus_services::automation_plans::{BindingRoute, DeviceBinding, DeviceIdentity};
        let base = Library::default();
        let mut input = Library::default();
        input.commands.push(Command {
            id: "test".into(),
            name: "AT".into(),
            body: "AT".into(),
            binding: Some(DeviceBinding {
                device: DeviceIdentity::Uart {
                    port: "COM9".into(),
                },
                tx: BindingRoute::Default,
                rx: BindingRoute::Default,
            }),
            ..Default::default()
        });
        let (result, _) = merge(&base, input, false).unwrap();
        assert!(result.commands[0].binding.is_none());
    }

    use super::{Command, Library, merge};
    #[test]
    fn merge_preview_does_not_modify_persisted_commands() {
        let mut base = Library::default();
        base.commands.push(Command {
            id: "a".into(),
            revision: 4,
            name: "A".into(),
            body: "AA".into(),
            ..Default::default()
        });
        let mut other = base.clone();
        other.commands[0].body = "BB".into();
        let (copy, count) = merge(&base, other.clone(), false).unwrap();
        assert_eq!(count, 1);
        assert_eq!(copy.commands.len(), 2);
        assert_ne!(copy.commands[1].id, "a");
        assert_eq!(copy.commands[1].name, "A (2)");
        let (replace, _) = merge(&base, other, true).unwrap();
        assert_eq!(replace.commands.len(), 1);
        assert_eq!(replace.commands[0].revision, 5);
        assert_eq!(replace.commands[0].body, "BB");
        assert_eq!(base.commands[0].body, "AA");
    }
}
