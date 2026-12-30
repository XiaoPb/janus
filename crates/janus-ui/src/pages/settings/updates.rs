//! User-facing signed release check, background download and explicit restart.
use super::release_feed::{self, Channel, Check};
use super::visual::word;
use super::*;
#[cfg(windows)]
use crate::components::app_icon::Icon;
use crate::components::app_icon::IconId;
#[cfg(windows)]
use crate::operation_notice::NoticeKey;
use crate::operation_notice::{Notice, NoticeAction, NoticeKind};
#[cfg(windows)]
use gpui_kit::component::Sizable;
use std::time::{Duration, Instant};

const CHANNELS: [Channel; 3] = [Channel::Stable, Channel::Rc, Channel::Nightly];
const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

use janus_core::diagnostic::{DiagnosticId, Domain, Incident, Operation, Reason, Severity, report};

fn feed_reason(error: release_feed::FeedError) -> Option<Reason> {
    use release_feed::FeedError;
    Some(match error {
        FeedError::DisabledForDelivery => return None,
        FeedError::Network | FeedError::Http(_) => Reason::Network,
        FeedError::Timeout => Reason::Timeout,
        FeedError::Invalid | FeedError::TooLarge => Reason::Invalid,
        FeedError::UnverifiableRelease => Reason::Integrity,
        #[cfg(windows)]
        FeedError::Local => Reason::Io,
        #[cfg(windows)]
        FeedError::Cancelled => return None,
    })
}

fn feed_diagnostic(operation: Operation, error: release_feed::FeedError) -> Option<DiagnosticId> {
    feed_reason(error).map(|reason| {
        report(Incident::new(
            Domain::Update,
            operation,
            reason,
            Severity::Warn,
        ))
    })
}

#[cfg(windows)]
fn update_io_diagnostic(operation: Operation, error: &std::io::Error) -> Option<DiagnosticId> {
    if let Some(feed) = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<release_feed::FeedError>())
    {
        return feed_diagnostic(operation, *feed);
    }
    Some(report(
        Incident::new(
            Domain::Update,
            operation,
            janus_core::diagnostic::reason_from_io(error.kind()),
            Severity::Error,
        )
        .with_io(error.kind(), error.raw_os_error()),
    ))
}

#[derive(Default)]
pub(super) struct State {
    in_flight: bool,
    generation: u64,
    last_started: Option<Instant>,
    checked_at: Option<jiff::Zoned>,
    result: Option<Result<Check, release_feed::FeedError>>,
    check_diagnostic: Option<DiagnosticId>,
    #[cfg(windows)]
    download_diagnostic: Option<DiagnosticId>,
    save_failed: bool,
    announced_tag: Option<String>,
    automatic_error: Option<Reason>,
    #[cfg(windows)]
    attempt_id: u64,
    #[cfg(windows)]
    ready_notice: Option<NoticeKey>,
    #[cfg(windows)]
    download: Download,
    #[cfg(windows)]
    restart_blocked: bool,
    #[cfg(windows)]
    route_invalid: bool,
    #[cfg(windows)]
    route_save_failed: bool,
    #[cfg(windows)]
    auto_attempt: Option<(String, Instant)>,
    #[cfg(windows)]
    dismissed_tag: Option<String>,
}

#[cfg(windows)]
#[derive(Default)]
enum Download {
    #[default]
    Idle,
    Fetching {
        progress: std::sync::Arc<std::sync::Mutex<(u64, u64)>>,
        cancel: std::sync::Arc<release_feed::DownloadCancel>,
        automatic: bool,
    },
    Ready(Box<crate::update_install::Ready>),
    Preparing,
    Failed,
}

#[cfg(windows)]
fn exact_ready(
    ready: bool,
    current_generation: u64,
    current_attempt: u64,
    result: Option<&Result<Check, release_feed::FeedError>>,
    generation: u64,
    tag: &str,
    attempt: u64,
) -> bool {
    ready
        && current_generation == generation
        && current_attempt == attempt
        && matches!(result,Some(Ok(Check::Available{tag:current,..})) if current==tag)
}

impl State {
    fn check_notice(
        &mut self,
        outcome: &Result<Check, release_feed::FeedError>,
        automatic: bool,
        en: bool,
    ) -> Option<Notice> {
        let w = |zh, en_text| word(en, zh, en_text);
        let title = w("更新", "Update");
        match outcome {
            Ok(Check::Available { tag, .. }) => {
                self.automatic_error = None;
                if automatic && self.announced_tag.as_ref() == Some(tag) {
                    return None;
                }
                self.announced_tag = Some(tag.clone());
                Some(
                    Notice::new(
                        NoticeKind::Update,
                        title,
                        format!("{} {tag}", w("发现新版本", "New version available:")),
                    )
                    .action(NoticeAction::OpenUpdate),
                )
            }
            Ok(Check::Current | Check::Empty) => {
                self.automatic_error = None;
                if automatic {
                    return None;
                }
                Some(Notice::new(
                    NoticeKind::Info,
                    title,
                    if matches!(outcome, Ok(Check::Current)) {
                        w("已是最新版本", "You're up to date")
                    } else {
                        w("本通道暂无发布", "No releases in this channel")
                    },
                ))
            }
            Err(error) => {
                let reason = feed_reason(*error)?;
                if automatic && self.automatic_error == Some(reason) {
                    return None;
                }
                if automatic {
                    self.automatic_error = Some(reason);
                }
                let notice = Notice::new(
                    NoticeKind::Warn,
                    title,
                    w("检查更新失败", "Couldn't check for updates"),
                );
                Some(if let Some(id) = self.check_diagnostic {
                    notice.incident(id)
                } else {
                    notice
                })
            }
        }
    }
    #[cfg(windows)]
    fn ready_matches(&self, generation: u64, tag: &str, attempt_id: u64) -> bool {
        exact_ready(
            self.restart_available(),
            self.generation,
            self.attempt_id,
            self.result.as_ref(),
            generation,
            tag,
            attempt_id,
        )
    }

