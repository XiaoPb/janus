//! One shared automation editor. Transport state belongs to AppService, never to a window.
use super::*;
use crate::pages::choice::select;
use crate::ui::grid::{Columns, Grid};
use gpui_kit::component::{Sizable as _, Size, checkbox::Checkbox, input::NumberInput};
use janus_services::automation_plans::{
    Command, DeviceBinding, DeviceIdentity, Library, Matcher, ReplyRule, Rule, Sequence, Step,
    TimerProfile, WorkspaceFile, WorkspaceMode, compile_sequence,
};
use janus_services::{
    AppService, Route as Wire, SendRequest, SessionKey, automation::AutomationState as State,
};
use std::path::PathBuf;
mod device_state;
mod exchange;
mod lua;

const INTERVAL: usize = 1;
const COUNT: usize = 2;
const NAME: usize = 3;
const GROUP: usize = 4;
const PATTERN: usize = 5;
const SAMPLE: usize = 6;
const TIME: usize = 7;
const COOL: usize = 8;
const LIMIT: usize = 9;
const SEQ: usize = 10;
const QUERY: usize = 11;
const FORMAT: &[&str] = &["Text", "HEX", "Escaped"];
const ENCODING: &[&str] = &["UTF-8", "GBK", "GB18030", "Big5", "Shift-JIS"];
const EOL: &[&str] = &["None", "CR", "LF", "CRLF"];
const SUM: &[&str] = &["None", "SUM8", "XOR", "CRC16/MODBUS"];
const MATCH: &[&str] = &["text", "hex", "wildcard", "regex"];
const MS: f32 = control::FORM * 4.;
type Ctx<'a> = Context<'a, JanusApp>;
fn col() -> Div {
    div().min_w_0().flex().flex_col().gap(px(space::SM))
}
fn timer_checkbox_row() -> Div {
    col().justify_center().h(px(control::FORM))
}
fn line() -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(space::SM))
}
// Intrinsic toolbar buttons wrap as a group; forms use stable twelve-column tracks.
fn form_row<const N: usize>(width: f32, fields: [Div; N]) -> Div {
    let grid = Grid::new(width, Columns::Twelve);
    let columns = form_columns(grid, N);
    let mut rows = col();
    let mut fields = fields.into_iter();
    loop {
        let Some(first) = fields.next() else { break };
        let track = |f: Div| {
            div()
                .min_w_0()
                .flex_shrink_0()
                .w(px(grid.span(12 / columns)))
                .child(f)
        };
        let mut row = div()
            .min_w_0()
            .flex()
            .items_end()
            .gap(px(grid.gutter()))
            .child(track(first));
        for field in (&mut fields).take(columns - 1) {
            row = row.child(track(field));
        }
        rows = rows.child(row);
    }
    rows
}
fn side_by_side(grid: Grid) -> bool {
    grid.fits(&[(5, MS * 2.), (7, MS * 3. + space::LG * 2.)])
}
fn form_columns(grid: Grid, wanted: usize) -> usize {
    [4, 3, 2, 1]
        .into_iter()
        .find(|count| {
            *count <= wanted && !(wanted == 4 && *count == 3) && grid.span(12 / count) >= MS
        })
        .unwrap_or(1)
}
fn label_action_row() -> Div {
    line()
}
fn bytes(data: &[u8]) -> String {
    data.iter()
        .map(|v| format!("{v:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}
fn tr(en: bool, zh: &'static str, eng: &'static str) -> &'static str {
    if en { eng } else { zh }
}
fn legacy_path() -> Option<PathBuf> {
    crate::platform_paths::config_dir().map(|p| p.join("automation/v1/library.json"))
}
fn active(s: State) -> bool {
    matches!(s, State::Running | State::Paused | State::Stopping)
}
fn chosen_rx(selected: Option<&Wire>, candidates: &[Wire]) -> Option<Wire> {
    match selected {
        Some(r) => candidates.contains(r).then(|| r.clone()),
        None if candidates.len() == 1 => Some(candidates[0].clone()),
        _ => None,
    }
}
fn route_label(r: &Wire) -> String {
    match r {
        Wire::RttUp(n) => format!("Up {n}"),
        Wire::UdpPeer(peer) => peer.to_string(),
        Wire::Default => "TX / RX".into(),
        Wire::Topic(t) => t.clone(),
        Wire::Gatt {
            characteristic,
            service,
        } => format!("{characteristic:032X} · {service:032X}"),
    }
}
fn status(svc: &AppService, key: SessionKey, en: bool) -> Option<String> {
    let snap = svc.automation_snapshot(key)?;
    let label = match snap.state {
        State::Running => tr(en, "运行中", "Running"),
        State::Paused => tr(en, "已暂停", "Paused"),
        State::Stopping => tr(en, "停止中", "Stopping"),
        State::Stopped => tr(en, "已停止", "Stopped"),
        State::Completed => tr(en, "已完成", "Completed"),
        State::Failed => tr(en, "失败", "Failed"),
    };
    Some(format!(
        "{} · {} · TX {} · RX {}{}{}",
        tr(en, "自动化", "Automation"),
        label,
        snap.written,
        snap.matched,
        if snap.step > 0 {
            format!(" · {} {}", tr(en, "步骤", "Step"), snap.step)
        } else {
            String::new()
        },
        if snap.active() {
            format!(" · {} s", snap.started_at.elapsed().as_secs())
        } else {
            String::new()
        }
    ))
}

impl Toolbox {
    fn workspace_for_editor_mut(&mut self, owner: u64) -> Option<&mut Workspace> {
        if self
            .automation
            .as_ref()
            .is_some_and(|ws| ws.owns_editor(owner))
        {
            return self.automation.as_mut();
        }
        self.automation_drafts
            .values_mut()
            .find(|ws| ws.owns_editor(owner))
    }
    fn editor_for_mut(&mut self, owner: u64) -> Option<&mut device_state::Draft> {
        self.automation
            .as_mut()
            .and_then(|ws| ws.draft_for_mut(owner))
            .or_else(|| {
                self.automation_drafts
                    .values_mut()
                    .find_map(|ws| ws.draft_for_mut(owner))
            })
    }
    pub(crate) fn with_automation_root(root: Option<PathBuf>) -> Self {
        Self {
            automation_boot_root: root,
            ..Default::default()
        }
    }
    pub(crate) fn ensure_automation(
        &mut self,
        root: Option<PathBuf>,
        w: &mut Window,
        cx: &mut Ctx<'_>,
    ) {
        if self.automation.as_ref().is_some_and(|ws| ws.file == root) {
            return;
        }
        if let Some(ws) = self.automation.take() {
            self.automation_drafts.insert(ws.file.clone(), ws);
        }
        let legacy = if root.is_some() && root == self.automation_boot_root {
            legacy_path()
        } else {
            None
        };
        self.automation = Some(
            if let Some(mut draft) = self.automation_drafts.remove(&root) {
                draft.refresh_saved_library();
                draft
            } else {
                Workspace::init(w, cx, root, legacy.as_deref())
            },
        );
    }

    fn smoke_editor_devices(ws: &mut Workspace, w: &mut Window, cx: &mut Ctx<'_>) {
        let a = SessionKey {
            session_id: u64::MAX - 8,
            epoch: 1,
        };
        let b = SessionKey {
            session_id: u64::MAX - 7,
            epoch: 1,
        };
        if ws
            .drafts
            .get(device_state::Address {
                key: Some(a),
                section: 0,
            })
            .is_some()
        {
            return;
        }
        ws.switch(Some(a), 0, w, cx);
        let a_owner = ws.owner;
        ws.f[NAME].update(cx, |input, cx| input.set_value("COM9 timer", w, cx));
        ws.dirty = true;
        ws.switch(Some(b), 0, w, cx);
        assert_ne!(ws.owner, a_owner);
        assert!(ws.val(NAME, cx).is_empty());
        ws.f[NAME].update(cx, |input, cx| input.set_value("COM10 timer", w, cx));
        ws.draft_for_mut(a_owner).unwrap().preview = Some("A response".into());
        assert!(ws.preview.is_none());
        ws.switch(Some(a), 2, w, cx);
        assert!(ws.val(NAME, cx).is_empty());
        ws.switch(Some(a), 0, w, cx);
        assert_eq!(ws.val(NAME, cx), "COM9 timer");
        assert_eq!(ws.preview.as_deref(), Some("A response"));
        assert!(ws.dirty);
        ws.switch(Some(b), 0, w, cx);
        assert_eq!(ws.val(NAME, cx), "COM10 timer");
        ws.switch(None, 0, w, cx);
    }
    pub(crate) fn smoke_automation(&mut self, section: usize, w: &mut Window, cx: &mut Ctx<'_>) {
        self.automation
            .get_or_insert_with(|| Workspace::init(w, cx, None, None));
        self.open(Automation, 0, w, cx);
        if let Some(ws) = self.automation.as_mut() {
            if section == 0 {
                Self::smoke_editor_devices(ws, w, cx);
            }
            ws.switch(
                None,
                section.min(if lua::available() { 3 } else { 2 }),
                w,
                cx,
            );
            assert!(ws.library.commands.iter().any(|item| item.name == "AT"));
            assert!(
                !ws.library.rules.is_empty()
                    && ws
                        .library
                        .rules
                        .iter()
                        .all(|r| !r.enabled && r.binding.is_none())
            );
            if let Some(root) = std::env::var_os("JANUS_AUTOMATION_SMOKE_ROOT").map(PathBuf::from) {
                let section = ws.section;
                let wanted = [
                    "default-timers.json",
                    "commands.json",
                    "reply-rules.json",
                    "preview-ping.lua",
                ][section];
                let catalog = files(Some(&root), section);
                let file = catalog
                    .iter()
                    .find(|f| f.name == wanted)
                    .expect("selectable per-mode file")
                    .clone();
                let source = load_local_file(&root, section, &file).expect("load local file");
                ws.catalog[section] = catalog;
                if section == 3 {
                    ws.lua.smoke_file(source, file, w, cx);
                } else {
                    let kind = [4, 0, 2][section];
                    ws.load_from_library(kind, 0, &source, true, w, cx);
                    assert!(!ws.body.read(cx).value().is_empty());
                    assert!(ws.local_payload && ws.picked.is_none());
                    ws.local_files[section] = Some((file, source));
                }
                return;
            }
            if ws.section == 3 {
                ws.lua.smoke_template(w, cx);
            }
        }
    }
    pub(crate) fn automation_run_status(
        &self,
        service: &AppService,
        key: SessionKey,
        en: bool,
    ) -> Option<String> {
        status(service, key, en)
    }
    pub(crate) fn automation_status(&self, service: &AppService, en: bool) -> Option<String> {
        if self.active != Automation {
            return None;
        }
        let ws = self.automation.as_ref()?;
        if let Some(note) = ws.notice {
            return Some(tr(en, note.0, note.1).to_string());
        }
        status(service, ws.key?, en)
    }
}
impl JanusApp {
    fn effective_automation_root(&self) -> Option<PathBuf> {
        if self.is_mock() {
            None
        } else {
            self.preferences.applied().storage_root()
        }
    }
    pub(crate) fn ensure_automation_storage(&mut self, w: &mut Window, cx: &mut Ctx<'_>) {
        self.toolbox
            .ensure_automation(self.effective_automation_root(), w, cx);
        if self
            .toolbox
            .automation
            .as_ref()
            .is_some_and(|ws| ws.section == 3)
        {
            self.ensure_lua_connection_catalog(w, cx);
        }
    }
    pub(crate) fn open_automation(
        &mut self,
        id: u64,
        epoch: u64,
        w: &mut Window,
        cx: &mut Ctx<'_>,
    ) {
        let Some(key) = self.service.session_key(id).filter(|k| k.epoch == epoch) else {
            return;
        };
        self.goto(crate::Route::Tools);
        self.toolbox.open(Automation, 0, w, cx);
        self.ensure_automation_storage(w, cx);
        let ws = self.toolbox.automation.as_mut().unwrap();
        ws.select_target(Some(key), w, cx);
        self.focus_tab(Some(Automation as u64), w, cx);
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
struct CatalogScope {
    generation: u64,
    key: SessionKey,
    file: WorkspaceFile,
    tx: Wire,
    rx: Wire,
}
impl CatalogScope {
    fn matches(&self, key: SessionKey, tx: &Wire, rx: &Wire, file: &WorkspaceFile) -> bool {
        self.key == key && self.tx == *tx && self.rx == *rx && self.file == *file
    }
}
const MAX_CATALOG_SCOPES: usize = 128;
#[derive(Default)]
struct CatalogScopes {
    entries: Vec<CatalogScope>,
}
static NEXT_CATALOG_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
impl CatalogScopes {
    fn get(&self, key: SessionKey) -> Option<&CatalogScope> {
        self.entries.iter().find(|scope| scope.key == key)
    }
    fn record(&mut self, mut scope: CatalogScope, live: impl Fn(SessionKey) -> bool) {
        self.entries
            .retain(|old| old.key != scope.key && live(old.key));
        if self.entries.len() >= MAX_CATALOG_SCOPES {
            self.entries.remove(0);
        }
        scope.generation =
            NEXT_CATALOG_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.entries.push(scope);
    }
}
pub(super) struct Workspace {
    section: usize,
    key: Option<SessionKey>,
    library: Library,
    catalog: [Vec<WorkspaceFile>; 4],
    catalog_scopes: CatalogScopes,
    file: Option<PathBuf>,
    editor: device_state::Draft,
    drafts: device_state::DraftShelf<device_state::Draft>,
    previous_modes: std::collections::HashMap<Option<SessionKey>, usize>,
}
impl std::ops::Deref for Workspace {
    type Target = device_state::Draft;
    fn deref(&self) -> &Self::Target {
        &self.editor
    }
}
impl std::ops::DerefMut for Workspace {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.editor
    }
}
impl Workspace {
    #[cfg(windows)]
    pub(super) fn busy_for_restart(&self, cx: &App) -> bool {
        let busy = |draft: &device_state::Draft| {
            draft.dirty || draft.lua.busy_for_restart(&self.library, cx)
        };
        busy(&self.editor) || self.drafts.any(busy)
    }
    fn init(
        w: &mut Window,
        cx: &mut Ctx<'_>,
        file: Option<PathBuf>,
        legacy: Option<&std::path::Path>,
    ) -> Self {
        let lib = if let Some(path) = &file {
            setup_library(path, legacy)
        } else {
            let mut lib = Library::default();
            add_factory(&mut lib, true, true).map(|()| lib)
        };
        let mut editor = device_state::Draft::new(w, cx);
        editor.notice = lib
            .is_err()
            .then_some(("命令库读取失败", "Could not load library"));
        Self {
            section: 0,
            key: None,
            library: lib.unwrap_or_default(),
            catalog: std::array::from_fn(|section| files(file.as_deref(), section)),
            catalog_scopes: CatalogScopes::default(),
            file,
            editor,
            drafts: Default::default(),
            previous_modes: Default::default(),
        }
    }
    fn address(&self) -> device_state::Address {
        device_state::Address {
            key: self.key,
            section: self.section,
        }
    }
    fn switch(
        &mut self,
        key: Option<SessionKey>,
        section: usize,
        w: &mut Window,
        cx: &mut Ctx<'_>,
    ) {
        let target = device_state::Address { key, section };
        let old = self.address();
        if old == target {
            return;
        }
        let draft = self
            .drafts
            .take(target)
            .unwrap_or_else(|| device_state::Draft::new(w, cx));
        let parked = std::mem::replace(&mut self.editor, draft);
        self.drafts.park(old, parked);
        self.key = key;
        self.section = section;
        self.previous_modes.insert(key, section);
    }
    fn select_target(&mut self, key: Option<SessionKey>, w: &mut Window, cx: &mut Ctx<'_>) {
        self.switch(
            key,
            self.previous_modes
                .get(&key)
                .copied()
                .unwrap_or(self.section),
            w,
            cx,
        );
    }
    fn owns_editor(&self, owner: u64) -> bool {
        self.editor.owner == owner || self.drafts.any(|draft| draft.owner == owner)
    }
    fn draft_for_mut(&mut self, owner: u64) -> Option<&mut device_state::Draft> {
        if self.editor.owner == owner {
            Some(&mut self.editor)
        } else {
            self.drafts.find_mut(|draft| draft.owner == owner)
        }
    }
    fn refresh_catalog(&mut self, section: usize) {
        self.catalog[section] = files(self.file.as_deref(), section);
        if section == 1 {
            self.catalog_scopes
                .entries
                .retain(|scope| self.catalog[1].contains(&scope.file));
        }
        if let Some(slot) = self.editor.local_files.get_mut(section)
            && slot
                .as_ref()
                .is_some_and(|(token, _)| !self.catalog[section].contains(token))
        {
            *slot = None;
        }
    }
    fn remember_catalog_scope(&mut self, scope: CatalogScope, service: &AppService) {
        self.catalog_scopes
            .record(scope, |key| service.live_device_identity(key).is_some());
    }
    fn refresh_saved_library(&mut self) {
        let Some(result) = saved_library(self.file.as_deref()) else {
            return;
        };
        let latest = match result {
            Ok(lib) if lib == self.library => return,
            Ok(lib) => lib,
            Err(_) => {
                self.notice = Some(("命令库读取失败", "Could not load library"));
                Library::default()
            }
        };
        self.library = latest;
        self.rx = None;
        self.picked = None;
        self.import = None;
        self.lua.reset_grant();
    }
    fn saved_library_current(&self) -> bool {
        saved_library_current(self.file.as_deref(), &self.library)
    }
    fn has_draft(&self, cx: &App) -> bool {
        self.dirty || self.lua.is_dirty(&self.library, cx)
    }
    fn val(&self, i: usize, cx: &App) -> String {
        self.f[i].read(cx).value().to_string()
    }
    fn num(&self, i: usize, cx: &App) -> Result<u64, ()> {
        self.val(i, cx).trim().parse().map_err(|_| ())
    }
    fn command(&self, cx: &App) -> Command {
        Command {
            name: self.val(NAME, cx).trim().into(),
            group: self.val(GROUP, cx).trim().into(),
            body: self.body.read(cx).value().to_string(),
            format: FORMAT[self.choice[0]].into(),
            encoding: ENCODING[self.choice[1]].into(),
            eol: EOL[self.choice[2]].into(),
            checksum: SUM[self.choice[3]].into(),
            ..Default::default()
        }
    }
    fn routes(&self, app: &JanusApp, cx: &App) -> Option<(SendRequest, Wire)> {
        let key = self.key?;
        if app.service.session_key(key.session_id) != Some(key) {
            return None;
        }
        let (req, rx) = app.devices_ui.automation_routes(key, cx)?;
        let selected = chosen_rx(self.rx.as_ref(), &rx)?;
        Some((req, selected))
    }
    fn save(&mut self, lib: Library) -> bool {
        let Some(p) = self.file.as_ref() else {
            self.notice = Some(("命令库保存失败", "Could not save library"));
            return false;
        };
        if Library::load_workspace(p, None).is_ok_and(|old| old == self.library)
            && lib.save_workspace(p).is_ok()
        {
            self.library = lib;
            self.dirty = false;
            self.notice = Some(("已保存", "Saved"));
            true
        } else {
            self.notice = Some(("命令库保存失败", "Could not save library"));
            false
        }
    }
    fn load_cmd(&mut self, c: Command, w: &mut Window, cx: &mut Ctx<'_>) {
        self.body.update(cx, |a, cx| a.set_value(c.body, w, cx));
        for (i, v) in [(NAME, c.name), (GROUP, c.group)] {
            self.f[i].update(cx, |a, cx| a.set_value(v, w, cx));
        }
        for (i, (all, val)) in [
            (FORMAT, c.format),
            (ENCODING, c.encoding),
            (EOL, c.eol),
            (SUM, c.checksum),
        ]
        .into_iter()
        .enumerate()
        {
            self.choice[i] = all
                .iter()
                .position(|a| a.eq_ignore_ascii_case(&val))
                .unwrap_or(0);
        }
        self.dirty = true;
        self.preview = None;
    }
    fn select_step(&mut self, i: usize, w: &mut Window, cx: &mut Ctx<'_>) {
        let Some(step) = self.steps.get(i).cloned() else {
            return;
        };
        self.selected = Some(i);
        self.preview = None;
        let mut write =
            |index: usize, text: String| self.f[index].update(cx, |a, cx| a.set_value(text, w, cx));
        match step {
            Step::Send(data) => {
                self.choice[..4].copy_from_slice(&[1, 0, 0, 0]);
                self.body
                    .update(cx, |a, cx| a.set_value(bytes(&data), w, cx));
            }
            Step::Wait(ms) => write(TIME, ms.to_string()),
            Step::Expect {
                mode,
                pattern,
                timeout_ms,
            } => {
                write(TIME, timeout_ms.to_string());
                write(PATTERN, pattern);
                self.choice[4] = MATCH
                    .iter()
                    .position(|v| v.eq_ignore_ascii_case(&mode))
                    .unwrap_or(0);
            }
            Step::Label(label) => write(PATTERN, label),
            Step::Repeat { label, total } => {
                write(PATTERN, label);
                write(COUNT, total.to_string());
            }
        }
    }
    fn load_item(&mut self, kind: usize, i: usize, w: &mut Window, cx: &mut Ctx<'_>) {
        self.load_from_library(kind, i, &self.library.clone(), false, w, cx);
    }
    fn load_from_library(
        &mut self,
        kind: usize,
        i: usize,
        source: &Library,
        local: bool,
        w: &mut Window,
        cx: &mut Ctx<'_>,
    ) {
        self.picked = source.item_id(kind, i).map(|id| (kind, id.to_owned()));
        if local {
            self.picked = None;
        }
        if matches!(kind, 0 | 2 | 4) {
            self.local_payload = local;
            self.draft_catalog = None;
            self.payload_source = self.picked.clone();
        }
        if kind == 1 {
            self.local_steps = local;
            self.sequence_catalog = None;
            self.sequence_sources = self.picked.iter().cloned().collect();
        }
        match kind {
            0 => self.load_cmd(source.commands[i].clone(), w, cx),
            1 => {
                let s = source.sequences[i].clone();
                self.steps = s.steps;
                self.selected = None;
                self.dirty = true;
                for (k, v) in [(SEQ, s.name), (GROUP, s.group)] {
                    self.f[k].update(cx, |s, cx| s.set_value(v, w, cx));
                }
            }
            4 => {
                let timer = source.timers[i].clone();
                self.load_cmd(
                    Command {
                        name: timer.name,
                        ..timer.command
                    },
                    w,
                    cx,
                );
                for (idx, value) in [(INTERVAL, timer.interval_ms), (COUNT, timer.count)] {
                    self.f[idx].update(cx, |f, cx| f.set_value(value.to_string(), w, cx));
                }
                self.immediate = timer.immediate;
            }
            3 => self.lua.load(source.scripts[i].clone(), w, cx),
            _ => {
                let r = source.rules[i].clone();
                self.load_cmd(
                    Command {
                        name: r.name,
                        group: r.group,
                        format: "HEX".into(),
                        body: bytes(&r.reply),
                        ..Default::default()
                    },
                    w,
                    cx,
                );
                self.choice[4] = MATCH
                    .iter()
                    .position(|s| s.eq_ignore_ascii_case(&r.mode))
                    .unwrap_or(0);
                for (k, v) in [
                    (PATTERN, r.pattern),
                    (TIME, r.delay_ms.to_string()),
                    (COOL, r.cooldown_ms.to_string()),
                    (LIMIT, r.max_hits.to_string()),
                ] {
                    self.f[k].update(cx, |s, cx| s.set_value(v, w, cx));
                }
            }
        }
    }
    fn load_catalog_item(
        &mut self,
        kind: usize,
        i: usize,
        file: &WorkspaceFile,
        source: &Library,
        w: &mut Window,
        cx: &mut Ctx<'_>,
    ) {
        self.load_from_library(kind, i, source, true, w, cx);
        if kind == 1 {
            self.sequence_catalog = Some(file.clone());
        } else {
            self.draft_catalog = Some(file.clone());
        }
    }
    fn edit(&mut self, act: &str, w: &mut Window, cx: &mut Ctx<'_>) -> Result<(), ()> {
        let mut c = self.command(cx);
        if self.local_payload {
            c.name = local_copy_name(&c.name, |name| match act {
                "timer" => self.library.timers.iter().any(|x| x.name == name),
                "rule" => self
                    .library
                    .rules
                    .iter()
                    .any(|x| x.name == name && x.group == c.group),
                _ => self
                    .library
                    .commands
                    .iter()
                    .any(|x| x.name == name && x.group == c.group),
            });
        }
        let mut lib = self.library.clone();
        let id = || format!("auto-{}", janus_core::time::wall_now().as_nanosecond());
        let payload = || c.compile().map_err(|_| ());
        let mode = MATCH[self.choice[4]].to_owned();
        let pattern = self.val(PATTERN, cx);
        self.notice = None;
        match act {
            "preview" => self.preview = Some(bytes(&payload()?)),
            "test" => {
                let matched = Matcher::new(&mode, &pattern)
                    .map_err(|_| ())?
                    .find(self.val(SAMPLE, cx).as_bytes());
                self.preview = matched.map(|m| {
                    format!(
                        "RX {}..{} → TX {}",
                        m.start,
                        m.end,
                        bytes(&c.compile().unwrap_or_default())
                    )
                });
                if self.preview.is_none() {
                    self.notice = Some(("未命中", "No match"));
                } else {
                    payload()?;
                }
            }
            "timer" => {
                if c.name.is_empty() {
                    return Err(());
                }
                payload()?;
                let mut timer = TimerProfile {
                    id: id(),
                    revision: 1,
                    name: c.name.clone(),
                    command: c,
                    interval_ms: self.num(INTERVAL, cx)?,
                    count: self.num(COUNT, cx)?,
                    immediate: self.immediate,
                    binding: None,
                };
                if let Some(old) = lib.timers.iter_mut().find(|x| x.name == timer.name) {
                    timer.id = old.id.clone();
                    timer.revision = old.revision.saturating_add(1);
                    timer.binding = old.binding.clone();
                    *old = timer.clone();
                } else {
                    lib.timers.push(timer.clone());
                }
                if self.save(lib) {
                    self.f[NAME].update(cx, |f, cx| f.set_value(timer.name, w, cx));
                    self.picked = Some((4, timer.id.clone()));
                    self.payload_source = self.picked.clone();
                    self.local_payload = false;
                    self.editor.local_files[self.section.min(2)] = None;
                }
            }
            "save" => {
                let final_name = c.name.clone();
                if c.name.is_empty() {
                    return Err(());
                }
                payload()?;
                let mark = lib
                    .commands
                    .iter()
                    .find(|e| e.name == c.name && e.group == c.group)
                    .map(|e| e.id.clone())
                    .unwrap_or_else(id);
                if let Some(old) = lib
                    .commands
                    .iter_mut()
                    .find(|x| x.name == c.name && x.group == c.group)
                {
                    *old = Command {
                        id: old.id.clone(),
                        revision: old.revision.saturating_add(1),
                        binding: old.binding.clone(),
                        ..c
                    };
                } else {
                    lib.commands.push(Command {
                        id: mark.clone(),
                        revision: 1,
                        ..c
                    });
                }
                if self.save(lib) {
                    self.f[NAME].update(cx, |f, cx| f.set_value(final_name, w, cx));
                    self.picked = Some((0, mark.clone()));
                    self.payload_source = Some((0, mark));
                    self.local_payload = false;
                    self.editor.local_files[self.section.min(2)] = None;
                }
            }
            "rule" => {
                if c.name.is_empty() {
                    return Err(());
                }
                let mut r = Rule {
                    id: id(),
                    revision: 1,
                    name: c.name.clone(),
                    group: c.group.clone(),
                    enabled: false,
                    mode,
                    pattern,
                    reply: payload()?,
                    delay_ms: self.num(TIME, cx)?,
                    cooldown_ms: self.num(COOL, cx)?,
                    max_hits: self.num(LIMIT, cx)?,
                    binding: None,
                };
                let saved_name = r.name.clone();
                if let Some(old) = lib
                    .rules
                    .iter_mut()
                    .find(|x| x.name == r.name && x.group == r.group)
                {
                    r.id = old.id.clone();
                    r.enabled = old.enabled;
                    r.binding = old.binding.clone();
                    r.revision = old.revision.saturating_add(1);
                    *old = r;
                } else {
                    lib.rules.push(r);
                }
                let saved = lib
                    .rules
                    .iter()
                    .find(|x| x.name == saved_name && x.group == c.group)
                    .map(|x| x.id.clone());
                if self.save(lib) {
                    self.picked = saved.map(|id| (2, id));
                    self.payload_source = self.picked.clone();
                    self.local_payload = false;
                    self.local_files[2] = None;
                    self.f[NAME].update(cx, |f, cx| f.set_value(saved_name, w, cx));
                }
            }
            "seq" => {
                let name = self.val(SEQ, cx).trim().to_owned();
                let name = if self.local_steps {
                    local_copy_name(&name, |n| {
                        lib.sequences
                            .iter()
                            .any(|x| x.name == n && x.group == c.group)
                    })
                } else {
                    name
                };
                if name.is_empty() {
                    return Err(());
                }
                compile_sequence(&self.steps).map_err(|_| ())?;
                let mark = lib
                    .sequences
                    .iter()
                    .find(|e| e.name == name && e.group == c.group)
                    .map(|e| e.id.clone())
                    .unwrap_or_else(id);
                if let Some(old) = lib
                    .sequences
                    .iter_mut()
                    .find(|x| x.name == name && x.group == c.group)
                {
                    old.steps = self.steps.clone();
                    old.revision = old.revision.saturating_add(1);
                } else {
                    lib.sequences.push(Sequence {
                        id: mark.clone(),
                        revision: 1,
                        group: c.group,
                        name: name.clone(),
                        steps: self.steps.clone(),
                        binding: None,
                    });
                }
                if self.save(lib) {
                    self.f[SEQ].update(cx, |f, cx| f.set_value(name, w, cx));
                    self.picked = Some((1, mark.clone()));
                    self.sequence_sources = vec![(1, mark)];
                    self.local_steps = false;
                    self.local_files[1] = None;
                }
            }
            "clear" => {
                self.steps.clear();
                self.sequence_sources.clear();
                self.local_steps = false;
                self.selected = None;
                self.dirty = true;
            }
            "lines" => {
                if self
                    .drafts
                    .get(device_state::Address {
                        key: self.key,
                        section: 1,
                    })
                    .is_some_and(|draft| draft.dirty)
                {
                    self.notice = Some(("请先保存草稿", "Save the draft first"));
                    return Ok(());
                }
                let step = self.num(INTERVAL, cx)?;
                let mut list = vec![];
                for line in c.body.lines().filter(|x| !x.is_empty()) {
                    if !list.is_empty() {
                        list.push(Step::Wait(step))
                    }
                    list.push(Step::Send(
                        Command {
                            body: line.into(),
                            ..c.clone()
                        }
                        .compile()
                        .map_err(|_| ())?,
                    ));
                }
                compile_sequence(&list).map_err(|_| ())?;
                let sources = self.payload_source.iter().cloned().collect();
                let local = self.local_payload;
                let file = self.draft_catalog.clone();
                self.switch(self.key, 1, w, cx);
                self.steps = list;
                self.sequence_sources = sources;
                self.local_steps = local;
                self.sequence_catalog = file;
                self.selected = None;
                self.dirty = true;
            }
            "send" | "wait" | "expect" | "label" | "repeat" | "replace" => {
                let replacing = act == "replace";
                let act = if replacing {
                    match self.steps.get(self.selected.ok_or(())?).ok_or(())? {
                        Step::Send(_) => "send",
                        Step::Wait(_) => "wait",
                        Step::Expect { .. } => "expect",
                        Step::Label(_) => "label",
                        Step::Repeat { .. } => "repeat",
                    }
                } else {
                    act
                };
                if !replacing && self.steps.len() >= 256 {
                    return Err(());
                }
                let step = match act {
                    "send" => Step::Send(payload()?),
                    "wait" => Step::Wait(self.num(TIME, cx)?),
                    "expect" => Step::Expect {
                        mode,
                        pattern,
                        timeout_ms: self.num(TIME, cx)?,
                    },
                    "label" => Step::Label(pattern),
                    _ => Step::Repeat {
                        label: pattern,
                        total: self.num(COUNT, cx)?.try_into().map_err(|_| ())?,
                    },
                };
                if act == "send" && self.local_payload {
                    if !self.local_steps {
                        self.sequence_catalog = self.draft_catalog.clone();
                    } else if self.sequence_catalog != self.draft_catalog {
                        self.sequence_catalog = None;
                    }
                    self.local_steps = true;
                }
                if act == "send"
                    && let Some(owner) = &self.editor.payload_source
                    && !self.sequence_sources.contains(owner)
                {
                    self.editor.sequence_sources.push(owner.clone());
                }
                if replacing {
                    let index = self.selected.take().ok_or(())?;
                    self.steps[index] = step;
                } else {
                    self.steps.push(step);
                    self.selected = None;
                }
                self.dirty = true;
            }
            "new" => {
                self.picked = None;
                self.payload_source = None;
                self.local_payload = false;
                self.load_cmd(Command::default(), w, cx);
                self.dirty = false;
            }
            _ => return Err(()),
        }
        Ok(())
    }
}

fn field(ws: &Workspace, i: usize, label: &'static str) -> Div {
    let d = col().flex_1().min_w(px(MS)).child(label);
    if matches!(i, INTERVAL | COUNT | TIME | COOL | LIMIT) {
        d.child(
            crate::ui::input_surface(NumberInput::new(&ws.f[i]))
                .h(px(control::FORM))
                .accessibility_label(label)
                .stepper(false),
        )
    } else {
        d.child(regular_input(&ws.f[i]).aria_label(label).w_full())
    }
}
fn editor_is_current(
    active: u64,
    expected: u64,
    file: Option<&std::path::Path>,
    effective: Option<&std::path::Path>,
) -> bool {
    active == expected && file == effective
}
fn current_editor(app: &mut JanusApp, owner: u64) -> Option<&mut Workspace> {
    let effective = app.effective_automation_root();
    app.toolbox
        .automation
        .as_mut()
        .filter(|ws| editor_is_current(ws.owner, owner, ws.file.as_deref(), effective.as_deref()))
}
fn pick(ws: &Workspace, i: usize, label: &'static str, cx: &mut Ctx<'_>) -> Div {
    let owner = ws.owner;
    let opts = [FORMAT, ENCODING, EOL, SUM, MATCH][i];
    col().flex_1().min_w(px(MS)).child(label).child(select(
        format!("auto-choice-{owner}-{i}"),
        label,
        "",
        Some(ws.choice[i]),
        opts.iter()
            .enumerate()
            .map(|(n, v)| (n, v.to_string()))
            .collect(),
        move |app, v, _, cx| {
            let Some(ws) = current_editor(app, owner) else {
                return;
            };
            ws.choice[i] = v;
            ws.preview = None;
            ws.dirty = true;
            ws.notice = None;
            cx.notify()
        },
        cx,
    ))
}
fn take_operation_failure(
    note: &mut Option<(&'static str, &'static str)>,
) -> Option<(&'static str, &'static str)> {
    let (_, english) = note.as_ref()?;
    matches!(
        *english,
        "Could not load library"
            | "Could not save library"
            | "Save the draft first"
            | "Invalid parameters"
            | "Could not start"
            | "Session unavailable"
            | "Import failed"
            | "Export failed"
            | "Enter a name and script"
            | "Script failed"
            | "Timeout"
            | "Lua worker version mismatch"
            | "Lua worker unavailable"
    )
    .then(|| note.take())
    .flatten()
}
fn publish_failure(
    app: &mut JanusApp,
    origin: AnyWindowHandle,
    note: Option<(&'static str, &'static str)>,
    incident: Option<janus_core::diagnostic::DiagnosticId>,
) {
    if let Some((zh, en)) = note {
        let detail = tr(app.language == janus_services::Language::English, zh, en);
        super::operation_failure(
            app,
            origin,
            ("自动化操作失败", "Automation operation failed"),
            detail,
            incident,
        );
    }
}
fn publish_current_failure(app: &mut JanusApp, origin: AnyWindowHandle) {
    let note = app
        .toolbox
        .automation
        .as_mut()
        .and_then(|ws| take_operation_failure(&mut ws.notice));
    publish_failure(app, origin, note, None);
}
fn publish_editor_failure(app: &mut JanusApp, owner: u64, origin: AnyWindowHandle) {
    let note = app
        .toolbox
        .editor_for_mut(owner)
        .and_then(|ws| take_operation_failure(&mut ws.notice));
    publish_failure(app, origin, note, None);
}

fn action(ws: &Workspace, id: &'static str, label: &'static str, cx: &mut Ctx<'_>) -> Button {
    let owner = ws.owner;
    regular_button(Button::new(format!("auto-{owner}-{id}")))
        .neutral_outline()
        .label(label)
        .on_click(cx.listener(move |app, _, w, cx| {
            let Some(ws) = current_editor(app, owner) else {
                return;
            };
            if ws.edit(id, w, cx).is_err() {
                ws.preview = None;
                ws.notice = Some(("参数无效", "Invalid parameters"))
            }
            publish_current_failure(app, w.window_handle());
            cx.notify()
        }))
}
fn saved_library(root: Option<&std::path::Path>) -> Option<Result<Library, String>> {
    root.map(|root| Library::load_workspace(root, None))
}
fn saved_library_current(root: Option<&std::path::Path>, snapshot: &Library) -> bool {
    saved_library(root).is_none_or(|value| value.is_ok_and(|lib| lib == *snapshot))
}
fn run(app: &mut JanusApp, once: bool, cx: &App) -> Result<(), ()> {
    let owner = app.toolbox.automation.as_ref().ok_or(())?.owner;
    if current_editor(app, owner).is_none() {
        return Err(());
    }
    if let Some(ws) = app.toolbox.automation.as_mut()
        && !ws.saved_library_current()
    {
        ws.refresh_saved_library();
        return Err(());
    }
    let ws = app.toolbox.automation.as_ref().ok_or(())?;
    let key = ws.key.ok_or(())?;
    let needs_rx = !once
        && (ws.section == 2
            || (ws.section == 1 && ws.steps.iter().any(|s| matches!(s, Step::Expect { .. }))));
    let (mut req, rx) = if needs_rx {
        ws.routes(app, cx).ok_or(())?
    } else {
        let (req, _) = app.devices_ui.automation_routes(key, cx).ok_or(())?;
        let route = req.route.clone();
        (req, route)
    };
    let validation_rx = scoped_routes(&app.devices_ui, key, ws.rx.as_ref(), cx)
        .map_or_else(|| rx.clone(), |(_, rx)| rx);
    let validate = |b: Option<&DeviceBinding>| {
        app.service
            .automation_validate_device_binding(key, &req.route, &validation_rx, b)
            .is_ok()
    };
    let sources: &[(usize, String)] = if once || ws.section == 0 {
        ws.payload_source.as_slice()
    } else if ws.section == 1 {
        &ws.sequence_sources
    } else {
        &[]
    };
    if !source_bindings_match(&ws.library, sources, validate) {
        return Err(());
    }
    if ((once || ws.section == 0 || ws.section == 2) && ws.local_payload)
        || (!once && ws.section == 1 && ws.local_steps)
    {
        let token = if once {
            ws.draft_catalog.as_ref()
        } else {
            ws.sequence_catalog.as_ref()
        };
        if ws.section != 1
            || app.preferences.applied().storage_root() != ws.file
            || !token.is_some_and(|token| {
                ws.catalog_scopes
                    .get(key)
                    .is_some_and(|scope| scope.matches(key, &req.route, &validation_rx, token))
                    && ws
                        .file
                        .as_deref()
                        .is_some_and(|root| load_local_file(root, 1, token).is_ok())
            })
        {
            return Err(());
        }
    }
    let scoped_rules = ws
        .library
        .rules
        .iter()
        .filter(|r| {
            r.enabled
                && validate(r.binding.as_ref())
                && ws
                    .picked
                    .as_ref()
                    .is_none_or(|(kind, id)| *kind != 2 || r.id == *id)
        })
        .map(ReplyRule::from)
        .collect::<Vec<_>>();
    let now = Instant::now();
    let result = if once {
        req.payload = ws.command(cx).compile().map_err(|_| ())?.into();
        app.service.automation_send_once(key, req, now)
    } else {
        match ws.section {
            0 => {
                req.payload = ws.command(cx).compile().map_err(|_| ())?.into();
                let count = ws.num(COUNT, cx)?;
                app.service.automation_start(
                    key,
                    req,
                    Duration::from_millis(ws.num(INTERVAL, cx)?),
                    (count > 0).then_some(count),
                    ws.immediate,
                    now,
                )
            }
            1 => app
                .service
                .automation_sequence(key, req, rx, &ws.steps, now),
            2 => app
                .service
                .automation_reply(key, req, rx, &scoped_rules, now),
            _ => return Err(()),
        }
    };
    result.map(|_| ()).map_err(|_| ())
}
fn start_button(owner: u64, once: bool, disabled: bool, en: bool, cx: &mut Ctx<'_>) -> Button {
    let b = regular_button(Button::new(if once { "auto-once" } else { "auto-run" }));
    let b = if once {
        b.neutral_outline().label(tr(en, "发送", "Send"))
    } else {
        b.primary().label(tr(en, "运行", "Run"))
    };
    b.disabled(disabled)
        .on_click(cx.listener(move |app, _, w, cx| {
            if current_editor(app, owner).is_none() {
                return;
            }
            let err = run(app, once, cx).is_err();
            app.toolbox.automation.as_mut().unwrap().notice =
                err.then_some(("无法启动", "Could not start"));
            publish_current_failure(app, w.window_handle());
            cx.notify()
        }))
}
fn toolbar(ctx: &PageContext<'_>, ws: &Workspace, en: bool, cx: &mut Ctx<'_>) -> (Div, Div, Div) {
    let devices = ctx.devices_ui.automation_targets(ctx.service);
    let target = tr(en, "设备", "Device");
    let selector = div()
        .w(px(MS + control::FORM * 2.))
        .min_w_0()
        .flex_shrink_1()
        .child(select(
            "auto-target",
            target,
            target,
            ws.key,
            devices,
            |app, key, w, cx| {
                if app.service.session_key(key.session_id) != Some(key) {
                    return;
                }
                let ws = app.toolbox.automation.as_mut().unwrap();
                ws.select_target(Some(key), w, cx);
                cx.notify()
            },
            cx,
        ));
    let owner = ws.owner;
    let mut row = line();
    let routes = ws.key.and_then(|k| ctx.devices_ui.automation_routes(k, cx));
    let mut rx_ready = false;
    if let Some((req, options)) = &routes {
        if req.route != Wire::Default {
            row = row.child(
                div()
                    .flex_1()
                    .min_w(px(MS))
                    .truncate()
                    .child(format!("TX {}", route_label(&req.route))),
            );
        }
        let chosen = chosen_rx(ws.rx.as_ref(), options);
        rx_ready = chosen.is_some();
        if req.route != Wire::Default {
            row = row.child(
                div().min_w(px(MS)).flex_1().child(select(
                    format!("auto-rx-{}", ws.owner),
                    "RX",
                    "RX",
                    chosen,
                    options
                        .iter()
                        .map(|r| (r.clone(), route_label(r)))
                        .collect(),
                    move |app, v, _, cx| {
                        if let Some(ws) = current_editor(app, owner) {
                            ws.rx = Some(v);
                        }
                        cx.notify()
                    },
                    cx,
                )),
            );
        }
    }
    let mut buttons = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(space::SM))
        .justify_end();
    let snap = ws
        .key
        .and_then(|k| Some((k, ctx.service.automation_snapshot(k)?)))
        .filter(|(_, s)| active(s.state));
    if let Some((key, s)) = snap {
        let id = s.id;
        if ws.section != 3 {
            let paused = s.state == State::Paused;
            buttons = buttons.child(
                regular_button(Button::new("auto-pause"))
                    .neutral_outline()
                    .label(if paused {
                        tr(en, "继续", "Resume")
                    } else {
                        tr(en, "暂停", "Pause")
                    })
                    .disabled(s.state == State::Stopping)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if paused {
                            app.service.automation_resume(key, id, Instant::now());
                        } else {
                            app.service.automation_pause(key, id, Instant::now());
                        }
                        cx.notify()
                    })),
            );
        }
        buttons = buttons.child(
            regular_button(Button::new("auto-stop"))
                .neutral_outline()
                .label(tr(en, "停止", "Stop"))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.service.automation_stop(key, id, Instant::now());
                    if let Some(ws) = current_editor(app, owner) {
                        ws.notice = None;
                    }
                    cx.notify()
                })),
        );
    } else if ws.section != 3 {
        if ws.section == 1 {
            buttons = buttons.child(start_button(ws.owner, true, routes.is_none(), en, cx))
        }
        let unavailable = match ws.section {
            1 => {
                ws.steps.is_empty()
                    || (!rx_ready && ws.steps.iter().any(|s| matches!(s, Step::Expect { .. })))
            }
            2 => !rx_ready || !ws.library.rules.iter().any(|r| r.enabled),
            _ => false,
        };
        buttons = buttons.child(start_button(
            ws.owner,
            false,
            routes.is_none() || unavailable,
            en,
            cx,
        ));
    }
    (selector, row, buttons)
}

