//! One persistent settings tab. Changes are staged until explicitly applied.
use crate::ui::NeutralOutline as _;
mod appearance;
/// Settings-specific layout; shared form controls keep the same frame as other pages.
mod metrics {
    use super::{control, space};
    pub const SELECT_WIDTH: f32 = 208.;
    pub const TTL_WIDTH: f32 = 120.;
    pub const RETRY_ICON: f32 = 14.;
    pub const FIELD_CONTENT: f32 = control::FORM + space::XXS + space::HAIRLINE;
    pub const FIELD_PAD: f32 = space::SM;
    pub const FIELD_INDENT: f32 = control::INLINE_ICON + space::SM;
    pub const KEY_WIDTH: f32 = 145.;
    pub const NUMERIC_WIDTH: f32 = 66.;
    pub const HEX_WIDTH: f32 = 114.;
    pub const LICENSE_BADGE_MAX: f32 = 240.;
    pub const ART_WIDTH: f32 = 96.;
    pub const ART_HEIGHT: f32 = 54.;
    pub const APP_MARK: f32 = 64.;
}
mod artwork;
mod feedback;
mod folder_open;
mod preferences;
mod recipes;
pub(crate) mod release_feed;
mod sharing;
mod shortcuts;
mod storage;
mod system_accent;
mod third_party;
mod updates;
// Use the same Kit controls and draft-only mutations in every settings section.
macro_rules! toggle_field {
    ($kind:ident, $field:ident, $icon:ident, $title:expr, $help:expr, $t:expr, $v:expr, $cx:expr) => {
        visual::field(
            $t,
            IconId::$icon,
            $title,
            $help,
            $kind::new(stringify!($field))
                .accessibility_label($title)
                .checked($v.$field)
                .on_change($cx.listener(|app, value: &bool, _, cx| {
                    app.preferences.state.draft.$field = *value;
                    app.preferences.state.note = None;
                    cx.notify();
                })),
        )
    };
}
mod visual;
use super::PageContext;
use crate::ui::{
    design::{control, space},
    regular_button, regular_input,
};
use crate::{
    JanusApp, Route,
    ui::{Tokens, kv_row},
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    base::Disableable,
    component::{
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        switch::Switch,
    },
    *,
};
use janus_services::{Language as AppLanguage, ThemeMode};
use preferences::{Drafts, Feedback, MemoryOnly, SECTIONS, Section, Section::*, diagnostic};
pub(crate) use preferences::{TerminalFormat, Values};

fn format_about_version(version: &str, revision: Option<&str>) -> String {
    match revision
        .filter(|hash| hash.len() == 7 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        Some(hash) => format!("v{version}-{hash}"),
        None => format!("v{version}"),
    }
}

fn about_version() -> String {
    format_about_version(
        env!("CARGO_PKG_VERSION"),
        option_env!("JANUS_BUILD_REVISION"),
    )
}

#[derive(Default)]
pub struct Preferences {
    pub(crate) interface_fonts: Vec<String>,
    pub(crate) backdrop: crate::theme::material::Backdrop,
    state: Drafts,
    memory_only: bool,
    artwork: artwork::Cache,
    revision: u64,
    // Section changes and session-only actions must not dismiss a failed startup restore.
    restore_issue: Option<&'static str>,
    storage_picker_generation: u64,
    storage_picker_pending: bool,
    edits: appearance::Edits,
    version_copied: bool,
    update_info: bool,
    component_info: bool,
    expanded_library: Option<usize>,
    updates: updates::State,
    feedback: feedback::State,
    uninstall: bool,
    summary: bool,
    about_scroll: ScrollHandle,
    category_focus: std::cell::OnceCell<[FocusHandle; SECTIONS.len()]>,
    frame_options_focus: std::cell::OnceCell<FocusHandle>,
    diagnostic_focus: std::cell::OnceCell<FocusHandle>,
    transfer: Option<&'static str>,
    license: bool,
    sharing: sharing::Preview,
    pub(crate) mcp_resident: crate::mcp_resident::Resident,
    #[cfg(all(windows, feature = "mcp-local-dev"))]
    pub(crate) mcp_local: crate::mcp_desktop::Desktop,
}
impl Values {
    pub fn theme_mode(&self) -> ThemeMode {
        match self.theme {
            1 => ThemeMode::Light,
            2 => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }
    pub fn language(&self) -> AppLanguage {
        if self.english {
            AppLanguage::English
        } else {
            AppLanguage::SimplifiedChinese
        }
    }
    pub fn manual_accent_rgb(&self) -> u32 {
        self.custom_accent.unwrap_or(visual::COLORS[self.accent])
    }
}
// The About scroll container has four direct children: product header,
// the shared disclosure card, file locations, and open-source licenses.
const ABOUT_FEEDBACK: usize = 1;

impl Preferences {
    pub(crate) fn dashboard_layout_root(&self) -> Option<std::path::PathBuf> {
        (!self.memory_only)
            .then(crate::platform_paths::config_dir)
            .flatten()
    }

    #[cfg(all(windows, feature = "mcp-local-dev"))]
    pub(crate) fn mcp_storage_visible(&self) -> bool {
        self.state.section == Storage
    }
    pub(crate) fn interface_family(&self, route: Route) -> &str {
        self.appearance_for(route)
            .interface_font
            .as_deref()
            .filter(|name| {
                self.interface_fonts
                    .binary_search_by(|s| s.as_str().cmp(name))
                    .is_ok()
            })
            .unwrap_or(".SystemUIFont")
    }
    /// A header selection is an in-memory apply. Preserve an explicitly edited
    /// settings draft, but never let a stale mode undo the header on save.
    pub(crate) fn sync_theme_mode(&mut self, mode: ThemeMode) {
        let index = match mode {
            ThemeMode::System => 0,
            ThemeMode::Light => 1,
            ThemeMode::Dark => 2,
        };
        if self.state.draft.theme == self.state.applied.theme {
            self.state.draft.theme = index;
        }
        self.state.applied.theme = index;
    }

    /// Like the theme menu, the title bar applies a session preference.
    /// A separate draft date format must not prevent the locale from following it.
    pub(crate) fn sync_language(&mut self, language: AppLanguage) {
        let state = &mut self.state;
        if state.applied.language() == language {
            // Preserve a pending locale, and feedback from Settings Apply/Save.
            return;
        }
        if state.draft.english == state.applied.english {
            state.draft.english = language == AppLanguage::English;
        }
        state.applied.english = language == AppLanguage::English;
        if matches!(state.note, Some(Feedback::Message(_))) {
            state.note = None;
        }
    }

    pub(crate) fn fixture() -> Self {
        #[allow(unused_mut)]
        let mut fixture = Self {
            memory_only: true,
            ..Self::default()
        };
        #[cfg(all(debug_assertions, feature = "fixture-driver"))]
        fixture.seed_glass_fixture();
        fixture
    }

    fn toggle_diagnostics(&mut self) {
        self.summary = !self.summary;
        self.transfer = None;
        if self.summary {
            // GPUI consumes this on the next layout, only moving as far as
            // required. Never request it from render or after ordinary scrolling.
            self.about_scroll.scroll_to_item(ABOUT_FEEDBACK);
        }
    }

    pub(crate) fn stage_material(&mut self, index: usize, high: bool, legacy: bool) -> bool {
        if !self.memory_only || !self.stage_scene("settings") {
            return false;
        }
        for v in [&mut self.state.applied, &mut self.state.draft] {
            v.material = index;
            v.contrast = high;
            v.native_acrylic = !legacy && index == 2;
            v.native_transparent = !legacy && index == 5;
        }
        true
    }

    pub fn stage_scene(&mut self, scene: &str) -> bool {
        self.state.section = match scene {
            "settings" | "settings-custom" => Appearance,
            "settings-language" => Language,
            "settings-terminal" => Terminal,
            "settings-serial" => Connection,
            "settings-plot" => Plot,
            "settings-data" => Storage,
            "settings-mcp" => Mcp,
            "settings-shortcuts" => Shortcuts,
            "settings-about" => About,
            _ => return false,
        };
        self.sharing.open = false;
        self.summary = false;
        self.license = false;
        self.update_info = false;
        self.component_info = false;
        self.expanded_library = None;
        self.version_copied = false;
        self.uninstall = false;
        true
    }
    pub fn load_local() -> Self {
        Self::restore(storage::location().and_then(|path| storage::read(&path)))
    }