    fn can_check(&self) -> bool {
        #[cfg(windows)]
        if matches!(
            self.download,
            Download::Fetching { .. } | Download::Ready(_) | Download::Preparing
        ) {
            return false;
        }
        !self.in_flight
    }
    #[cfg(windows)]
    fn can_download(&self) -> bool {
        !self.in_flight
            && !self.route_invalid
            && !self.route_save_failed
            && matches!(self.download, Download::Idle | Download::Failed)
    }
    #[cfg(windows)]
    fn automatic_due(&self, tag: &str, now: Instant) -> bool {
        self.can_download()
            && self.dismissed_tag.as_deref() != Some(tag)
            && self
                .auto_attempt
                .as_ref()
                .is_none_or(|(previous, started)| {
                    previous != tag || now.saturating_duration_since(*started) >= CHECK_INTERVAL
                })
    }

    #[cfg(windows)]
    fn cancel_or_discard(&mut self) {
        if let Some(Ok(Check::Available { tag, .. })) = &self.result {
            self.dismissed_tag = Some(tag.clone());
        }
        match &self.download {
            Download::Fetching { cancel, .. } => cancel.cancel(),
            Download::Ready(_) => self.download = Download::Idle,
            _ => {}
        }
        self.restart_blocked = false;
    }

    pub(super) fn restart_available(&self) -> bool {
        #[cfg(windows)]
        {
            matches!(self.download, Download::Ready(_))
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn due(&self, now: Instant) -> bool {
        self.can_check()
            && self
                .last_started
                .is_none_or(|last| now.saturating_duration_since(last) >= CHECK_INTERVAL)
    }

    fn channel_changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.last_started = None;
        self.checked_at = None;
        self.result = None;
        self.check_diagnostic = None;
        self.announced_tag = None;
        self.automatic_error = None;
        #[cfg(windows)]
        {
            self.download_diagnostic = None;
            self.download = Download::Idle;
            self.restart_blocked = false;
            self.auto_attempt = None;
            self.dismissed_tag = None;
        }
    }
}

fn set_options(p: &mut Preferences, channel: Option<Channel>, auto: bool) {
    #[cfg(windows)]
    if matches!(p.updates.download, Download::Preparing)
        || (matches!(p.updates.download, Download::Fetching { .. })
            && p.applied().update_channel != channel.filter(|channel| *channel != Channel::Stable))
    {
        return;
    }
    if !crate::windows_delivery::current().github_checks() {
        return;
    }
    if !p.memory_only && p.restore_issue.is_some() {
        p.updates.save_failed = true;
        return;
    }
    let mut next = p.state.applied.clone();
    next.update_channel = channel.filter(|channel| *channel != Channel::Stable);
    next.auto_check_updates = auto;
    if !p.memory_only {
        let revision = storage::location().and_then(|path| {
            let mut store = storage::LocalStore {
                path,
                revision: p.revision,
            };
            store.save(&next)?;
            Ok(store.revision)
        });
        let Ok(revision) = revision else {
            p.updates.save_failed = true;
            return;
        };
        p.revision = revision;
    }
    if p.state.applied.update_channel != next.update_channel {
        p.updates.channel_changed();
    }
    p.state.draft.update_channel = next.update_channel;
    p.state.draft.auto_check_updates = next.auto_check_updates;
    p.state.applied = next;
    p.updates.save_failed = false;
    #[cfg(windows)]
    if !auto
        && matches!(
            p.updates.download,
            Download::Fetching {
                automatic: true,
                ..
            }
        )
    {
        p.updates.cancel_or_discard();
    }
}

#[cfg(windows)]
fn route_is_auto(v: &Values) -> bool {
    v.update_route_auto
        .unwrap_or(v.update_download_route.is_empty())
}

#[cfg(windows)]
fn set_auto_download(p: &mut Preferences, enabled: bool) {
    if matches!(p.updates.download, Download::Preparing)
        || !crate::windows_delivery::current().github_checks()
    {
        return;
    }
    if p.state.applied.auto_download_updates == enabled {
        return;
    }
    if !p.memory_only && p.restore_issue.is_some() {
        p.updates.save_failed = true;
        return;
    }
    let mut next = p.state.applied.clone();
    next.auto_download_updates = enabled;
    if !p.memory_only {
        let revision = storage::location().and_then(|path| {
            let mut store = storage::LocalStore {
                path,
                revision: p.revision,
            };
            store.save(&next)?;
            Ok(store.revision)
        });
        let Ok(revision) = revision else {
            p.updates.save_failed = true;
            return;
        };
        p.revision = revision;
    }
    p.state.draft.auto_download_updates = enabled;
    p.state.applied = next;
    p.updates.save_failed = false;
    if !enabled
        && matches!(
            p.updates.download,
            Download::Fetching {
                automatic: true,
                ..
            }
        )
    {
        p.updates.cancel_or_discard();
    }
}

#[cfg(windows)]
fn set_route(p: &mut Preferences, input: &str) -> bool {
    set_route_mode(p, false, input)
}

#[cfg(windows)]
fn set_route_mode(p: &mut Preferences, automatic: bool, input: &str) -> bool {
    if matches!(
        p.updates.download,
        Download::Fetching { .. } | Download::Ready(_) | Download::Preparing
    ) || !crate::windows_delivery::current().github_checks()
    {
        return false;
    }
    let Ok(route) = release_feed::normalize_route(if automatic { "" } else { input }) else {
        p.updates.route_invalid = true;
        return false;
    };
    p.updates.route_invalid = false;
    if p.state.applied.update_download_route == route && route_is_auto(p.applied()) == automatic {
        p.updates.route_save_failed = false;
        return true;
    }
    if !p.memory_only && p.restore_issue.is_some() {
        p.updates.route_save_failed = true;
        return false;
    }
    let mut next = p.state.applied.clone();
    next.update_download_route = route;
    next.update_route_auto = Some(automatic);
    if !p.memory_only {
        let revision = storage::location().and_then(|path| {
            let mut store = storage::LocalStore {
                path,
                revision: p.revision,
            };
            store.save(&next)?;
            Ok(store.revision)
        });
        let Ok(revision) = revision else {
            p.updates.route_save_failed = true;
            return false;
        };
        p.revision = revision;
    }
    p.state.draft.update_download_route = next.update_download_route.clone();
    p.state.draft.update_route_auto = next.update_route_auto;
    p.state.applied = next;
    p.updates.route_save_failed = false;
    true
}

// GPUI Kit has no editable AutoComplete in this pinned version. Use the same
// native Input + preset menu combination as the editable waveform controls.
#[cfg(windows)]
#[derive(IntoElement)]
struct RouteInput {
    app: WeakEntity<JanusApp>,
    committed: String,
    name: &'static str,
    direct: &'static str,
    auto_label: &'static str,
    automatic: bool,
    enabled: bool,
}

#[cfg(windows)]
struct RouteBinding {
    input: Entity<gpui_kit::base::input::InputState>,
    committed: String,
    automatic: bool,
    enabled: bool,
    _subscription: Subscription,
}

#[cfg(windows)]
impl RenderOnce for RouteInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use gpui_kit::{
            base::input::{InputEvent, InputState},
            component::menu::{DropdownMenu, PopupMenuItem},
        };
        let app = self.app.clone();
        let placeholder = if self.automatic {
            self.auto_label
        } else {
            self.direct
        };
        let binding = window.use_keyed_state(
            "update-download-route",
            cx,
            |window, cx: &mut Context<RouteBinding>| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(self.committed.clone())
                        .placeholder(placeholder)
                });
                let subscription = cx.subscribe_in(
                    &input,
                    window,
                    move |binding, input, event: &InputEvent, _, cx| {
                        if binding.enabled
                            && matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
                        {
                            let raw = input.read(cx).value().to_string();
                            let changed = raw != binding.committed;
                            let _ = app.update(cx, |app, cx| {
                                let p = &mut app.preferences;
                                if changed {
                                    set_route(p, &raw);
                                } else if p.updates.route_invalid || p.updates.route_save_failed {
                                    set_route_mode(p, binding.automatic, &raw);
                                }
                                option_failure_notice(app);
                                cx.notify();
                            });
                        }
                    },
                );
                RouteBinding {
                    input,
                    committed: self.committed.clone(),
                    automatic: self.automatic,
                    enabled: self.enabled,
                    _subscription: subscription,
                }
            },
        );
        let input = binding.update(cx, |binding, cx| {
            if binding.committed != self.committed {
                binding.committed = self.committed.clone();
                binding.input.update(cx, |input, cx| {
                    input.set_value(self.committed.clone(), window, cx)
                });
            }
            if binding.input.read(cx).presentation().placeholder().as_ref() != placeholder {
                binding.input.update(cx, |input, cx| {
                    input.set_placeholder(placeholder, window, cx)
                });
            }
            binding.enabled = self.enabled;
            binding.automatic = self.automatic;
            binding.input.clone()
        });
        let owner = self.app;
        let direct = self.direct;
        let auto_label = self.auto_label;
        let enabled = self.enabled;
        let trigger = Button::new("update-route-presets")
            .ghost()
            .xsmall()
            .accessibility_label(self.name)
            .child(Icon::new(IconId::Expand).size(px(control::INLINE_ICON)))
            .disabled(!enabled)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (label, value, automatic) in [(auto_label, "", true), (direct, "", false)]
                    .into_iter()
                    .chain(
                        release_feed::DOWNLOAD_ROUTES
                            .into_iter()
                            .map(|route| (route, route, false)),
                    )
                {
                    let owner = owner.clone();
                    let input = input.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let saved = owner
                            .update(cx, |app, cx| {
                                let saved = set_route_mode(&mut app.preferences, automatic, value);
                                option_failure_notice(app);
                                cx.notify();
                                saved
                            })
                            .unwrap_or(false);
                        if saved {
                            input.update(cx, |input, cx| {
                                input.set_value(value.to_owned(), window, cx)
                            });
                        }
                    }));
                }
                menu
            });
        div()
            .w(px(metrics::SELECT_WIDTH))
            .max_w_full()
            .max_w(relative(0.52))
            .min_w_0()
            .child(
                regular_input(&binding.read(cx).input)
                    .aria_label(self.name)
                    .disabled(!enabled)
                    .suffix(trigger),
            )
    }
}