fn local_copy_name(base: &str, unused: impl Fn(&str) -> bool) -> String {
    if !unused(base) {
        return base.into();
    }
    let mut n = 2;
    loop {
        let name = format!("{base} ({n})");
        if !unused(&name) {
            return name;
        }
        n += 1;
    }
}
fn mode(section: usize) -> WorkspaceMode {
    match section {
        0 => WorkspaceMode::Timer,
        1 => WorkspaceMode::Commands,
        2 => WorkspaceMode::Rules,
        _ => WorkspaceMode::Lua,
    }
}
fn files(root: Option<&std::path::Path>, section: usize) -> Vec<WorkspaceFile> {
    root.and_then(|root| Library::catalog_workspace(root, mode(section)).ok())
        .unwrap_or_default()
}
fn refresh_file_button(ws: &Workspace, en: bool, cx: &mut Ctx<'_>) -> Button {
    use crate::components::app_icon::{Icon, IconId};
    let section = ws.section;
    let label = tr(en, "刷新文件", "Refresh files");
    regular_button(Button::new(format!("automation-refresh-{section}")))
        .ghost()
        .w(px(control::FORM))
        .child(Icon::new(IconId::Retry).size(px(control::INLINE_ICON)))
        .tooltip(label)
        .accessibility_label(label)
        .disabled(ws.file.is_none())
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(ws) = app.toolbox.automation.as_mut() {
                ws.refresh_catalog(section);
                cx.notify();
            }
        }))
}
fn load_local_file(
    root: &std::path::Path,
    section: usize,
    file: &WorkspaceFile,
) -> Result<Library, String> {
    Library::load_workspace_file(root, mode(section), file)
}
fn local_file_select(ws: &Workspace, en: bool, cx: &mut Ctx<'_>) -> Div {
    let owner = ws.owner;
    let section = ws.section;
    let standard = match section {
        0 => "timer.json",
        1 => "library.json",
        _ => "rules.json",
    };
    let selected = ws.local_files[section]
        .as_ref()
        .map(|(file, _)| file.clone());
    let choices = std::iter::once((None, tr(en, "当前库", "Active library").into()))
        .chain(
            ws.catalog[section]
                .iter()
                .filter(|file| file.name != standard)
                .cloned()
                .map(|file| (Some(file.clone()), file.name)),
        )
        .collect();
    let label = tr(en, "文件", "File");
    select(
        format!("auto-source-{owner}-{section}"),
        label,
        label,
        Some(selected),
        choices,
        move |app, file, w, cx| {
            if app
                .toolbox
                .automation
                .as_mut()
                .filter(|ws| ws.owner == owner)
                .is_none()
            {
                return;
            }
            let scope = (section == 1)
                .then(|| file.as_ref().and_then(|f| app.command_catalog_scope(f, cx)))
                .flatten();
            let Some(ws) = app
                .toolbox
                .automation
                .as_mut()
                .filter(|ws| ws.owner == owner)
            else {
                return;
            };
            ws.notice = None;
            if let Some(file) = file {
                match ws
                    .file
                    .as_deref()
                    .ok_or(())
                    .and_then(|root| load_local_file(root, section, &file).map_err(|_| ()))
                {
                    Ok(lib) => {
                        ws.local_files[section] = Some((file, lib));
                        if let Some(scope) = scope {
                            ws.remember_catalog_scope(scope, &app.service);
                        }
                    }
                    Err(()) => ws.notice = Some(("命令库读取失败", "Could not load library")),
                }
            } else {
                ws.local_files[section] = None;
            }
            publish_current_failure(app, w.window_handle());
            cx.notify()
        },
        cx,
    )
}
fn bind_catalog_button(ws: &Workspace, en: bool, cx: &mut Ctx<'_>) -> Button {
    let owner = ws.owner;
    regular_button(Button::new("auto-bind-catalog"))
        .neutral_outline()
        .label(tr(en, "绑定当前设备", "Bind device"))
        .disabled(ws.key.is_none())
        .on_click(cx.listener(move |app, _, w, cx| {
            if current_editor(app, owner).is_none() {
                return;
            }
            let scope = app
                .toolbox
                .automation
                .as_ref()
                .and_then(|ws| ws.local_files[1].as_ref())
                .and_then(|(f, _)| app.command_catalog_scope(f, cx));
            if let Some(ws) = app
                .toolbox
                .automation
                .as_mut()
                .filter(|ws| ws.owner == owner)
            {
                if let Some(scope) = scope {
                    ws.remember_catalog_scope(scope, &app.service);
                } else {
                    ws.notice = Some(("会话不可用", "Session unavailable"));
                }
                publish_current_failure(app, w.window_handle());
                cx.notify()
            }
        }))
}
fn directory(ws: &Workspace, en: bool, cx: &mut Ctx<'_>) -> Div {
    let owner = ws.owner;
    let query = ws.val(QUERY, cx).to_lowercase();
    let mut d = col().child(exchange::controls(ws, en, cx)).child(field(
        ws,
        QUERY,
        tr(en, "搜索", "Search"),
    ));
    let local = ws.local_files[ws.section].as_ref();
    let lib = local.map_or(&ws.library, |(_, lib)| lib);
    let entries = lib
        .commands
        .iter()
        .enumerate()
        .map(|(i, c)| (0, i, c.group.as_str(), c.name.as_str()))
        .chain(
            lib.sequences
                .iter()
                .enumerate()
                .map(|(i, c)| (1, i, c.group.as_str(), c.name.as_str())),
        )
        .chain(
            lib.rules
                .iter()
                .enumerate()
                .map(|(i, c)| (2, i, c.group.as_str(), c.name.as_str())),
        )
        .chain(
            lib.timers
                .iter()
                .enumerate()
                .map(|(i, x)| (4, i, "", x.name.as_str())),
        );
    let section = ws.section;
    for (kind, i, g, name) in entries {
        let caption = if g.is_empty() {
            name.to_owned()
        } else {
            format!("{g} / {name}")
        };
        if match ws.section {
            0 => kind != 4,
            1 => !matches!(kind, 0 | 1),
            _ => kind != 2,
        } || !caption.to_lowercase().contains(&query)
        {
            continue;
        }
        let browsing_local = local.is_some();
        let expected_file = local.map(|(file, _)| file.clone());
        let title = div().flex_1().min_w(px(MS)).max_w_full().child(
            regular_button(Button::new(format!("auto-item-{kind}-{i}")))
                .neutral_outline()
                .w_full()
                .accessibility_label(caption.clone())
                .tooltip(caption.clone())
                .child(div().min_w_0().w_full().truncate().child(caption))
                .on_click(cx.listener(move |app, _, w, cx| {
                    let Some(ws) = current_editor(app, owner) else {
                        return;
                    };
                    ws.preview = None;
                    ws.notice = None;
                    if let Some(expected) = &expected_file {
                        if ws.has_draft(cx) {
                            ws.notice = Some(("请先保存草稿", "Save the draft first"));
                            publish_current_failure(app, w.window_handle());
                            cx.notify();
                            return;
                        }
                        if !ws.local_files[section]
                            .as_ref()
                            .is_some_and(|(actual, _)| actual == expected)
                        {
                            return;
                        }
                        let library = ws
                            .file
                            .as_deref()
                            .and_then(|root| load_local_file(root, section, expected).ok());
                        if let Some(lib) = library {
                            ws.load_catalog_item(kind, i, expected, &lib, w, cx);
                            ws.dirty = false;
                        } else {
                            ws.local_files[section] = None;
                            ws.refresh_catalog(section);
                            ws.notice = Some(("命令库读取失败", "Could not load library"));
                        }
                    } else {
                        ws.load_item(kind, i, w, cx);
                        ws.dirty = false;
                    }
                    publish_current_failure(app, w.window_handle());
                    cx.notify()
                })),
        );
        if browsing_local {
            d = d.child(title);
            continue;
        }
        let mut actions = line().justify_end().max_w_full();
        if kind == 2 {
            actions = actions.child(
                Checkbox::new(format!("auto-enable-{i}"))
                    .checked(ws.library.rules[i].enabled)
                    .on_change(cx.listener(move |app, on: &bool, w, cx| {
                        let Some(ws) = current_editor(app, owner) else {
                            return;
                        };
                        let mut lib = ws.library.clone();
                        lib.rules[i].enabled = *on;
                        lib.rules[i].revision += 1;
                        ws.save(lib);
                        publish_current_failure(app, w.window_handle());
                        cx.notify()
                    })),
            );
        }
        d = d.child(
            label_action_row().child(title).child(
                actions
                    .child(binding_buttons(ws, kind, i, en, cx))
                    .child(moves(ws, kind, i, en, cx)),
            ),
        );
    }
    d
}
fn moves(ws: &Workspace, kind: usize, i: usize, en: bool, cx: &mut Ctx<'_>) -> Div {
    let owner = ws.owner;
    let mut d = line();
    for (act, label) in [
        tr(en, "上移", "Up"),
        tr(en, "下移", "Down"),
        tr(en, "删除", "Delete"),
    ]
    .into_iter()
    .enumerate()
    {
        if matches!(kind, 0 | 1 | 4) && act != 2 {
            continue;
        }
        d = d.child(
            regular_button(Button::new(format!("auto-order-{kind}-{i}-{act}")))
                .neutral_outline()
                .label(label)
                .on_click(cx.listener(move |app, _, w, cx| {
                    fn apply<T>(v: &mut Vec<T>, i: usize, a: usize) {
                        if i < v.len() {
                            match a {
                                0 if i > 0 => v.swap(i, i - 1),
                                1 if i + 1 < v.len() => v.swap(i, i + 1),
                                2 => {
                                    v.remove(i);
                                }
                                _ => {}
                            }
                        }
                    }
                    let Some(ws) = current_editor(app, owner) else {
                        return;
                    };
                    if kind == 3 {
                        apply(&mut ws.steps, i, act);
                        ws.selected = None;
                        ws.dirty = true
                    } else {
                        let mut lib = ws.library.clone();
                        match kind {
                            0 => apply(&mut lib.commands, i, act),
                            1 => apply(&mut lib.sequences, i, act),
                            4 => apply(&mut lib.timers, i, act),
                            _ => apply(&mut lib.rules, i, act),
                        }
                        ws.save(lib);
                    }
                    publish_current_failure(app, w.window_handle());
                    cx.notify()
                })),
        );
    }
    d
}
fn sequence(ws: &Workspace, width: f32, en: bool, cx: &mut Ctx<'_>) -> Div {
    let owner = ws.owner;
    let toolbar = line()
        .justify_end()
        .child(action(ws, "send", tr(en, "添加命令", "Add command"), cx))
        .child(action(ws, "wait", tr(en, "等待", "Wait"), cx))
        .child(action(ws, "expect", tr(en, "等待接收", "Expect"), cx))
        .child(action(ws, "label", tr(en, "标签", "Label"), cx))
        .child(action(ws, "repeat", tr(en, "循环", "Repeat"), cx))
        .when(ws.selected.is_some(), |row| {
            row.child(action(ws, "replace", tr(en, "更新步骤", "Update step"), cx))
        })
        .child(action(ws, "clear", tr(en, "清空", "Clear"), cx))
        .child(action(ws, "seq", tr(en, "保存序列", "Save sequence"), cx));
    let mut d = col()
        .child(form_row(
            width,
            [
                field(ws, SEQ, tr(en, "序列", "Sequence")),
                field(ws, TIME, tr(en, "等待 / 超时 (ms)", "Wait / timeout (ms)")),
                field(ws, COUNT, tr(en, "次数", "Count")),
            ],
        ))
        .child(form_row(
            width,
            [
                pick(ws, 4, tr(en, "匹配", "Match"), cx),
                field(ws, PATTERN, tr(en, "模式 / 标签", "Pattern / label")),
            ],
        ))
        .child(toolbar);
    for (i, s) in ws.steps.iter().enumerate() {
        let caption = match s {
            Step::Send(b) => format!("TX {}", bytes(&b[..b.len().min(32)])),
            Step::Wait(n) => format!("{n} ms"),
            Step::Expect {
                mode,
                pattern,
                timeout_ms,
            } => format!("RX {mode} {pattern} · {timeout_ms} ms"),
            Step::Label(l) => l.clone(),
            Step::Repeat { label, total } => format!("{label} × {total}"),
        };
        d = d.child(
            label_action_row()
                .child(
                    div().flex_1().min_w_0().child(
                        regular_button(Button::new(("auto-step", i)))
                            .ghost()
                            .w_full()
                            .accessibility_label(format!("{}. {caption}", i + 1))
                            .child(
                                div()
                                    .min_w_0()
                                    .w_full()
                                    .truncate()
                                    .child(format!("{}. {caption}", i + 1)),
                            )
                            .on_click(cx.listener(move |app, _, w, cx| {
                                if let Some(ws) = current_editor(app, owner) {
                                    ws.select_step(i, w, cx);
                                }
                                cx.notify()
                            })),
                    ),
                )
                .child(moves(ws, 3, i, en, cx)),
        );
    }
    d
}
const FACTORY_COMMANDS: &str =
    include_str!("../../../../janus-tools/assets/automation/commands.json");
