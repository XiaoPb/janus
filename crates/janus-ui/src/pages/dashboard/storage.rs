use super::super::protocols::local_path;
use super::*;
use crate::{theme::glass, ui::design};
use gpui_kit::{
    AppContext, ScrollHandle,
    base::{Scrollbar, ScrollbarMode},
    component::{WindowExt as _, button::ButtonVariants as _},
};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
const LIMIT: usize = 512 * 1024;
const MAX_BOARDS: usize = 64;
#[derive(Default)]
struct Library {
    boards: Vec<(Board, Vec<u8>)>,
    damaged: bool,
}
pub(super) fn encode(b: &Board) -> Result<Vec<u8>, ()> {
    if !b.valid() {
        return Err(());
    }
    let bytes = serde_json::to_vec_pretty(b).map_err(|_| ())?;
    (bytes.len() <= LIMIT).then_some(bytes).ok_or(())
}
pub(super) fn decode(bytes: &[u8]) -> Result<Board, ()> {
    // Serde also accepts positional struct arrays. The interchange format is a
    // versioned object; deserialize directly so duplicate keys remain errors.
    if bytes.len() > LIMIT || bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
        return Err(());
    }
    let board = match serde_json::from_slice::<Board>(bytes) {
        Ok(b) => b,
        Err(_) => {
            let (protocol, cards) = fields::template::legacy(bytes)?;
            if cards.is_empty() {
                return Err(());
            }
            let mut b = Board::default();
            b.slots.push(Slot {
                id: 1,
                protocol,
                protocol_version: None,
                label: "A".into(),
                max_age_ms: None,
            });
            for c in cards {
                b.append(1, 1, &c);
            }
            b
        }
    };
    if !board.valid() {
        return Err(());
    }
    Ok(board)
}
fn plain(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return false;
        }
    }
    !m.file_type().is_symlink()
}
fn directory(root: &Path) -> Result<PathBuf, ()> {
    if !local_path(root) || !fs::symlink_metadata(root).is_ok_and(|m| m.is_dir() && plain(&m)) {
        return Err(());
    }
    let canonical = root.canonicalize().map_err(|_| ())?;
    local_path(&canonical).then_some(canonical).ok_or(())
}
fn json_path(path: &Path) -> bool {
    local_path(path)
        && path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        && path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| !s.contains(':'))
}
fn read(path: &Path) -> Result<Vec<u8>, ()> {
    if !json_path(path)
        || !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && plain(&m))
        || !local_path(&path.canonicalize().map_err(|_| ())?)
    {
        return Err(());
    }
    let file = fs::File::open(path).map_err(|_| ())?;
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && plain(&m) && m.len() <= LIMIT as u64)
    {
        return Err(());
    }
    let mut data = Vec::new();
    file.take(LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| ())?;
    (data.len() <= LIMIT).then_some(data).ok_or(())
}
fn path(root: &Path, id: Uuid) -> PathBuf {
    root.join(format!("{id}.json"))
}
// tempfile::reopen on Windows uses ReOpenFile on the original handle, not
// the directory entry. Compare a fresh path lookup to the still-live file.
#[cfg(windows)]
fn identity(file: &fs::File) -> Result<(u32, u32, u32), ()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: both the borrowed file and writable result outlive this call.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|_| ())?;
    if info.nNumberOfLinks != 1 || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0) {
        return Err(());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}