fn update_network_allowed(
    delivery: crate::windows_delivery::Delivery,
    mock: bool,
    memory_only: bool,
    accepted: bool,
) -> bool {
    delivery.github_checks() && !mock && !memory_only && accepted
}

pub(super) fn dismiss_stale_ready(app: &mut JanusApp) {
    #[cfg(windows)]
    {
        let state = &mut app.preferences.updates;
        if let Some(NoticeKey::UpdateReady(generation, tag, attempt)) = &state.ready_notice
            && !state.ready_matches(*generation, tag, *attempt)
        {
            let key = state.ready_notice.take().expect("ready key");
            app.dismiss_notice(&key);
        }
    }
    #[cfg(not(windows))]
    let _ = app;
}
pub(super) fn option_failure_notice(app: &mut JanusApp) {
    dismiss_stale_ready(app);
    let state = &app.preferences.updates;
    let en = app.language == AppLanguage::English;
    let w = |zh, en_text| word(en, zh, en_text);
    #[cfg(windows)]
    let save_failed = state.save_failed || state.route_save_failed;
    #[cfg(not(windows))]
    let save_failed = state.save_failed;
    if save_failed {
        app.enqueue_notice(Notice::new(
            NoticeKind::Error,
            w("更新设置", "Update settings"),
            w("无法保存更新设置", "Couldn't save update settings"),
        ));
    }
}
pub(super) fn dispatch_action(
    app: &mut JanusApp,
    action: NoticeAction,
    cx: &mut Context<JanusApp>,
) -> bool {
    match action {
        NoticeAction::OpenUpdate => {
            if crate::windows_delivery::current().github_checks() && !app.shell_locked() {
                super::open_update(app, cx);
            }
            true
        }
        NoticeAction::RestartUpdate {
            generation,
            tag,
            attempt_id,
        } => {
            #[cfg(windows)]
            {
                if !app
                    .preferences
                    .updates
                    .ready_matches(generation, &tag, attempt_id)
                {
                    return true;
                }
                if app.shell_locked() {
                    return false;
                }
                start_restart(app, cx);
                !app.preferences
                    .updates
                    .ready_matches(generation, &tag, attempt_id)
            }
            #[cfg(not(windows))]
            {
                let _ = (generation, tag, attempt_id);
                true
            }
        }
    }
}