const FACTORY_RULES: &str =
    include_str!("../../../../janus-tools/assets/automation/reply-rules.json");
fn add_factory(lib: &mut Library, commands: bool, rules: bool) -> Result<(), String> {
    let mut seen = lib
        .commands
        .iter()
        .map(|x| x.id.clone())
        .chain(lib.sequences.iter().map(|x| x.id.clone()))
        .chain(lib.rules.iter().map(|x| x.id.clone()))
        .chain(lib.timers.iter().map(|x| x.id.clone()))
        .chain(lib.scripts.iter().map(|x| x.id.clone()))
        .collect::<std::collections::HashSet<_>>();
    if commands {
        for mut item in Library::from_bytes(FACTORY_COMMANDS.as_bytes())?.commands {
            if seen.insert(item.id.clone())
                && !lib
                    .commands
                    .iter()
                    .any(|x| x.group == item.group && x.name == item.name)
            {
                item.binding = None;
                lib.commands.push(item);
            }
        }
    }
    if rules {
        for mut item in Library::from_bytes(FACTORY_RULES.as_bytes())?.rules {
            if seen.insert(item.id.clone())
                && !lib
                    .rules
                    .iter()
                    .any(|x| x.group == item.group && x.name == item.name)
            {
                item.binding = None;
                item.enabled = false;
                lib.rules.push(item);
            }
        }
    }
    lib.validate()
}
fn setup_library(
    root: &std::path::Path,
    legacy: Option<&std::path::Path>,
) -> Result<Library, String> {
    let mut lib = Library::load_workspace(root, legacy)?;
    if !Library::workspace_exists(root)? {
        add_factory(&mut lib, true, true)?;
        lib.save_workspace(root)?;
    }
    Library::install_workspace_defaults(root)?;
    Ok(lib)
}
fn overview_fits(grid: Grid) -> bool {
    grid.fits(&[(4, MS + control::FORM * 2.), (8, MS * 4.)])
}
fn device_overview(
    ctx: &PageContext<'_>,
    ws: &Workspace,
    t: &Tokens,
    en: bool,
    cx: &mut Ctx<'_>,
) -> Div {
    use crate::components::app_icon::{Icon, IconId};
    let mut rows = col();
    for (key, name) in ctx.devices_ui.automation_targets(ctx.service) {
        let is_current = ws.key == Some(key);
        let title = regular_button(Button::new(("auto-overview-device", key.session_id)))
            .accessibility_label(name.clone())
            .tooltip(name.clone())
            .child(div().truncate().min_w_0().child(name));
        let title = if is_current {
            title.primary()
        } else {
            title.neutral_outline()
        };
        let title = title.w_full().on_click(cx.listener(move |app, _, w, cx| {
            if app.service.session_key(key.session_id) == Some(key)
                && let Some(ws) = app.toolbox.automation.as_mut()
            {
                ws.select_target(Some(key), w, cx);
                cx.notify();
            }
        }));
        let snap = ctx
            .service
            .automation_snapshot(key)
            .filter(|run| run.active());
        let state = (!is_current)
            .then(|| {
                snap.as_ref().map(|run| match run.state {
                    State::Paused => tr(en, "已暂停", "Paused"),
                    State::Stopping => tr(en, "停止中", "Stopping"),
                    _ => tr(en, "运行中", "Running"),
                })
            })
            .flatten();
        let placeholder = div().w(px(control::FORM)).flex_shrink_0();
        let stop = if let Some(snap) = snap
            && !is_current
        {
            let run = snap.id;
            let label = tr(en, "停止", "Stop");
            placeholder.child(
                regular_button(Button::new(("auto-overview-stop", key.session_id)))
                    .ghost()
                    .w(px(control::FORM))
                    .tooltip(label)
                    .accessibility_label(label)
                    .disabled(snap.state == State::Stopping)
                    .child(Icon::new(IconId::RecordStop).size(px(control::INLINE_ICON)))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.service.automation_stop(key, run, Instant::now());
                        cx.notify();
                    })),
            )
        } else {
            placeholder
        };
        rows = rows.child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(space::SM))
                .child(div().min_w_0().flex_1().child(title))
                .child(
                    div()
                        .w(px(control::FORM * 2.))
                        .flex_shrink_0()
                        .truncate()
                        .children(state),
                )
                .child(stop),
        );
    }
    card(
        t,
        Some(tr(en, "设备", "Device").into()),
        rows.into_any_element(),
    )
}
fn compact_overview(
    ctx: &PageContext<'_>,
    ws: &Workspace,
    en: bool,
    cx: &mut Ctx<'_>,
) -> AnyElement {
    use gpui_kit::{
        Anchor,
        component::menu::{DropdownMenu, PopupMenuItem},
    };
    let active = ctx
        .devices_ui
        .automation_targets(ctx.service)
        .into_iter()
        .filter_map(|(key, name)| {
            let snap = ctx
                .service
                .automation_snapshot(key)
                .filter(|s| s.active())?;
            Some((key, name, snap.id))
        })
        .collect::<Vec<_>>();
    let current = ws.key;
    let app = cx.weak_entity();
    regular_button(Button::new("auto-active-devices"))
        .neutral_outline()
        .label(format!("{} {}", tr(en, "运行中", "Running"), active.len()))
        .disabled(active.is_empty())
        .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
            for (key, name, run) in &active {
                let (key, run) = (*key, *run);
                if current == Some(key) {
                    menu = menu.label(name.clone());
                    continue;
                }
                let app = app.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("{name} · {}", tr(en, "停止", "Stop"))).on_click(
                        move |_, _, cx| {
                            let _ = app.update(cx, |app, cx| {
                                app.service.automation_stop(key, run, Instant::now());
                                cx.notify();
                            });
                        },
                    ),
                );
            }
            menu
        })
        .into_any_element()
}
pub(super) fn view(ctx: &PageContext<'_>, area: f32, t: Tokens, en: bool, cx: &mut Ctx<'_>) -> Div {
    let ws = ctx.toolbox.automation.as_ref().unwrap();
    let owner = ws.owner;
    let shell_grid = Grid::new(area, Columns::Twelve);
    let show_sidebar = overview_fits(shell_grid);
    let content_area = shell_grid.span(if show_sidebar { 8 } else { 12 });
    let grid = Grid::new(content_area, Columns::Twelve);
    let wide = side_by_side(grid);
    let form_width = grid.span(if wide { 7 } else { 12 }) - (space::LG + space::HAIRLINE) * 2.;
    let compact = content_area < control::FORM * 20.;
    let modes = [
        tr(en, "定时发送", "Timer"),
        if compact {
            tr(en, "序列", "Sequence")
        } else {
            tr(en, "命令与序列", "Commands & sequences")
        },
        if compact {
            tr(en, "回复", "Reply")
        } else {
            tr(en, "自动回复", "Auto-reply")
        },
        "Lua",
    ]
    .into_iter()
    .enumerate()
    .filter(|(i, _)| *i != 3 || lua::available())
    .collect::<Vec<_>>();
    let select_mode = |app: &mut JanusApp, i: usize, w: &mut Window, cx: &mut Ctx<'_>| {
        let Some(ws) = app.toolbox.automation.as_mut() else {
            return;
        };
        ws.switch(ws.key, i, w, cx);
        ws.refresh_catalog(i);
        cx.notify();
    };
    let segmented = grid.fits(&[
        (8, if en { MS * 2.5 } else { MS * 2. }),
        (4, control::FORM * 4.),
    ]);
    let nav = if segmented {
        let mut nav = div()
            .flex()
            .items_center()
            .gap(px(space::SM))
            .flex_shrink_0();
        for (i, title) in modes {
            let b = regular_button(Button::new(format!("auto-section-{i}"))).label(title);
            nav = nav.child(
                if ws.section == i {
                    b.primary()
                } else {
                    b.neutral_outline()
                }
                .on_click(cx.listener(move |app, _, w, cx| select_mode(app, i, w, cx))),
            );
        }
        nav
    } else {
        div().min_w(px(MS)).flex_1().child(select(
            "auto-mode",
            tr(en, "模式", "Mode"),
            "",
            Some(ws.section),
            modes
                .into_iter()
                .map(|(i, name)| (i, name.into()))
                .collect(),
            select_mode,
            cx,
        ))
    };
    let (target, top, buttons) = toolbar(ctx, ws, en, cx);
    let buttons = if ws.section == 3
        && !ws
            .key
            .and_then(|key| ctx.service.automation_snapshot(key))
            .is_some_and(|run| run.active())
    {
        buttons.child(lua::run_button(ws, en, cx))
    } else {
        buttons
    };
    let buttons = if ws.section == 3 || !lua::available() {
        buttons.child(
            regular_button(Button::new("lua-api-help"))
                .label(tr(en, "Lua API 文档", "Lua API reference"))
                .neutral_outline()
                .on_click(cx.listener(|app, _, window, cx| app.open_help("lua.api", window, cx))),
        )
    } else {
        buttons
    };
    let mode_row = line().justify_between().child(nav).child(buttons);
    let page = col()
        .size_full()
        .min_h_0()
        .when(!show_sidebar, |page| {
            page.child(
                line()
                    .justify_between()
                    .child(target)
                    .child(compact_overview(ctx, ws, en, cx)),
            )
        })
        .child(mode_row);
    let overview = show_sidebar.then(|| device_overview(ctx, ws, &t, en, cx));
    let layout = |content: Div| {
        let right = page.child(
            div()
                .id(("automation-section", ws.owner))
                .min_h_0()
                .flex_1()
                .overflow_y_scroll()
                .child(col().child(top).child(content)),
        );
        if let Some(overview) = overview {
            div()
                .size_full()
                .min_h_0()
                .flex()
                .gap(px(shell_grid.gutter()))
                .child(
                    div()
                        .id("auto-device-overview")
                        .w(px(shell_grid.span(4)))
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(overview),
                )
                .child(div().w(px(content_area)).min_w_0().min_h_0().child(right))
        } else {
            right
        }
    };
    if ws.section == 3 {
        return layout(col().child(lua::view(ctx, content_area, t, en, cx)));
    }
    let mut body = col();
    if ws.section != 0 {
        body = body.child(form_row(
            form_width,
            [
                field(ws, GROUP, tr(en, "分组", "Group")),
                field(ws, NAME, tr(en, "名称", "Name")),
            ],
        ));
    }
    body = body
        .child(form_row(
            form_width,
            [
                pick(ws, 0, tr(en, "格式", "Format"), cx),
                pick(ws, 1, tr(en, "编码", "Encoding"), cx),
                pick(ws, 2, tr(en, "行尾", "EOL"), cx),
                pick(ws, 3, tr(en, "校验", "Checksum"), cx),
            ],
        ))
        .child(
            crate::ui::input_surface(gpui_kit::component::input::Textarea::new(&ws.body))
                .aria_label(tr(en, "发送内容", "Payload"))
                .min_h(px(control::FORM * 2.))
                .w_full(),
        );
    let mut actions =
        line()
            .justify_end()
            .child(action(ws, "preview", tr(en, "预览", "Preview"), cx));
    if ws.section == 0 {
        let immediate = timer_checkbox_row().child(
            Checkbox::new("auto-immediate")
                .with_size(Size::Large)
                .label(tr(en, "立即发送", "Immediate"))
                .checked(ws.immediate)
                .on_change(cx.listener(move |app, v: &bool, _, cx| {
                    if let Some(ws) = current_editor(app, owner) {
                        ws.immediate = *v;
                    }
                    cx.notify();
                })),
        );
        body = body.child(form_row(
            form_width,
            [
                field(ws, NAME, tr(en, "名称", "Name")),
                field(ws, INTERVAL, tr(en, "间隔 (ms)", "Interval (ms)")),
                field(ws, COUNT, tr(en, "次数（0 不限）", "Count (0 unlimited)")),
                immediate,
            ],
        ));
        actions = actions
            .child(action(ws, "new", tr(en, "新建", "New"), cx))
            .child(action(
                ws,
                "timer",
                tr(en, "保存定时任务", "Save timer"),
                cx,
            ));
        actions = actions.child(action(
            ws,
            "lines",
            tr(en, "按行生成序列", "Split into steps"),
            cx,
        ));
    } else if ws.section == 1 {
        actions = actions
            .child(action(ws, "new", tr(en, "新建", "New"), cx))
            .child(action(ws, "save", tr(en, "保存命令", "Save command"), cx));
    } else {
        body = body
            .child(form_row(
                form_width,
                [
                    pick(ws, 4, tr(en, "匹配", "Match"), cx),
                    field(ws, PATTERN, tr(en, "模式", "Pattern")),
                    field(ws, SAMPLE, tr(en, "测试文本", "Test text")),
                ],
            ))
            .child(form_row(
                form_width,
                [
                    field(ws, TIME, tr(en, "延时 (ms)", "Delay (ms)")),
                    field(ws, COOL, tr(en, "冷却 (ms)", "Cooldown (ms)")),
                    field(ws, LIMIT, tr(en, "上限（0 不限）", "Limit (0 unlimited)")),
                ],
            ));
        actions = actions
            .child(action(ws, "test", tr(en, "测试", "Test"), cx))
            .child(action(ws, "rule", tr(en, "保存规则", "Save rule"), cx));
    }
    body = body.child(actions);
    if let Some(s) = &ws.preview {
        body = body.child(div().truncate().child(s.clone()));
    }
    let mut main = col().child(card(&t, None, body.into_any_element()));
    if ws.section == 1 {
        main = main.child(card(
            &t,
            None,
            sequence(ws, form_width, en, cx).into_any_element(),
        ));
    }

    let list = card(
        &t,
        Some(
            match ws.section {
                0 => tr(en, "定时发送", "Timer"),
                1 => tr(en, "命令库", "Library"),
                _ => tr(en, "规则", "Rules"),
            }
            .into(),
        ),
        directory(ws, en, cx).into_any_element(),
    );
    if wide {
        layout(
            div()
                .flex()
                .items_start()
                .gap(px(grid.gutter()))
                .child(div().w(px(grid.span(5))).child(list))
                .child(main.flex_1()),
        )
    } else {
        layout(col().child(list).child(main))
    }
}

