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
    let prefix = janus_core::time::wall_now().as_nanosecond();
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

fn import(
    _w: &Window,
    root: Option<std::path::PathBuf>,
    section: usize,
    owner: u64,
    cx: &mut Ctx<'_>,
) {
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
    let origin = _w.window_handle();
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = picker.await else {
            return;
        };
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        let selected_root = root.clone();
        let incoming = cx
            .background_spawn(async move {
                if !json(&path) || !path.is_file() {
                    return Err(());
                }
                if let Some(root) = &selected_root
                    && let Some(file) =
                        Library::workspace_file_from_path(root, mode(section), &path)
                            .map_err(|_| ())?
                {
                    return load_local_file(root, section, &file)
                        .map(|lib| (Some(file), lib))
                        .map_err(|_| ());
                }
                Library::load(&path)
                    .map(|lib| (None, mode_export(lib, section)))
                    .map_err(|_| ())
            })
            .await;
        let _ = this.update(cx, |app, cx| {
            // An inactive editor may receive its own file result but must not bind against the now-visible device.
            let source_active = app
                .toolbox
                .automation
                .as_ref()
                .is_some_and(|ws| ws.editor.owner == owner && ws.file == root);
            let scope = if section == 1 && source_active {
                incoming
                    .as_ref()
                    .ok()
                    .and_then(|(f, _)| f.as_ref())
                    .and_then(|f| app.command_catalog_scope(f, cx))
            } else {
                None
            };
            let Some(ws) = app
                .toolbox
                .workspace_for_editor_mut(owner)
                .filter(|ws| ws.file == root)
            else {
                return;
            };
            if let Some(scope) = scope {
                ws.remember_catalog_scope(scope, &app.service);
            }
            let pending = match incoming.as_ref() {
                Ok((None, lib)) if !empty(lib) => merge(&ws.library, lib.clone(), false)
                    .ok()
                    .map(|(_, n)| (lib.clone(), n)),
                _ => None,
            };
            let Some(editor) = ws.draft_for_mut(owner) else {
                return;
            };
            editor.notice = None;
            editor.import = None;
            match incoming {
                Ok((Some(file), lib)) => {
                    let canonical = matches!(
                        (section, file.name.as_str()),
                        (0, "timer.json") | (1, "library.json") | (2, "rules.json")
                    );
                    editor.local_files[section] = (!canonical).then_some((file, lib));
                }
                Ok((None, _)) if pending.is_some() => editor.import = pending,
                _ => editor.notice = Some(("导入失败", "Import failed")),
            }
            publish_editor_failure(app, owner, origin);
            cx.notify()
        });
    })
    .detach()
}
fn empty(lib: &Library) -> bool {
    lib.timers.is_empty()
        && lib.commands.is_empty()
        && lib.sequences.is_empty()
        && lib.rules.is_empty()
}
fn mode_export(mut lib: Library, section: usize) -> Library {
    if section != 0 {
        lib.timers.clear()
    }
    if section != 1 {
        lib.commands.clear();
        lib.sequences.clear()
    }
    if section != 2 {
        lib.rules.clear()
    }
    lib.scripts.clear();
    lib
}
fn export(app: &mut JanusApp, origin: AnyWindowHandle, cx: &mut Ctx<'_>) {
    let Some(ws) = app.toolbox.automation.as_ref() else {
        return;
    };
    let owner = ws.owner;
    let mut lib = mode_export(
        ws.local_files[ws.section]
            .as_ref()
            .map_or(&ws.library, |(_, lib)| lib)
            .clone(),
        ws.section,
    );
    lib.timers.iter_mut().for_each(|x| x.binding = None);
    lib.commands.iter_mut().for_each(|i| i.binding = None);
    lib.sequences.iter_mut().for_each(|i| i.binding = None);
    lib.rules.iter_mut().for_each(|i| {
        i.binding = None;
        i.enabled = false;
    });
    let Some(dir) = crate::platform_paths::export_start_dir(None, || Some(".".into())) else {
        return;
    };
    let picker = cx.prompt_for_new_path(&dir, Some("automation.json"));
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
            if let Some(ws) = app.toolbox.editor_for_mut(owner) {
                ws.notice = Some(if ok {
                    ("已导出", "Exported")
                } else {
                    ("导出失败", "Export failed")
                });
                publish_editor_failure(app, owner, origin);
                cx.notify()
            }
        });
    })
    .detach()
}
pub(super) fn controls(ws: &Workspace, en: bool, cx: &mut Ctx<'_>) -> Div {
    let owner = ws.owner;
    let mut row = line()
        .justify_end()
        .child(
            div()
                .flex_1()
                .min_w(px(MS))
                .child(local_file_select(ws, en, cx)),
        )
        .child(refresh_file_button(ws, en, cx))
        .when(ws.section == 1 && ws.local_files[1].is_some(), |row| {
            row.child(bind_catalog_button(ws, en, cx))
        });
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
                    .neutral_outline()
                    .label(label)
                    .on_click(cx.listener(move |app, _, w, cx| {
                        let Some(ws) = current_editor(app, owner) else {
                            return;
                        };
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
                        publish_current_failure(app, w.window_handle());
                        cx.notify()
                    })),
            );
        }
        row
    } else {
        row.child(
            regular_button(Button::new("auto-import"))
                .neutral_outline()
                .label(tr(en, "导入", "Import"))
                .disabled(ws.file.is_none())
                .on_click(cx.listener(move |app, _, w, cx| {
                    if current_editor(app, owner).is_none() {
                        return;
                    }
                    let root = app
                        .toolbox
                        .automation
                        .as_ref()
                        .and_then(|ws| ws.file.clone());
                    let section = app.toolbox.automation.as_ref().map_or(0, |ws| ws.section);
                    let owner = app.toolbox.automation.as_ref().map_or(0, |ws| ws.owner);
                    import(w, root, section, owner, cx)
                })),
        )
        .child(
            regular_button(Button::new("auto-export"))
                .neutral_outline()
                .label(tr(en, "导出", "Export"))
                .disabled(ws.file.is_none())
                .on_click(cx.listener(move |app, _, w, cx| {
                    if current_editor(app, owner).is_some() {
                        export(app, w.window_handle(), cx)
                    }
                })),
        )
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