pub(crate) fn check_if_due(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    dismiss_stale_ready(app);
    if crate::windows_delivery::current().github_checks()
        && !app.is_mock()
        && !app.preferences.memory_only
        && app.preferences.applied().auto_check_updates
        && app.preferences.updates.due(Instant::now())
    {
        start_check(app, cx, true);
    }
}

fn start_check(app: &mut JanusApp, cx: &mut Context<JanusApp>, _automatic: bool) {
    if !app.preferences.updates.can_check()
        || !update_network_allowed(
            crate::windows_delivery::current(),
            app.is_mock(),
            app.preferences.memory_only,
            crate::privacy::accepted(),
        )
    {
        return;
    }
    let channel = app
        .preferences
        .applied()
        .update_channel
        .unwrap_or(Channel::Stable);
    let state = &mut app.preferences.updates;
    state.in_flight = true;
    state.check_diagnostic = None;
    state.last_started = Some(Instant::now());
    let generation = state.generation;
    cx.notify();
    cx.spawn(async move |entity, cx| {
        let outcome = cx
            .background_spawn(async move { release_feed::check(channel) })
            .await;
        let _ = entity.update(cx, |app, cx| {
            let en = app.language == AppLanguage::English;
            let state = &mut app.preferences.updates;
            state.in_flight = false;
            let mut notice = None;
            if state.generation == generation {
                state.checked_at = Some(janus_core::time::local_now());
                state.check_diagnostic = outcome
                    .as_ref()
                    .err()
                    .and_then(|error| feed_diagnostic(Operation::Check, *error));
                notice = state.check_notice(&outcome, _automatic, en);
                state.result = Some(outcome);
                #[cfg(windows)]
                {
                    state.download = Download::Idle;
                }
            }
            #[cfg(windows)]
            if state.generation == generation
                && (!_automatic || app.preferences.applied().auto_check_updates)
                && app.preferences.applied().auto_download_updates
            {
                start_download(app, cx, true);
            }
            if let Some(notice) = notice {
                app.enqueue_notice(notice);
            }
            cx.notify();
        });
    })
    .detach();
}

#[cfg(windows)]
fn start_download(app: &mut JanusApp, cx: &mut Context<JanusApp>, automatic: bool) {
    use std::sync::{Arc, Mutex};
    if !update_network_allowed(
        crate::windows_delivery::current(),
        app.is_mock(),
        app.preferences.memory_only,
        crate::privacy::accepted(),
    ) {
        return;
    }
    let Some(kind) = crate::update_install::current_kind() else {
        return;
    };
    let Some(Ok(Check::Available { tag, .. })) = &app.preferences.updates.result else {
        return;
    };
    let Ok(version) = semver::Version::parse(tag.trim_start_matches('v')) else {
        return;
    };
    if !kind.supports(&version) || !app.preferences.updates.can_download() {
        return;
    }
    let now = Instant::now();
    if automatic && !app.preferences.updates.automatic_due(tag, now) {
        return;
    }
    let tag = tag.clone();
    let route = if route_is_auto(app.preferences.applied()) {
        release_feed::DownloadRoute::Automatic
    } else {
        release_feed::DownloadRoute::Explicit(
            app.preferences.applied().update_download_route.clone(),
        )
    };
    let channel = app
        .preferences
        .applied()
        .update_channel
        .unwrap_or(Channel::Stable);
    dismiss_stale_ready(app);
    let state = &mut app.preferences.updates;
    let generation = state.generation;
    let Some(attempt_id) = state.attempt_id.checked_add(1) else {
        return;
    };
    state.attempt_id = attempt_id;
    let notice_tag = tag.clone();
    let progress = Arc::new(Mutex::new((0, 0)));
    let cancel = Arc::new(release_feed::DownloadCancel::default());
    if automatic {
        state.auto_attempt = Some((tag.clone(), now));
    }
    state.restart_blocked = false;
    state.download_diagnostic = None;
    state.download = Download::Fetching {
        progress: progress.clone(),
        cancel: cancel.clone(),
        automatic,
    };
    if !automatic {
        let en = app.language == AppLanguage::English;
        app.enqueue_notice(Notice::new(
            NoticeKind::Info,
            word(en, "更新", "Update"),
            word(en, "开始下载更新", "Downloading update"),
        ));
    }
    cx.notify();
    cx.spawn(async move |entity, cx| {
        let worker_cancel = cancel.clone();
        let result = cx
            .background_spawn(async move {
                crate::update_install::download(
                    channel,
                    &tag,
                    kind,
                    &route,
                    &worker_cancel,
                    |done, total| {
                        if let Ok(mut p) = progress.lock() {
                            *p = (done, total);
                        }
                    },
                )
            })
            .await;
        let _ = entity.update(cx, |app, cx| {
            let en = app.language == AppLanguage::English;
            let w = |zh, en_text| word(en, zh, en_text);
            let state = &mut app.preferences.updates;
            if state.generation == generation
                && state.attempt_id == attempt_id
                && matches!(state.download, Download::Fetching { .. })
            {
                let mut notice = None;
                state.download = if cancel.requested() {
                    Download::Idle
                } else {
                    match result {
                        Ok(ready) => {
                            let key =
                                NoticeKey::UpdateReady(generation, notice_tag.clone(), attempt_id);
                            state.ready_notice = Some(key.clone());
                            notice = Some(
                                Notice::new(
                                    NoticeKind::Update,
                                    w("更新已就绪", "Update ready"),
                                    format!(
                                        "{} {}",
                                        w("已完成签名和文件校验", "Signed package verified:"),
                                        notice_tag
                                    ),
                                )
                                .key(key)
                                .action(
                                    NoticeAction::RestartUpdate {
                                        generation,
                                        tag: notice_tag.clone(),
                                        attempt_id,
                                    },
                                ),
                            );
                            Download::Ready(Box::new(ready))
                        }
                        Err(error) => {
                            state.download_diagnostic =
                                update_io_diagnostic(Operation::Download, &error);
                            let failure = Notice::new(
                                NoticeKind::Error,
                                w("更新下载失败", "Update download failed"),
                                w(
                                    "无法下载或验证更新",
                                    "Couldn't download or verify the update",
                                ),
                            );
                            notice = Some(if let Some(id) = state.download_diagnostic {
                                failure.incident(id)
                            } else {
                                failure
                            });
                            Download::Failed
                        }
                    }
                };
                if let Some(notice) = notice {
                    app.enqueue_notice(notice);
                }
                cx.notify();
            }
        });
    })
    .detach();
    cx.spawn(async move |entity, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let active = entity
                .update(cx, |app, cx| {
                    let state = &app.preferences.updates;
                    let active = state.generation == generation
                        && state.attempt_id == attempt_id
                        && matches!(state.download, Download::Fetching { .. });
                    if active && update_progress_visible(app) {
                        cx.notify();
                    }
                    active
                })
                .unwrap_or(false);
            if !active {
                break;
            }
        }
    })
    .detach();
}