    fn restore(snapshot: Result<Option<storage::Snapshot>, &'static str>) -> Self {
        let mut prefs = Self::default();
        match snapshot {
            Ok(Some(snap)) => {
                prefs.revision = snap.revision;
                prefs.state.draft = snap.values.clone();
                prefs.state.applied = snap.values;
            }
            Ok(None) => {}
            Err(msg) => prefs.restore_issue = Some(msg),
        }
        prefs
    }

    // Commit synchronously. The store takes a nonblocking lock and checks
    // its revision before replacing any data. Never publish a pending draft.
    fn commit(
        &mut self,
        target: Option<Result<std::path::PathBuf, &'static str>>,
    ) -> Result<(), &'static str> {
        // Smoke, parity and material probes start from defaults. Never let a
        // fixture overwrite the real profile, even via a synthetic save action.
        let target = target.filter(|_| !self.memory_only);
        let persist = target.is_some();
        let result = match target {
            Some(path) => path.and_then(|path| self.save_to(path)),
            None => self.state.apply(&mut MemoryOnly),
        };
        self.state.note = Some(match (persist, result) {
            (true, Err(error)) => Feedback::SaveFailed(error),
            (false, Err(error)) => Feedback::Message(error),
            (true, Ok(())) => Feedback::Message("已保存生效设置。其他分类的草稿未提交。"),
            (false, Ok(())) => Feedback::Message("已应用于当前进程，未写入磁盘。"),
        });
        result
    }

    fn feedback(&self, en: bool) -> Option<String> {
        match self.state.note? {
            Feedback::Message(msg) => Some(localized_feedback(msg, en).into()),
            Feedback::SaveFailed(error) => {
                let prefix = if en {
                    "Save failed. "
                } else {
                    "保存失败。"
                };
                let detail = if self.restore_issue == Some(error) {
                    // The persistent banner above the section already explains recovery.
                    if en {
                        "Original not overwritten. Drafts kept."
                    } else {
                        "未覆盖原件，草稿已保留。"
                    }
                } else {
                    localized_feedback(error, en)
                };
                Some(format!("{prefix}{detail}"))
            }
        }
    }

    fn save_to(&mut self, path: std::path::PathBuf) -> Result<(), &'static str> {
        let mut store = storage::LocalStore {
            path,
            revision: self.revision,
        };
        if self.state.dirty(self.state.section) {
            self.state.apply(&mut store)?;
        } else {
            store.save(&self.state.applied)?;
        }
        self.revision = store.revision;
        self.restore_issue = None;
        Ok(())
    }

    pub(crate) fn remember_rtt_reconnect_delay(
        &mut self,
        delay_ms: u32,
    ) -> Result<(), &'static str> {
        let path = (!self.memory_only).then(storage::location).transpose()?;
        self.store_rtt_reconnect_delay(delay_ms, path)
    }

    fn store_rtt_reconnect_delay(
        &mut self,
        delay_ms: u32,
        path: Option<std::path::PathBuf>,
    ) -> Result<(), &'static str> {
        if delay_ms > 60000 {
            return Err("invalid RTT reconnect delay");
        }
        if self.state.applied.rtt_reconnect_delay_ms == delay_ms {
            return Ok(());
        }
        let mut next = self.state.applied.clone();
        next.rtt_reconnect_delay_ms = delay_ms;
        if let Some(path) = path {
            let mut store = storage::LocalStore {
                path,
                revision: self.revision,
            };
            store.save(&next)?;
            self.revision = store.revision;
            self.restore_issue = None;
        }
        self.state.draft.rtt_reconnect_delay_ms = delay_ms;
        self.state.applied = next;
        Ok(())
    }

    pub(crate) fn remember_toolbox_order(&mut self, group: usize, order: Vec<String>) {
        let path = (!self.memory_only).then(storage::location);
        let result = path
            .transpose()
            .and_then(|path| self.store_toolbox_order(group, order, path));
        if result.is_err() {
            crate::runtime_log::emit(crate::runtime_log::Event::PreferencesFailed);
        }
    }

    fn store_toolbox_order(
        &mut self,
        group: usize,
        order: Vec<String>,
        path: Option<std::path::PathBuf>,
    ) -> Result<(), &'static str> {
        let mut next = self.state.applied.clone();
        let target = next
            .toolbox_order
            .get_mut(group)
            .ok_or("invalid toolbox catalog")?;
        *target = order;
        if let Some(path) = path {
            let mut store = storage::LocalStore {
                path,
                revision: self.revision,
            };
            store.save(&next)?;
            self.revision = store.revision;
            self.restore_issue = None;
        }
        self.state
            .draft
            .toolbox_order
            .clone_from(&next.toolbox_order);
        self.state.applied = next;
        Ok(())
    }

    pub(crate) fn smoke_date(&self) -> bool {
        self.state.draft.slash
    }
    /// Rendering only. Device defaults, storage and service settings always use applied().
    pub(crate) fn appearance_for(&self, route: Route) -> &Values {
        if route == Route::Settings
            && self.state.section == Appearance
            && self.state.draft.validate(Appearance).is_ok()
        {
            &self.state.draft
        } else {
            self.applied()
        }
    }
    pub(crate) fn cancel_storage_picker(&mut self) {
        self.storage_picker_generation = self.storage_picker_generation.wrapping_add(1);
        self.storage_picker_pending = false;
    }

    pub fn applied(&self) -> &Values {
        &self.state.applied
    }
    pub(crate) fn smoke_category_focus(&self, index: usize) -> FocusHandle {
        assert_eq!(self.state.section, SECTIONS[index]);
        self.category_focus.get().expect("settings rendered")[index].clone()
    }
    pub(crate) fn smoke_select_category(&mut self, index: usize) -> bool {
        let Some(section) = SECTIONS.get(index) else {
            return false;
        };
        self.state.section = *section;
        self.sharing.open = *section == Mcp;
        true
    }
}

fn disclosure_body(t: &Tokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .px(px(space::SM))
        .py(px(space::MD))
        .border_t_1()
        .border_color(rgb(t.line))
}

pub(crate) use updates::check_if_due;
pub(crate) fn dispatch_update_notice_action(
    app: &mut JanusApp,
    action: crate::operation_notice::NoticeAction,
    cx: &mut Context<JanusApp>,
) -> bool {
    updates::dispatch_action(app, action, cx)
}
fn settings_notice(
    app: &mut JanusApp,
    kind: crate::operation_notice::NoticeKind,
    zh: &'static str,
    en_text: &'static str,
) {
    let en = app.language == AppLanguage::English;
    app.enqueue_notice(crate::operation_notice::Notice::new(
        kind,
        visual::word(en, "设置", "Settings"),
        visual::word(en, zh, en_text),
    ));
}
pub(crate) use visual::path_readout;

pub(crate) fn restart_update_available(app: &JanusApp) -> bool {
    app.preferences.updates.restart_available()
}

pub(crate) fn open_update(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    app.goto(Route::Settings);
    select(app, About, cx);
    app.preferences.update_info = true;
    app.preferences.about_scroll.scroll_to_item(0);
    cx.notify();
}

#[cfg(windows)]
pub(super) fn update_progress_visible(app: &JanusApp) -> bool {
    app.route == Route::Settings
        && app.preferences.state.section == About
        && app.preferences.update_info
}

fn choice(
    id: &'static str,
    title: &'static str,
    names: &[impl AsRef<str>],
    current: usize,
    cx: &mut Context<JanusApp>,
    set: impl Fn(&mut Preferences, usize) + 'static,
) -> AnyElement {
    let options = names
        .iter()
        .enumerate()
        .map(|(index, name)| (index, name.as_ref().to_owned()))
        .collect();
    // A common trailing edge keeps each settings group aligned. Cap the
    // column on narrow windows to leave room for the label and description.
    div()
        .w(px(if id == "ttl" {
            metrics::TTL_WIDTH
        } else {
            metrics::SELECT_WIDTH
        }))
        .max_w_full()
        .max_w(relative(0.52))
        .min_h(px(control::FORM))
        .flex()
        .items_center()
        .min_w_0()
        .child(super::choice::select(
            id,
            title,
            title,
            Some(current),
            options,
            move |app, index, _, _| {
                set(&mut app.preferences, index);
                app.preferences.state.note = None;
                if id == "update-channel" {
                    updates::option_failure_notice(app);
                }
            },
            cx,
        ))
        .into_any_element()
}

