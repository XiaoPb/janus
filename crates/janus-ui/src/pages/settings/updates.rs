//! User-facing update checks; package download and installation are separate.
use super::release_feed::{self, Channel, Check};
use super::visual::word;
use super::*;
use crate::components::app_icon::IconId;
use std::time::{Duration, Instant};

const CHANNELS: [Channel; 3] = [Channel::Stable, Channel::Rc, Channel::Nightly];
const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub(super) struct State {
    in_flight: bool,
    generation: u64,
    last_started: Option<Instant>,
    checked_at: Option<jiff::Zoned>,
    result: Option<Result<Check, release_feed::FeedError>>,
    save_failed: bool,
}

impl State {
    fn due(&self, now: Instant) -> bool {
        !self.in_flight
            && self
                .last_started
                .is_none_or(|last| now.saturating_duration_since(last) >= CHECK_INTERVAL)
    }

    fn channel_changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.last_started = None;
        self.checked_at = None;
        self.result = None;
    }
}

fn set_options(p: &mut Preferences, channel: Option<Channel>, auto: bool) {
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
}

pub(crate) fn check_if_due(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    if crate::windows_delivery::current().github_checks()
        && app.preferences.applied().auto_check_updates
        && app.preferences.updates.due(Instant::now())
    {
        start_check(app, cx);
    }
}

fn start_check(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    if !crate::windows_delivery::current().github_checks()
        || app.is_mock()
        || app.preferences.memory_only
        || app.preferences.updates.in_flight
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
    state.last_started = Some(Instant::now());
    let generation = state.generation;
    cx.notify();
    cx.spawn(async move |entity, cx| {
        let outcome = cx
            .background_spawn(async move { release_feed::check(channel) })
            .await;
        let _ = entity.update(cx, |app, cx| {
            let state = &mut app.preferences.updates;
            state.in_flight = false;
            if state.generation == generation {
                state.checked_at = Some(janus_core::time::local_now());
                state.result = Some(outcome);
            }
            cx.notify();
        });
    })
    .detach();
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
        .outline()
        .disabled(state.in_flight)
        .on_click(cx.listener(|app, _, _, cx| start_check(app, cx)));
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
                    .outline()
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
            Some(format!("{} {tag}", w("有新版本", "Update available:")))
        }
        Some(Ok(Check::Current)) => Some(w("已是最新版本", "You're up to date").to_owned()),
        Some(Ok(Check::Empty)) => {
            Some(w("此通道暂无发布", "No releases in this channel").to_owned())
        }
        Some(Err(_)) => Some(w("检查更新失败", "Couldn't check for updates").to_owned()),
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
                    cx.notify();
                })),
        ))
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
        .when(state.save_failed, |body| {
            body.child(note(
                t,
                w("无法保存更新设置", "Couldn't save update settings"),
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::{CHECK_INTERVAL, Channel, Duration, Instant, Preferences, State, set_options};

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