#[cfg(windows)]
fn safe_to_restart(app: &JanusApp, cx: &App) -> bool {
    #[cfg(feature = "mcp-local-dev")]
    if app.preferences.mcp_local.enabled() {
        return false;
    }
    !app.is_mock()
        && !app.preferences.memory_only
        && app.preferences.state.applied == app.preferences.state.draft
        && !app.dashboard.has_unsaved()
        && !app.preferences.storage_picker_pending
        && !app.preferences.mcp_resident.busy_for_restart()
        && app.service.idle_for_restart()
        && !app.devices_ui.busy_for_restart()
        && !app.toolbox.busy_for_restart(cx)
}

#[cfg(windows)]
fn start_restart(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    if !safe_to_restart(app, cx) {
        if matches!(app.preferences.updates.download, Download::Ready(_)) {
            app.preferences.updates.restart_blocked = true;
            let en = app.language == AppLanguage::English;
            app.enqueue_notice(Notice::new(
                NoticeKind::Warn,
                word(en, "暂时无法重启", "Restart blocked"),
                word(
                    en,
                    "断开设备、停止任务和 MCP、保存草稿后再重试。",
                    "Disconnect devices, stop tasks and MCP, and save drafts before retrying.",
                ),
            ));
            cx.notify();
        }
        return;
    }
    let state = &mut app.preferences.updates;
    if !matches!(state.download, Download::Ready(_)) {
        return;
    }
    let Download::Ready(ready) = std::mem::replace(&mut state.download, Download::Preparing) else {
        unreachable!()
    };
    state.restart_blocked = false;
    state.download_diagnostic = None;
    let generation = state.generation;
    let attempt_id = state.attempt_id;
    dismiss_stale_ready(app);
    cx.notify();
    cx.spawn(async move |entity, cx| {
        let outcome = cx.background_spawn(async move { ready.prepare() }).await;
        let _ = entity.update(cx, |app, cx| {
            let safe = safe_to_restart(app, cx);
            let state = &mut app.preferences.updates;
            if state.generation != generation
                || state.attempt_id != attempt_id
                || !matches!(state.download, Download::Preparing)
            {
                return;
            }
            // No async work between the second safety check, GO and the quit.
            match outcome {
                Ok(launch) if safe => match launch.commit() {
                    Ok(()) => cx.quit(),
                    Err(error) => {
                        state.download_diagnostic =
                            update_io_diagnostic(Operation::Restart, &error);
                        state.download = Download::Failed;
                    }
                },
                Err(error) => {
                    state.download_diagnostic = update_io_diagnostic(Operation::Restart, &error);
                    state.download = Download::Failed;
                    state.restart_blocked = !safe;
                }
                Ok(_) => {
                    state.download_diagnostic = Some(report(Incident::new(
                        Domain::Update,
                        Operation::Restart,
                        Reason::Busy,
                        Severity::Warn,
                    )));
                    state.download = Download::Failed;
                    state.restart_blocked = true;
                }
            }
            if matches!(state.download, Download::Failed) {
                let en = app.language == AppLanguage::English;
                let notice = Notice::new(
                    if state.restart_blocked {
                        NoticeKind::Warn
                    } else {
                        NoticeKind::Error
                    },
                    word(en, "更新准备失败", "Update preparation failed"),
                    word(
                        en,
                        "未重启应用，请在更新页面重试。",
                        "The app was not restarted. Retry from the update page.",
                    ),
                );
                let notice = if let Some(id) = state.download_diagnostic {
                    notice.incident(id)
                } else {
                    notice
                };
                app.enqueue_notice(notice);
            }
            cx.notify();
        });
    })
    .detach();
}

#[cfg(windows)]
pub(super) fn quick_restart_button(locale: &'static str, cx: &mut Context<JanusApp>) -> Button {
    regular_button(Button::new("quick-restart-update"))
        .label(word(locale == "en", "重启更新", "Restart to update"))
        .primary()
        .on_click(cx.listener(|app, _, _, cx| {
            app.preferences.update_info = true;
            start_restart(app, cx);
        }))
}