trait LibraryItems {
    fn item_id(&self, k: usize, i: usize) -> Option<&str>;
    fn entries(&self, k: usize) -> Vec<(&str, &str, Option<&DeviceBinding>)>;
}
impl LibraryItems for Library {
    fn item_id(&self, k: usize, i: usize) -> Option<&str> {
        self.entries(k).get(i).map(|e| e.0)
    }
    fn entries(&self, k: usize) -> Vec<(&str, &str, Option<&DeviceBinding>)> {
        macro_rules! get {
            ($v:ident) => {
                self.$v
                    .iter()
                    .map(|x| (x.id.as_str(), x.name.as_str(), x.binding.as_ref()))
                    .collect()
            };
        }
        match k {
            0 => get!(commands),
            1 => get!(sequences),
            2 => get!(rules),
            4 => get!(timers),
            _ => get!(scripts),
        }
    }
}
fn source_bindings_match(
    lib: &Library,
    sources: &[(usize, String)],
    valid: impl Fn(Option<&DeviceBinding>) -> bool,
) -> bool {
    sources
        .iter()
        .all(|(kind, id)| lib.entries(*kind).iter().any(|e| e.0 == id && valid(e.2)))
}
fn scoped_routes(
    devices: &crate::pages::connect::DeviceWorkspace,
    key: SessionKey,
    rx: Option<&Wire>,
    cx: &App,
) -> Option<(SendRequest, Wire)> {
    let (tx, available) = devices.automation_routes(key, cx)?;
    let rx =
        chosen_rx(rx, &available).or_else(|| available.is_empty().then(|| tx.route.clone()))?;
    Some((tx, rx))
}
impl JanusApp {
    pub(crate) fn automation_lua_available(&self) -> bool {
        lua::available()
    }
    fn command_catalog_scope(&self, file: &WorkspaceFile, cx: &App) -> Option<CatalogScope> {
        let ws = self.toolbox.automation.as_ref()?;
        let root = self.preferences.applied().storage_root()?;
        if ws.file.as_ref() != Some(&root) {
            return None;
        }
        let key = ws.key?;
        let (tx, rx) = scoped_routes(&self.devices_ui, key, ws.rx.as_ref(), cx)?;
        self.service
            .automation_device_binding(key, &tx.route, &rx)
            .ok()?;
        load_local_file(&root, 1, file).ok()?;
        Some(CatalogScope {
            generation: 0,
            key,
            file: file.clone(),
            tx: tx.route,
            rx,
        })
    }
    fn scoped_command_catalog(&self, key: SessionKey, cx: &App) -> Option<(CatalogScope, Library)> {
        let ws = self.toolbox.automation.as_ref()?;
        let root = self.preferences.applied().storage_root()?;
        if ws.file.as_ref() != Some(&root) {
            return None;
        }
        let scope = ws.catalog_scopes.get(key)?;
        let candidate = &scope.file;
        let (tx, rx) = scoped_routes(&self.devices_ui, key, Some(&scope.rx), cx)?;
        if !scope.matches(key, &tx.route, &rx, candidate) {
            return None;
        }
        self.service
            .automation_device_binding(key, &tx.route, &rx)
            .ok()?;
        Some((scope.clone(), load_local_file(&root, 1, candidate).ok()?))
    }
    pub(crate) fn automation_items(
        &self,
        id: u64,
        epoch: u64,
        cx: &App,
    ) -> Vec<(usize, String, String)> {
        let Some(key) = self.service.session_key(id).filter(|k| k.epoch == epoch) else {
            return vec![];
        };
        let Some(root) = self.preferences.applied().storage_root() else {
            return vec![];
        };
        let Ok(lib) = Library::load_workspace(&root, None) else {
            return vec![];
        };
        let Some((tx, rx)) = self.devices_ui.automation_routes(key, cx) else {
            return vec![];
        };
        let mut results = Vec::new();
        for k in 0..5 {
            if k == 3 && !lua::available() {
                continue;
            }
            let mut entries = lib.entries(k);
            if k == 3 {
                entries = lib
                    .scripts
                    .iter()
                    .filter(|s| {
                        !s.archived
                            && !lib
                                .scripts
                                .iter()
                                .any(|other| other.id == s.id && other.revision > s.revision)
                    })
                    .map(|s| (s.id.as_str(), s.name.as_str(), s.binding.as_ref()))
                    .collect();
            }
            for (id, name, binding) in entries {
                if rx.iter().any(|rx| {
                    self.service
                        .automation_validate_device_binding(key, &tx.route, rx, binding)
                        .is_ok()
                }) {
                    let section = match k {
                        0 => 1,
                        4 => 0,
                        _ => k,
                    };
                    results.push((section, format!("{k}:{id}"), name.into()));
                }
            }
        }
        if let Some((scope, catalog)) = self.scoped_command_catalog(key, cx) {
            for kind in [0, 1] {
                results.extend(catalog.entries(kind).into_iter().map(|(id, name, _)| {
                    (
                        1,
                        format!("catalog:{}:{kind}:{id}", scope.generation),
                        name.into(),
                    )
                }));
            }
        }
        results
    }
    pub(crate) fn open_automation_item(
        &mut self,
        id: u64,
        epoch: u64,
        section: usize,
        item_id: &str,
        w: &mut Window,
        cx: &mut Ctx<'_>,
    ) -> bool {
        if !self
            .automation_items(id, epoch, cx)
            .iter()
            .any(|(i, item, _)| *i == section && item == item_id)
        {
            return false;
        }
        let source = item_id.strip_prefix("catalog:").and_then(|leaf| {
            let (generation, item) = leaf.split_once(':')?;
            let (kind, item_id) = item.split_once(':')?;
            let generation = generation.parse::<u64>().ok()?;
            let kind = kind.parse::<usize>().ok().filter(|kind| *kind <= 1)?;
            let key = SessionKey {
                session_id: id,
                epoch,
            };
            let (scope, lib) = self.scoped_command_catalog(key, cx)?;
            if scope.generation != generation {
                return None;
            }
            let i = lib.entries(kind).iter().position(|x| x.0 == item_id)?;
            Some((scope, lib, kind, i))
        });
        self.open_automation(id, epoch, w, cx);
        let ws = self.toolbox.automation.as_mut().unwrap();
        ws.switch(ws.key, section, w, cx);
        if ws.key.map(|k| (k.session_id, k.epoch)) != Some((id, epoch)) || ws.has_draft(cx) {
            ws.notice = Some(if ws.has_draft(cx) {
                ("请先保存草稿", "Save the draft first")
            } else {
                ("会话不可用", "Session unavailable")
            });
            publish_current_failure(self, w.window_handle());
            cx.notify();
            return false;
        }
        if let Some((scope, lib, k, i)) = source {
            ws.rx = Some(scope.rx);
            ws.load_catalog_item(k, i, &scope.file, &lib, w, cx);
            ws.local_files[1] = Some((scope.file, lib));
            ws.dirty = false;
            cx.notify();
            return true;
        }
        let Some(ref root) = ws.file else {
            return false;
        };
        let Ok(latest) = Library::load_workspace(root, None) else {
            return false;
        };
        ws.library = latest;
        let Some((k, id)) = item_id.split_once(':') else {
            return false;
        };
        let Ok(k) = k.parse::<usize>() else {
            return false;
        };
        let i = if k == 3 {
            ws.library
                .scripts
                .iter()
                .enumerate()
                .filter(|(_, s)| s.id == id && !s.archived)
                .max_by_key(|(_, s)| s.revision)
                .map(|(i, _)| i)
        } else {
            ws.library.entries(k).iter().position(|x| x.0 == id)
        };
        let Some(i) = i else {
            return false;
        };
        let key = ws.key.unwrap();
        let Some((tx, candidates)) = self.devices_ui.automation_routes(key, cx) else {
            return false;
        };
        let binding = ws.library.entries(k)[i].2;
        let Some(rx) = candidates.into_iter().find(|rx| {
            self.service
                .automation_validate_device_binding(key, &tx.route, rx, binding)
                .is_ok()
        }) else {
            return false;
        };
        ws.rx = Some(rx);
        ws.load_item(k, i, w, cx);
        ws.dirty = false;
        cx.notify();
        true
    }
}
fn binding_buttons(ws: &Workspace, k: usize, i: usize, en: bool, cx: &mut Ctx<'_>) -> Div {
    let owner = ws.owner;
    let Some((id, _, bound)) = ws.library.entries(k).get(i).copied() else {
        return div();
    };
    let id = id.to_owned();
    let version = (k == 3).then(|| ws.library.scripts[i].revision);
    let mut buttons = line();
    if let Some(bound) = bound {
        let text = match &bound.device {
            DeviceIdentity::Uart { port } => port,
            DeviceIdentity::Ble { peer } => peer,
            DeviceIdentity::Tcp { endpoint } | DeviceIdentity::Mqtt { endpoint, .. } => endpoint,
        };
        buttons = buttons.child(div().max_w(px(MS)).truncate().child(text.clone()));
    }
    for clear in [false, true] {
        if clear && bound.is_none() {
            continue;
        }
        let label = if clear {
            tr(en, "解绑", "Unbind")
        } else {
            tr(en, "绑定当前设备", "Bind device")
        };
        let id = id.clone();
        buttons = buttons.child(
            regular_button(Button::new(format!("auto-device-binding-{k}-{i}-{clear}")))
                .neutral_outline()
                .label(label)
                .disabled(!clear && ws.key.is_none())
                .on_click(cx.listener(move |app, _, w, cx| {
                    if current_editor(app, owner).is_none() {
                        return;
                    }
                    let Some(ws) = app
                        .toolbox
                        .automation
                        .as_ref()
                        .filter(|ws| ws.owner == owner)
                    else {
                        return;
                    };
                    let binding = if clear {
                        Some(None)
                    } else {
                        ws.key.and_then(|key| {
                            let (tx, rx) = scoped_routes(&app.devices_ui, key, ws.rx.as_ref(), cx)?;
                            app.service
                                .automation_device_binding(key, &tx.route, &rx)
                                .ok()
                                .map(Some)
                        })
                    };
                    let Some(ws) = current_editor(app, owner) else {
                        return;
                    };
                    if let Some(binding) = binding {
                        let mut lib = ws.library.clone();
                        macro_rules! set {
                            ($v:ident) => {
                                if let Some(item) = lib
                                    .$v
                                    .iter_mut()
                                    .filter(|item| {
                                        item.id == id && version.is_none_or(|v| item.revision == v)
                                    })
                                    .max_by_key(|item| item.revision)
                                {
                                    item.binding = binding;
                                } else {
                                    return;
                                }
                            };
                        }
                        match k {
                            0 => set!(commands),
                            1 => set!(sequences),
                            2 => set!(rules),
                            4 => set!(timers),
                            _ => set!(scripts),
                        }
                        let dirty = ws.dirty;
                        ws.save(lib);
                        ws.dirty = dirty;
                    } else {
                        ws.notice = Some(("会话不可用", "Session unavailable"));
                    }
                    publish_current_failure(app, w.window_handle());
                    cx.notify()
                })),
        );
    }
    buttons
}

