//! One bounded, scoped operation-notification channel. Producers publish once
//! when an operation settles; renderers never synthesize events from error text.
use crate::{
    JanusApp, Language, Route,
    ui::{
        Tokens,
        design::{corner, space},
        regular_button,
    },
};
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt,
        button::{Button, ButtonVariants as _},
        live_region::LiveRegion,
        notification::{Notification, NotificationDelivery},
    },
    *,
};
use janus_core::diagnostic::DiagnosticId;
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

pub(crate) const TTL: Duration = Duration::from_secs(5);
const PENDING_LIMIT: usize = 32;
const SEEN_LIMIT: usize = 512;
const TEXT_LIMIT: usize = 4096;
const ACTIVE_NORMAL: usize = 5;
const ACTIVE_LIMIT: usize = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NoticeKind {
    Info,
    Success,
    Warn,
    Error,
    Update,
}
impl NoticeKind {
    fn important(self) -> bool {
        matches!(self, Self::Warn | Self::Error)
    }
    fn caption_color(self, t: Tokens, material: &crate::theme::glass::Glass) -> u32 {
        let preferred = self.color(t);
        let base = if material.enabled {
            // Bound both gradient stops against the worst backing for this palette.
            let panel = crate::ui::mix_rgb(
                t.surface,
                t.accent_soft,
                u32::from(material.rim.min(100)) / 5,
            );
            let backing = if crate::ui::luminance(t.ink) > 0.5 {
                0xffffff
            } else {
                0
            };
            let alpha = crate::theme::glass::ControlSurfaces::new(
                true,
                true,
                material.component_transparency,
            )
            .popup_alpha();
            crate::ui::composite(backing, panel, alpha)
        } else {
            t.background
        };
        (0..=20)
            .map(|step| crate::ui::mix_rgb(preferred, t.ink, step * 5))
            .find(|&candidate| crate::ui::contrast(candidate, base) >= 4.5)
            .unwrap_or(t.ink)
    }