pub(super) fn panel(
    p: &Preferences,
    t: &Tokens,
    locale: &'static str,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = |zh, en| word(locale == "en", zh, en);
    let current = p.applied().update_channel.unwrap_or(Channel::Stable);
    let current = CHANNELS
        .iter()
        .position(|channel| *channel == current)
        .unwrap_or_default();
    let channel = w("更新通道", "Update channel");
    let auto = w("自动检查", "Automatically check");
    let state = &p.updates;
    let check_label = if state.in_flight {
        w("检查中", "Checking")
    } else {
        w("检查更新", "Check for updates")
    };
    let check = regular_button(Button::new("update-check"))
        .label(check_label)
        .neutral_outline()
        .disabled(!state.can_check())
        .on_click(cx.listener(|app, _, _, cx| start_check(app, cx, false)));
    let mut actions = div()
        .max_w_full()
        .flex()
        .flex_wrap()
        .flex_shrink_0()
        .items_center()
        .justify_end()
        .gap(px(space::SM));
    let result = match &state.result {
        Some(Ok(Check::Available { tag, url })) => {
            let url = url.clone();
            actions = actions.child(
                regular_button(Button::new("update-release"))
                    .label(w("查看发布", "View release"))
                    .neutral_outline()
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
            #[cfg(windows)]
            if let Some(kind) = crate::update_install::visible_kind()
                && semver::Version::parse(tag.trim_start_matches('v'))
                    .is_ok_and(|version| kind.supports(&version))
            {
                match &state.download {
                    Download::Idle | Download::Failed => {
                        actions = actions.child(
                            regular_button(Button::new("update-download"))
                                .label(format!(
                                    "{} ({})",
                                    w("下载更新", "Download update"),
                                    match kind {
                                        release_feed::Kind::Portable => "ZIP",
                                        release_feed::Kind::Setup => "EXE",
                                        release_feed::Kind::Msi => "MSI",
                                    }
                                ))
                                .neutral_outline()
                                .disabled(!state.can_download())
                                .on_click(
                                    cx.listener(|app, _, _, cx| start_download(app, cx, false)),
                                ),
                        );
                    }
                    Download::Fetching { cancel, .. } => {
                        actions = actions.child(
                            regular_button(Button::new("update-cancel-download"))
                                .label(w("取消下载", "Cancel download"))
                                .neutral_outline()
                                .disabled(cancel.requested())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.preferences.updates.cancel_or_discard();
                                    dismiss_stale_ready(app);
                                    cx.notify();
                                })),
                        );
                    }
                    Download::Ready(_) => {
                        actions = actions.child(
                            regular_button(Button::new("update-discard"))
                                .label(w("取消更新", "Discard update"))
                                .neutral_outline()
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.preferences.updates.cancel_or_discard();
                                    dismiss_stale_ready(app);
                                    cx.notify();
                                })),
                        );
                        actions = actions.child(
                            regular_button(Button::new("update-restart"))
                                .label(w("重启更新", "Restart to update"))
                                .neutral_outline()
                                .on_click(cx.listener(|app, _, _, cx| start_restart(app, cx))),
                        );
                    }
                    _ => {}
                }
            }
            Some(format!("{} {tag}", w("有新版本", "Update available:")))
        }
        Some(Ok(Check::Current)) => Some(w("已是最新版本", "You're up to date").to_owned()),
        Some(Ok(Check::Empty)) => {
            Some(w("此通道暂无发布", "No releases in this channel").to_owned())
        }
        Some(Err(_)) => None,
        None => None,
    };
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(visual::field(
            t,
            IconId::Export,
            channel,
            "",
            choice(
                "update-channel",
                channel,
                &[w("正式版", "Stable"), "RC", "Nightly"],
                current,
                cx,
                |p, index| {
                    if let Some(channel) = CHANNELS.get(index) {
                        set_options(p, Some(*channel), p.applied().auto_check_updates);
                    }
                },
            ),
        ))
        .child(visual::field(
            t,
            IconId::Time,
            auto,
            "",
            Switch::new("auto-check-updates")
                .accessibility_label(auto)
                .checked(p.applied().auto_check_updates)
                .on_change(cx.listener(|app, enabled: &bool, _, cx| {
                    let channel = app.preferences.applied().update_channel;
                    set_options(&mut app.preferences, channel, *enabled);
                    option_failure_notice(app);
                    cx.notify();
                })),
        ))
        .children({
            #[cfg(windows)]
            {
                let name = w("自动下载", "Automatically download");
                crate::update_install::visible_kind().map(|_| visual::field(
                    t, IconId::Export, name, "",
                    Switch::new("auto-download-updates").accessibility_label(name)
                        .checked(p.applied().auto_download_updates)
                        .disabled(matches!(state.download, Download::Preparing))
                        .on_change(cx.listener(|app, enabled: &bool, _, cx| {
                            set_auto_download(&mut app.preferences, *enabled);
                            option_failure_notice(app);
                            if app.preferences.applied().auto_download_updates && *enabled {
                                start_download(app, cx, true);
                            }
                            cx.notify();
                        })),
                ))
            }
            #[cfg(not(windows))]
            { None::<Div> }
        })
        .children({
            #[cfg(windows)]
            {
                let name = w("下载线路", "Download route");
                crate::update_install::visible_kind().map(|_| visual::field(
                    t,
                    IconId::Tcp,
                    name,
                    "",
                    RouteInput {
                        app: cx.entity().downgrade(),
                        committed: p.applied().update_download_route.clone(),
                        name,
                        direct: w("直连 GitHub", "Direct GitHub"),
                        auto_label: w("自动选择", "Automatic"),
                        automatic: route_is_auto(p.applied()),
                        enabled: matches!(state.download, Download::Idle | Download::Failed),
                    },
                ))
            }
            #[cfg(not(windows))]
            { None::<Div> }
        })
        .children({
            #[cfg(windows)]
            {
                (p.applied().update_download_route == release_feed::DOWNLOAD_ROUTES[0]).then(|| note(t, w("www.gh-proxy.org 使用官方 gh-proxy.org 下载端点。", "www.gh-proxy.org uses the official gh-proxy.org download endpoint.")).whitespace_normal())
            }
            #[cfg(not(windows))]
            { None::<Div> }
        })
        .children({
            #[cfg(windows)]
            {
                state.route_invalid.then(|| note(t, w("请输入 HTTPS 下载前缀或留空。", "Enter an HTTPS download prefix or leave it empty.")).whitespace_normal())
            }
            #[cfg(not(windows))]
            { None::<Div> }
        })
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(space::SM))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .children(result.map(|value| note(t, value).whitespace_normal())),
                )
                .child(actions.child(check)),
        )
        .children({
            #[cfg(windows)]
            {
                let status = match &state.download {
                    Download::Fetching { progress, cancel, .. } => {
                        if cancel.requested() { Some(w("正在取消", "Cancelling").to_owned()) } else {
                        let (done, total) = progress.lock().map(|p| *p).unwrap_or_default();
                        let percent = done.saturating_mul(100).checked_div(total).unwrap_or(0);
                        Some(format!("{} {percent}%", w("正在下载","Downloading")))
                    }
                    }
                    Download::Ready(_) => Some(w("更新已验证","Update verified").to_owned()),
                    Download::Preparing => Some(w("正在准备更新","Preparing update").to_owned()),
                    Download::Failed => None,
                    _ => None,
                };
                status.map(|value| note(t,value).whitespace_normal())
            }
            #[cfg(not(windows))]
            { None::<Div> }
        })
        .children({
            #[cfg(windows)]
            {
                state.restart_blocked.then(|| note(t,w("重启前请断开设备、停止任务和 MCP，并保存草稿。","Disconnect devices, stop tasks and MCP, and save drafts before restarting.")).whitespace_normal())
            }
            #[cfg(not(windows))]
            { None::<Div> }
        })
        .children(state.checked_at.as_ref().map(|time| {
            note(
                t,
                format!(
                    "{} {}",
                    w("上次检查：", "Last checked:"),
                    time.strftime("%Y-%m-%d %H:%M")
                ),
            )
        }))
}

