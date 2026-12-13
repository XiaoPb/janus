//! Shell focus targets are stable when the rail collapses or the tab list changes.
use crate::{JanusApp, Route};
use gpui_kit::*;
use std::collections::VecDeque;

pub(crate) struct ShellInput {
    pub shell: FocusHandle,
    pub tab: FocusHandle,
    pub toggle: FocusHandle,
    pub modules: [FocusHandle; 9],
    pub rail_list: ScrollHandle,
    pub instance_list: ScrollHandle,
    pub hint: Option<Route>,
    pub search_dialog: FocusHandle,
    pub search_cursor: usize,
    pub search_list: ScrollHandle,
    pub previous_focus: Option<FocusHandle>,
    pub recent: VecDeque<(Route, String)>,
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
        if route.is_device() && !label.is_empty() {
            self.recent.retain(|(r, s)| *r != route || s != label);
            self.recent.push_front((route, label.into()));
            self.recent.truncate(8);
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
    use super::{Route, module_target};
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