fn baud_options(current: u32) -> Vec<u32> {
    let mut rates = super::connect::BAUD_RATES.to_vec();
    if let Err(i) = rates.binary_search(&current) {
        rates.insert(i, current);
    }
    rates
}

fn change(
    id: &'static str,
    label: impl Into<SharedString>,
    cx: &mut Context<JanusApp>,
    f: impl Fn(&mut Values) + 'static,
) -> Button {
    regular_button(Button::new(id))
        .label(label)
        .neutral_outline()
        .on_click(cx.listener(move |this, _, _, cx| {
            let state = &mut this.preferences.state;
            f(&mut state.draft);
            state.note = None;
            cx.notify();
        }))
}
pub(crate) fn open_storage(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    app.goto(crate::Route::Settings);
    select(app, Storage, cx);
}
fn select(this: &mut JanusApp, section: Section, cx: &mut Context<JanusApp>) {
    if this.preferences.state.section != section {
        this.preferences.cancel_storage_picker();
    }
    this.preferences.state.section = section;
    this.preferences.state.note = None;
    cx.notify();
}
fn apply(this: &mut JanusApp, cx: &mut Context<JanusApp>, persist: bool) {
    let p = &mut this.preferences;
    if p.state.section == Appearance && p.edits.invalid() {
        return;
    }
    if p.state.section == Storage {
        p.cancel_storage_picker();
    }
    let dirty = p.state.dirty(p.state.section);
    let previous_main_sidebar = p.state.applied.main_sidebar_expanded;
    if p.commit(persist.then(storage::location)).is_err() {
        crate::runtime_log::emit(crate::runtime_log::Event::PreferencesFailed);
        let en = this.language == AppLanguage::English;
        let message = p.feedback(en).unwrap_or_else(|| {
            visual::word(en, "无法应用设置", "Couldn't apply settings").to_owned()
        });
        this.enqueue_notice(crate::operation_notice::Notice::new(
            crate::operation_notice::NoticeKind::Error,
            visual::word(en, "设置", "Settings"),
            message,
        ));
        cx.notify();
        return;
    }
    if p.state.section == Appearance {
        p.artwork.commit(&p.state.applied);
    }
    let s = &mut p.state;
    if !dirty {
        settings_notice(
            this,
            crate::operation_notice::NoticeKind::Success,
            "设置已保存",
            "Settings saved",
        );
        cx.notify();
        return;
    }
    let v = s.applied.clone();
    match s.section {
        Appearance => {
            this.rail
                .apply_default(previous_main_sidebar, v.main_sidebar_expanded);
            this.service.settings_mut().set_font_size(v.size);
            this.set_theme_mode(
                [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark][v.theme],
                cx,
            );
        }
        Language => this.set_language_choice(v.language(), cx),
        Storage => this.sync_storage(),
        _ => {}
    }
    let (zh, en_text) = if persist {
        ("设置已保存并应用", "Settings saved and applied")
    } else {
        (
            "已应用于当前进程，未写入磁盘",
            "Applied for this run. No settings saved.",
        )
    };
    settings_notice(
        this,
        crate::operation_notice::NoticeKind::Success,
        zh,
        en_text,
    );
    cx.notify();
}
fn choose_storage_root(this: &mut JanusApp, _window: &mut Window, cx: &mut Context<JanusApp>) {
    let prefs = &mut this.preferences;
    if prefs.storage_picker_pending || prefs.state.section != Storage {
        return;
    }
    prefs.storage_picker_generation = prefs.storage_picker_generation.wrapping_add(1);
    prefs.storage_picker_pending = true;
    let generation = prefs.storage_picker_generation;
    let draft_root = prefs.state.draft.path.clone();
    #[cfg(windows)]
    let picker = folder_open::pick_root(
        prefs.state.draft.storage_root(),
        folder_open::owner_window(_window),
        if this.language == janus_services::Language::English {
            "Choose storage root"
        } else {
            "选择存储根目录"
        },
    );
    #[cfg(not(windows))]
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
    });
    cx.notify();
    cx.spawn(async move |this, cx| {
        let picked = match picker.await {
            Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                let path = paths.remove(0);
                cx.background_spawn(async move {
                    if path.is_absolute() && path.is_dir() {
                        path.to_str().map(str::to_owned).map(Some).ok_or(())
                    } else {
                        Err(())
                    }
                })
                .await
            }
            Ok(Ok(None)) => Ok(None),
            _ => Err(()),
        };
        let _ = this.update(cx, |app, cx| {
            let prefs = &mut app.preferences;
            if !prefs.storage_picker_pending || prefs.storage_picker_generation != generation {
                return;
            }
            prefs.storage_picker_pending = false;
            if app.route == Route::Settings
                && prefs.state.section == Storage
                && prefs.state.draft.path == draft_root
            {
                match picked {
                    Ok(Some(path)) => {
                        prefs.state.draft.path = path;
                        prefs.state.note = None;
                    }
                    Ok(None) => {}
                    Err(()) => settings_notice(
                        app,
                        crate::operation_notice::NoticeKind::Error,
                        "无法选择目录。",
                        "Could not choose the folder.",
                    ),
                }
            }
            cx.notify();
        });
    })
    .detach();
}

fn note(t: &Tokens, s: impl Into<SharedString>) -> Div {
    let text: SharedString = s.into();
    div().text_sm().text_color(rgb(t.ink_muted)).child(text)
}
// GPUI builders allocate sizeable temporaries in an unoptimized Windows
// build. Keep the eight independent branches out of the shell's stack frame.
#[inline(never)]
fn render_section(f: impl FnOnce() -> Div) -> Div {
    f()
}