    fn color(self, t: Tokens) -> u32 {
        match self {
            Self::Info | Self::Update => t.accent,
            Self::Success => t.ok,
            Self::Warn => t.warn,
            Self::Error => t.danger,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NoticeScope {
    Primary,
    Window(AnyWindowHandle),
    Tab(Route, u64),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum NoticeKey {
    UpdateReady(u64, String, u64),
    Incident(DiagnosticId),
    Unique(String),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum NoticeAction {
    OpenUpdate,
    RestartUpdate {
        generation: u64,
        tag: String,
        attempt_id: u64,
    },
}
#[derive(Clone, Debug)]
pub(crate) struct Notice {
    kind: NoticeKind,
    caption: String,
    detail: String,
    scope: NoticeScope,
    key: Option<NoticeKey>,
    action: Option<NoticeAction>,
    english: Option<bool>,
    /// Number of original messages represented, retained through regrouping.
    weight: usize,
}
fn terminal_incident(text: &str) -> Option<DiagnosticId> {
    let text = text.trim_end();
    let raw = text
        .rsplit_once(" [J")
        .and_then(|(_, id)| id.strip_suffix(']'))
        .or_else(|| text.strip_prefix("[J").and_then(|id| id.strip_suffix(']')))?;
    let (process, sequence) = raw.split_once('-')?;
    if process.is_empty()
        || sequence.is_empty()
        || !process.bytes().all(|x| x.is_ascii_digit())
        || !sequence.bytes().all(|x| x.is_ascii_digit())
    {
        return None;
    }
    let id = DiagnosticId::from_parts(process.parse().ok()?, sequence.parse().ok()?)?;
    (id.to_string() == format!("J{raw}")).then_some(id)
}
fn bounded(s: String) -> String {
    if s.chars().count() <= TEXT_LIMIT {
        return s;
    }
    let tail = terminal_incident(&s).map(|id| format!(" [{id}]"));
    let mut text = s
        .chars()
        .take(TEXT_LIMIT.saturating_sub(1 + tail.as_ref().map_or(0, String::len)))
        .collect::<String>();
    text.push('…');
    if let Some(tail) = tail {
        text.push_str(&tail);
    }
    text
}
impl Notice {
    pub(crate) fn new(
        kind: NoticeKind,
        caption: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            caption: bounded(caption.into()),
            detail: bounded(detail.into()),
            scope: NoticeScope::Primary,
            key: None,
            action: None,
            english: None,
            weight: 1,
        }
    }
    pub(crate) fn scope(mut self, scope: NoticeScope) -> Self {
        self.scope = scope;
        self
    }
    pub(crate) fn key(mut self, key: NoticeKey) -> Self {
        self.key = Some(key);
        self
    }
    pub(crate) fn incident(mut self, id: DiagnosticId) -> Self {
        // A producer may already have composed the same diagnostic suffix.
        let suffix = id.to_string();
        if !self.detail.contains(&suffix) {
            self.detail.push_str(&format!(" [{suffix}]"));
        }
        if self.key.is_none() {
            self.key = Some(NoticeKey::Incident(id));
        }
        self
    }
    /// Recover an already formatted, terminal diagnostic receipt from legacy
    /// UI projections. Embedded text and noncanonical IDs never become keys.
    pub(crate) fn dedup_displayed_incident(mut self) -> Self {
        if self.key.is_none() {
            if let Some(id) = terminal_incident(&self.detail) {
                self.key = Some(NoticeKey::Incident(id));
            }
        }
        self
    }
    pub(crate) fn action(mut self, action: NoticeAction) -> Self {
        self.action = Some(action);
        self
    }
    pub(crate) fn language(mut self, en: bool) -> Self {
        self.english = Some(en);
        self
    }
    fn sticky(&self) -> bool {
        matches!(&self.key, Some(NoticeKey::UpdateReady(..)))
            && matches!(&self.action, Some(NoticeAction::RestartUpdate { .. }))
    }
}
#[derive(Default)]
pub(crate) struct NoticeQueue {
    pending: VecDeque<Notice>,
    seen: VecDeque<NoticeKey>,
    displayed: Vec<(NoticeKey, AnyWindowHandle, usize)>,
    removed: Vec<(AnyWindowHandle, usize)>,
    dismissed: VecDeque<NoticeKey>,
    overflow: usize,
}
impl NoticeQueue {
    fn enqueue(&mut self, notice: Notice) {
        if notice.key.as_ref().is_some_and(|k| self.seen.contains(k)) {
            return;
        }
        if self.pending.len() >= PENDING_LIMIT {
            let evict = self
                .pending
                .iter()
                .position(|n| {
                    !n.sticky()
                        && matches!(
                            n.kind,
                            NoticeKind::Info | NoticeKind::Success | NoticeKind::Update
                        )
                })
                .or_else(|| {
                    if notice.kind.important() || notice.sticky() {
                        self.pending.iter().position(|n| !n.sticky())
                    } else {
                        None
                    }
                });
            // Do not discard a verified ready action to make room for an
            // ordinary background message. Retain overflow visibility.
            if let Some(i) = evict {
                let evicted = self.pending.remove(i).expect("selected pending item");
                self.overflow = self.overflow.saturating_add(evicted.weight);
            } else {
                self.overflow = self.overflow.saturating_add(notice.weight);
                return;
            }
        }
        if let Some(key) = notice.key.clone() {
            if self.seen.len() == SEEN_LIMIT {
                self.seen.pop_front();
            }
            self.seen.push_back(key);
        }
        if notice.sticky() {
            self.pending.push_front(notice);
        } else {
            self.pending.push_back(notice);
        }
    }
    fn requeue(&mut self, notice: Notice) {
        // This exact key was already registered on original admission.
        // Reuse the same priority and capacity rule without re-deduplication.
        if self.pending.len() >= PENDING_LIMIT {
            let evict = self
                .pending
                .iter()
                .position(|n| !n.sticky() && !n.kind.important())
                .or_else(|| {
                    if notice.sticky() || notice.kind.important() {
                        self.pending.iter().position(|n| !n.sticky())
                    } else {
                        None
                    }
                });
            if let Some(i) = evict {
                let evicted = self.pending.remove(i).expect("selected pending item");
                self.overflow = self.overflow.saturating_add(evicted.weight);
            } else {
                self.overflow = self.overflow.saturating_add(notice.weight);
                return;
            }
        }
        if notice.sticky() {
            self.pending.push_front(notice);
        } else {
            self.pending.push_back(notice);
        }
    }
    fn dismiss(&mut self, key: &NoticeKey) {
        if !self.dismissed.contains(key) {
            if self.dismissed.len() == SEEN_LIMIT {
                self.dismissed.pop_front();
            }
            self.dismissed.push_back(key.clone());
        }
        self.pending.retain(|n| n.key.as_ref() != Some(key));
        if let Some(i) = self.displayed.iter().position(|(k, _, _)| k == key) {
            let (_, window, id) = self.displayed.swap_remove(i);
            self.removed.push((window, id));
        }
    }
    fn closed(&mut self, key: &NoticeKey, id: usize) {
        self.displayed.retain(|(k, _, n)| k != key || *n != id);
    }
    fn track(&mut self, key: NoticeKey, handle: AnyWindowHandle, id: usize) {
        // Keep the bookkeeping bounded, even if a native window disappears
        // without invoking the notification's close callback.
        if self.displayed.len() >= PENDING_LIMIT * 2 {
            // Ready is an explicit user-action receipt; never evict it merely
            // because unrelated windows generated ordinary operation errors.
            let Some(index) = self
                .displayed
                .iter()
                .position(|(key, _, _)| !matches!(key, NoticeKey::UpdateReady(..)))
            else {
                return;
            };
            let (_, window, id) = self.displayed.remove(index);
            self.removed.push((window, id));
            self.overflow = self.overflow.saturating_add(1);
        }
        self.displayed.push((key, handle, id));
    }
}
struct OperationToast;
static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
fn next_id() -> usize {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ShowResult {
    Shown,
    Grouped,
    Deferred,
    Unavailable,
}
struct Grouped {
    count: usize,
    en: bool,
    tokens: Tokens,
    owner: Option<WeakEntity<JanusApp>>,
}
#[derive(Default)]
struct WindowGroups(std::collections::HashMap<WindowId, Grouped>);
impl Global for WindowGroups {}
fn grouped_notice(count: usize, en: bool) -> Notice {
    let (caption, detail) = if en {
        (
            "Additional notifications",
            format!("{count} messages were grouped. Check the application log for details."),
        )
    } else {
        (
            "更多通知",
            format!("已合并 {count} 条消息，详情请查看应用日志。"),
        )
    };
    let mut notice = Notice::new(NoticeKind::Warn, caption, detail);
    notice.weight = count.max(1);
    notice
}
fn group_window(
    window: &mut Window,
    cx: &mut App,
    tokens: Tokens,
    en: bool,
    owner: Option<WeakEntity<JanusApp>>,
    weight: usize,
) {
    if !cx.has_global::<WindowGroups>() {
        cx.set_global(WindowGroups::default());
    }
    let handle = window.window_handle();
    let id = handle.window_id();
    if let Some(entry) = cx.global_mut::<WindowGroups>().0.get_mut(&id) {
        entry.count = entry.count.saturating_add(weight);
        if owner.is_some() {
            entry.owner = owner;
        }
        return;
    }
    cx.global_mut::<WindowGroups>().0.insert(
        id,
        Grouped {
            count: weight,
            en,
            tokens,
            owner,
        },
    );
    // One bounded counter and one task per overflowing window, not one
    // timer or notification per missed message.
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(TTL).await;
            let complete = cx.update(|cx| {
                if !cx.has_global::<WindowGroups>() {
                    return true;
                }
                let Some(entry) = cx.global_mut::<WindowGroups>().0.remove(&id) else {
                    return true;
                };
                #[cfg(windows)]
                if entry
                    .owner
                    .as_ref()
                    .and_then(|owner| owner.update(cx, |app, _| app.mcp_window.hidden()).ok())
                    .unwrap_or(false)
                {
                    cx.global_mut::<WindowGroups>().0.insert(id, entry);
                    return false;
                }
                let displayed = handle
                    .update(cx, |_, w, cx| {
                        if w.root::<gpui_kit::base::Root>().flatten().is_none() {
                            return ShowResult::Unavailable;
                        }
                        if w.notifications(cx).len() >= ACTIVE_NORMAL {
                            return ShowResult::Deferred;
                        }
                        show_inner(
                            grouped_notice(entry.count, entry.en),
                            entry.tokens,
                            entry.en,
                            entry.owner.clone(),
                            next_id(),
                            w,
                            cx,
                        )
                    })
                    .unwrap_or(ShowResult::Unavailable);
                match displayed {
                    ShowResult::Deferred => {
                        cx.global_mut::<WindowGroups>().0.insert(id, entry);
                        false
                    }
                    ShowResult::Unavailable => {
                        if let Some(owner) = entry.owner {
                            let _ = owner.update(cx, |app, cx| {
                                app.enqueue_notice(grouped_notice(entry.count, entry.en));
                                cx.notify();
                            });
                        }
                        true
                    }
                    _ => true,
                }
            });
            if complete {
                break;
            }
        }
    })
    .detach();
}

/// Direct notices on the actual originating window.
pub(crate) fn show(notice: Notice, t: Tokens, window: &mut Window, cx: &mut App) {
    let en = notice.english.unwrap_or_else(|| {
        !notice
            .caption
            .chars()
            .chain(notice.detail.chars())
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
    });
    let _ = show_inner(notice, t, en, None, next_id(), window, cx);
}

fn show_inner(
    notice: Notice,
    t: Tokens,
    en: bool,
    owner: Option<WeakEntity<JanusApp>>,
    id: usize,
    window: &mut Window,
    cx: &mut App,
) -> ShowResult {
    // Every shipped Janus window is opened through Kit Root. Offscreen raw
    // test views are not notification hosts; never panic or report them shown.
    if window.root::<gpui_kit::base::Root>().flatten().is_none() {
        return ShowResult::Unavailable;
    }
    let limit = if notice.sticky() {
        ACTIVE_LIMIT
    } else {
        ACTIVE_NORMAL
    };
    if window.notifications(cx).len() >= limit {
        if notice.sticky() {
            return ShowResult::Deferred;
        }
        group_window(window, cx, t, en, owner, notice.weight);
        return ShowResult::Grouped;
    }
    let sticky = notice.sticky();
    let kind = notice.kind;
    let caption = notice.caption;
    let detail = notice.detail;
    let copied = format!("{caption}\n{detail}");
    let copy_needed = matches!(notice.key.as_ref(), Some(NoticeKey::Incident(_)))
        || copied.chars().count() > 160
        || terminal_incident(&detail).is_some();
    // Queued notices belong to an app. Direct window notices (for example
    // RTT validation) have no owner and use the current Kit palette instead.
    let source = owner.clone();
    let palette = move |cx: &App| {
        if let Some(app) = source.as_ref().and_then(|weak| weak.upgrade()) {
            return app.read(cx).ui_tokens();
        }
        let theme = cx.theme();
        let mut tokens = if !theme.is_dark() {
            Tokens::LIGHT
        } else if theme.colors.list == Hsla::from(rgb(Tokens::DARK_GRAY.surface)) {
            Tokens::DARK_GRAY
        } else {
            Tokens::DARK
        };
        tokens.accent = u32::from(theme.primary.to_rgb()) >> 8;
        tokens.accent_soft = u32::from(theme.selection.to_rgb()) >> 8;
        tokens.line = u32::from(theme.border.to_rgb()) >> 8;
        tokens
    };
    let content_palette = palette.clone();
    let mut toast = Notification::new()
        .id1::<OperationToast>(id)
        .delivery(NotificationDelivery::InApp)
        .placement(Anchor::BottomRight)
        .autohide(false)
        .content(move |toast, window, cx| {
            let t = content_palette(cx);
            let material = crate::theme::glass::Glass::overlay(window);
            let color = kind.caption_color(t, &material);
            let header = if material.enabled {
                rgba(0)
            } else {
                rgb(t.background)
            };
            // Kit invokes the content builder before applying the outer style.
            // Keep the same entity, scroll position, action and expiry timer.
            *toast.style() = StyleRefinement::default()
                .p_0()
                .border_color(rgb(t.line))
                .bg(crate::theme::glass::control::overlay_fill(t, &material))
                .rounded(if material.enabled {
                    crate::ui::design::glass::GROUP_RADIUS
                } else {
                    corner::LG
                })
                .overflow_hidden();
            let region = LiveRegion::new(("operation-notice-detail", id), detail.clone());
            div()
                .id(("operation-notice", id))
                .role(if matches!(kind, NoticeKind::Error | NoticeKind::Warn) {
                    Role::Alert
                } else {
                    Role::Status
                })
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .px(px(space::MD))
                        .pr(px(space::XL + space::SM))
                        .py(px(space::SM))
                        .border_b_1()
                        .border_color(rgb(t.line))
                        .bg(header)
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color))
                        .child(caption.clone()),
                )
                .child(
                    div()
                        .id(("operation-notice-scroll", id))
                        .max_h(px(crate::ui::design::shell::NOTICE_BODY_MAX))
                        .overflow_y_scroll()
                        .child(
                            if matches!(kind, NoticeKind::Error | NoticeKind::Warn) {
                                region.assertive()
                            } else {
                                region
                            }
                            .p(px(space::MD))
                            .whitespace_normal()
                            .text_sm()
                            .text_color(rgb(t.ink)),
                        ),
                )
                .into_any_element()
        });
    let expiry_owner = owner.clone().zip(notice.key.clone());
    if let (Some(owner), Some(key)) = (owner.clone(), notice.key.clone()) {
        toast = toast.on_close(move |_, cx| {
            let _ = owner.update(cx, |app, _| app.operation_notices.closed(&key, id));
        });
    }
    if let (Some(owner), Some(action)) = (owner, notice.action) {
        let label = match (&action, en) {
            (NoticeAction::OpenUpdate, true) => "View update",
            (NoticeAction::OpenUpdate, false) => "查看更新",
            (NoticeAction::RestartUpdate { .. }, true) => "Restart to update",
            (NoticeAction::RestartUpdate { .. }, false) => "重启更新",
        };
        toast = toast.action(move |_, window, cx| {
            let owner = owner.clone();
            let action = action.clone();
            crate::theme::glass::Glass::overlay(window)
                .scope(palette(cx), 0, || {
                    regular_button(Button::new(format!("operation-notice-action-{id}")))
                })
                .label(label)
                .primary()
                .on_click(move |_, window, cx| {
                    let remove = owner
                        .update(cx, |app, cx| {
                            crate::pages::settings::dispatch_update_notice_action(
                                app,
                                action.clone(),
                                cx,
                            )
                        })
                        .unwrap_or(true);
                    if remove {
                        window.remove_notification1::<OperationToast>(id, cx);
                    }
                })
        });
    } else if copy_needed {
        let label = if en { "Copy" } else { "复制" };
        toast = toast.action(move |_, window, cx| {
            let copied = copied.clone();
            crate::theme::glass::Glass::overlay(window)
                .scope(palette(cx), 0, || {
                    regular_button(Button::new(format!("operation-notice-copy-{id}")))
                })
                .label(label)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                })
        });
    }
    window.push_notification(toast, cx);
    if !sticky {
        let handle = window.window_handle();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(TTL).await;
            cx.update(|cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    if window.root::<gpui_kit::base::Root>().flatten().is_some() {
                        window.remove_notification1::<OperationToast>(id, cx);
                    }
                });
                if let Some((owner, key)) = expiry_owner {
                    let _ = owner.update(cx, |app, _| app.operation_notices.closed(&key, id));
                }
            });
        })
        .detach();
    }
    ShowResult::Shown
}

