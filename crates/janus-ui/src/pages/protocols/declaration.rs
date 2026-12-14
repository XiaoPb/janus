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
    let mut card = stack().gap_2();
    let open = editor.show_declaration || editor.declaration.is_some();
    let advanced = Button::new("yaml-advanced")
        .ghost()
        .label(if open {
            w("收起高级选项", "Hide advanced options")
        } else {
            w("高级选项", "Advanced options")
        })
        .disabled(editor.declaration.is_some())
        .on_click(cx.listener(|app, _, _, cx| {
            let editor = &mut app.protocol_panel.live;
            editor.invalidate();
            editor.show_declaration = !editor.show_declaration;
            cx.notify();
        }));
    card = card.child(
        row()
            .flex_wrap()
            .child(hint(
                if editor.declaration.is_some() {
                    w("自定义声明", "Custom declaration")
                } else {
                    w("自动使用内置声明", "Using built-in declaration")
                },
                t,
            ))
            .child(advanced),
    );
    if !open {
        return card;
    }
    let mut line = row().flex_wrap().child(
        Button::new("yaml-file")
            .label(w("选择声明文件", "Choose YAML"))
            .on_click(cx.listener(move |app, _, _, cx| {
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
                    if let Ok(Ok(Some(mut paths))) = picker.await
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
                                Ok(_) => {
                                    e.feedback = Some(
                                        wf(
                                            app.language,
                                            "声明与所选协议不匹配",
                                            "Protocol mismatch",
                                        )
                                        .into(),
                                    )
                                }
                                Err(err) => e.feedback = Some(err),
                            }
                            cx.notify();
                        });
                    }
                })
                .detach();
                cx.notify();
            })),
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
                Button::new("yaml-clear")
                    .label(w("使用内置声明", "Use built-in"))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.protocol_panel.live.declaration = None;
                        app.protocol_panel.live.show_declaration = false;
                        app.protocol_panel.live.invalidate();
                        cx.notify();
                    })),
            );
        for msg in &p.warnings {
            card = card.child(hint(msg.clone(), t));
        }
    }

    card.child(line)
}