#[cfg(test)]
mod tests {
    #[test]
    fn timer_checkbox_row_centers_against_form_input() {
        use crate::gpui::{JustifyContent, Styled as _};
        assert_eq!(
            super::timer_checkbox_row().style().justify_content,
            Some(JustifyContent::Center)
        );
    }

    #[test]
    fn stale_editor_controls_reject_previous_effective_root_even_with_same_owner() {
        use std::path::Path;
        let a = Some(Path::new("capture-A"));
        let b = Some(Path::new("capture-B"));
        assert!(super::editor_is_current(14, 14, a, a));
        assert!(!super::editor_is_current(14, 14, a, b));
        assert!(!super::editor_is_current(14, 15, a, a));
        assert!(super::editor_is_current(1, 1, None, None));
        assert!(!super::editor_is_current(1, 1, None, b));
    }

    #[test]
    fn two_device_catalogs_remain_independent_and_old_menu_ids_expire() {
        use janus_services::automation_plans::Library;
        use janus_services::{Route, SessionKey};
        let dir = tempfile::tempdir().unwrap();
        Library::install_workspace_defaults(dir.path()).unwrap();
        let a = super::files(Some(dir.path()), 1)
            .into_iter()
            .next()
            .unwrap();
        let mut library = super::load_local_file(dir.path(), 1, &a).unwrap();
        library.commands[0].body = "AT+GMR".into();
        std::fs::write(
            dir.path().join("scripts/commands/com10.json"),
            serde_json::to_vec(&library).unwrap(),
        )
        .unwrap();
        let b = super::files(Some(dir.path()), 1)
            .into_iter()
            .find(|f| f.name == "com10.json")
            .unwrap();
        let com9 = SessionKey {
            session_id: 9,
            epoch: 4,
        };
        let com10 = SessionKey {
            session_id: 10,
            epoch: 4,
        };
        let scope = |key, file| super::CatalogScope {
            generation: 0,
            key,
            file,
            tx: Route::Default,
            rx: Route::Default,
        };
        let live = |_| true;
        let mut scopes = super::CatalogScopes::default();
        scopes.record(scope(com9, a.clone()), live);
        let previous = scopes.get(com9).unwrap().generation;
        scopes.record(scope(com10, b.clone()), live);
        assert_eq!(scopes.get(com9).unwrap().file, a);
        assert_eq!(scopes.get(com10).unwrap().file, b);
        assert!(
            !scopes
                .get(com9)
                .unwrap()
                .matches(com10, &Route::Default, &Route::Default, &a)
        );
        scopes.record(scope(com9, b.clone()), live);
        assert_ne!(scopes.get(com9).unwrap().generation, previous);
        assert_eq!(scopes.get(com10).unwrap().file, b);
        scopes.record(scope(com9, a), |key| key != com10);
        assert!(scopes.get(com10).is_none());
    }