#[cfg(unix)]
fn identity(file: &fs::File) -> Result<(u64, u64), ()> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().map_err(|_| ())?;
    if meta.nlink() != 1 {
        return Err(());
    }
    Ok((meta.dev(), meta.ino()))
}
fn verify_entry(file: &fs::File, path: &Path) -> Result<(), ()> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && plain(&m)) {
        return Err(());
    }
    let observed = fs::File::open(path).map_err(|_| ())?;
    if identity(file)? != identity(&observed)? {
        return Err(());
    }
    Ok(())
}
// Save and export both publish in the target directory. Only a library
// update under the cooperating lock can supply an existing baseline.
fn publish(target: &Path, data: &[u8], previous: Option<&[u8]>) -> Result<(), ()> {
    publish_with(target, data, previous, |file, bytes| {
        file.write_all(bytes)?;
        file.sync_all()
    })
}
// Keep the staging barrier testable: a short write, disk-full error, or
// sync failure must not publish a temporary file or modify the predecessor.
fn publish_with(
    target: &Path,
    data: &[u8],
    previous: Option<&[u8]>,
    stage: impl FnOnce(&mut fs::File, &[u8]) -> std::io::Result<()>,
) -> Result<(), ()> {
    if !json_path(target) {
        return Err(());
    }
    let root = directory(target.parent().ok_or(())?)?;
    let target = root.join(target.file_name().ok_or(())?);
    let unchanged = || match previous {
        Some(p) => read(&target).is_ok_and(|bytes| bytes == p),
        None => {
            matches!(fs::symlink_metadata(&target),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        }
    };
    if !unchanged() {
        return Err(());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(&root).map_err(|_| ())?;
    stage(tmp.as_file_mut(), data).map_err(|_| ())?;
    if !unchanged() {
        return Err(());
    }
    verify_entry(tmp.as_file(), tmp.path())?;
    if previous.is_some() {
        tmp.persist(&target).map_err(|_| ())?;
    } else {
        tmp.persist_noclobber(&target).map_err(|_| ())?;
    }
    Ok(())
}
fn save(root: &Path, board: &Board, previous: Option<&[u8]>) -> Result<Vec<u8>, ()> {
    let data = encode(board)?;
    if !local_path(root) {
        return Err(());
    }
    fs::create_dir_all(root).map_err(|_| ())?;
    let root = directory(root)?;
    let target = path(&root, board.board_id);
    // Serialize additions as well as updates, so two windows cannot overfill the library.
    let lp = root.join("boards.lock");
    if fs::symlink_metadata(&lp).is_ok_and(|m| !m.is_file() || !plain(&m)) {
        return Err(());
    }
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lp)
        .map_err(|_| ())?;
    lock.try_lock().map_err(|_| ())?;
    verify_entry(&lock, &lp)?;
    if previous.is_none()
        && fs::read_dir(&root)
            .map_err(|_| ())?
            .filter(|e| {
                e.as_ref().map_or(true, |f| {
                    f.path()
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
                })
            })
            .take(MAX_BOARDS)
            .count()
            >= MAX_BOARDS
    {
        return Err(());
    }
    publish(&target, &data, previous)?;
    Ok(data)
}
fn library(root: &Path) -> Result<Library, ()> {
    if !local_path(root) {
        return Err(());
    }
    if matches!(fs::symlink_metadata(root),Err(e) if e.kind()==std::io::ErrorKind::NotFound) {
        return Ok(Library::default());
    }
    let root = directory(root)?;
    let mut result = Library::default();
    for file in fs::read_dir(&root).map_err(|_| ())? {
        let Ok(file) = file else {
            result.damaged = true;
            continue;
        };
        let entry = file.path();
        if entry
            .extension()
            .is_none_or(|s| !s.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        if result.boards.len() >= MAX_BOARDS {
            result.damaged = true;
            break;
        }
        if let Some(id) = entry
            .file_stem()
            .and_then(|x| x.to_str()?.parse::<Uuid>().ok())
            && entry == path(&root, id)
            && let Ok(bytes) = read(&entry)
            && let Ok(b) = decode(&bytes)
            && b.board_id == id
        {
            result.boards.push((b, bytes))
        } else {
            result.damaged = true
        }
    }
    result.boards.sort_by_key(|(b, _)| b.board_id);
    Ok(result)
}
// The request owns a snapshot. In particular Save As may not change the
// active UUID, history or the list of boards until publication succeeds.
enum SaveMode {
    Update,
    Branch {
        owner: Uuid,
        archived: Option<Board>,
    },
}
enum Selection {
    Cancelled,
    Exported,
    Imported(Board),
}

// Build the review from the same portable model that encode consumes. Never
// enrich it with device names, live values or the active connection.
fn review_lines(board: &Board, en: bool) -> Vec<String> {
    let tr = |zh, english| word(en, zh, english);
    let mut lines = vec![board.label(en)];
    for slot in &board.slots {
        let mut line = format!("S{} · {}", slot.id, slot.protocol);
        if !slot.label.is_empty() {
            line.push_str(" · ");
            line.push_str(&slot.label);
        }
        if let Some(ms) = slot.max_age_ms {
            line.push_str(&format!(" · {ms} ms"));
        }
        lines.push(line);
    }
    for (i, section) in board.sections.iter().enumerate() {
        let mut title = format!("{} {}", tr("分区", "Section"), i + 1);
        if !section.title.is_empty() {
            title.push_str(" · ");
            title.push_str(&section.title);
        }
        lines.push(title);
        if let Some(slot) = section.filter {
            lines.push(format!("{} · S{slot}", tr("筛选", "Filter")));
        }
        if let Some(rule) = &section.rule {
            let op = match rule.op {
                Comparison::Eq => "=",
                Comparison::Ge => "≥",
                Comparison::Le => "≤",
            };
            lines.push(format!(
                "{} · {} {op} {}",
                tr("筛选", "Filter"),
                rule.key.caption(),
                rule.value
            ));
        }
        for (n, widget) in board
            .widgets
            .iter()
            .filter(|w| w.section == section.id)
            .enumerate()
        {
            let mut title = format!("{} {}", tr("组件", "Widget"), n + 1);
            if !widget.title.is_empty() {
                title.push_str(" · ");
                title.push_str(&widget.title);
            }
            if let Some(panel) = widget.panel {
                title.push_str(&format!(" · S{}", panel.slot));
            }
            if let Some(slot) = widget.terminal_slot {
                title.push_str(&format!(" · S{slot}"));
            }
            lines.push(title);
            lines.extend(widget.series.iter().map(Line::caption));
        }
    }
    lines
}
pub(super) fn export_button(app: &JanusApp, cx: &Context<JanusApp>) -> Button {
    let en = app.language == Language::English;
    ui::regular_button(Button::new("board-out"))
        .label(word(en, "导出", "Export"))
        .disabled(app.dashboard.busy || app.dashboard.root.is_none())
        .on_click(cx.listener(|app, _, window, cx| {
            let w = &app.dashboard;
            if w.busy || w.root.is_none() {
                return;
            }
            let owner = w.doc.board_id;
            let revision = w.revision;
            let view = cx.weak_entity();
            let scroll = ScrollHandle::new();
            let snapshot = w.doc.clone();
            let origin = window.window_handle();
            window.open_dialog(cx, move |dialog, window, cx| {
                let (en, t, ready) = view
                    .read_with(cx, |a, _| {
                        let w = &a.dashboard;
                        let t = a
                            .preferences
                            .appearance_for(crate::Route::Dashboard)
                            .appearance_tokens(Tokens::for_theme(a.theme));
                        (
                            a.language == Language::English,
                            t,
                            !w.busy && w.doc.board_id == owner && w.revision == revision,
                        )
                    })
                    .unwrap_or((false, Tokens::LIGHT, false));
                let material = glass::Glass::overlay(window);
                let confirm = view.clone();
                let footer = material.scope(t, 0, || {
                    row()
                        .flex_wrap()
                        .justify_end()
                        .child(
                            ui::regular_button(Button::new("board-export-cancel"))
                                .label(word(en, "取消", "Cancel"))
                                .on_click(|_, win, cx| win.close_dialog(cx)),
                        )
                        .child(
                            ui::regular_button(Button::new("board-export-confirm"))
                                .primary()
                                .label(word(en, "导出", "Export"))
                                .disabled(!ready)
                                .on_click(move |_, win, cx| {
                                    if win.window_handle() != origin {
                                        return;
                                    }
                                    win.close_dialog(cx);
                                    let _ = confirm.update(cx, |app, cx| {
                                        let w = &mut app.dashboard;
                                        if w.doc.board_id == owner
                                            && w.revision == revision
                                            && !w.busy
                                        {
                                            w.choose(true, cx);
                                            cx.notify()
                                        }
                                    });
                                }),
                        )
                });
                let lines = review_lines(&snapshot, en);
                let scroll = scroll.clone();
                dialog
                    .title(word(en, "导出", "Export"))
                    .centered()
                    .width(
                        px(design::shell::CLOSE_DIALOG_WIDTH)
                            .min(window.viewport_size().width - px(space::PAGE)),
                    )
                    .bg(glass::control::overlay_fill(t, &material))
                    .text_color(rgb(t.ink))
                    .border_color(rgb(t.line))
                    .rounded(if material.enabled {
                        design::glass::PANEL_RADIUS
                    } else {
                        design::corner::LG
                    })
                    .content(move |content, win, _| {
                        let body = div()
                            .id("dashboard-export-lines")
                            .size_full()
                            .min_h_0()
                            .pr(px(space::MD))
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .children(lines.iter().cloned().map(|line| {
                                div()
                                    .w_full()
                                    .whitespace_normal()
                                    .py(px(space::XS))
                                    .child(line)
                            }));
                        content.child(
                            div()
                                .relative()
                                .min_w_0()
                                .h(win.viewport_size().height * 0.5)
                                .child(body)
                                .child(Scrollbar::vertical(&scroll).mode(ScrollbarMode::Always)),
                        )
                    })
                    .footer(footer)
            });
        }))
}
impl Workspace {
    // The saved-board library is also the user's template library. There is
    // one canonical persisted snapshot per UUID; a write failure must retain
    // the previous entry and not silently expose the failed draft as a template.
    fn remember_saved(&mut self, id: Uuid, bytes: Vec<u8>) {
        if let Ok(board) = decode(&bytes)
            && board.board_id == id
        {
            self.saved_names.insert(id, board.name);
        }
        self.saved.insert(id, bytes);
    }

    pub(super) fn saved_templates(&self, en: bool) -> Vec<(presets::Template, String)> {
        let mut entries = self
            .saved_names
            .iter()
            .map(|(id, name)| {
                let title = if name.is_empty() {
                    word(en, "仪表盘", "Dashboard").to_owned()
                } else {
                    name.clone()
                };
                (*id, title)
            })
            .collect::<Vec<_>>();
        entries.sort_by(|(a, an), (b, bn)| an.cmp(bn).then(a.cmp(b)));
        entries
            .iter()
            .map(|(id, title)| {
                let duplicate = entries.iter().filter(|(_, t)| t == title).count() > 1;
                let title = if duplicate {
                    format!("{} · {title}", &id.simple().to_string()[..8])
                } else {
                    title.clone()
                };
                (
                    presets::Template::Saved(*id),
                    format!("{} · {title}", word(en, "我的模板", "My template")),
                )
            })
            .collect()
    }

    pub(super) fn open_template(&mut self, template: presets::Template, en: bool) -> bool {
        if self.busy || self.recording.is_some() || self.others.len() >= MAX_BOARDS {
            return false;
        }
        let mut board = match template {
            presets::Template::BuiltIn(preset) => preset.board(en),
            presets::Template::GattLive(..) => return false,
            presets::Template::Saved(id) => {
                let Some(board) = self
                    .saved
                    .get(&id)
                    .and_then(|bytes| decode(bytes).ok())
                    .filter(|board| board.board_id == id)
                else {
                    self.error = Some(Problem::Invalid);
                    return false;
                };
                board
            }
        };
        // A template is a new draft: a fresh identity is never eligible to
        // resume the saved board's parked live assignments or overwrite it.
        loop {
            board.board_id = Uuid::new_v4();
            if board.board_id != self.doc.board_id
                && !self.saved.contains_key(&board.board_id)
                && !self
                    .others
                    .iter()
                    .any(|other| other.board_id == board.board_id)
            {
                break;
            }
        }
        if !self.open(board) {
            return false;
        }
        self.editing = true;
        self.left = true;
        true
    }

    pub(super) fn init_library(&mut self, root: Option<PathBuf>, cx: &mut Context<JanusApp>) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.focus = Some(cx.focus_handle());
        self.section = self.doc.sections[0].id;
        let Some(root) = root else { return };
        self.root = Some(root.clone());
        self.busy = true;
        cx.spawn(async move |app, cx| {
            let result = cx.background_spawn(async move { library(&root) }).await;
            let _ = app.update(cx, |a, cx| {
                let w = &mut a.dashboard;
                w.busy = false;
                match result {
                    Err(()) => w.failed = true,
                    Ok(library) => {
                        if library.damaged {
                            w.error = Some(Problem::Invalid)
                        }
                        for (b, bytes) in library.boards {
                            w.saved_names.insert(b.board_id, b.name.clone());
                            w.saved.insert(b.board_id, bytes);
                            w.others.push(b);
                        }
                    }
                }
                cx.notify()
            });
        })
        .detach();
    }
    pub(super) fn persist(&mut self, cx: &mut Context<JanusApp>) {
        self.persist_board(self.doc.clone(), cx)
    }
    pub(super) fn save_as(&mut self, cx: &mut Context<JanusApp>) {
        if self.busy || self.root.is_none() {
            return;
        }
        if self.others.len() >= MAX_BOARDS || self.saved.len() >= MAX_BOARDS {
            self.error = Some(Problem::Invalid);
            return;
        }
        let owner = self.doc.board_id;
        let Ok(archived) = self
            .saved
            .get(&owner)
            .map(|bytes| decode(bytes))
            .transpose()
        else {
            self.error = Some(Problem::Invalid);
            return;
        };
        let mut next = self.doc.clone();
        next.board_id = Uuid::new_v4();
        self.start_save(next, SaveMode::Branch { owner, archived }, cx)
    }
    pub(super) fn persist_board(&mut self, board: Board, cx: &mut Context<JanusApp>) {
        self.start_save(board, SaveMode::Update, cx)
    }
    fn start_save(&mut self, board: Board, mode: SaveMode, cx: &mut Context<JanusApp>) {
        if self.busy {
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let id = board.board_id;
        if id == self.doc.board_id {
            self.auto_at = None
        }
        let revision = self.revision;
        let previous = match &mode {
            SaveMode::Update => self.saved.get(&id).cloned(),
            SaveMode::Branch { .. } => None,
        };
        if previous.is_none() && self.saved.len() >= MAX_BOARDS {
            self.error = Some(Problem::Invalid);
            return;
        }
        self.busy = true;
        cx.spawn(async move |app, cx| {
            let result = cx
                .background_spawn(async move {
                    save(&root, &board, previous.as_deref()).map_err(|_| {
                        let target = path(&root, id);
                        if previous.is_some_and(|last| read(&target).ok() != Some(last)) {
                            Some(Problem::Conflict)
                        } else {
                            None
                        }
                    })
                })
                .await;
            let _ = app.update(cx, |a, cx| {
                a.dashboard.finish_save(id, revision, mode, result);
                cx.notify()
            });
        })
        .detach();
    }
    fn finish_save(
        &mut self,
        id: Uuid,
        revision: u64,
        mode: SaveMode,
        result: Result<Vec<u8>, Option<Problem>>,
    ) {
        self.busy = false;
        self.failed = result.is_err();
        self.error = None;
        match result {
            Ok(bytes) => {
                if let SaveMode::Branch { owner, archived } = mode {
                    if self.doc.board_id != owner || self.revision != revision {
                        // Keep a newer active draft intact even if the UI later
                        // allows switching or editing during a background save.
                        if let Ok(copy) = decode(&bytes) {
                            self.others.push(copy);
                        }
                        self.remember_saved(id, bytes);
                        return;
                    }
                    let preserves_original = archived.is_some();
                    self.detach_for_copy(archived.as_ref());
                    self.enlarged = None;
                    if let Some(old) = archived {
                        self.others.push(old)
                    }
                    self.doc.board_id = id;
                    self.archived_tab(owner, preserves_original);
                    self.undo.clear();
                    self.redo.clear();
                    self.revision += 1;
                    self.dirty = false;
                    self.auto_at = None;
                } else if self.revision == revision {
                    self.drafts.remove(&id);
                    if self.doc.board_id == id {
                        self.dirty = false;
                        self.auto_at = None;
                    }
                }
                self.remember_saved(id, bytes);
                if self.doc.board_id == id {
                    self.register_active_tab();
                }
            }
            Err(problem) => self.error = problem,
        }
    }
    fn saved_tab_close(
        &mut self,
        tab: u64,
        owner: Uuid,
        bytes: Vec<u8>,
        service: &janus_services::AppService,
    ) -> bool {
        if self.tab_board(tab) != Some(owner) {
            return false;
        }
        self.remember_saved(owner, bytes);
        if self.doc.board_id == owner {
            self.dirty = false;
            self.auto_at = None;
        }
        self.drafts.remove(&owner);
        self.queue.remove(&owner);
        self.finish_tab_close(tab, service, false)
    }

    pub(super) fn choose(&mut self, export: bool, cx: &mut Context<JanusApp>) {
        if self.busy || (!export && !self.can_switch_tabs()) {
            return;
        }
        let Some(dir) = crate::platform_paths::export_start_dir(None, || Some(".".into())) else {
            self.failed = true;
            return;
        };
        let write = export.then(|| cx.prompt_for_new_path(&dir, Some("dashboard.json")));
        let open = (!export).then(|| {
            cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            })
        });
        let b = self.doc.clone();
        let owner = b.board_id;
        self.busy = true;
        cx.spawn(async move |app, cx| {
            let result = if let Some(p) = write {
                match p.await {
                    Ok(Ok(Some(file))) => {
                        cx.background_spawn(async move {
                            publish(&file, &encode(&b)?, None)?;
                            Ok(Selection::Exported)
                        })
                        .await
                    }
                    Ok(Ok(None)) => Ok(Selection::Cancelled),
                    _ => Err(()),
                }
            } else if let Some(p) = open {
                match p.await {
                    Ok(Ok(Some(paths))) if paths.len() == 1 => {
                        cx.background_spawn(async move {
                            decode(&read(&paths[0])?).map(Selection::Imported)
                        })
                        .await
                    }
                    Ok(Ok(None)) => Ok(Selection::Cancelled),
                    _ => Err(()),
                }
            } else {
                Err(())
            };
            let _ = app.update(cx, |a, cx| {
                let w = &mut a.dashboard;
                w.busy = false;
                if w.doc.board_id == owner && !matches!(result, Ok(Selection::Cancelled)) {
                    w.failed = result.is_err();
                    w.error = (result.is_err() && !export).then_some(Problem::Invalid);
                    if let Ok(Selection::Imported(mut b)) = result {
                        b.board_id = Uuid::new_v4();
                        w.open(b);
                    }
                }
                cx.notify()
            });
        })
        .detach();
    }
}
impl JanusApp {
    pub(crate) fn request_dashboard_tab_close(
        &mut self,
        tab: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let w = &mut self.dashboard;
        if !w.can_switch_tabs() {
            return;
        }
        let Some(owner) = w.tab_board(tab) else {
            return;
        };
        if !w.board_dirty(owner) {
            w.finish_tab_close(tab, &self.service, false);
            return;
        }
        let Some(board) = w.board_by_id(owner).cloned() else {
            return;
        };
        let revision = w.revision;
        let previous = w.saved.get(&owner).cloned();
        let root = w.root.clone();
        let en = self.language == Language::English;
        let options = if root.is_some() {
            vec![
                word(en, "取消", "Cancel"),
                word(en, "保存", "Save"),
                word(en, "放弃修改", "Discard changes"),
            ]
        } else {
            vec![
                word(en, "取消", "Cancel"),
                word(en, "放弃修改", "Discard changes"),
            ]
        };
        w.asking = true;
        w.busy = true;
        let choice = window.prompt(
            crate::gpui::PromptLevel::Info,
            word(en, "仪表盘有未保存的修改", "Unsaved dashboard changes"),
            Some(&board.label(en)),
            &options,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = choice.await.ok();
            let result = if answer == Some(1) && root.is_some() {
                let root = root.unwrap();
                Some(
                    cx.background_spawn(async move { save(&root, &board, previous.as_deref()) })
                        .await,
                )
            } else {
                None
            };
            let _ = this.update(cx, |app, cx| {
                let w = &mut app.dashboard;
                w.busy = false;
                w.asking = false;
                if w.revision != revision || w.tab_board(tab) != Some(owner) {
                    cx.notify();
                    return;
                }
                match result {
                    Some(Ok(bytes)) => {
                        w.saved_tab_close(tab, owner, bytes, &app.service);
                    }
                    Some(Err(())) => w.failed = true,
                    None if answer == Some(options.len() - 1) => {
                        w.finish_tab_close(tab, &app.service, true);
                    }
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl JanusApp {
    pub(crate) fn guard_dashboard_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let w = &mut self.dashboard;
        if w.root.is_none() || w.allow_close || !w.has_unsaved() {
            return false;
        }
        if w.asking || w.busy {
            return true;
        }
        w.asking = true;
        let revision = w.revision;
        let en = self.language == Language::English;
        let parent = window.window_handle();
        let choice = window.prompt(
            crate::gpui::PromptLevel::Info,
            word(en, "仪表盘有未保存的更改", "Unsaved dashboard changes"),
            None,
            &[
                word(en, "取消", "Cancel"),
                word(en, "保存", "Save"),
                word(en, "放弃更改", "Discard changes"),
            ],
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = choice.await.ok();
            let request = this
                .update(cx, |app, cx| {
                    let w = &mut app.dashboard;
                    w.asking = false;
                    if !matches!(answer, Some(1 | 2)) || w.revision != revision || w.busy {
                        return None;
                    }
                    w.busy = true;
                    cx.notify();
                    let boards = std::iter::once(&w.doc)
                        .chain(&w.others)
                        .filter(|b| {
                            answer == Some(1)
                                && ((b.board_id == w.doc.board_id && w.dirty)
                                    || w.drafts.contains(&b.board_id))
                        })
                        .map(|b| (b.clone(), w.saved.get(&b.board_id).cloned()))
                        .collect::<Vec<_>>();
                    Some((w.root.clone()?, boards))
                })
                .ok()
                .flatten();
            let Some((root, boards)) = request else {
                return;
            };
            let results = cx
                .background_spawn(async move {
                    boards
                        .into_iter()
                        .map(|(d, previous)| (d.board_id, save(&root, &d, previous.as_deref())))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = cx.update(|cx| {
                parent.update(cx, |_, win, cx| {
                    let _ = this.update(cx, |app, cx| {
                        let w = &mut app.dashboard;
                        w.busy = false;
                        w.failed = false;
                        for (id, result) in results {
                            if let Ok(bytes) = result {
                                w.remember_saved(id, bytes);
                                if w.revision == revision {
                                    w.queue.remove(&id);
                                    w.drafts.remove(&id);
                                    if id == w.doc.board_id {
                                        w.dirty = false;
                                        w.auto_at = None
                                    }
                                }
                            } else {
                                w.failed = true
                            }
                        }
                        if w.failed || w.revision != revision {
                            app.goto(crate::Route::Dashboard);
                            cx.notify();
                            return;
                        }
                        // Re-enter the ordinary close path. In particular, never bypass
                        // factory cleanup or a resident MCP/tray prompt.
                        w.allow_close = true;
                        #[cfg(windows)]
                        let close = app.request_primary_close(win, cx);
                        #[cfg(not(windows))]
                        let close = !app.guard_factory_close(win, cx);
                        app.dashboard.allow_close = false;
                        if close {
                            win.remove_window()
                        } else {
                            cx.notify()
                        }
                    });
                })
            });
        })
        .detach();
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_covers_aliases_titles_every_trace_and_filter_without_changing_export() {
        let mut board=decode(br#"{"version":1,"protocol":"rpc","cards":[{"stream":{"rpc":7},"source":{"signal":"first"},"kind":"trend","span":8}]}"#).unwrap();
        board.name = "My dashboard".into();
        board.slots[0].label = "Bench A".into();
        board.sections[0].title = "测试".into();
        let w = &mut board.widgets[0];
        w.title = "Trace pair".into();
        w.series[0].unit = "m/s".into();
        let mut line = w.series[0].clone();
        line.field = fields::Source::Signal("second".into());
        line.unit = "Hz".into();
        w.series.push(line.clone());
        line.field = fields::Source::Signal("threshold".into());
        board.sections[0].rule = Some(Rule {
            key: line,
            op: Comparison::Ge,
            value: "23.5".into(),
        });
        let before = encode(&board).unwrap();
        for en in [false, true, false] {
            let text = review_lines(&board, en).join("\n");
            for item in [
                "My dashboard",
                "Bench A",
                "rpc",
                "测试",
                "Trace pair",
                "RPC 7 · first [m/s]",
                "RPC 7 · second [Hz]",
                "threshold [Hz] ≥ 23.5",
                word(en, "分区", "Section"),
                word(en, "组件", "Widget"),
                word(en, "筛选", "Filter"),
            ] {
                assert!(text.contains(item), "{item}");
            }
            assert!(!text.contains(&board.board_id.to_string()));
            assert_eq!(encode(&board).unwrap(), before);
        }
    }
    #[test]
    fn successful_saves_are_reusable_templates_and_failed_drafts_are_not() {
        use presets::{HealthPreset, Template};
        let directory = tempfile::tempdir().unwrap();
        let mut w = Workspace::default();
        let mut board = HealthPreset::Gh3036.board(true);
        board.name = "Bench".into();
        // Extra card setting proves this is a complete persisted snapshot,
        // not an approximation reconstructed from the built-in preset.
        board.widgets[0].appearance.color = Some(0x987654);
        board.widgets[0].appearance.opacity = Some(63);
        let id = board.board_id;
        assert!(w.saved_templates(true).is_empty());
        w.finish_save(id, w.revision, SaveMode::Update, Err(None));
        assert!(w.saved_templates(true).is_empty());
        let bytes = save(directory.path(), &board, None).unwrap();
        w.finish_save(id, w.revision, SaveMode::Update, Ok(bytes.clone()));
        assert_eq!(
            w.saved_templates(true),
            vec![(Template::Saved(id), "My template · Bench".into())]
        );
        let mut draft = board.clone();
        draft.name = "Unsaved rename".into();
        w.doc = draft.clone();
        w.dirty = true;
        w.finish_save(
            id,
            w.revision,
            SaveMode::Update,
            Err(Some(Problem::Conflict)),
        );
        assert_eq!(w.saved_templates(true)[0].1, "My template · Bench");
        assert!(w.open_template(Template::Saved(id), true));
        let clone_id = w.doc.board_id;
        assert_ne!(clone_id, id);
        assert!(w.editing && w.left && w.dirty);
        assert!(w.hub.slots.is_empty());
        assert_eq!(w.others, vec![draft.clone()]);
        let mut expected = board.clone();
        expected.board_id = clone_id;
        assert_eq!(w.doc, expected);
        assert!(!w.saved.contains_key(&clone_id));
        assert_eq!(w.saved[&id], bytes);

        // A successful rename updates one item rather than adding a duplicate.
        draft.name = "Renamed".into();
        let renewed = save(directory.path(), &draft, Some(&bytes)).unwrap();
        w.finish_save(id, w.revision, SaveMode::Update, Ok(renewed.clone()));
        assert_eq!(
            w.saved_templates(true),
            vec![(Template::Saved(id), "My template · Renamed".into())]
        );
        let mut restart = Workspace::default();
        for (b, bytes) in library(directory.path()).unwrap().boards {
            restart.remember_saved(b.board_id, bytes);
        }
        assert_eq!(restart.saved_templates(true), w.saved_templates(true));
        assert!(restart.open_template(Template::Saved(id), true));
        assert_ne!(restart.doc.board_id, id);
        let mut expected = draft.clone();
        expected.board_id = restart.doc.board_id;
        assert_eq!(restart.doc, expected);
        assert!(restart.hub.slots.is_empty());
        assert_eq!(restart.saved[&id], renewed);
    }

    #[test]
    fn dashboard_tab_save_close_persists_the_dirty_snapshot_and_reopens_unbound() {
        let service = janus_services::AppService::new();
        let dir = tempfile::tempdir().unwrap();
        let mut w = Workspace::default();
        let mut original = presets::HealthPreset::Gh3220.board(true);
        original.name = "Before".into();
        let owner = original.board_id;
        let bytes = save(dir.path(), &original, None).unwrap();
        w.remember_saved(owner, bytes.clone());
        assert!(w.open(original.clone()));
        let tab = w.shell_tabs(true).selected.unwrap();
        let mut draft = original.clone();
        draft.name = "After".into();
        assert!(w.commit(draft.clone()));
        // Cancellation/failure keeps the draft and original on disk.
        assert!(!w.finish_tab_close(tab, &service, false));
        assert_eq!(read(&path(dir.path(), owner)).unwrap(), bytes);
        // Save-and-close an inactive dirty tab; the active tab and its undo
        // state must remain intact.
        assert!(w.open(Board::default()));
        let other = w.doc.board_id;
        let other_tab = w.shell_tabs(true).selected.unwrap();
        assert!(!w.finish_tab_close(tab, &service, false));
        assert!(w.board_dirty(owner));
        let persisted = save(dir.path(), &draft, Some(&bytes)).unwrap();
        assert!(w.saved_tab_close(tab, owner, persisted, &service));
        assert_eq!(w.shell_tabs(true).items.len(), 1);
        assert_eq!(w.shell_tabs(true).selected, Some(other_tab));
        assert_eq!(w.doc.board_id, other);
        assert_eq!(
            decode(&read(&path(dir.path(), owner)).unwrap()).unwrap(),
            draft
        );
        w.focus_board(owner, &service);
        assert!(w.shell_tabs(true).selected.unwrap() > tab);
        assert_eq!(w.doc, draft);
        assert!(w.hub.slots.is_empty() && !w.dirty);
    }

    #[test]
    fn save_as_commits_history_and_identity_only_after_success() {
        let mut w = Workspace::default();
        let original = w.doc.clone();
        let owner = original.board_id;
        w.saved.insert(owner, encode(&original).unwrap());
        let mut draft = original.clone();
        draft.name = "draft".into();
        assert!(w.commit(draft.clone()));
        let revision = w.revision;
        let mode = || SaveMode::Branch {
            owner,
            archived: Some(original.clone()),
        };
        let mut copy = draft.clone();
        copy.board_id = Uuid::new_v4();
        let id = copy.board_id;
        let deadline = w.auto_at;
        w.busy = true;
        w.finish_save(id, revision, mode(), Err(None));
        assert!(w.failed && w.dirty && !w.busy);
        assert_eq!(w.doc, draft);
        assert_eq!(w.undo, std::slice::from_ref(&original));
        assert_eq!(w.auto_at, deadline);
        assert!(w.others.is_empty());
        assert_eq!(w.revision, revision);
        assert!(!w.saved.contains_key(&id));
        w.finish_save(id, revision, mode(), Ok(encode(&copy).unwrap()));
        assert_eq!(w.doc, copy);
        assert_eq!(w.others, std::slice::from_ref(&original));
        assert!(!w.has_unsaved() && w.undo.is_empty() && w.auto_at.is_none());
        assert_eq!(decode(&w.saved[&owner]).unwrap(), original);
        assert_eq!(decode(&w.saved[&id]).unwrap(), copy);
    }
    #[test]
    fn earlier_write_never_clears_a_newer_draft() {
        let mut w = Workspace::default();
        let earlier = w.doc.clone();
        let rev = w.revision;
        let mut newer = earlier.clone();
        newer.name = "new".into();
        assert!(w.commit(newer.clone()));
        let bytes = encode(&earlier).unwrap();
        w.finish_save(earlier.board_id, rev, SaveMode::Update, Ok(bytes.clone()));
        assert_eq!(w.saved[&earlier.board_id], bytes);
        assert!(w.dirty);
        assert_eq!(w.doc, newer);
        let mut copy = earlier.clone();
        copy.board_id = Uuid::new_v4();
        w.finish_save(
            copy.board_id,
            rev,
            SaveMode::Branch {
                owner: earlier.board_id,
                archived: None,
            },
            Ok(encode(&copy).unwrap()),
        );
        assert_eq!(w.others, vec![copy]);
        assert!(w.dirty);
        assert_eq!(w.doc, newer);
    }
    #[test]
    fn quoted_objects_only_and_nonempty_legacy_import() {
        let b = Board::default();
        let array = serde_json::json!([2, b.board_id, "", [], b.sections, []]);
        assert!(decode(&serde_json::to_vec(&array).unwrap()).is_err());
        assert!(decode(br#"{"version":1,"protocol":"rpc","cards":[]}"#).is_err());
    }
    #[test]
    fn verify_identity_not_only_contents_and_export_never_clobbers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bytes = encode(&Board::default()).unwrap();
        let p = root.join("export.JSON");
        publish(&p, &bytes, None).unwrap();
        let handle = fs::File::open(&p).unwrap();
        verify_entry(&handle, &p).unwrap();
        let q = root.join("different.json");
        fs::write(&q, &bytes).unwrap();
        assert!(verify_entry(&handle, &q).is_err());
        assert!(publish(&p, b"other", None).is_err());
        assert_eq!(read(&p).unwrap(), bytes);
        assert!(publish(&root.join("bad.ext"), &bytes, None).is_err());
        assert!(publish(&root.join("data:other.json"), &bytes, None).is_err());
        assert!(library(root).unwrap().damaged);
    }
    #[cfg(unix)]
    #[test]
    fn reject_linked_directory_lock_and_board() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let b = Board::default();
        let p = path(root, b.board_id);
        let original = root.join("original");
        let bytes = encode(&b).unwrap();
        fs::write(&original, &bytes).unwrap();
        symlink(&original, &p).unwrap();
        assert!(read(&p).is_err());
        assert!(save(root, &b, Some(&bytes)).is_err());
        let link = root.join("linked");
        symlink(root, &link).unwrap();
        assert!(library(&link).is_err());
        assert!(save(&link, &Board::default(), None).is_err());
        let other = tempfile::tempdir().unwrap();
        symlink(&original, other.path().join("boards.lock")).unwrap();
        assert!(save(other.path(), &Board::default(), None).is_err());
        assert_eq!(fs::read(original).unwrap(), bytes);
    }
    #[test]
    fn disk_full_after_partial_staging_preserves_original_and_retry_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let original = Board::default();
        let prior = save(root, &original, None).unwrap();
        let p = path(root, original.board_id);
        let mut draft = original.clone();
        draft.name = "Recovered draft".into();
        let next = encode(&draft).unwrap();
        let new_copy = root.join("copy.json");
        let fail = |file: &mut fs::File, bytes: &[u8]| {
            file.write_all(&bytes[..bytes.len() / 2])?;
            Err(std::io::ErrorKind::StorageFull.into())
        };
        assert!(publish_with(&p, &next, Some(&prior), fail).is_err());
        assert_eq!(read(&p).unwrap(), prior);
        assert!(publish_with(&new_copy, &next, None, fail).is_err());
        assert!(!new_copy.exists());
        // NamedTempFile cleanup must not leave a damaged visible layout or
        // abandoned staging entry; the lock file belongs to the library.
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
        assert_eq!(
            library(root).unwrap().boards,
            vec![(original, prior.clone())]
        );
        save(root, &draft, Some(&prior)).unwrap();
        assert_eq!(decode(&read(&p).unwrap()).unwrap(), draft);
    }
    #[test]
    fn failed_sync_and_late_conflict_never_publish_staged_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let original = Board::default();
        let prior = save(root, &original, None).unwrap();
        let p = path(root, original.board_id);
        let mut draft = original.clone();
        draft.name = "Draft".into();
        let next = encode(&draft).unwrap();
        assert!(
            publish_with(&p, &next, Some(&prior), |f, bytes| {
                f.write_all(bytes)?;
                Err(std::io::Error::other("simulated sync failure"))
            })
            .is_err()
        );
        assert_eq!(read(&p).unwrap(), prior);
        let mut external = original.clone();
        external.name = "Other window".into();
        let external = encode(&external).unwrap();
        assert!(
            publish_with(&p, &next, Some(&prior), |f, bytes| {
                f.write_all(bytes)?;
                f.sync_all()?;
                fs::write(&p, &external)
            })
            .is_err()
        );
        assert_eq!(read(&p).unwrap(), external);
    }
    #[test]
    fn corrupt_original_can_be_recovered_as_new_copy_without_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut board = Board::default();
        let prior = save(root, &board, None).unwrap();
        let old = path(root, board.board_id);
        fs::write(&old, b"{broken").unwrap();
        board.name = "Draft recovered to new UUID".into();
        assert!(save(root, &board, Some(&prior)).is_err());
        let id = board.board_id;
        board.board_id = Uuid::new_v4();
        let bytes = save(root, &board, None).unwrap();
        assert_ne!(id, board.board_id);
        assert_eq!(fs::read(&old).unwrap(), b"{broken");
        let library = library(root).unwrap();
        assert!(library.damaged);
        assert_eq!(library.boards, vec![(board, bytes)]);
    }
    #[test]
    fn conflicts_and_corruption_preserve_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = Board::default();
        let d = save(dir.path(), &b, None).unwrap();
        assert_eq!(decode(&d).unwrap(), b);
        b.name = "next".into();
        assert!(save(dir.path(), &b, None).is_err());
        save(dir.path(), &b, Some(&d)).unwrap();
        assert!(save(dir.path(), &b, Some(&d)).is_err());
        let p = path(dir.path(), b.board_id);
        fs::write(&p, b"{").unwrap();
        assert!(save(dir.path(), &b, Some(&d)).is_err());
        assert_eq!(fs::read(p).unwrap(), b"{");
        assert!(decode(&vec![0; LIMIT + 1]).is_err());
    }
    #[test]
    fn v1_rebinds_logically() {
        let b=decode(br#"{"version":1,"protocol":"rpc","cards":[{"stream":{"rpc":null},"source":{"signal":"x"},"kind":"trend","span":8}]}"#).unwrap();
        assert_eq!(b.widgets[0].rect.w, 8);
        assert_eq!(b.widgets[0].series[0].group, Channel::Rpc(None));
        assert!(b.slots[0].protocol_version.is_none());
    }
    #[test]
    fn damaged_sibling_does_not_hide_valid_boards_or_allow_overflow() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let b = Board::default();
        let bytes = save(root, &b, None).unwrap();
        let broken = root.join("broken.json");
        fs::write(&broken, b"{").unwrap();
        let library = library(root).unwrap();
        assert!(library.damaged);
        assert_eq!(library.boards, vec![(b.clone(), bytes.clone())]);
        for i in 2..MAX_BOARDS {
            fs::write(root.join(format!("{i}.json")), b"{}").unwrap()
        }
        assert!(save(root, &Board::default(), None).is_err());
        let mut next = b.clone();
        next.name = "Changed".to_owned();
        save(root, &next, Some(&bytes)).unwrap();
        assert_eq!(fs::read(broken).unwrap(), b"{");
    }
    #[test]
    fn locked_writer_and_untrusted_input_never_replace_existing_data() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut b = Board::default();
        let prior = save(root, &b, None).unwrap();
        let lock = fs::OpenOptions::new()
            .write(true)
            .read(true)
            .open(root.join("boards.lock"))
            .unwrap();
        lock.lock().unwrap();
        b.name = "other".into();
        assert!(save(root, &b, Some(&prior)).is_err());
        assert_eq!(fs::read(path(root, b.board_id)).unwrap(), prior);
        let json = String::from_utf8(prior).unwrap();
        for bad in [
            json.replacen('{', "{\"session_id\":3,", 1),
            json.replacen('{', "{\"version\":2,", 1),
            json.replace("\"version\": 2", "\"version\": 3"),
            json.replace("\"name\": \"\"", "\"name\": \"token=x\""),
        ] {
            assert!(decode(bad.as_bytes()).is_err(), "{bad}");
        }
    }
    #[test]
    fn migrated_widgets_round_trip_without_live_lease_or_device() {
        let fixtures = [
            ("latest", "signal"),
            ("table", "text"),
            ("stats", "signal"),
            ("gauge", "signal"),
            ("trend", "signal"),
            ("heatmap", "signal"),
            ("bits", "flag"),
        ];
        for (i, (kind, key)) in fixtures.iter().enumerate() {
            let span = [8, 12, 24][i % 3];
            let field = if *key == "flag" {
                serde_json::json!(0)
            } else {
                serde_json::json!("ch[0]")
            };
            let bytes=serde_json::to_vec(&serde_json::json!({"version":1,"protocol":"gh-rpc","cards":[{"stream":{"rpc":7},"source":{*key:field},"kind":kind,"span":span}]})).unwrap();
            let doc = decode(&bytes).unwrap();
            assert_eq!(doc.widgets[0].rect.w, span);
            let encoded = encode(&doc).unwrap();
            assert_eq!(decode(&encoded).unwrap(), doc);
            let text = std::str::from_utf8(&encoded).unwrap();
            for forbidden in [
                "session",
                "device_id",
                "generation",
                "route",
                "password",
                "raw_bytes",
                "snapshot",
                "run_id",
            ] {
                assert!(!text.contains(forbidden))
            }
        }
    }
}
