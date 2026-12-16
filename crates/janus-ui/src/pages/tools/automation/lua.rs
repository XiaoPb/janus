use super::*;
use gpui_kit::{
    base::input::TextareaState,
    component::{checkbox::Checkbox, input::Textarea},
};
use janus_automation_lua::{Host, Options, Preview, Report, run, worker_path};
use janus_services::{SessionKey, automation::ExternalHost, automation_plans::Script};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) fn available() -> bool {
    worker_path().is_some()
}
#[derive(Default)]
struct Grant {
    source: String,
    key: Option<SessionKey>,
    routes: Option<(Wire, Wire)>,
    read: bool,
    write: bool,
}
impl Grant {
    fn current(&self, source: &str, key: Option<SessionKey>) -> bool {
        key.is_some() && key == self.key && source == self.source
    }
}
const TEMPLATES: &[(&str, &str)] = &[
    (
        "PING/PONG",
        include_str!("../../../../../janus-tools/assets/automation/preview-ping.lua"),
    ),
    (
        "Parameters",
        include_str!("../../../../../janus-tools/assets/automation/preview-parameters.lua"),
    ),
    (
        "Binary",
        include_str!("../../../../../janus-tools/assets/automation/preview-binary.lua"),
    ),
];
#[derive(Clone, Debug, Eq, PartialEq)]
enum ScriptChoice {
    Original,
    Managed(String, u64),
    File(WorkspaceFile),
}
fn script_choice_key(choice: &ScriptChoice) -> String {
    match choice {
        ScriptChoice::Original => String::new(),
        ScriptChoice::Managed(id, rev) => format!("version:{id}:{rev}"),
        ScriptChoice::File(file) => format!("file:{}", file.name),
    }
}
struct TemplateDraft {
    name: String,
    source: String,
    sample: String,
    parameters: String,
    command: Option<Command>,
    selected: Option<(String, u64)>,
}
pub(super) struct Editor {
    template: Option<usize>,
    local_file: Option<WorkspaceFile>,
    file_drafts: std::collections::HashMap<String, TemplateDraft>,
    drafts: std::collections::HashMap<Option<usize>, TemplateDraft>,
    name: Entity<InputState>,
    source: Entity<TextareaState>,
    sample: Entity<TextareaState>,
    parameters: Entity<TextareaState>,
    command: Option<Command>,
    selected: Option<(String, u64)>,
    grant: Grant,
    cancel: Option<Arc<AtomicBool>>,
    output: Vec<String>,
}
impl Editor {
    pub(super) fn new(w: &mut Window, cx: &mut Context<JanusApp>, owner: u64) -> Self {
        let source = cx.new(|cx| {
            TextareaState::new(w, cx)
                .rows(10)
                .soft_wrap(true)
                .submit_on_enter(false)
        });
        cx.subscribe(&source, move |app, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change)
                && let Some(ws) = app.toolbox.editor_for_mut(owner)
            {
                ws.lua.grant = Grant::default();
                cx.notify();
            }
        })
        .detach();
        let parameters = cx.new(|cx| TextareaState::new(w, cx).rows(2).submit_on_enter(false));
        cx.subscribe(&parameters, move |app, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change)
                && let Some(ws) = app.toolbox.editor_for_mut(owner)
            {
                ws.lua.grant = Grant::default();
                cx.notify();
            }
        })
        .detach();
        Self {
            template: None,
            local_file: None,
            file_drafts: Default::default(),
            drafts: Default::default(),
            parameters,
            command: None,
            name: cx.new(|cx| InputState::new(w, cx)),
            source,
            sample: cx.new(|cx| TextareaState::new(w, cx).rows(2).submit_on_enter(false)),
            selected: None,
            grant: Grant::default(),
            cancel: None,
            output: vec![],
        }
    }
    fn file_choice(&self) -> ScriptChoice {
        if let Some(file) = &self.local_file {
            ScriptChoice::File(file.clone())
        } else if let Some((id, rev)) = &self.selected {
            ScriptChoice::Managed(id.clone(), *rev)
        } else {
            ScriptChoice::Original
        }
    }
    fn choose_file(
        &mut self,
        choice: ScriptChoice,
        script: Script,
        w: &mut Window,
        cx: &mut Ctx<'_>,
    ) {
        if self.cancel.is_some() || self.file_choice() == choice {
            return;
        }
        let current = script_choice_key(&self.file_choice());
        self.file_drafts.insert(
            current,
            TemplateDraft {
                name: self.name.read(cx).value().to_string(),
                source: self.source.read(cx).value().to_string(),
                sample: self.sample.read(cx).value().to_string(),
                parameters: self.parameters.read(cx).value().to_string(),
                command: self.command.clone(),
                selected: self.selected.clone(),
            },
        );
        if let Some(old) = self.file_drafts.remove(&script_choice_key(&choice)) {
            self.load(
                Script {
                    name: old.name,
                    source: old.source,
                    ..Default::default()
                },
                w,
                cx,
            );
            self.sample
                .update(cx, |e, cx| e.set_value(old.sample, w, cx));
            self.parameters
                .update(cx, |e, cx| e.set_value(old.parameters, w, cx));
            self.command = old.command;
            self.selected = old.selected;
        } else {
            self.load(script, w, cx);
            self.sample.update(cx, |e, cx| {
                e.set_value(
                    if matches!(&choice,ScriptChoice::File(f) if f.name=="preview-ping.lua") {
                        "PING\n"
                    } else {
                        ""
                    },
                    w,
                    cx,
                )
            });
        }
        if let ScriptChoice::File(file) = choice {
            self.local_file = Some(file);
            self.selected = None;
        }
    }
    pub(super) fn reset_grant(&mut self) {
        self.grant = Grant::default();
    }
    pub(super) fn is_dirty(&self, lib: &Library, cx: &App) -> bool {
        let n = self.name.read(cx).value();
        let s = self.source.read(cx).value();
        if let Some(old) = self.selected.as_ref().and_then(|(id, rev)| {
            lib.scripts
                .iter()
                .find(|x| x.id == *id && x.revision == *rev)
        }) {
            old.name.as_str() != n.as_str() || old.source.as_str() != s.as_str()
        } else {
            !n.is_empty() || !s.is_empty()
        }
    }
    fn stash_template_draft(&mut self, cx: &App) {
        self.drafts.insert(
            self.template,
            TemplateDraft {
                name: self.name.read(cx).value().to_string(),
                source: self.source.read(cx).value().to_string(),
                sample: self.sample.read(cx).value().to_string(),
                parameters: self.parameters.read(cx).value().to_string(),
                command: self.command.clone(),
                selected: self.selected.clone(),
            },
        );
    }
    fn choose_template(&mut self, choice: Option<usize>, w: &mut Window, cx: &mut Ctx<'_>) {
        if self.template == choice || self.cancel.is_some() {
            return;
        }
        self.stash_template_draft(cx);
        let previous = self.drafts.remove(&choice);
        if let Some(previous) = previous {
            self.replace(
                Script {
                    name: previous.name,
                    source: previous.source,
                    ..Default::default()
                },
                w,
                cx,
            );
            self.sample
                .update(cx, |field, cx| field.set_value(previous.sample, w, cx));
            self.parameters
                .update(cx, |field, cx| field.set_value(previous.parameters, w, cx));
            self.command = previous.command;
            self.selected = previous.selected;
        } else if let Some((name, source)) = choice.and_then(|i| TEMPLATES.get(i)) {
            self.replace(
                Script {
                    name: (*name).into(),
                    source: (*source).into(),
                    ..Default::default()
                },
                w,
                cx,
            );
            self.sample.update(cx, |field, cx| {
                field.set_value(if choice == Some(0) { "PING\n" } else { "" }, w, cx)
            });
        }
        self.template = choice;
        cx.notify();
    }
    pub(super) fn smoke_file(
        &mut self,
        lib: Library,
        file: WorkspaceFile,
        w: &mut Window,
        cx: &mut Ctx<'_>,
    ) {
        let script = lib.scripts.into_iter().next().expect("editable local Lua");
        let name = script.name.clone();
        let source = script.source.clone();
        self.choose_file(ScriptChoice::File(file), script, w, cx);
        assert_eq!(self.name.read(cx).value().as_str(), name);
        assert_eq!(self.source.read(cx).value().as_str(), source);
        assert!(self.selected.is_none() && !self.grant.read && !self.grant.write);
    }
    pub(super) fn smoke_template(&mut self, w: &mut Window, cx: &mut Ctx<'_>) {
        self.choose_template(Some(0), w, cx);
        assert_eq!(self.source.read(cx).value().as_str(), TEMPLATES[0].1);
        assert_eq!(self.name.read(cx).value().as_str(), TEMPLATES[0].0);
        assert!(self.selected.is_none() && !self.grant.read && !self.grant.write);
        self.source
            .update(cx, |field, cx| field.set_value("-- edited template", w, cx));
        self.choose_template(Some(1), w, cx);
        assert_eq!(self.source.read(cx).value().as_str(), TEMPLATES[1].1);
        self.choose_template(Some(0), w, cx);
        assert_eq!(self.source.read(cx).value().as_str(), "-- edited template");
        self.load(
            Script {
                id: "fixture".into(),
                name: "Saved".into(),
                source: "return".into(),
                revision: 1,
                ..Default::default()
            },
            w,
            cx,
        );
        self.choose_template(Some(0), w, cx);
        assert_eq!(self.source.read(cx).value().as_str(), "-- edited template");
        self.drafts.remove(&Some(1));
        self.drafts.remove(&Some(0));
        self.replace(Script::default(), w, cx);
        self.choose_template(Some(0), w, cx);
    }
    pub(super) fn load(&mut self, s: Script, w: &mut Window, cx: &mut Ctx<'_>) {
        if self.template.is_some() {
            self.stash_template_draft(cx);
        }
        self.replace(s, w, cx);
    }
    fn replace(&mut self, s: Script, w: &mut Window, cx: &mut Context<JanusApp>) {
        self.template = None;
        self.local_file = None;
        self.grant = Grant::default();
        self.output.clear();
        self.command = None;
        self.parameters.update(cx, |e, cx| e.set_value("", w, cx));
        self.selected = (!s.id.is_empty()).then_some((s.id, s.revision));
        self.name.update(cx, |e, cx| e.set_value(s.name, w, cx));
        self.source.update(cx, |e, cx| e.set_value(s.source, w, cx));
        cx.notify();
    }
}
fn import_script(app: &mut JanusApp, w: &mut Window, cx: &mut Context<JanusApp>) {
    let Some(ws) = app.toolbox.automation.as_ref() else {
        return;
    };
    let before = ws.lua.source.read(cx).value().to_string();
    let root = ws.file.clone();
    let owner = ws.owner;
    #[cfg(windows)]
    let picker = crate::pages::file_picker::pick(w, crate::pages::file_picker::Filter::Lua);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let picker = async {
        let path = rfd::AsyncFileDialog::new()
            .add_filter("Lua", &["lua"])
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
    cx.spawn_in(w, async move |this, cx| {
        let Ok(Ok(Some(paths))) = picker.await else {
            return;
        };
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        let selected_root = root.clone();
        let script = cx
            .background_spawn(async move {
                use std::io::Read;
                if !is_lua(&path) || !path.is_file() {
                    return None;
                }
                if let Some(root) = &selected_root
                    && let Some(file) =
                        Library::workspace_file_from_path(root, WorkspaceMode::Lua, &path).ok()?
                {
                    let script = load_local_file(root, 3, &file)
                        .ok()?
                        .scripts
                        .into_iter()
                        .next()?;
                    return Some((Some(file), script));
                }
                let mut source = String::new();
                std::fs::File::open(&path)
                    .ok()?
                    .take(262145)
                    .read_to_string(&mut source)
                    .ok()?;
                if source.len() > 262144 {
                    return None;
                }
                Some((
                    None,
                    Script {
                        name: path.file_stem()?.to_string_lossy().into_owned(),
                        source: source.trim_start_matches('\u{feff}').to_owned(),
                        ..Default::default()
                    },
                ))
            })
            .await;
        let _ = this.update_in(cx, |app, w, cx| {
            if let Some(ws) = app.toolbox.editor_for_mut(owner) {
                if let Some((file, script)) = script
                    && ws.lua.source.read(cx).value().as_str() == before.as_str()
                {
                    if let Some(file) = file {
                        ws.lua.choose_file(ScriptChoice::File(file), script, w, cx);
                    } else {
                        ws.lua.load(script, w, cx);
                    }
                    ws.notice = None;
                } else {
                    ws.notice = Some(("导入失败", "Import failed"));
                }
                cx.notify();
            }
        });
    })
    .detach();
}
fn is_lua(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("lua"))
}
fn export_script(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    let Some(ws) = app.toolbox.automation.as_ref() else {
        return;
    };
    let source = ws.lua.source.read(cx).value().to_string();
    let owner = ws.owner;
    let picker = cx.prompt_for_new_path(std::path::Path::new("."), Some("script.lua"));
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(mut path))) = picker.await else {
            return;
        };
        let done = cx
            .background_spawn(async move {
                use std::io::Write;
                if path.extension().is_none() {
                    path.set_extension("lua");
                }
                is_lua(&path)
                    && std::fs::File::create_new(path)
                        .and_then(|mut f| f.write_all(source.as_bytes()))
                        .is_ok()
            })
            .await;
        let _ = this.update(cx, |app, cx| {
            if let Some(ws) = app.toolbox.editor_for_mut(owner) {
                ws.notice = Some(if done {
                    ("已导出", "Exported")
                } else {
                    ("导出失败", "Export failed")
                });
                cx.notify();
            }
        });
    })
    .detach();
}
fn save(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    let Some(ws) = app.toolbox.automation.as_mut() else {
        return;
    };
    let e = &ws.lua;
    let name = e.name.read(cx).value().trim().to_string();
    let source = e.source.read(cx).value().to_string();
    if name.is_empty() || source.trim().is_empty() {
        ws.notice = Some(("请填写名称和脚本", "Enter a name and script"));
        cx.notify();
        return;
    }
    let mut lib = ws.library.clone();
    let id = e
        .selected
        .as_ref()
        .map(|s| s.0.clone())
        .unwrap_or_else(|| format!("lua-{}", janus_core::time::wall_now().as_nanosecond()));
    let Some(revision) = lib
        .scripts
        .iter()
        .filter(|v| v.id == id)
        .map(|v| v.revision)
        .max()
        .unwrap_or_default()
        .checked_add(1)
    else {
        return;
    };
    let binding = e
        .selected
        .as_ref()
        .and_then(|(id, rev)| {
            lib.scripts
                .iter()
                .find(|s| s.id == *id && s.revision == *rev)
        })
        .and_then(|s| s.binding.clone());
    lib.scripts.push(Script {
        id: id.clone(),
        revision,
        name,
        source,
        binding,
        ..Default::default()
    });
    if ws.save(lib) {
        ws.lua.selected = Some((id, revision));
        ws.lua.local_file = None;
    }
    cx.notify();
}
struct Live(ExternalHost);
impl Host for Live {
    fn set_deadline(&mut self, deadline: std::time::Instant) {
        self.0.set_deadline(deadline);
    }
    fn send(&mut self, b: &[u8]) -> Result<u64, String> {
        self.0.send(b)
    }
    fn read(&mut self, max: usize, ms: u64) -> Result<Vec<u8>, String> {
        self.0.read(max, ms)
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Action {
    Check,
    Preview,
    Live,
}
fn parse_parameters(text: &str, options: &mut Options) -> Result<(), ()> {
    use serde_json::Value;
    if text.len() > 16384 {
        return Err(());
    }
    for line in text.lines().filter(|s| !s.trim().is_empty()) {
        let (key, value) = line.split_once('=').ok_or(())?;
        let (key, ty) = key.split_once(':').unwrap_or((key, "string"));
        let key = key.trim();
        if key.is_empty() || options.params.contains_key(key) {
            return Err(());
        }
        let field = match ty.trim() {
            "string" => Value::String(value.to_owned()),
            "int" => Value::from(value.trim().parse::<i64>().map_err(|_| ())?),
            "number" => Value::Number(
                serde_json::Number::from_f64(value.trim().parse().map_err(|_| ())?).ok_or(())?,
            ),
            "bool" => Value::from(value.trim().parse::<bool>().map_err(|_| ())?),
            "hex" => {
                let s = value.split_ascii_whitespace().collect::<String>();
                if !s.len().is_multiple_of(2) || !s.bytes().all(|v| v.is_ascii_hexdigit()) {
                    return Err(());
                }
                Value::Array(
                    (0..s.len())
                        .step_by(2)
                        .map(|i| {
                            u8::from_str_radix(&s[i..i + 2], 16)
                                .map(Value::from)
                                .map_err(|_| ())
                        })
                        .collect::<Result<_, _>>()?,
                )
            }
            _ => return Err(()),
        };
        options.params.insert(key.to_owned(), field);
    }
    Ok(())
}
fn launch(app: &mut JanusApp, action: Action, cx: &mut Context<JanusApp>) {
    let Some(path) = worker_path() else { return };
    let Some(owner) = app.toolbox.automation.as_ref().map(|ws| ws.owner) else {
        return;
    };
    if current_editor(app, owner).is_none() {
        return;
    }
    if action == Action::Live
        && let Some(ws) = app.toolbox.automation.as_mut()
        && !ws.saved_library_current()
    {
        ws.refresh_saved_library();
        ws.notice = Some(("无法启动", "Could not start"));
        cx.notify();
        return;
    }
    let Some(ws) = app.toolbox.automation.as_ref() else {
        return;
    };
    if ws.lua.cancel.is_some() {
        return;
    }
    let script = ws.lua.source.read(cx).value().to_string();
    let sample = ws.lua.sample.read(cx).value().to_string();
    let key = ws.key;
    let rights = &ws.lua.grant;
    let valid = rights.current(&script, key);
    let mut options = Options {
        read: action == Action::Preview || valid && rights.read,
        write: action == Action::Preview || valid && rights.write,
        check_only: action == Action::Check,
        ..Default::default()
    };
    if action != Action::Check {
        let params = ws.lua.parameters.read(cx).value();
        if parse_parameters(&params, &mut options).is_err() {
            app.toolbox.automation.as_mut().unwrap().notice =
                Some(("参数无效", "Invalid parameters"));
            cx.notify();
            return;
        }
        if let Some(command) = &ws.lua.command {
            let Ok(bytes) = command.compile() else { return };
            options.commands.insert("selected".to_string(), bytes);
        }
    }
    let mut live = None;
    if action == Action::Live {
        let Some((key, (request, rx))) = key.zip(ws.routes(app, cx)) else {
            return;
        };
        let bound = ws.lua.selected.as_ref().and_then(|(id, rev)| {
            ws.library
                .scripts
                .iter()
                .find(|s| s.id == *id && s.revision == *rev && !s.archived)
        });
        if app
            .service
            .automation_validate_device_binding(
                key,
                &request.route,
                &rx,
                bound.and_then(|s| s.binding.as_ref()),
            )
            .is_err()
        {
            app.toolbox.automation.as_mut().unwrap().notice =
                Some(("会话不可用", "Session unavailable"));
            cx.notify();
            return;
        }
        if ws.lua.command.as_ref().is_some_and(|cmd| {
            app.service
                .automation_validate_device_binding(key, &request.route, &rx, cmd.binding.as_ref())
                .is_err()
        }) {
            app.toolbox.automation.as_mut().unwrap().notice =
                Some(("会话不可用", "Session unavailable"));
            cx.notify();
            return;
        }
        if rights.routes.as_ref() != Some(&(request.route.clone(), rx.clone()))
            || (!options.read && !options.write)
        {
            return;
        }
        match app
            .service
            .automation_external(key, request, rx, Instant::now())
        {
            Ok((_, host)) => {
                live = Some(Live(host));
                options.transport = "session".into();
            }
            Err(_) => {
                app.toolbox.automation.as_mut().unwrap().notice =
                    Some(("会话不可用", "Session unavailable"));
                cx.notify();
                return;
            }
        }
    }
    let cancel = live
        .as_ref()
        .map_or_else(|| Arc::new(AtomicBool::new(false)), |h| h.0.cancellation());
    let ws = app.toolbox.automation.as_mut().unwrap();
    ws.lua.cancel = Some(cancel.clone());
    ws.lua.grant = Grant::default();
    ws.lua.output.clear();
    ws.notice = None;
    let owner = ws.owner;
    let expected_cancel = cancel.clone();
    cx.spawn(async move |this, cx| {
        let result = cx
            .background_spawn(async move {
                let mut preview = Preview {
                    rx: sample.into_bytes().into(),
                    tx: vec![],
                };
                let result = if let Some(mut host) = live {
                    let result = run(&path, &script, &options, &cancel, &mut host);
                    host.0.finish(
                        result
                            .as_ref()
                            .map_err(|_| "script failed".to_owned())
                            .and_then(|report| {
                                if failed(report) {
                                    Err("script failed".to_owned())
                                } else {
                                    Ok(())
                                }
                            }),
                    );
                    result
                } else {
                    run(&path, &script, &options, &cancel, &mut preview)
                };
                result.map(|report| (failed(&report), output(report, preview)))
            })
            .await;
        let _ = this.update(cx, |app, cx| {
            if let Some(ws) = app.toolbox.editor_for_mut(owner)
                && ws
                    .lua
                    .cancel
                    .as_ref()
                    .is_some_and(|cancel| Arc::ptr_eq(cancel, &expected_cancel))
            {
                ws.lua.cancel = None;
                match result {
                    Ok((failure, rows)) => {
                        ws.lua.output = rows;
                        ws.notice = Some(if failure {
                            ("脚本执行失败", "Script failed")
                        } else if action == Action::Check {
                            ("检查通过", "Check passed")
                        } else {
                            ("已完成", "Completed")
                        });
                    }
                    Err(e) => {
                        ws.notice = Some(if e == "cancelled" {
                            ("已停止", "Stopped")
                        } else if e == "timeout" {
                            ("超时", "Timeout")
                        } else {
                            ("脚本执行失败", "Script failed")
                        });
                    }
                }
                cx.notify();
            }
        });
    })
    .detach();
    cx.notify();
}
fn failed(report: &Report) -> bool {
    report.results.get("ok").and_then(|v| v.as_bool()) == Some(false)
}
fn output(report: Report, preview: Preview) -> Vec<String> {
    let mut rows = report
        .results
        .into_iter()
        .map(|(k, v)| {
            format!(
                "{k}: {}",
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            )
        })
        .collect::<Vec<_>>();
    for b in preview.tx {
        rows.push(format!(
            "TX  {}",
            b.iter()
                .map(|n| format!("{n:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    rows
}
pub(super) fn run_button(ws: &Workspace, en: bool, cx: &mut Ctx<'_>) -> Button {
    let owner = ws.owner;
    let e = &ws.lua;
    let source = e.source.read(cx).value();
    let disabled = e.cancel.is_some()
        || source.trim().is_empty()
        || !e.grant.current(&source, ws.key)
        || !(e.grant.read || e.grant.write);
    regular_button(Button::new("lua-run"))
        .label(tr(en, "运行", "Run"))
        .primary()
        .disabled(disabled)
        .on_click(cx.listener(move |app, _, _, cx| {
            if current_editor(app, owner).is_some() {
                launch(app, Action::Live, cx)
            }
        }))
}
pub(super) fn view(
    ctx: &PageContext<'_>,
    _area: f32,
    t: Tokens,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let tr = |zh, eng| if en { eng } else { zh };
    let ws = ctx.toolbox.automation.as_ref().unwrap();
    let owner = ws.owner;
    let e = &ws.lua;
    let busy = e.cancel.is_some();
    let source = e.source.read(cx).value();
    let blank = source.trim().is_empty();
    let valid = e.grant.current(&source, ws.key);
    let row = || {
        div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(space::SM))
    };
    let entries = std::iter::once((
        ScriptChoice::Original,
        tr("原草稿", "Original draft").into(),
    ))
    .chain(
        ws.library
            .scripts
            .iter()
            .filter(|s| !s.archived)
            .rev()
            .map(|s| {
                (
                    ScriptChoice::Managed(s.id.clone(), s.revision),
                    format!("{} · v{}", s.name, s.revision),
                )
            }),
    )
    .chain(
        ws.catalog[3]
            .iter()
            .cloned()
            .map(|f| (ScriptChoice::File(f.clone()), f.name)),
    )
    .collect();
    let label = tr("脚本文件", "Script file");
    let selector = select(
        format!("lua-files-{owner}"),
        label,
        label,
        Some(e.file_choice()),
        entries,
        move |app, choice, w, cx| {
            let Some(ws) = current_editor(app, owner) else {
                return;
            };
            let source = match &choice {
                ScriptChoice::Original => Some(Script::default()),
                ScriptChoice::Managed(id, rev) => ws
                    .library
                    .scripts
                    .iter()
                    .find(|s| &s.id == id && s.revision == *rev && !s.archived)
                    .cloned(),
                ScriptChoice::File(file) => ws
                    .file
                    .as_deref()
                    .and_then(|root| load_local_file(root, 3, file).ok())
                    .and_then(|lib| lib.scripts.into_iter().next()),
            };
            if let Some(s) = source {
                ws.lua.choose_file(choice, s, w, cx);
                ws.notice = None;
            } else {
                ws.notice = Some(("导入失败", "Import failed"));
            }
            cx.notify()
        },
        cx,
    );
    let controls = row()
        .justify_end()
        .child(
            div().min_w(px(MS)).flex_1().child(
                regular_input(&e.name)
                    .aria_label(tr("脚本名称", "Script name"))
                    .w_full(),
            ),
        )
        .child(
            regular_button(Button::new("lua-new"))
                .label(tr("新建", "New"))
                .outline()
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    if let Some(ws) = current_editor(app, owner) {
                        ws.lua.load(Script::default(), w, cx);
                    }
                })),
        )
        .child(
            regular_button(Button::new("lua-save"))
                .label(tr("保存版本", "Save version"))
                .outline()
                .disabled(blank)
                .on_click(cx.listener(move |app, _, _, cx| {
                    if current_editor(app, owner).is_some() {
                        save(app, cx)
                    }
                })),
        );
    let file_row = row()
        .justify_end()
        .child(div().flex_1().min_w(px(MS)).child(selector))
        .child(refresh_file_button(ws, en, cx))
        .child(
            regular_button(Button::new("lua-import"))
                .outline()
                .label(tr("导入", "Import"))
                .disabled(busy)
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    if current_editor(app, owner).is_some() {
                        import_script(app, w, cx)
                    }
                })),
        )
        .child(
            regular_button(Button::new("lua-export"))
                .outline()
                .label(tr("导出", "Export"))
                .disabled(blank)
                .on_click(cx.listener(move |app, _, _, cx| {
                    if current_editor(app, owner).is_some() {
                        export_script(app, cx)
                    }
                })),
        );
    let mut actions = row().justify_end();
    for (id, label, write) in [
        ("lua-read", tr("读取", "Read"), false),
        ("lua-write", tr("写入", "Write"), true),
    ] {
        actions = actions.child(
            Checkbox::new(id)
                .label(label)
                .checked(valid && if write { e.grant.write } else { e.grant.read })
                .disabled(busy || ws.key.is_none())
                .on_change(cx.listener(move |app, v: &bool, _, cx| {
                    let routes = app
                        .toolbox
                        .automation
                        .as_ref()
                        .and_then(|ws| ws.routes(app, cx))
                        .map(|(req, rx)| (req.route, rx));
                    if let Some(ws) = current_editor(app, owner) {
                        let source = ws.lua.source.read(cx).value().to_string();
                        let g = &mut ws.editor.lua.grant;
                        if !g.current(&source, ws.key) || routes != g.routes {
                            *g = Grant {
                                source,
                                key: ws.key,
                                routes,
                                ..Default::default()
                            };
                        }
                        if write {
                            g.write = *v;
                        } else {
                            g.read = *v;
                        }
                        cx.notify();
                    }
                })),
        );
    }
    for (id, label, action) in [
        ("lua-check", tr("检查", "Check"), Action::Check),
        ("lua-preview", tr("预览", "Preview"), Action::Preview),
    ] {
        actions = actions.child(
            regular_button(Button::new(id))
                .label(label)
                .outline()
                .disabled(busy || blank)
                .on_click(cx.listener(move |app, _, _, cx| {
                    if current_editor(app, owner).is_some() {
                        launch(app, action, cx)
                    }
                })),
        );
    }
    if let Some(cancel) = e.cancel.clone() {
        actions = actions.child(
            regular_button(Button::new("lua-stop"))
                .label(tr("停止", "Stop"))
                .outline()
                .on_click(move |_, _, _| cancel.store(true, Ordering::Release)),
        );
    }
    if let Some(i) = e.selected.as_ref().and_then(|(id, rev)| {
        ws.library
            .scripts
            .iter()
            .position(|s| s.id == *id && s.revision == *rev)
    }) {
        actions = actions.child(binding_buttons(ws, 3, i, en, cx));
    }
    let mut choices = vec![(None, tr("无", "None").to_owned())];
    choices.extend(
        ws.library
            .commands
            .iter()
            .map(|c| (Some(c.clone()), format!("{} · v{}", c.name, c.revision))),
    );
    let binding = select(
        format!("lua-command-{owner}"),
        tr("命令", "Command"),
        "",
        Some(e.command.clone()),
        choices,
        move |app, cmd, _, cx| {
            if let Some(ws) = current_editor(app, owner) {
                ws.lua.command = cmd;
                ws.lua.grant = Grant::default();
                cx.notify();
            }
        },
        cx,
    );
    let mut page = div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(space::MD))
        .child(file_row)
        .child(controls)
        .child(
            Textarea::new(&e.source)
                .aria_label("Lua")
                .w_full()
                .h(px(control::FORM * 6.)),
        )
        .child(tr("预览输入", "Preview input"))
        .child(
            Textarea::new(&e.sample)
                .aria_label(tr("预览输入", "Preview input"))
                .w_full()
                .h(px(control::FORM * 2.)),
        )
        .child(tr("命令", "Command"))
        .child(binding)
        .child(tr("参数", "Parameters"))
        .child(
            Textarea::new(&e.parameters)
                .aria_label(tr("参数", "Parameters"))
                .w_full()
                .h(px(control::FORM * 2.)),
        )
        .child(actions);
    for v in e.output.iter().take(64) {
        page = page.child(div().min_w_0().truncate().child(v.clone()));
    }
    card(&t, None, page.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::{Options, parse_parameters};
    #[test]
    fn typed_lua_input() {
        let mut o = Options::default();
        parse_parameters(
            "msg=A=B\nx:int=-2\ny:number=0.2\nflag:bool=true\ndata:hex=00 ff",
            &mut o,
        )
        .unwrap();
        assert_eq!(o.params["msg"], "A=B");
        assert_eq!(o.params["x"], -2);
        assert_eq!(o.params["y"], 0.2);
        assert_eq!(o.params["flag"], true);
        assert_eq!(o.params["data"], serde_json::json!([0, 255]));
        for invalid in [
            "k:hex=0",
            "k:int=2.3",
            "k:bool=yes",
            "k:number=NaN",
            "a=1\na=2",
            "=nil",
        ] {
            assert!(parse_parameters(invalid, &mut Options::default()).is_err());
        }
    }
}