    #[test]
    fn catalog_shortcut_scope_is_exact_session_epoch_routes_and_file() {
        use janus_services::automation_plans::Library;
        use janus_services::{Route, SessionKey};
        let dir = tempfile::tempdir().unwrap();
        Library::install_workspace_defaults(dir.path()).unwrap();
        let file = super::files(Some(dir.path()), 1)
            .into_iter()
            .next()
            .unwrap();
        let key = SessionKey {
            session_id: 41,
            epoch: 8,
        };
        let other = SessionKey {
            session_id: 42,
            ..key
        };
        let scope = super::CatalogScope {
            generation: 0,
            key,
            file: file.clone(),
            tx: Route::Default,
            rx: Route::Default,
        };
        assert!(scope.matches(key, &Route::Default, &Route::Default, &file));
        assert!(!scope.matches(other, &Route::Default, &Route::Default, &file));
        assert!(!scope.matches(
            SessionKey {
                epoch: key.epoch + 1,
                ..key
            },
            &Route::Default,
            &Route::Default,
            &file
        ));
        assert!(!scope.matches(
            key,
            &Route::Topic("different".into()),
            &Route::Default,
            &file
        ));
        assert!(!scope.matches(
            key,
            &Route::Default,
            &Route::Topic("different".into()),
            &file
        ));
        let mut lib = super::load_local_file(dir.path(), 1, &file).unwrap();
        lib.commands[0].body = "AT+GMR".into();
        std::fs::write(
            dir.path().join("scripts/commands").join(&file.name),
            serde_json::to_vec(&lib).unwrap(),
        )
        .unwrap();
        let replaced = super::files(Some(dir.path()), 1)
            .into_iter()
            .next()
            .unwrap();
        assert!(!scope.matches(key, &Route::Default, &Route::Default, &replaced));
    }