#[cfg(test)]
mod tests {
    use super::{CHECK_INTERVAL, Channel, Duration, Instant, Preferences, State, set_options};

    #[test]
    fn check_notices_are_once_per_automatic_state_but_manual_is_explicit() {
        use super::{Check, release_feed::FeedError};
        let mut state = State::default();
        assert!(
            state
                .check_notice(&Ok(Check::Current), true, true)
                .is_none()
        );
        assert!(state.check_notice(&Ok(Check::Empty), true, true).is_none());
        assert!(
            state
                .check_notice(&Ok(Check::Current), false, true)
                .is_some()
        );
        let first = Ok(Check::Available {
            tag: "v9.0.0".into(),
            url: String::new(),
        });
        assert!(state.check_notice(&first, true, true).is_some());
        assert!(state.check_notice(&first, true, true).is_none());
        assert!(state.check_notice(&first, false, true).is_some());
        let next = Ok(Check::Available {
            tag: "v9.0.1".into(),
            url: String::new(),
        });
        assert!(state.check_notice(&next, true, true).is_some());
        assert!(
            state
                .check_notice(&Err(FeedError::Network), true, true)
                .is_some()
        );
        assert!(
            state
                .check_notice(&Err(FeedError::Http(503)), true, true)
                .is_none()
        );
        assert!(
            state
                .check_notice(&Err(FeedError::Network), false, true)
                .is_some()
        );
        assert!(
            state
                .check_notice(&Err(FeedError::Timeout), true, true)
                .is_some()
        );
        assert!(
            state
                .check_notice(&Err(FeedError::DisabledForDelivery), true, true)
                .is_none()
        );
        assert!(
            state
                .check_notice(&Ok(Check::Current), true, true)
                .is_none()
        );
        assert!(
            state
                .check_notice(&Err(FeedError::Network), true, true)
                .is_some()
        );
        state.channel_changed();
        assert!(state.check_notice(&next, true, true).is_some());
    }

    #[cfg(windows)]
    #[test]
    fn ready_action_requires_exact_signed_ready_generation_tag_and_attempt() {
        use super::{Check, exact_ready};
        let result = Ok(Check::Available {
            tag: "v9.0.0".into(),
            url: String::new(),
        });
        let current = Some(&result);
        assert!(exact_ready(true, 4, 8, current, 4, "v9.0.0", 8));
        assert!(!exact_ready(false, 4, 8, current, 4, "v9.0.0", 8));
        assert!(!exact_ready(true, 5, 8, current, 4, "v9.0.0", 8));
        assert!(!exact_ready(true, 4, 9, current, 4, "v9.0.0", 8));
        assert!(!exact_ready(true, 4, 8, current, 4, "v9.0.1", 8));
        assert!(!exact_ready(true, 4, 8, None, 4, "v9.0.0", 8));
    }

    #[test]
    fn automatic_network_never_runs_before_current_privacy_acceptance_or_in_fixture() {
        use super::update_network_allowed;
        use crate::windows_delivery::Delivery;
        assert!(update_network_allowed(Delivery::Direct, false, false, true));
        assert!(!update_network_allowed(
            Delivery::Direct,
            false,
            false,
            false
        ));
        assert!(!update_network_allowed(Delivery::Direct, true, false, true));
        assert!(!update_network_allowed(Delivery::Direct, false, true, true));
        assert!(!update_network_allowed(Delivery::Store, false, false, true));
        assert!(!update_network_allowed(
            Delivery::Unknown,
            false,
            false,
            true
        ));
        assert!(update_network_allowed(
            Delivery::Sideload,
            false,
            false,
            true
        ));
    }

    #[test]
    fn missing_old_update_preferences_migrate_to_enabled_but_explicit_false_survives() {
        let values = super::Values::default();
        let mut json = serde_json::to_value(&values).unwrap();
        json.as_object_mut().unwrap().remove("auto_check_updates");
        json.as_object_mut()
            .unwrap()
            .remove("auto_download_updates");
        let migrated: super::Values = serde_json::from_value(json.clone()).unwrap();
        assert!(migrated.auto_check_updates && migrated.auto_download_updates);
        json["auto_check_updates"] = serde_json::json!(false);
        json["auto_download_updates"] = serde_json::json!(false);
        let disabled: super::Values = serde_json::from_value(json).unwrap();
        assert!(!disabled.auto_check_updates && !disabled.auto_download_updates);
        let serialized = serde_json::to_value(disabled).unwrap();
        assert_eq!(serialized["auto_check_updates"], false);
        assert_eq!(serialized["auto_download_updates"], false);
    }

    #[cfg(windows)]
    #[test]
    fn auto_route_migrates_default_and_existing_custom_keeps_manual() {
        use super::{route_is_auto, set_route, set_route_mode};
        let mut p = Preferences::fixture();
        assert!(route_is_auto(p.applied()));
        let mut old = p.applied().clone();
        old.update_download_route = "https://example.com/".into();
        assert!(!route_is_auto(&old));
        assert!(set_route(&mut p, ""));
        assert!(!route_is_auto(p.applied()));
        assert_eq!(
            serde_json::to_value(p.applied()).unwrap()["update_route_auto"],
            false
        );
        assert!(set_route_mode(&mut p, true, ""));
        assert!(route_is_auto(p.applied()));
    }