fn localized_feedback(message: &'static str, en: bool) -> &'static str {
    if !en {
        return message;
    }
    match message {
        "无法选择目录。" => "Could not choose the folder.",
        "无法打开目录。" => "Could not open the folder.",
        "已应用于当前进程，未写入磁盘。" => {
            "Applied for this run. No settings were saved."
        }
        "已保存生效设置。其他分类的草稿未提交。" => {
            "Saved applied settings. Drafts in other sections are unchanged."
        }
        "请检查主题、材质与字号（10–24 px）。" => {
            "Check the theme, material and font size (10–24 px)."
        }
        "请检查终端字号、字体与行尾。" => {
            "Check the terminal font size, font and line ending."
        }
        "连接参数无效，请检查速率与超时。" => {
            "Invalid connection parameters. Check the frame, speed and timeouts."
        }
        "实时窗口必须大于 0 秒。" => "The live window must be longer than 0 seconds.",
        "目录无效：使用 Documents 下的相对目录或绝对路径，不含 .. 和保留字符。" => {
            "Use a path under Documents or an absolute path, without '..' or reserved characters."
        }
        "至少预选一种记录格式。" => "Select at least one default recording format.",
        "显示行数和分段大小必须为正。" => {
            "Log line count and segment size must both be positive."
        }
        "只读分类。" => "This section is read-only.",
        "本页没有更改。" => "No changes in this section.",
        "配置损坏或不兼容。已保留原件；请先备份并移走原文件，再重新保存。" => {
            "Settings are corrupt or incompatible. Back up and move the original before saving."
        }
        "设置目录不可写或目标只读。未覆盖原件。" => {
            "The settings location is read-only. The original was not overwritten."
        }
        "已有更新的设置，请重启后核对再保存。" => {
            "Newer settings exist. Restart and review before saving."
        }
        "写入或同步失败，原设置和草稿已保留。" => {
            "Could not save or sync. The original settings and your draft were kept."
        }
        "未找到本地应用数据目录。" => "The local app data directory was not found.",
        "偏好值超出可用范围。" => "A preference is outside its allowed range.",
        "其他窗口正在保存，请稍后重试。" => {
            "Another window is saving. Try again shortly."
        }
        "设置文件不可读，已保留原件。" => {
            "The settings file cannot be read. The original is unchanged."
        }
        _ => message,
    }
}

impl Preferences {
    pub(crate) const CATEGORY_COUNT: usize = SECTIONS.len();

    pub(crate) fn tab_status(&self, locale: &str) -> String {
        let section = self.state.section;
        let en = locale == "en";
        let name = if section == About {
            visual::about_title(locale)
        } else {
            labels(locale, section.label_key())
        };
        if self.state.dirty(section) {
            format!(
                "{name} · {}",
                if en {
                    "Pending changes"
                } else {
                    "有未应用的更改"
                }
            )
        } else {
            format!("{} · {name}", if en { "Settings" } else { "设置" })
        }
    }
}

fn labels(locale: &str, key: &'static str) -> &'static str {
    match rust_i18n::t!(key, locale = locale) {
        std::borrow::Cow::Borrowed(label) => label,
        std::borrow::Cow::Owned(_) => "",
    }
}

pub fn render(
    context: &PageContext<'_>,
    viewport_width: Pixels,
    verify_bounds: bool,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let locale = context.locale();
    let l = move |key: &'static str| labels(locale, key);
    let t = &context.tokens;
    let prefs = context.preferences;
    let state = &prefs.state;
    let v = &state.draft;
    let section = state.section;
    // The page receives applied tokens; never blend draft opacity twice.
    let nav = visual::rail(locale, *t, prefs, viewport_width, cx);
    use crate::components::app_icon::IconId;
    let w = |zh, en| visual::word(locale == "en", zh, en);
    let mut body = Vec::new();
    let mut head = div().flex().items_center().justify_between().child(
        div()
            .text_size(gpui_kit::rems(22. / 14.))
            .font_weight(FontWeight::BOLD)
            .child(if section == About {
                visual::about_title(locale)
            } else {
                l(section.label_key())
            }),
    );
    #[cfg(windows)]
    if section == About && prefs.updates.restart_available() {
        // The fixed page header is outside the scrolling About content, so
        // this explicit restart action is reachable even with long disclosures.
        head = head.child(updates::quick_restart_button(locale, cx));
    }
    let editable = !matches!(section, About | Shortcuts | Mcp);
    if editable {
        head = head.child(
            div()
                .flex()
                .items_center()
                .child(
                    crate::components::app_icon::Icon::new(
                        crate::components::app_icon::IconId::Retry,
                    )
                    .size(px(metrics::RETRY_ICON)),
                )
                .child(
                    regular_button(Button::new("reset-section"))
                        .label(l("prefs_reset_this_section"))
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            let p = &mut this.preferences;
                            p.state.reset();
                            if p.state.section == Appearance {
                                p.artwork.cancel();
                                p.edits = Default::default();
                                artwork::restore_default(this, cx);
                                return;
                            }
                            if p.state.section == Storage {
                                p.cancel_storage_picker()
                            }
                            cx.notify();
                        })),
                ),
        );
    }
    macro_rules! options {
        ($field:ident,$icon:ident,$title:expr,$help:expr,[$($val:expr),+]) => {{
            body.push(visual::field(
                t, IconId::$icon, $title, $help,
                choice(stringify!($field), $title, &[$($val),+], v.$field, cx,
                    |p, i| p.state.draft.$field = i),
            ));
        }};
    }
    macro_rules! pair {
        ($field:ident,$icon:ident,$title:expr,$help:expr,$on:expr,$off:expr) => {{
            body.push(visual::field(
                t,
                IconId::$icon,
                $title,
                $help,
                choice(
                    stringify!($field),
                    $title,
                    &[$off, $on],
                    usize::from(v.$field),
                    cx,
                    |p, i| p.state.draft.$field = i == 1,
                ),
            ));
        }};
    }
    macro_rules! toggle {
        ($kind:ident,$field:ident,$icon:ident,$title:expr,$help:expr) => {
            body.push(toggle_field!($kind, $field, $icon, $title, $help, t, v, cx))
        };
    }
    macro_rules! step {
        ($field:ident,$icon:ident,$title:expr,$help:expr,$min:expr,$max:expr,$step:expr) => {{
            let a = change(concat!(stringify!($field), "-"), "−", cx, |d| {
                d.$field = d.$field.saturating_sub($step).max($min)
            })
            .min_w(px(control::FORM))
            .disabled(v.$field <= $min);
            let b = change(concat!(stringify!($field), "+"), "+", cx, |d| {
                d.$field = d.$field.saturating_add($step).min($max)
            })
            .min_w(px(control::FORM))
            .disabled(v.$field >= $max);
            body.push(visual::field(
                t,
                IconId::$icon,
                $title,
                $help,
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::SM))
                    .child(a)
                    .child(
                        div()
                            .min_w(gpui_kit::rems(4.))
                            .text_center()
                            .child(v.$field.to_string()),
                    )
                    .child(b),
            ));
        }};
    }
    let body = match section {
        Appearance => visual::appearance(prefs, *t, locale, cx),
        Language => visual::language(v, *t, locale, cx),
        Terminal => render_section(|| {
            options!(
                font,
                Terminal,
                l("prefs_monospace_font"),
                w(
                    "只用于收发记录和输入框。",
                    "Applies to the log and message input."
                ),
                ["Cascadia Mono", "Consolas", l("prefs_system_monospace")]
            );
            step!(
                terminal_size,
                Zoom,
                l("prefs_terminal_font_size_px"),
                w(
                    "独立于界面字号，范围10–24。",
                    "Separate from the interface font, 10–24 px."
                ),
                10,
                24,
                1
            );
            let font = body;
            body = Vec::new();
            let formats = [l("prefs_transport_default"), l("prefs_text"), "HEX"];
            let format_index = |value| {
                TerminalFormat::ALL
                    .iter()
                    .position(|format| *format == value)
                    .unwrap_or(0)
            };
            let rx_format = l("prefs_display_format");
            body.push(visual::field(
                t,
                IconId::Code,
                rx_format,
                "",
                choice(
                    "terminal-receive-format",
                    rx_format,
                    &formats,
                    format_index(v.receive_format_choice()),
                    cx,
                    |p, i| p.state.draft.set_receive_format(TerminalFormat::ALL[i]),
                ),
            ));
            let tx_format = l("prefs_default_send_format");
            body.push(visual::field(
                t,
                IconId::Send,
                tx_format,
                "",
                choice(
                    "terminal-send-format",
                    tx_format,
                    &formats,
                    format_index(v.send_format),
                    cx,
                    |p, i| p.state.draft.send_format = TerminalFormat::ALL[i],
                ),
            ));
            let encoding = l("prefs_terminal_encoding");
            let encoding_names = super::connect::TerminalEncoding::ALL;
            body.push(visual::field(
                t,
                IconId::Code,
                encoding,
                "",
                choice(
                    "terminal-default-encoding",
                    encoding,
                    &encoding_names.map(|value| value.label()),
                    encoding_names
                        .iter()
                        .position(|value| *value == v.terminal_encoding)
                        .unwrap_or(0),
                    cx,
                    move |p, i| p.state.draft.terminal_encoding = encoding_names[i],
                ),
            ));
            toggle!(Switch, ansi_colors, Palette, l("prefs_ansi_colors"), "");
            options!(
                ending,
                Send,
                l("prefs_text_send_line_ending"),
                w(
                    "发送文本时自动追加的字符。",
                    "Append these characters to outgoing text."
                ),
                ["LF", "CRLF", l("prefs_none"), "CR"]
            );
            toggle!(
                Switch,
                timestamp,
                Time,
                l("prefs_timestamps"),
                w(
                    "在记录前显示采集时间。",
                    "Show capture time before each entry."
                )
            );
            pair!(
                rx_only,
                History,
                l("prefs_log_scope"),
                w(
                    "筛选记录，不影响实际收发。",
                    "Filter the log without changing traffic."
                ),
                l("prefs_receive_only"),
                l("prefs_receive_and_send")
            );
            toggle!(
                Switch,
                wrap,
                Density,
                l("prefs_wrap_lines"),
                w(
                    "过长的行按窗口宽度折行。",
                    "Wrap long lines to fit the window."
                )
            );
            toggle!(
                Switch,
                scroll,
                Expand,
                l("prefs_auto_scroll"),
                w(
                    "新记录到达时跟随到末尾。",
                    "Follow the latest entry as it arrives."
                )
            );
            div()
                .flex()
                .flex_col()
                .gap(px(space::SM))
                .pb(px(space::LG))
                .child(visual::defaults_heading(
                    t,
                    IconId::Terminal,
                    w("字体与大小", "Font and size"),
                ))
                .child(visual::rows(t, font))
                .child(visual::defaults_heading(
                    t,
                    IconId::History,
                    l("prefs_log_and_input"),
                ))
                .child(visual::rows(t, body))
        }),
        Connection => render_section(|| {
            let rates = baud_options(v.baud);
            let names = rates.iter().map(u32::to_string).collect::<Vec<_>>();
            let title = l("prefs_uart_baud_rate");
            body.push(visual::field(
                t,
                IconId::Pulse,
                title,
                w(
                    "串口每秒传输的符号数。",
                    "Serial transfer rate in symbols per second.",
                ),
                choice(
                    "baud",
                    title,
                    &names,
                    rates.binary_search(&v.baud).unwrap(),
                    cx,
                    move |p, i| p.state.draft.baud = rates[i],
                ),
            ));
            let bits = l("data_bits");
            body.push(visual::field(
                t,
                IconId::Code,
                bits,
                w("每帧包含 5–8 个数据位。", "Use 5–8 data bits per frame."),
                choice(
                    "data_bits",
                    bits,
                    &["5", "6", "7", "8"],
                    usize::from(v.data_bits - 5),
                    cx,
                    |p, i| p.state.draft.set_data_bits(5 + i as u8),
                ),
            ));
            options!(
                parity,
                Hash,
                l("parity"),
                w(
                    "与设备的校验方式保持一致。",
                    "Match the parity used by the device."
                ),
                [l("parity_none"), l("parity_even"), l("parity_odd")]
            );
            let stop = l("stop_bits");
            body.push(visual::field(
                t,
                IconId::Time,
                stop,
                w("可选值取决于数据位。", "Options depend on the data bits."),
                choice("stop_bits", stop, v.stop_options(), v.stop, cx, |p, i| {
                    p.state.draft.stop = i
                }),
            ));
            options!(
                flow,
                Channels,
                l("prefs_flow_control"),
                w(
                    "按设备要求选择硬件或软件流控。",
                    "Use hardware or software flow control as needed."
                ),
                [l("prefs_none"), "RTS/CTS", "XON/XOFF"]
            );
            let serial = body;
            body = Vec::new();
            step!(
                ble,
                Ble,
                l("prefs_ble_scan_sec"),
                w(
                    "每次搜索设备的时长，1–60秒。",
                    "Scan for devices for 1–60 seconds."
                ),
                1,
                60,
                1
            );
            step!(
                tcp,
                Tcp,
                l("prefs_tcp_timeout_sec"),
                w(
                    "建立连接的等待时间，1–120秒。",
                    "Wait 1–120 seconds for a connection."
                ),
                1,
                120,
                1
            );
            step!(
                mqtt,
                Mqtt,
                l("prefs_mqtt_keep_alive_sec"),
                w("保活间隔，5–600秒。", "Keep-alive interval, 5–600 seconds."),
                5,
                600,
                5
            );
            div()
                .flex()
                .flex_col()
                .gap(px(space::SM))
                .pb(px(space::LG))
                .child(visual::defaults_heading(
                    t,
                    crate::components::app_icon::IconId::Uart,
                    l("prefs_new_serial"),
                ))
                .child(visual::rows(t, serial))
                .child(visual::defaults_heading(
                    t,
                    crate::components::app_icon::IconId::Connection,
                    l("prefs_new_other_connections"),
                ))
                .child(visual::rows(t, body))
        }),
        Plot => render_section(|| {
            pair!(
                header,
                Csv,
                l("prefs_csv_header"),
                w(
                    "用跳过说明后的第一行作为列名。",
                    "Use the first remaining row as column names."
                ),
                l("prefs_present"),
                l("prefs_none")
            );
            step!(
                skip,
                Queue,
                l("prefs_skip_rows"),
                w(
                    "从文件开头略过0–10,000行说明。",
                    "Ignore up to 10,000 leading metadata rows."
                ),
                0,
                10000,
                1
            );
            let csv = body;
            body = Vec::new();
            toggle!(
                Switch,
                stats,
                Pulse,
                l("prefs_show_statistics"),
                w(
                    "显示最小值、最大值、均值和差值。",
                    "Show minimum, maximum, mean and difference."
                )
            );
            pair!(
                linked,
                Zoom,
                l("prefs_x_viewports"),
                w(
                    "同步或独立缩放、平移各图。",
                    "Zoom and pan charts together or separately."
                ),
                l("prefs_linked"),
                l("prefs_independent")
            );
            step!(
                window,
                Time,
                l("prefs_live_window_sec"),
                w(
                    "实时图表的显示时长，1–3,600秒。",
                    "Show 1–3,600 seconds of live data."
                ),
                1,
                3600,
                1
            );
            div()
                .flex()
                .flex_col()
                .gap(px(space::SM))
                .pb(px(space::LG))
                .child(visual::defaults_heading(
                    t,
                    IconId::Csv,
                    w("CSV 导入", "CSV import"),
                ))
                .child(visual::rows(t, csv))
                .child(visual::defaults_heading(
                    t,
                    IconId::Plot,
                    w("图表显示", "Chart display"),
                ))
                .child(visual::rows(t, body))
        }),
        Storage => render_section(|| {
            let current_root = v.displayed_folder();
            body.push(visual::path_field(
                t,
                IconId::OpenFolder,
                w("存储根目录", "Storage root"),
                "",
                div()
                    .id("storage-root-path")
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(px(space::SM))
                    .min_w_0()
                    .child(path_readout(
                        t,
                        "storage-root",
                        Some(current_root),
                        locale == "en",
                        true,
                    ))
                    .child(
                        regular_button(Button::new("path"))
                            .label(w("选择", "Choose"))
                            .accessibility_label(w("选择存储根目录", "Choose storage root"))
                            .neutral_outline()
                            .disabled(prefs.storage_picker_pending)
                            .on_click(cx.listener(|this, _, window, cx| {
                                choose_storage_root(this, window, cx)
                            })),
                    ),
            ));
            let root = v.storage_root();
            let paths = [
                (
                    "data",
                    w("数据目录", "Data folder"),
                    root.as_ref().map(|root| root.join("data")),
                ),
                (
                    "log",
                    w("日志目录", "Log folder"),
                    root.as_ref().map(|root| root.join("log")),
                ),
                (
                    "app-log",
                    w("应用日志目录", "Application log folder"),
                    root.clone().map(crate::runtime_log::directory),
                ),
            ];
            for (id, title, path) in paths {
                let display = path
                    .as_deref()
                    .map(|path| path.to_string_lossy().into_owned());
                let mut value = div()
                    .id(format!("derived-storage-path-{id}"))
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(px(space::SM))
                    .min_w_0()
                    .child(path_readout(t, id, display, locale == "en", true));
                {
                    let label = w("打开", "Open");
                    let expected_root = v.path.clone();
                    value = value.child(
                        regular_button(Button::new(format!("open-{id}")))
                            .label(label)
                            .neutral_outline()
                            .disabled(path.is_none() || state.applied.path != v.path)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let Some(path) = path.clone() else { return };
                                let owner = folder_open::owner_window(window);
                                if this.preferences.state.applied.path != expected_root {
                                    return;
                                }
                                let original_root = expected_root.clone();
                                cx.spawn(async move |this, cx| {
                                    if cx
                                        .background_spawn(
                                            async move { folder_open::open(&path, owner) },
                                        )
                                        .await
                                        .is_err()
                                    {
                                        let _ = this.update(cx, |app, cx| {
                                            if app.preferences.state.section == Storage
                                                && app.preferences.state.applied.path
                                                    == original_root
                                            {
                                                settings_notice(
                                                    app,
                                                    crate::operation_notice::NoticeKind::Error,
                                                    "无法打开目录。",
                                                    "Could not open the folder.",
                                                );
                                                cx.notify();
                                            }
                                        });
                                    }
                                })
                                .detach();
                            })),
                    );
                }
                let warning = if id == "app-log"
                    && state.applied.app_log_level != crate::runtime_log::Level::Off
                    && crate::runtime_log::failed()
                {
                    w("应用日志无法写入。", "Cannot write application logs.")
                } else {
                    ""
                };
                body.push(visual::path_field(
                    t,
                    IconId::OpenFolder,
                    title,
                    warning,
                    value,
                ));
            }
            use crate::runtime_log::Level;
            let levels = Level::ALL.map(|level| level.label());
            let level_label = w("应用日志级别", "Application log level");
            let current_level = Level::ALL
                .iter()
                .position(|level| *level == v.app_log_level)
                .unwrap_or(3);
            body.push(visual::field(
                t,
                IconId::History,
                level_label,
                "",
                choice(
                    "app-log-level",
                    level_label,
                    &levels,
                    current_level,
                    cx,
                    |p, i| p.state.draft.app_log_level = Level::ALL[i],
                ),
            ));
            let locations = std::mem::take(&mut body);
            step!(
                lines,
                Density,
                l("prefs_display_budget_lines"),
                w(
                    "屏幕保留500–100,000行记录。",
                    "Keep 500–100,000 lines on screen."
                ),
                500,
                100000,
                500
            );
            step!(
                mib,
                Save,
                l("prefs_segment_size_mib"),
                w(
                    "单个录制分段的大小，16–1,024 MiB。",
                    "MiB per recording segment (16–1,024)."
                ),
                16,
                1024,
                16
            );
            let storage = body;
            body = Vec::new();
            toggle!(
                Checkbox,
                raw,
                Code,
                l("prefs_raw_binary"),
                w(
                    "按原始字节保存，便于后续解析。",
                    "Keep the original bytes for later decoding."
                )
            );
            toggle!(
                Checkbox,
                text,
                Language,
                l("prefs_utf_8_text"),
                w(
                    "生成便于阅读和检索的文本记录。",
                    "Write a readable, searchable text log."
                )
            );
            div()
                .flex()
                .flex_col()
                .gap(px(space::SM))
                .pb(px(space::LG))
                .child(visual::rows(t, locations))
                .child(visual::defaults_heading(
                    t,
                    IconId::OpenFolder,
                    w("记录与分段", "Recording and segments"),
                ))
                .child(visual::rows(t, storage))
                .child(visual::defaults_heading(
                    t,
                    IconId::Save,
                    w("预选录制格式", "Recording formats"),
                ))
                .child(visual::rows(t, body))
        }),
        Mcp => render_section(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(space::SM))
                .children((!context.mock()).then(|| crate::mcp_resident::panel(context, cx)))
                .children(context.mock().then(|| {
                    visual::group(t)
                        .py(px(space::MD))
                        .flex_shrink_0()
                        .child(sharing::panel(t, &prefs.sharing, locale == "en", cx))
                }))
                .when(cfg!(all(windows, feature = "mcp-local-dev")), |panel| {
                    #[cfg(all(windows, feature = "mcp-local-dev"))]
                    let panel = panel.children(prefs.mcp_local.enabled().then(|| {
                        visual::group(t).py(px(space::MD)).flex_shrink_0().child(
                            sharing::desktop::panel(t, &prefs.mcp_local, locale == "en", cx),
                        )
                    }));
                    panel
                })
        }),
        Shortcuts => render_section(|| shortcuts::reference(t, locale)),
        About => render_section(|| {
            let summary = diagnostic(&about_version(), std::env::consts::OS, context.mock());
            let (header, updates) = visual::about(prefs, *t, locale, summary, cx);
            div()
                .flex()
                .flex_col()
                .gap(px(space::SM))
                .pb(px(space::LG))
                .child(header.flex_none())
                .child(updates.flex_none())
                .child(visual::locations(prefs, *t, locale, cx).flex_none())
                .child(visual::third_party_card(prefs, *t, locale, cx).flex_none())
        }),
    };
    let contents = match section {
        About => body,
        _ => div().child(body),
    };
    let mut content = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(space::MD))
        .p(px(space::MD))
        .bg(crate::theme::glass::fill(
            *t,
            t.background,
            crate::theme::glass::Layer::Workspace,
        ))
        .rounded(crate::ui::design::corner::LG)
        .min_h_0()
        .child(head.flex_shrink_0())
        .when_some(prefs.restore_issue, |el, issue| {
            el.child(
                note(t, localized_feedback(issue, locale == "en"))
                    .text_color(rgb(t.warn))
                    .flex_shrink_0(),
            )
        })
        .child(
            contents
                .id(("settings-body", section as usize))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .when(section == About, |el| el.track_scroll(&prefs.about_scroll)),
        );
    if editable {
        let invalid = section == Appearance && prefs.edits.invalid();
        let loading = section == Appearance && prefs.artwork.pending;
        let dirty = state.dirty(section)
            || invalid
            || (section == Appearance && prefs.artwork.picked.is_some());
        let result = if invalid {
            Err(if locale == "en" {
                "Use 10–24 px, #RRGGBB or 0–100% frame overlay strength."
            } else {
                "字号限 10–24，颜色用 #RRGGBB，外框覆盖强度限 0–100 的整数。"
            })
        } else {
            state.draft.validate(section)
        };
        let warning = result.is_err();
        let message = result
            .err()
            .map(|value| localized_feedback(value, locale == "en").to_owned())
            .unwrap_or_default();
        content = content
            .child(
                div()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(rgb(t.line))
                    .pt(px(space::XS))
                    .child(note(t, message).when(warning, |el| el.text_color(rgb(t.warn)))),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .flex_wrap()
                    .flex_shrink_0()
                    .gap(px(space::SM))
                    .child(
                        regular_button(Button::new("discard"))
                            .label(l("prefs_discard_changes"))
                            .neutral_outline()
                            .disabled(!dirty && !loading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let p = &mut this.preferences;
                                p.state.discard();
                                if p.state.section == Appearance {
                                    p.artwork.cancel();
                                    p.edits = Default::default();
                                }
                                if p.state.section == Storage {
                                    p.cancel_storage_picker()
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        regular_button(Button::new("apply"))
                            .label(w("仅本次应用", "Apply for this run"))
                            .neutral_outline()
                            .disabled(loading || !dirty || result.is_err())
                            .on_click(cx.listener(|this, _, _, cx| apply(this, cx, false))),
                    )
                    .child(
                        regular_button(Button::new("save-prefs"))
                            .label(w("保存并应用", "Save and apply"))
                            .primary()
                            .disabled(prefs.memory_only || loading || result.is_err())
                            .on_click(cx.listener(|this, _, _, cx| apply(this, cx, true))),
                    ),
            );
    }
    let gutter = px(crate::ui::grid::Grid::new(
        f32::from(viewport_width),
        crate::ui::grid::Columns::Twelve,
    )
    .gutter());
    let rail_width = visual::rail_width(viewport_width);
    let layout = div()
        .flex()
        .gap(gutter)
        .items_stretch()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .child(
            div()
                .id("settings-rail-scroll")
                .w(rail_width)
                .role(Role::TabList)
                .aria_label(visual::word(
                    locale == "en",
                    "设置分类",
                    "Settings categories",
                ))
                .flex_shrink_0()
                .border_r_1()
                .border_color(rgb(t.line))
                .min_h_0()
                .overflow_y_scroll()
                .child(nav),
        )
        .child(content);
    if verify_bounds {
        layout
            .on_children_prepainted(move |children, window, _| {
                let [rail, detail] = children.as_slice() else {
                    panic!("settings grid must paint two regions");
                };
                let near =
                    |a: Pixels, b: Pixels| f32::from((a - b).abs()) * window.scale_factor() <= 1.01;
                assert!(
                    near(rail.size.width, rail_width),
                    "settings rail {:?} expected {rail_width:?}",
                    rail.size.width
                );
                assert!(
                    near(detail.left() - rail.right(), gutter),
                    "settings gutter drift"
                );
                assert!(
                    near(detail.right() - rail.left(), viewport_width),
                    "settings content overflows"
                );
            })
            .into_any_element()
    } else {
        layout.into_any_element()
    }
}

#[cfg(test)]
mod localization_tests {
    use super::{labels, localized_feedback};
    #[test]
    fn apply_feedback_follows_the_visible_settings_locale() {
        let status = "已应用于当前进程，未写入磁盘。";
        assert_eq!(localized_feedback(status, false), status);
        assert_eq!(
            localized_feedback(status, true),
            "Applied for this run. No settings were saved."
        );
        assert!(
            localized_feedback("连接参数无效，请检查速率与超时。", true)
                .starts_with("Invalid connection parameters.")
        );
    }

    #[test]
    fn about_version_falls_back_without_git_metadata() {
        assert_eq!(
            super::format_about_version("0.1.0", Some("837225e")),
            "v0.1.0-837225e"
        );
        assert_eq!(
            super::format_about_version("0.1.0", Some("bad hash")),
            "v0.1.0"
        );
        assert_eq!(super::format_about_version("0.1.0", None), "v0.1.0");
    }

    #[test]
    fn third_party_disclosures_reset_with_settings_route() {
        let mut prefs = super::Preferences::fixture();
        assert!(!prefs.component_info);
        assert!(prefs.expanded_library.is_none());
        prefs.component_info = true;
        prefs.expanded_library = Some(2);
        assert!(prefs.stage_scene("settings-about"));
        assert!(!prefs.component_info && !prefs.update_info && !prefs.summary);
        assert!(prefs.expanded_library.is_none());
    }

    #[test]
    fn diagnostics_clear_old_copy_status_and_do_not_change_settings() {
        let mut prefs = super::Preferences::default();
        assert!(prefs.stage_scene("settings-about"));
        let before = prefs.state.draft.clone();
        prefs.transfer = Some("old");
        prefs.toggle_diagnostics();
        assert!(prefs.summary);
        assert!(prefs.transfer.is_none());
        prefs.transfer = Some("copied");
        prefs.toggle_diagnostics();
        assert!(!prefs.summary);
        assert!(prefs.transfer.is_none());
        assert_eq!(prefs.state.section, super::About);
        assert_eq!(prefs.state.draft, before);
    }
    #[test]
    fn quick_language_tracks_only_clean_locale_and_discard_uses_live_choice() {
        use super::{AppLanguage::*, Language, Preferences};
        let mut p = Preferences::default();
        p.state.section = Language;
        let slash = p.state.draft.slash;
        p.state.draft.slash = !slash;
        p.sync_language(English);
        assert_eq!(p.state.draft.language(), English);
        assert_eq!(p.applied().language(), English);
        assert_eq!(p.state.draft.slash, !slash);
        assert_eq!(p.applied().slash, slash);
        p.state.draft.english = false;
        p.sync_language(English);
        assert_eq!(p.state.draft.language(), SimplifiedChinese);
        p.state.discard();
        assert_eq!(p.state.draft.language(), English);
        assert_eq!(p.state.draft.slash, slash);
        p.sync_language(SimplifiedChinese);
        assert_eq!(p.state.draft.language(), SimplifiedChinese);
        assert!(!p.state.dirty(Language));
    }

    #[test]
    fn header_theme_tracks_applied_but_preserves_other_drafts() {
        let mut p = super::Preferences::default();
        p.state.draft.opacity = 57;
        p.sync_theme_mode(super::ThemeMode::Dark);
        assert_eq!((p.state.draft.theme, p.state.applied.theme), (2, 2));
        assert_eq!(p.state.draft.opacity, 57);
        assert_eq!(p.state.applied.opacity, 100);
        p.state.draft.theme = 1;
        p.sync_theme_mode(super::ThemeMode::System);
        assert_eq!((p.state.draft.theme, p.state.applied.theme), (1, 0));
    }

    #[test]
    fn live_appearance_is_scoped_validated_and_reversible() {
        use super::{Appearance, Route, Terminal};
        let mut p = super::Preferences::default();
        let original = p.applied().clone();
        p.state.section = Appearance;
        p.state.draft.theme = 2;
        p.state.draft.custom_accent = Some(0x733abc);
        p.state.draft.opacity = 55;
        assert_eq!(p.appearance_for(Route::Settings), &p.state.draft);
        assert_eq!(p.applied(), &original);
        assert_eq!(p.appearance_for(Route::Home), &original);
        p.state.section = Terminal;
        assert_eq!(p.appearance_for(Route::Settings), &original);
        p.state.section = Appearance;
        assert_eq!(p.appearance_for(Route::Settings).opacity, 55);
        p.state.draft.accent = usize::MAX;
        assert_eq!(p.appearance_for(Route::Settings), &original);
        p.state.discard();
        assert_eq!(p.appearance_for(Route::Settings), &original);
    }

    #[test]
    fn capture_routes_share_inline_appearance_without_resetting_draft() {
        let mut prefs = super::Preferences::default();
        for (slug, section) in [
            "settings",
            "settings-language",
            "settings-terminal",
            "settings-serial",
            "settings-plot",
            "settings-data",
            "settings-mcp",
            "settings-shortcuts",
            "settings-about",
        ]
        .into_iter()
        .zip(super::SECTIONS)
        {
            assert!(prefs.stage_scene(slug));
            assert_eq!(prefs.state.section, section);
        }
        prefs.state.draft.custom_accent = Some(0x733abc);
        let applied = prefs.applied().clone();
        for scene in ["settings-custom", "settings"] {
            assert!(prefs.stage_scene(scene));
            assert_eq!(prefs.state.section, super::Appearance);
            assert_eq!(prefs.state.draft.custom_accent, Some(0x733abc));
            assert_eq!(prefs.applied(), &applied);
        }
        assert!(!prefs.stage_scene("settings-unknown"));
        assert_eq!(prefs.state.section, super::Appearance);
    }
    #[test]
    fn settings_has_both_locales_for_all_static_control_labels() {
        let source = include_str!("../../../../locales/zh-CN.yml");
        let english = include_str!("../../../../locales/en.yml");
        let keys = |source: &'static str| {
            source
                .lines()
                .filter_map(|line| {
                    let (key, _) = line.split_once(": ")?;
                    key.starts_with("prefs_").then_some(key)
                })
                .collect::<std::collections::BTreeSet<_>>()
        };
        let expected = keys(source);
        assert!(expected.len() >= 100);
        assert_eq!(expected, keys(english));
        for key in expected {
            for locale in ["zh-CN", "en"] {
                let label = labels(locale, key);
                assert!(
                    !label.is_empty() && label != "—" && label != key,
                    "{locale} {key}"
                );
            }
        }
    }

    #[test]
    fn baud_presets_include_the_existing_custom_rate_once() {
        let expected = crate::pages::connect::BAUD_RATES;
        for rate in expected {
            assert_eq!(super::baud_options(rate), expected);
        }
        let with_custom = super::baud_options(76_800);
        assert_eq!(with_custom.len(), expected.len() + 1);
        assert!(with_custom.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(with_custom.contains(&76_800));
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::{Appearance, Preferences, Terminal, Values, localized_feedback, storage};
    use std::fs;

    #[test]
    fn layout_defaults_roundtrip_and_restart_without_committing_other_sections() {
        use super::TerminalFormat;
        use crate::pages::connect::TerminalEncoding;

        let dir = std::env::temp_dir().join(format!(
            "janus-layout-defaults-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond(),
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("preferences-v1.json");
        let restart = || Preferences::restore(storage::read(&path));
        let mut p = restart();

        p.commit(Some(Ok(path.clone()))).unwrap();
        let old = fs::read_to_string(&path).unwrap();
        for field in [
            "main_sidebar_expanded",
            "device_sidebar_expanded",
            "receive_format",
            "send_format",
            "terminal_encoding",
            "ansi_colors",
        ] {
            assert!(!old.contains(field));
        }
        assert!(!restart().applied().main_sidebar_expanded);
        assert!(!restart().applied().device_sidebar_expanded);
        let mut old_values = serde_json::to_value(Values::default()).unwrap();
        old_values["hex"] = true.into();
        let legacy: Values = serde_json::from_value(old_values.clone()).unwrap();
        assert_eq!(legacy.receive_format_choice(), TerminalFormat::Hex);
        assert!(legacy.receive_format.is_default());
        old_values["unrelated_future_field"] = true.into();
        assert!(serde_json::from_value::<Values>(old_values).is_err());

        p.state.section = Appearance;
        p.state.draft.main_sidebar_expanded = true;
        p.state.draft.device_sidebar_expanded = true;
        p.state.draft.set_receive_format(TerminalFormat::Text);
        p.state.draft.send_format = TerminalFormat::Hex;
        p.state.draft.terminal_encoding = TerminalEncoding::Gbk;
        p.state.draft.ansi_colors = true;
        p.commit(None).unwrap();
        assert!(!restart().applied().main_sidebar_expanded);
        assert!(p.applied().main_sidebar_expanded);
        p.commit(Some(Ok(path.clone()))).unwrap();
        assert!(restart().applied().device_sidebar_expanded);
        assert!(restart().applied().receive_format.is_default());

        p.state.section = Terminal;
        p.commit(Some(Ok(path.clone()))).unwrap();
        let mut next = restart();
        assert!(next.applied().main_sidebar_expanded && next.applied().device_sidebar_expanded);
        assert_eq!(next.applied().receive_format, TerminalFormat::Text);
        assert_eq!(next.applied().send_format, TerminalFormat::Hex);
        assert_eq!(next.applied().terminal_encoding, TerminalEncoding::Gbk);
        assert!(next.applied().ansi_colors);

        next.state.section = Terminal;
        next.state.reset();
        next.commit(Some(Ok(path.clone()))).unwrap();
        assert_eq!(
            restart().applied().terminal_encoding,
            TerminalEncoding::Utf8
        );
        assert!(restart().applied().device_sidebar_expanded);
        fs::remove_file(&path).unwrap();
        fs::remove_file(path.with_extension("lock")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn toolbox_order_reloads_without_committing_unrelated_settings_draft() {
        let dir = std::env::temp_dir().join(format!(
            "janus-toolbox-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond(),
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("preferences-v1.json");
        let reopen = || Preferences::restore(storage::read(&path));
        let mut p = reopen();
        p.commit(Some(Ok(path.clone()))).unwrap();
        // A default v1 snapshot omits the new field and still loads.
        assert!(!fs::read_to_string(&path).unwrap().contains("toolbox_order"));
        assert!(reopen().applied().toolbox_order.iter().all(Vec::is_empty));
        p.state.section = Appearance;
        p.state.draft.size = 23;
        let main = vec!["timer".into(), "crc".into()];
        let demo = vec!["record".into(), "queue".into()];
        p.store_toolbox_order(0, main.clone(), Some(path.clone()))
            .unwrap();
        p.store_toolbox_order(2, demo.clone(), Some(path.clone()))
            .unwrap();
        let saved = reopen();
        assert_eq!(saved.applied().toolbox_order, [main, vec![], demo]);
        assert_eq!(saved.applied().size, Values::default().size);
        assert_eq!(p.state.draft.size, 23);
        assert!(p.state.dirty(Appearance));
        let snapshot = fs::read(&path).unwrap();
        let mut stale = Preferences::default();
        assert!(
            stale
                .store_toolbox_order(0, vec!["hex".into()], Some(path.clone()))
                .is_err()
        );
        assert!(stale.applied().toolbox_order[0].is_empty());
        assert_eq!(fs::read(&path).unwrap(), snapshot);
        fs::remove_file(&path).unwrap();
        fs::remove_file(path.with_extension("lock")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn rtt_delay_quick_save_is_revisioned_and_keeps_other_drafts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences-v1.json");
        let mut prefs = Preferences::default();
        prefs.state.draft.size = 20;
        prefs
            .store_rtt_reconnect_delay(2345, Some(path.clone()))
            .unwrap();
        let saved = storage::read(&path).unwrap().unwrap();
        assert_eq!(saved.values.rtt_reconnect_delay_ms, 2345);
        assert_eq!(saved.values.size, Values::default().size);
        assert_eq!(prefs.state.draft.size, 20);
        assert_eq!(prefs.state.draft.rtt_reconnect_delay_ms, 2345);
        assert!(
            prefs
                .store_rtt_reconnect_delay(60001, Some(path.clone()))
                .is_err()
        );
        assert_eq!(
            storage::read(&path)
                .unwrap()
                .unwrap()
                .values
                .rtt_reconnect_delay_ms,
            2345
        );
        let mut stale = Preferences::default();
        assert!(stale.store_rtt_reconnect_delay(500, Some(path)).is_err());
        assert_eq!(stale.applied().rtt_reconnect_delay_ms, 1500);
    }

    #[test]
    fn quick_language_restarts_only_after_explicit_save_without_other_drafts() {
        use super::{AppLanguage::*, Language};
        let dir = std::env::temp_dir().join(format!(
            "janus-lang-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("preferences-v1.json");
        let reopen = || Preferences::restore(storage::read(&path));
        let mut p = reopen();
        p.state.section = Language;
        p.state.draft.size = 23;
        p.sync_language(English);
        assert!(!p.state.dirty(Language));
        assert!(!path.exists());
        assert_eq!(reopen().applied().language(), SimplifiedChinese);
        p.commit(Some(Ok(path.clone()))).unwrap();
        assert_eq!(reopen().applied().language(), English);
        assert_eq!(reopen().applied().size, Values::default().size);
        assert_eq!(p.state.draft.size, 23);
        p.state.draft.english = false;
        p.commit(None).unwrap();
        p.sync_language(SimplifiedChinese);
        assert_eq!(p.applied().language(), SimplifiedChinese);
        assert_eq!(reopen().applied().language(), English);
        p.commit(Some(Ok(path.clone()))).unwrap();
        assert_eq!(reopen().applied().language(), SimplifiedChinese);
        assert_eq!(reopen().revision, 2);
        fs::remove_file(&path).unwrap();
        fs::remove_file(path.with_extension("lock")).unwrap();
        let mut fixture = Preferences::fixture();
        fixture.state.section = Language;
        fixture.state.draft.english = true;
        fixture.commit(Some(Ok(path.clone()))).unwrap();
        assert_eq!(fixture.applied().language(), English);
        assert!(!path.exists());
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn corrupt_startup_warning_survives_edits_until_explicit_recovery() {
        let dir = std::env::temp_dir().join(format!(
            "janus-restore-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("preferences-v1.json");
        let backup = path.with_extension("bak");
        assert!(
            Preferences::restore(storage::read(&path))
                .restore_issue
                .is_none()
        );
        fs::write(&path, b"{").unwrap();
        let mut prefs = Preferences::restore(storage::read(&path));
        let issue = prefs.restore_issue.unwrap();
        assert!(localized_feedback(issue, true).contains("Back up"));
        assert_eq!(prefs.state.applied, Values::default());
        prefs.state.section = Terminal;
        prefs.state.discard();
        prefs.state.section = Appearance;
        prefs.state.draft.size = 23;
        assert_eq!(prefs.commit(Some(Ok(path.clone()))), Err(issue));
        assert_eq!(
            prefs.feedback(false).unwrap(),
            "保存失败。未覆盖原件，草稿已保留。"
        );
        assert_eq!(
            prefs.feedback(true).unwrap(),
            "Save failed. Original not overwritten. Drafts kept."
        );
        prefs.state.section = super::Language;
        prefs.state.draft.english = true;
        assert_eq!(prefs.commit(Some(Ok(path.clone()))), Err(issue));
        assert!(!prefs.state.applied.english);
        assert!(prefs.feedback(false).unwrap().starts_with("保存失败"));
        prefs.state.section = Appearance;
        assert_eq!(prefs.state.draft.size, 23);
        assert_eq!(prefs.state.applied, Values::default());
        prefs.commit(None).unwrap();
        assert!(!prefs.feedback(true).unwrap().contains("failed"));
        assert_eq!(prefs.restore_issue, Some(issue));
        assert_eq!(fs::read(&path).unwrap(), b"{");
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))
            .unwrap();
        lock.try_lock().unwrap();
        assert!(prefs.commit(Some(Ok(path.clone()))).is_err());
        assert!(prefs.feedback(true).unwrap().contains("Another window"));
        assert!(prefs.feedback(false).unwrap().contains("稍后重试"));
        assert_eq!(prefs.restore_issue, Some(issue));
        drop(lock);
        fs::rename(&path, &backup).unwrap();
        prefs.commit(Some(Ok(path.clone()))).unwrap();
        assert!(prefs.state.dirty(super::Language));
        assert!(prefs.feedback(true).unwrap().starts_with("Saved"));
        assert_eq!(prefs.restore_issue, None);
        let reopened = Preferences::restore(storage::read(&path));
        assert_eq!(reopened.revision, 1);
        assert_eq!(reopened.state.applied.size, 23);
        assert_eq!(fs::read(&backup).unwrap(), b"{");
        for file in [path.with_extension("lock"), path, backup] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
}