    #[test]
    fn refreshed_file_catalog_rejects_the_old_row_token() {
        use janus_services::automation_plans::Library;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        Library::install_workspace_defaults(root).unwrap();
        let path = root.join("scripts/commands/commands.json");
        let token = super::files(Some(root), 1)
            .into_iter()
            .find(|file| file.name == "commands.json")
            .unwrap();
        assert!(super::load_local_file(root, 1, &token).is_ok());
        let mut external = super::load_local_file(root, 1, &token).unwrap();
        external.commands[0].body = "AT+GMR".into();
        std::fs::write(&path, serde_json::to_vec(&external).unwrap()).unwrap();
        assert!(!super::files(Some(root), 1).contains(&token));
        assert!(super::load_local_file(root, 1, &token).is_err());
        let refreshed = super::files(Some(root), 1)
            .into_iter()
            .find(|file| file.name == "commands.json")
            .unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(!super::files(Some(root), 1).contains(&refreshed));
        assert!(super::load_local_file(root, 1, &refreshed).is_err());
    }

    #[test]
    fn per_mode_file_choices_load_editable_data_without_writing() {
        use janus_services::automation_plans::Library;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        Library::install_workspace_defaults(root).unwrap();
        let fixtures = [
            "timer/default-timers.json",
            "commands/commands.json",
            "rules/reply-rules.json",
            "lua/preview-ping.lua",
        ];
        for (section, path) in fixtures.into_iter().enumerate() {
            let before = std::fs::read(root.join("scripts").join(path)).unwrap();
            let token = super::files(Some(root), section)
                .into_iter()
                .find(|file| path.ends_with(&file.name))
                .unwrap();
            let source = super::load_local_file(root, section, &token).unwrap();
            match section {
                0 => assert!(source.timers.iter().any(|x| x.interval_ms > 0
                    && x.command.compile().is_ok()
                    && x.binding.is_none())),
                1 => assert!(
                    source
                        .commands
                        .iter()
                        .any(|x| x.name == "AT" && x.compile().is_ok())
                ),
                2 => assert!(
                    source
                        .rules
                        .iter()
                        .any(|x| !x.enabled && !x.reply.is_empty() && x.binding.is_none())
                ),
                _ => assert!(
                    source
                        .scripts
                        .iter()
                        .any(|x| x.source.contains("PING") && x.binding.is_none())
                ),
            }
            assert_eq!(
                std::fs::read(root.join("scripts").join(path)).unwrap(),
                before
            );
        }
        assert!(!Library::workspace_exists(root).unwrap());
        assert_eq!(super::local_copy_name("AT", |name| name == "AT"), "AT (2)");
    }

