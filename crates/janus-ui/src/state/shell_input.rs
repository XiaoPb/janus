//! Shell focus targets are stable when the rail collapses or the tab list changes.
use crate::{JanusApp, Route};
use gpui_kit::*;
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const RECENT_DEVICES: usize = 8;
const RECENT_FILES: usize = 4;
const HISTORY_LIMIT: u64 = 256 * 1024;
const HISTORY_FILE: &str = "recent-workspace-v1.json";
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RecentHistory {
    devices: VecDeque<(String, String)>,
    files: Vec<PathBuf>,
}

fn device_route(key: &str) -> Option<Route> {
    Route::ALL
        .into_iter()
        .find(|r| r.is_device() && r.key() == key)
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.len() <= 512 && !label.chars().any(char::is_control)
}

fn valid_file(path: &Path) -> bool {
    path.is_absolute() && path.to_str().is_some_and(|path| path.len() <= 8192)
}

impl RecentHistory {
    fn read(root: &Path) -> io::Result<Self> {
        let path = root.join(HISTORY_FILE);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
            Ok(m) if !m.is_file() || m.len() > HISTORY_LIMIT => {
                return Err(io::ErrorKind::InvalidData.into());
            }
            _ => {}
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(HISTORY_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > HISTORY_LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut history: Self = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if history.devices.len() > RECENT_DEVICES || history.files.len() > RECENT_FILES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        history
            .devices
            .retain(|(key, label)| device_route(key).is_some() && valid_label(label));
        history.files.retain(|path| valid_file(path));
        Ok(history)
    }

    fn write(&self, root: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        if bytes.len() as u64 > HISTORY_LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        fs::create_dir_all(root)?;
        let temporary = root.join(format!(
            ".{HISTORY_FILE}.{}.{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        let result = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        let result = result.and_then(|_| fs::rename(&temporary, root.join(HISTORY_FILE)));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}

fn promote<T: PartialEq>(list: &mut VecDeque<T>, value: T, limit: usize) -> bool {
    if list.front() == Some(&value) {
        return false;
    }
    list.retain(|item| item != &value);
    list.push_front(value);
    list.truncate(limit);
    true
}

pub(crate) struct ShellInput {
    pub shell: FocusHandle,
    pub tab: FocusHandle,
    pub toggle: FocusHandle,
    pub modules: [FocusHandle; Route::ALL.len()],
    pub rail_list: ScrollHandle,
    pub instance_list: ScrollHandle,
    pub hint: Option<Route>,
    pub search_dialog: FocusHandle,
    pub search_cursor: usize,
    pub search_list: ScrollHandle,
    pub previous_focus: Option<FocusHandle>,
    pub recent: VecDeque<(Route, String)>,
    pub recent_files: Vec<PathBuf>,
    history_root: Option<PathBuf>,
    observed_files: Vec<PathBuf>,
    active_history: VecDeque<(Route, String, u64)>,
}

impl ShellInput {
    pub fn new(window: &mut Window, cx: &mut Context<JanusApp>) -> Self {
        let modules = Route::ALL.map(|route| {
            let handle = cx.focus_handle();
            cx.on_focus(&handle, window, move |app, _, cx| {
                app.input.hint = Some(route);
                cx.notify();
            })
            .detach();
            cx.on_blur(&handle, window, move |app, _, cx| {
                if app.input.hint == Some(route) {
                    app.input.hint = None;
                    cx.notify();
                }
            })
            .detach();
            handle
        });
        Self {
            shell: cx.focus_handle().tab_stop(false),
            tab: cx.focus_handle(),
            toggle: cx.focus_handle(),
            modules,
            rail_list: ScrollHandle::new(),
            instance_list: ScrollHandle::new(),
            hint: None,
            search_dialog: cx.focus_handle(),
            search_cursor: 0,
            search_list: ScrollHandle::new(),
            previous_focus: None,
            recent: VecDeque::new(),
            recent_files: Vec::new(),
            history_root: None,
            observed_files: Vec::new(),
            active_history: VecDeque::new(),
        }
    }

    pub fn module(&self, route: Route) -> &FocusHandle {
        &self.modules[route as usize]
    }
    pub fn focus_module(
        &self,
        route: Route,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<JanusApp>,
    ) {
        if route != Route::Settings && (compact || route != Route::Home) {
            self.rail_list.scroll_to_item(
                route as usize - usize::from(!compact)
                    + usize::from(compact && route != Route::Home)
                    + usize::from(route as usize >= Route::Protocols as usize),
            );
        }
        self.module(route).focus(window, cx);
    }
    pub fn remember(&mut self, route: Route, label: &str) {
        if route.is_device()
            && valid_label(label)
            && promote(&mut self.recent, (route, label.into()), RECENT_DEVICES)
        {
            self.persist_history();
        }
    }

    pub fn load_history(&mut self, root: Option<PathBuf>) {
        self.history_root = root;
        let Some(history) = self
            .history_root
            .as_deref()
            .and_then(|root| RecentHistory::read(root).ok())
        else {
            return;
        };
        self.recent = history
            .devices
            .into_iter()
            .filter_map(|(key, label)| Some((device_route(&key)?, label)))
            .collect();
        self.recent_files = history.files;
    }

    pub fn is_latest_session(&self, route: Route, id: u64) -> bool {
        self.active_history
            .front()
            .is_some_and(|(r, _, active)| *r == route && *active == id)
    }

    pub fn remember_session(&mut self, route: Route, label: &str, id: u64) {
        if self
            .active_history
            .front()
            .is_some_and(|(r, s, active)| *r == route && s == label && *active == id)
        {
            return;
        }
        if !route.is_device() || !valid_label(label) || id == 0 {
            return;
        }
        self.active_history
            .retain(|(r, s, _)| *r != route || s != label);
        self.active_history.push_front((route, label.into(), id));
        self.active_history.truncate(RECENT_DEVICES);
        self.remember(route, label);
    }

    pub fn recent_session(&self, route: Route, label: &str) -> Option<u64> {
        self.active_history
            .iter()
            .find(|(r, s, _)| *r == route && s == label)
            .map(|(_, _, id)| *id)
    }

    pub fn update_recent_files(&mut self, paths: Vec<PathBuf>) {
        if paths == self.observed_files {
            return;
        }
        let mut merged = self.recent_files.clone();
        for path in paths
            .iter()
            .take(RECENT_FILES)
            .rev()
            .filter(|path| valid_file(path))
        {
            merged.retain(|item| item != path);
            merged.insert(0, path.clone());
        }
        merged.truncate(RECENT_FILES);
        self.observed_files = paths;
        if self.recent_files != merged {
            self.recent_files = merged;
            self.persist_history();
        }
    }

    fn persist_history(&self) {
        if let Some(root) = &self.history_root {
            let history = RecentHistory {
                devices: self
                    .recent
                    .iter()
                    .map(|(route, label)| (route.key().into(), label.clone()))
                    .collect(),
                files: self.recent_files.clone(),
            };
            let _ = history.write(root);
        }
    }
}

pub fn module_target(route: Route, key: &str) -> Option<Route> {
    let len = Route::ALL.len();
    let i = route as usize;
    Some(
        Route::ALL[match key {
            "up" => (i + len - 1) % len,
            "down" => (i + 1) % len,
            "home" => 0,
            "end" => len - 1,
            _ => return None,
        }],
    )
}

#[cfg(test)]
mod tests {
    use super::{HISTORY_FILE, RECENT_DEVICES, RecentHistory, Route, module_target, promote};
    use std::{fs, path::PathBuf};

    #[test]
    fn workspace_history_round_trips_only_local_shortcut_metadata() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("数据.csv");
        let mut history = RecentHistory::default();
        for (key, label) in [
            ("uart", "COM9"),
            ("ble", "BLE probe"),
            ("tcp", "Client 127.0.0.1:9999"),
            ("mqtt", "Broker"),
        ] {
            assert!(promote(
                &mut history.devices,
                (key.into(), label.into()),
                RECENT_DEVICES
            ));
        }
        assert!(!promote(
            &mut history.devices,
            ("mqtt".into(), "Broker".into()),
            RECENT_DEVICES
        ));
        history.files.push(file.clone());
        history.write(root.path()).unwrap();

        let mut reopened = RecentHistory::read(root.path()).unwrap();
        assert_eq!(reopened.devices, history.devices);
        assert_eq!(reopened.files, [file.clone()]);
        assert!(
            !file.exists(),
            "loading history does not open or create its paths"
        );
        assert!(promote(
            &mut reopened.devices,
            ("uart".into(), "COM9".into()),
            RECENT_DEVICES
        ));
        reopened.write(root.path()).unwrap();
        let reopened = RecentHistory::read(root.path()).unwrap();
        assert_eq!(reopened.devices.front().unwrap().1, "COM9");
        assert_eq!(reopened.devices.len(), 4);
    }

    #[test]
    fn invalid_recent_history_is_ignored_without_touching_user_paths() {
        let root = tempfile::tempdir().unwrap();
        let bad = RecentHistory {
            devices: [
                ("settings".into(), "debug".into()),
                ("tcp".into(), "control\r".into()),
            ]
            .into(),
            files: vec![PathBuf::from("relative.csv")],
        };
        bad.write(root.path()).unwrap();
        let history = RecentHistory::read(root.path()).unwrap();
        assert!(history.devices.is_empty() && history.files.is_empty());
        fs::write(root.path().join(HISTORY_FILE), b"{invalid").unwrap();
        assert!(RecentHistory::read(root.path()).is_err());
    }
    #[test]
    fn module_navigation_includes_home_and_settings_in_either_layout() {
        for (i, route) in Route::ALL.into_iter().enumerate() {
            assert_eq!(route as usize, i);
            assert_eq!(module_target(route, "end"), Some(Route::Settings));
            assert_eq!(module_target(route, "home"), Some(Route::Home));
            let next = module_target(route, "down").unwrap();
            assert_eq!(module_target(next, "up"), Some(route));
            assert_eq!(module_target(route, "enter"), None);
        }
    }
}
