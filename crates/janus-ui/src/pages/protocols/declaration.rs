use super::*;
use gpui_kit::PathPromptOptions;
use janus_services::profile::{self, Profile};
use std::{io::Read, path::Path};
pub(super) struct Draft {
    pub(super) profile: Profile,
    name: String,
}
fn load(path: &Path) -> Result<Draft, String> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("YAML")?
        .to_owned();
    if !matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("yaml" | "yml")
    ) || !path.is_file()
    {
        return Err("YAML · .yaml / .yml".into());
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(256 * 1024 + 1).read_to_string(&mut text))
        .map_err(|_| "YAML · UTF-8")?;
    Ok(Draft {
        name,
        profile: profile::parse(&text)?,
    })
}
pub(super) fn controls(app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let editor = &app.protocol_panel.live;
    let mut card = stack().gap(px(space::SM));
    let open = editor.show_declaration || editor.declaration.is_some();
    let advanced = regular_button(Button::new("yaml-advanced"))
        .ghost()
        .label(if open {
            w("收起高级选项", "Hide advanced options")
        } else {
            w("高级选项", "Advanced options")
        })
        .disabled(editor.declaration.is_some())
        .on_click(crate::JanusApp::window_listener(cx, |app, _, _, cx| {
            let editor = &mut app.protocol_panel.live;
            editor.invalidate();
            editor.show_declaration = !editor.show_declaration;
            cx.notify();
        }));
    card = card.child(row().flex_wrap().child(advanced));
    if !open {
        return card;
    }
    let mut line = row().flex_wrap().child(
        regular_button(Button::new("yaml-file"))
            .label(w("选择声明文件", "Choose YAML"))
            .on_click(crate::JanusApp::window_listener(
                cx,
                move |app, _, window, cx| {
                    let owner = window.window_handle();
                    let e = &mut app.protocol_panel.live;
                    e.invalidate();
                    let revision = e.revision;
                    let picker = cx.prompt_for_paths(PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: None,
                    });
                    cx.spawn(async move |this, cx| {
                        let selected = match picker.await {
                            Ok(Ok(paths)) => paths,
                            Ok(Err(_)) | Err(_) => {
                                let _ = this.update(cx, |app, cx| {
                                    if app.protocol_panel.live.revision == revision {
                                        protocol_operation_error(
                                            app,
                                            owner,
                                            wf(
                                                app.language,
                                                "无法打开文件选择器",
                                                "Cannot open file picker",
                                            ),
                                        );
                                        cx.notify();
                                    }
                                });
                                return;
                            }
                        };
                        if let Some(mut paths) = selected
                            && let Some(path) = paths.pop()
                        {
                            let parsed = cx.background_spawn(async move { load(&path) }).await;
                            let _ = this.update(cx, |app, cx| {
                                let e = &mut app.protocol_panel.live;
                                if revision != e.revision {
                                    return;
                                }
                                match parsed {
                                    Ok(d) if d.profile.protocol == e.id => e.declaration = Some(d),
                                    Ok(_) => protocol_operation_error(
                                        app,
                                        owner,
                                        wf(
                                            app.language,
                                            "声明与所选协议不匹配",
                                            "Protocol mismatch",
                                        ),
                                    ),
                                    Err(_) => protocol_operation_error(
                                        app,
                                        owner,
                                        wf(
                                            app.language,
                                            "无法读取或解析 YAML 声明文件",
                                            "Cannot read or parse the YAML declaration",
                                        ),
                                    ),
                                }
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                    cx.notify();
                },
            )),
    );
    if let Some(d) = &editor.declaration {
        let p = &d.profile;
        line = line
            .child(hint(
                format!(
                    "{} · {} · {} {} · {} {}",
                    d.name,
                    p.chip.name(),
                    p.functions.len(),
                    w("功能", "functions"),
                    p.commands.len(),
                    w("命令", "commands")
                ),
                t,
            ))
            .child(
                regular_button(Button::new("yaml-clear"))
                    .label(w("使用内置声明", "Use built-in"))
                    .on_click(crate::JanusApp::window_listener(cx, |app, _, _, cx| {
                        app.protocol_panel.live.declaration = None;
                        app.protocol_panel.live.show_declaration = false;
                        app.protocol_panel.live.invalidate();
                        cx.notify();
                    })),
            );
    }

    card.child(line)
}