    #[test]
    fn automation_grid_reflows_without_subminimum_form_tracks() {
        use super::{Columns, Grid, MS, form_columns, side_by_side, space};
        for window in [880., 1280.] {
            // The workspace excludes the caption frame and navigation rail.
            let content = window - MS - (space::LG + space::HAIRLINE) * 2.;
            let grid = Grid::new(content, Columns::Twelve);
            assert_eq!(super::overview_fits(grid), window == 1280.);
            let wide = side_by_side(grid);
            assert_eq!(wide, window == 1280.);
            let editor = Grid::new(
                grid.span(if wide { 7 } else { 12 }) - space::LG * 2.,
                Columns::Twelve,
            );
            for field_count in [2, 3, 4] {
                let tracks = form_columns(editor, field_count);
                assert!(editor.span(12 / tracks) >= MS);
                // Every equal-width track lines up from both card edges.
                assert!(
                    (editor.span(12 / tracks) * tracks as f32
                        + editor.gutter() * (tracks - 1) as f32
                        - editor.width())
                    .abs()
                        < 0.01
                );
            }
        }
        assert_eq!(
            form_columns(Grid::new(MS + space::LG, Columns::Twelve), 4),
            1
        );
    }

    #[test]
    fn cached_project_cannot_launch_stale_rules_after_a_b_a_root_switch() {
        use janus_services::automation_plans::{Library, Rule};
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let mut draft = Library::default();
        draft.rules.push(Rule {
            id: "a".into(),
            mode: "text".into(),
            pattern: "PING".into(),
            reply: b"PONG".to_vec(),
            enabled: true,
            ..Default::default()
        });
        draft.save_workspace(a.path()).unwrap();
        Library::default().save_workspace(b.path()).unwrap();
        assert!(super::saved_library_current(Some(a.path()), &draft));
        let mut externally_edited = draft.clone();
        externally_edited.rules[0].enabled = false;
        externally_edited.save_workspace(a.path()).unwrap();
        assert!(!super::saved_library_current(Some(a.path()), &draft));
        assert!(
            super::saved_library(Some(b.path()))
                .unwrap()
                .unwrap()
                .rules
                .is_empty()
        );
        let refreshed = super::saved_library(Some(a.path())).unwrap().unwrap();
        assert!(!refreshed.rules[0].enabled);
        Library::default().save_workspace(a.path()).unwrap();
        assert!(
            super::saved_library(Some(a.path()))
                .unwrap()
                .unwrap()
                .rules
                .is_empty()
        );
        assert!(!super::saved_library_current(Some(a.path()), &refreshed));
        assert!(super::saved_library_current(None, &draft));
    }

    #[test]
    fn seeding_uses_editable_records_and_never_overwrites_user_ids() {
        use janus_services::automation_plans::{Command, Library};
        let mut lib = Library::default();
        lib.commands.push(Command {
            id: "builtin-at".into(),
            name: "My AT".into(),
            body: "USER".into(),
            ..Default::default()
        });
        super::add_factory(&mut lib, true, true).unwrap();
        let snapshot = lib.clone();
        super::add_factory(&mut lib, true, true).unwrap();
        assert_eq!(snapshot, lib);
        assert_eq!(
            lib.commands
                .iter()
                .find(|c| c.id == "builtin-at")
                .unwrap()
                .body,
            "USER"
        );
        assert!(
            lib.commands
                .iter()
                .any(|c| c.name == "*IDN?" && c.compile().unwrap() == b"*IDN?\n")
        );
        assert!(
            !lib.rules.is_empty() && lib.rules.iter().all(|r| !r.enabled && r.binding.is_none())
        );
    }

    #[test]
    fn shared_editor_sources_reject_other_ports_even_for_reply_payload() {
        use janus_services::automation_plans::{
            BindingRoute, DeviceBinding, DeviceIdentity, Library, Rule,
        };
        let mut library = Library::default();
        library.rules.push(Rule {
            id: "reply".into(),
            binding: Some(DeviceBinding {
                device: DeviceIdentity::Uart {
                    port: "COM9".into(),
                },
                tx: BindingRoute::Default,
                rx: BindingRoute::Default,
            }),
            ..Default::default()
        });
        let shared = [(2, "reply".into())];
        let valid = |want: &'static str| move |b: Option<&DeviceBinding>| matches!(b.map(|b|&b.device),Some(DeviceIdentity::Uart{port}) if port==want);
        assert!(super::source_bindings_match(
            &library,
            &shared,
            valid("COM9")
        ));
        assert!(!super::source_bindings_match(
            &library,
            &shared,
            valid("COM10")
        ));
    }

    use super::{Automation, Command, ENCODING, EOL, FORMAT, Hex, SUM, Toolbox, Wire, chosen_rx};
    #[test]
    fn rx_route_never_switches_to_another_subscription() {
        let first = Wire::Topic("sensor/first".into());
        let second = Wire::Topic("sensor/second".into());
        assert_eq!(chosen_rx(None, &[]), None);
        assert_eq!(chosen_rx(None, &[Wire::Default]), Some(Wire::Default));
        assert_eq!(chosen_rx(None, &[first.clone(), second.clone()]), None);
        assert_eq!(chosen_rx(Some(&first), std::slice::from_ref(&second)), None);
        assert_eq!(
            chosen_rx(Some(&second), &[first, second.clone()]),
            Some(second)
        );
    }
    #[test]
    fn editor_options_compile_and_reject_odd_hex() {
        for format in FORMAT {
            for encoding in ENCODING {
                for eol in EOL {
                    for checksum in SUM {
                        let c = Command {
                            body: "0ABC".into(),
                            format: format.to_string(),
                            encoding: encoding.to_string(),
                            eol: eol.to_string(),
                            checksum: checksum.to_string(),
                            ..Default::default()
                        };
                        let data = c.compile().unwrap();
                        if *format == "HEX" {
                            assert!(data.starts_with(&[10, 188]));
                            assert!(
                                Command {
                                    body: "ABC".into(),
                                    ..c
                                }
                                .compile()
                                .is_err()
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn automation_tab_is_singleton_and_survives_scope_switch() {
        let mut tb = Toolbox::default();
        tb.remember_tab(Automation);
        tb.remember_tab(Automation);
        tb.remember_tab(Hex);
        tb.activate(Hex);
        let old = tb.scope_tab(Automation as u64);
        assert_eq!(tb.tabs(true).selected, Some(Automation as u64));
        assert_eq!(tb.open_tabs, vec![Automation, Hex]);
        tb.restore_tab(old);
        assert_eq!(tb.active, Hex);
    }
}