impl JanusApp {
    pub(crate) fn enqueue_notice(&mut self, notice: Notice) {
        self.operation_notices.enqueue(notice);
    }
    pub(crate) fn dismiss_notice(&mut self, key: &NoticeKey) {
        self.operation_notices.dismiss(key);
    }
    /// Called by the existing UI pump, never by a renderer. Defer the actual
    /// WindowState mutation until the originating entity update has ended.
    pub(crate) fn flush_operation_notices(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if self.mcp_window.hidden() {
            return;
        }
        let en = self.language == Language::English;
        let windows = cx.windows();
        self.operation_notices
            .displayed
            .retain(|(_, window, _)| windows.contains(window));
        let count = std::mem::take(&mut self.operation_notices.overflow);
        let primary = self.primary_notice_window();
        let removed = std::mem::take(&mut self.operation_notices.removed);
        let mut pending = std::mem::take(&mut self.operation_notices.pending);
        if pending.is_empty() && removed.is_empty() && count == 0 {
            return;
        }
        let owner = cx.weak_entity();
        let t = self.ui_tokens();
        let mut batch = Vec::with_capacity(pending.len() + usize::from(count != 0));
        while let Some(notice) = pending.pop_front() {
            let handle = match notice.scope {
                NoticeScope::Primary => primary,
                NoticeScope::Window(handle) => handle,
                NoticeScope::Tab(route, id) => self.session_action_window(route, id),
            };
            batch.push((handle, notice, next_id()));
        }
        if count != 0 {
            batch.push((primary, grouped_notice(count, en), next_id()));
        }
        cx.defer(move |cx| {
            for (handle, id) in removed {
                let _ = handle.update(cx, |_, window, cx| {
                    if window.root::<gpui_kit::base::Root>().flatten().is_some() {
                        window.remove_notification1::<OperationToast>(id, cx);
                    }
                });
            }
            for (wanted, notice, id) in batch {
                let valid = owner
                    .update(cx, |app, _| {
                        if notice
                            .key
                            .as_ref()
                            .is_some_and(|key| app.operation_notices.dismissed.contains(key))
                        {
                            return false;
                        }
                        #[cfg(windows)]
                        if app.mcp_window.hidden() {
                            // Tray became hidden after scheduling. Keep this exact
                            // item once without registering its dedup key again.
                            app.operation_notices.requeue(notice.clone());
                            return false;
                        }
                        true
                    })
                    .unwrap_or(false);
                if !valid {
                    continue;
                }

                // The caller may have closed the child while the callback was
                // deferred. Fall back only to this Janus owner's primary.
                let mut target = wanted;
                let key = notice.key.clone();
                let owner_for_toast = owner.clone();
                let mut displayed = wanted
                    .update(cx, |_, w, cx| {
                        show_inner(
                            notice.clone(),
                            t,
                            en,
                            Some(owner_for_toast.clone()),
                            id,
                            w,
                            cx,
                        )
                    })
                    .unwrap_or(ShowResult::Unavailable);
                if displayed == ShowResult::Unavailable && wanted != primary {
                    target = primary;
                    displayed = primary
                        .update(cx, |_, w, cx| {
                            show_inner(notice.clone(), t, en, Some(owner_for_toast), id, w, cx)
                        })
                        .unwrap_or(ShowResult::Unavailable);
                }
                if displayed == ShowResult::Deferred {
                    let _ = owner.update(cx, |app, _| app.operation_notices.requeue(notice));
                } else if displayed == ShowResult::Shown {
                    if let Some(key) = key {
                        let _ =
                            owner.update(cx, |app, _| app.operation_notices.track(key, target, id));
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn toast_caption_survives_opposite_backing_at_maximum_transparency() {
        use crate::ui::{composite, contrast, mix_rgb};
        let material = crate::theme::glass::Glass {
            enabled: true,
            rim: 100,
            component_transparency: 100,
            ..Default::default()
        };
        let mut prefs = crate::pages::settings::Values::default();
        for base in [Tokens::LIGHT, Tokens::DARK, Tokens::DARK_GRAY] {
            for swatch in 0..10 {
                prefs.accent = swatch;
                let t = base.with_appearance(prefs.manual_accent_rgb(), false);
                let alpha =
                    crate::theme::glass::ControlSurfaces::new(true, true, 100).popup_alpha();
                for kind in [
                    NoticeKind::Info,
                    NoticeKind::Update,
                    NoticeKind::Success,
                    NoticeKind::Warn,
                    NoticeKind::Error,
                ] {
                    let fg = kind.caption_color(t, &material);
                    for backing in [0, 0xffffff] {
                        for bg in [
                            composite(backing, t.surface, 247),
                            composite(backing, mix_rgb(t.surface, t.accent_soft, 20), alpha),
                        ] {
                            assert!(contrast(fg, bg) >= 4.5);
                        }
                    }
                }
            }
        }
    }

    #[::core::prelude::v1::test]
    fn same_operation_is_once_but_independent_failures_survive_and_queue_is_bounded() {
        let mut q = NoticeQueue::default();
        let notice =
            || Notice::new(NoticeKind::Error, "x", "y").key(NoticeKey::Unique("epoch-1".into()));
        q.enqueue(notice());
        q.enqueue(notice());
        assert_eq!(q.pending.len(), 1);
        q.enqueue(
            Notice::new(NoticeKind::Error, "x", "y").key(NoticeKey::Unique("epoch-2".into())),
        );
        assert_eq!(q.pending.len(), 2);
        let ready = NoticeKey::UpdateReady(1, "v1".into(), 1);
        q.enqueue(
            Notice::new(NoticeKind::Update, "ready", "verified")
                .key(ready.clone())
                .action(NoticeAction::RestartUpdate {
                    generation: 1,
                    tag: "v1".into(),
                    attempt_id: 1,
                }),
        );
        for _ in 0..100 {
            q.enqueue(Notice::new(NoticeKind::Warn, "x", "y"));
        }
        assert_eq!(q.pending.len(), PENDING_LIMIT);
        assert!(q.overflow > 0);
        assert!(q.pending.iter().any(|n| n.key.as_ref() == Some(&ready)));
        q.dismiss(&ready);
        assert!(!q.pending.iter().any(|n| n.key.as_ref() == Some(&ready)));
        let mut full = NoticeQueue::default();
        for _ in 0..PENDING_LIMIT {
            full.enqueue(Notice::new(NoticeKind::Error, "x", "y"));
        }
        full.requeue(
            Notice::new(NoticeKind::Update, "ready", "verified")
                .key(ready.clone())
                .action(NoticeAction::RestartUpdate {
                    generation: 1,
                    tag: "v1".into(),
                    attempt_id: 1,
                }),
        );
        assert_eq!(full.pending.len(), PENDING_LIMIT);
        assert_eq!(full.pending.front().unwrap().key.as_ref(), Some(&ready));
        assert_eq!(full.overflow, 1);
    }
    #[::core::prelude::v1::test]
    fn grouped_message_weight_survives_queue_eviction_and_requeue() {
        for requeue in [false, true] {
            let mut q = NoticeQueue::default();
            q.enqueue(grouped_notice(7, true));
            for _ in 1..PENDING_LIMIT {
                q.enqueue(Notice::new(NoticeKind::Error, "x", "y"));
            }
            if requeue {
                q.requeue(grouped_notice(3, true));
            } else {
                q.enqueue(grouped_notice(3, true));
            }
            assert_eq!(q.pending.len(), PENDING_LIMIT);
            assert_eq!(q.overflow, 7);
            assert!(q.pending.iter().any(|n| n.weight == 3));
            assert_eq!(
                q.pending.iter().map(|n| n.weight).sum::<usize>() + q.overflow,
                PENDING_LIMIT + 9
            );
            // A second overflow report must retain all seven originals.
            assert_eq!(grouped_notice(q.overflow, true).weight, 7);
        }
    }
    #[::core::prelude::v1::test]
    fn diagnostic_suffix_is_once_even_if_already_present() {
        let id = DiagnosticId::from_parts(12, 3).unwrap();
        let notice = Notice::new(NoticeKind::Error, "e", format!("bad [{id}]")).incident(id);
        assert_eq!(notice.detail.matches(&id.to_string()).count(), 1);
        assert_eq!(notice.key, Some(NoticeKey::Incident(id)));
        assert_eq!(
            Notice::new(NoticeKind::Error, "e", "bad [J12-3]")
                .dedup_displayed_incident()
                .key,
            Some(NoticeKey::Incident(id))
        );
        let long = Notice::new(
            NoticeKind::Error,
            "e",
            format!("{} [J12-3]", "x".repeat(5000)),
        )
        .dedup_displayed_incident();
        assert!(long.detail.chars().count() <= TEXT_LIMIT);
        assert!(long.detail.ends_with("[J12-3]"));
        assert_eq!(long.key, Some(NoticeKey::Incident(id)));
        for detail in [
            "bad [J12-3] tail",
            "bad [J0-3]",
            "bad [J12-0]",
            "bad [J012-3]",
            "bad [J12-x]",
            "[J12-3] [other]",
        ] {
            assert!(
                Notice::new(NoticeKind::Error, "e", detail)
                    .dedup_displayed_incident()
                    .key
                    .is_none()
            );
        }
    }
}
/// Exercise the real Kit Root/notification list; mock AppService only, no
/// update downloads or device I/O. A visible action must be clicked to route.
#[cfg(all(test, feature = "fixture-driver"))]
#[::core::prelude::v1::test]
fn shared_notice_gpui_lifetime_and_action() {
    std::thread::Builder::new()
        .name("janus-operation-notice-fixture".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            gpui_kit::run_test(
                1,
                &[],
                0,
                &mut |dispatcher, _| {
                    let mut cx = gpui_kit::TestAppContext::build(
                        dispatcher.clone(),
                        Some("janus-operation-notice"),
                    );
                    let _refcounts = cx.app.borrow().ref_counts_drop_handle();
                    notice_fixture(&mut cx);
                    cx.update(|cx| cx.quit());
                    cx.run_until_parked();
                    drop(cx);
                    dispatcher.drain_tasks();
                },
                None,
            );
        })
        .unwrap()
        .join()
        .unwrap();
}
#[cfg(all(test, feature = "fixture-driver"))]
fn notice_fixture(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{base::Root, test::TestWindowExt as _};
    struct Probe;
    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut owner = None;
    let handle = cx.open_window(size(px(800.), px(600.)), |w, cx: &mut Context<Root>| {
        owner = Some(cx.new(|cx| {
            JanusApp::new(
                w,
                cx,
                janus_services::AppService::with_mode(janus_services::ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        }));
        let probe = cx.new(|_| Probe);
        Root::new(probe, w, cx)
    });
    let owner = owner.unwrap();
    cx.update_window(handle.into(), |_, w, _| {
        crate::theme::glass::Glass {
            enabled: true,
            component_transparency: 100,
            rim: 60,
            ..Default::default()
        }
        .retire_disabled(w);
        w.activate_window()
    })
    .unwrap();
    let first = NoticeKey::Unique("fixture-first".into());
    cx.update_window(handle.into(), |_, _, cx| {
        owner.update(cx, |app, cx| {
            let n = Notice::new(
                NoticeKind::Error,
                "Connection failed",
                format!("{} [J12-3]", "long detail ".repeat(350)),
            )
            .key(first.clone());
            app.enqueue_notice(n.clone());
            app.enqueue_notice(n);
            app.flush_operation_notices(cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    let first_id = cx
        .update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.notifications(cx).len(), 1);
            owner.read(cx).operation_notices.displayed[0].2
        })
        .unwrap();
    cx.update_window(handle.into(), |_, w, cx| {
        // Kit registers the actual Notification and its interactive action,
        // not static div IDs in custom content. Verify actual bounded toast.
        let toast = w.find("notification");
        assert!(toast.visible());
        assert!(toast.bounds().size.height <= px(400.));
        let copy = format!("operation-notice-copy-{first_id}");
        assert!(w.find(copy.clone()).visible());
        w.click(copy, cx);
        assert!(
            cx.read_from_clipboard()
                .and_then(|v| v.text())
                .is_some_and(|s| s.ends_with("[J12-3]") && s.contains("long detail"))
        );
    })
    .unwrap();
    // Keep the existing toast alive across both theme transitions. A new
    // notification would break its dedup key, action identity and deadline.
    let original = cx
        .update_window(handle.into(), |_, w, cx| w.notifications(cx)[0].clone())
        .unwrap();
    for mode in [
        janus_services::ThemeMode::Dark,
        janus_services::ThemeMode::Light,
    ] {
        cx.update_window(handle.into(), |_, _, cx| {
            owner.update(cx, |app, cx| app.set_theme_mode(mode, cx));
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            let visible = w.notifications(cx);
            assert_eq!(visible.len(), 1);
            assert_eq!(visible[0].entity_id(), original.entity_id());
            let t = owner.read(cx).ui_tokens();
            let material = crate::theme::glass::Glass::overlay(w);
            let expected = crate::theme::glass::control::overlay_fill(t, &material);
            original.update(cx, |toast, _| {
                assert_eq!(toast.style().background, Some(expected.into()));
            });
        })
        .unwrap();
    }
    cx.executor().advance_clock(Duration::from_secs(4));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, w, cx| {
        assert_eq!(w.notifications(cx).len(), 1);
        assert!(
            owner
                .read(cx)
                .operation_notices
                .displayed
                .iter()
                .any(|(key, _, id)| key == &first && *id == first_id)
        );
    })
    .unwrap();
    let second = NoticeKey::Unique("fixture-second".into());
    cx.update_window(handle.into(), |_, _, cx| {
        owner.update(cx, |app, cx| {
            app.enqueue_notice(
                Notice::new(NoticeKind::Update, "Update", "View details")
                    .key(second.clone())
                    .action(NoticeAction::OpenUpdate),
            );
            app.flush_operation_notices(cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    // At the fixed 5s deadline Janus requests removal and retires its key.
    // GPUI Kit 1.0 retains Ending toasts until its documented-in-source
    // 200ms exit transition, sampled by the 50ms lifecycle advance timer.
    // Exercise the real list until that bounded transition completes, rather
    // than expecting close() to immediately remove the rendered component.
    cx.update_window(handle.into(), |_, _, cx| {
        assert!(
            !owner
                .read(cx)
                .operation_notices
                .displayed
                .iter()
                .any(|(key, _, id)| key == &first && *id == first_id)
        );
    })
    .unwrap();
    for _ in 0..6 {
        let remaining = cx
            .update_window(handle.into(), |_, w, cx| w.notifications(cx).len())
            .unwrap();
        if remaining == 1 {
            break;
        }
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
    }
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        let app = owner.read(cx);
        assert_ne!(app.route, Route::Settings);
        let second_id = app
            .operation_notices
            .displayed
            .iter()
            .find(|(k, _, _)| k == &second)
            .unwrap()
            .2;
        let target = format!("operation-notice-action-{second_id}");
        assert_ne!(first_id, second_id);
        assert_eq!(w.notifications(cx).len(), 1);
        assert!(w.find(target.clone()).visible());
        w.click(target, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, _, cx| {
        assert_eq!(owner.read(cx).route, Route::Settings)
    })
    .unwrap();
    // Both direct unkeyed and queued notices must count against the same
    // native Kit list, not merely its max-visible rendering setting.
    cx.update_window(handle.into(), |_, w, cx| {
        for _ in 0..20 {
            show(
                Notice::new(NoticeKind::Error, "x", "y"),
                Tokens::LIGHT,
                w,
                cx,
            );
        }
        assert!(w.notifications(cx).len() <= ACTIVE_NORMAL);
        let group_id = w.window_handle().window_id();
        let before = cx.global_mut::<WindowGroups>().0[&group_id].count;
        show(grouped_notice(7, true), Tokens::LIGHT, w, cx);
        show(grouped_notice(3, true), Tokens::LIGHT, w, cx);
        assert_eq!(
            cx.global_mut::<WindowGroups>().0[&group_id].count,
            before + 10
        );

        assert!(
            cx.global_mut::<WindowGroups>()
                .0
                .get(&w.window_handle().window_id())
                .is_some_and(|g| g.count >= 15)
        );
        owner.update(cx, |app, cx| {
            app.enqueue_notice(Notice::new(NoticeKind::Warn, "other", "queued"));
            app.flush_operation_notices(cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, w, cx| {
        assert!(w.notifications(cx).len() <= ACTIVE_LIMIT)
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(6));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(6));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, w, cx| {
        crate::theme::glass::close_window(w.window_handle().window_id());
        assert!(
            !cx.global_mut::<WindowGroups>()
                .0
                .contains_key(&w.window_handle().window_id())
        )
    })
    .unwrap();
}