    #[cfg(windows)]
    #[test]
    fn automatic_download_retries_hourly_only_and_discard_suppresses_this_tag() {
        use super::{Check, Download};
        let now = Instant::now();
        let mut s = State::default();
        assert!(s.automatic_due("v1.0.0", now));
        s.in_flight = true;
        assert!(!s.can_download());
        assert!(!s.automatic_due("v1.0.0", now));
        s.in_flight = false;
        s.auto_attempt = Some(("v1.0.0".into(), now));
        assert!(!s.automatic_due("v1.0.0", now + Duration::from_secs(3599)));
        assert!(s.automatic_due("v1.0.0", now + CHECK_INTERVAL));
        assert!(s.automatic_due("v1.0.1", now));
        s.result = Some(Ok(Check::Available {
            tag: "v1.0.0".into(),
            url: String::new(),
        }));
        let cancel = std::sync::Arc::new(super::release_feed::DownloadCancel::default());
        s.download = Download::Fetching {
            progress: Default::default(),
            cancel: cancel.clone(),
            automatic: true,
        };
        assert!(!s.automatic_due("v1.0.1", now));
        assert!(!s.restart_available());
        s.cancel_or_discard();
        assert!(cancel.requested());
        s.download = Download::Idle;
        assert!(!s.automatic_due("v1.0.0", now + CHECK_INTERVAL));
        assert!(s.automatic_due("v1.0.1", now));
        assert!(!s.restart_available());
    }

    #[cfg(windows)]
    #[test]
    fn automatic_download_opt_out_cancels_automatic_only() {
        use super::{Download, set_auto_download};
        let mut p = Preferences::fixture();
        assert!(p.applied().auto_download_updates);
        let cancel = std::sync::Arc::new(super::release_feed::DownloadCancel::default());
        p.updates.download = Download::Fetching {
            progress: Default::default(),
            cancel: cancel.clone(),
            automatic: true,
        };
        set_auto_download(&mut p, false);
        assert!(!p.applied().auto_download_updates);
        assert!(cancel.requested());
        assert!(!p.updates.restart_available());
        p.updates.download = Download::Idle;
        set_auto_download(&mut p, true);
        let manual = std::sync::Arc::new(super::release_feed::DownloadCancel::default());
        p.updates.download = Download::Fetching {
            progress: Default::default(),
            cancel: manual.clone(),
            automatic: false,
        };
        set_auto_download(&mut p, false);
        assert!(!manual.requested());
    }

    #[cfg(windows)]
    #[test]
    fn route_saves_only_the_valid_selection_and_never_during_transfer() {
        use super::{Download, set_route};
        let mut p = Preferences::fixture();
        assert!(p.applied().update_download_route.is_empty());
        let original_size = p.applied().size;
        p.state.draft.size = original_size + 1;
        assert!(set_route(&mut p, "https://gh-proxy.com"));
        assert_eq!(p.applied().update_download_route, "https://gh-proxy.com/");
        assert_eq!(
            p.state.applied.update_download_route,
            p.state.draft.update_download_route
        );
        assert_eq!(p.state.applied.size, original_size);
        assert_eq!(p.state.draft.size, original_size + 1);
        assert!(!set_route(&mut p, "http://unsafe.example.com"));
        assert!(p.updates.route_invalid);
        assert_eq!(p.applied().update_download_route, "https://gh-proxy.com/");
        p.updates.download = Download::Fetching {
            progress: Default::default(),
            cancel: Default::default(),
            automatic: false,
        };
        assert!(!set_route(&mut p, ""));
        assert_eq!(p.applied().update_download_route, "https://gh-proxy.com/");
        p.updates.download = Download::Idle;
        assert!(set_route(&mut p, ""));
        assert!(p.applied().update_download_route.is_empty());
        assert!(!p.updates.route_invalid);
        let serialized = serde_json::to_value(p.applied()).unwrap();
        assert!(serialized.get("update_download_route").is_none());
        assert_eq!(serialized["update_route_auto"], false);
    }

    #[cfg(windows)]
    #[test]
    fn failed_route_save_does_not_download_through_previous_selection() {
        use super::set_route;
        let mut p = Preferences::fixture();
        p.memory_only = false;
        p.restore_issue = Some("fixture restore failure");
        assert!(!set_route(&mut p, "https://gh-proxy.com/"));
        assert!(!p.updates.can_download());
        assert!(p.applied().update_download_route.is_empty());
        assert!(super::set_route_mode(&mut p, true, ""));
        assert!(p.updates.can_download());
    }

    #[test]
    fn update_failure_categories_do_not_include_transfer_data() {
        use super::{feed_reason, release_feed::FeedError};
        use janus_core::diagnostic::Reason;
        assert_eq!(feed_reason(FeedError::Network), Some(Reason::Network));
        assert_eq!(feed_reason(FeedError::Timeout), Some(Reason::Timeout));
        assert_eq!(
            feed_reason(FeedError::UnverifiableRelease),
            Some(Reason::Integrity)
        );
        assert_eq!(feed_reason(FeedError::Http(503)), Some(Reason::Network));
        assert_eq!(feed_reason(FeedError::DisabledForDelivery), None);
        #[cfg(windows)]
        {
            assert_eq!(feed_reason(FeedError::Cancelled), None);
            assert_eq!(feed_reason(FeedError::Local), Some(Reason::Io));
        }
    }

    #[test]
    fn checks_are_hourly_and_channel_switch_ignores_old_results() {
        let now = Instant::now();
        let mut state = State {
            last_started: Some(now),
            ..State::default()
        };
        assert!(!state.due(now + Duration::from_secs(3599)));
        assert!(state.due(now + CHECK_INTERVAL));
        state.in_flight = true;
        state.channel_changed();
        assert_eq!(state.generation, 1);
        assert!(!state.due(now));
        state.in_flight = false;
        assert!(state.due(now));
    }

    #[test]
    fn persists_only_channel_and_auto_check_not_other_drafts() {
        let mut p = Preferences::fixture();
        let original_size = p.applied().size;
        p.state.draft.size = original_size + 1;
        set_options(&mut p, Some(Channel::Nightly), true);
        assert_eq!(p.applied().update_channel, Some(Channel::Nightly));
        assert!(p.applied().auto_check_updates);
        assert_eq!(p.applied().size, original_size);
        assert_eq!(p.state.draft.size, original_size + 1);
        set_options(&mut p, Some(Channel::Stable), false);
        assert_eq!(p.applied().update_channel, None);
        assert!(!p.applied().auto_check_updates);
    }
}
