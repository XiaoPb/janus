//! Session-owned repeat tool, driven by the app's 100 ms event pump.
use super::*;
use gpui_kit::component::input::NumberInput;

fn interval(value: &str) -> Option<Duration> {
    let ms = value.parse::<u64>().ok()?;
    ((100..=60000).contains(&ms) && ms.is_multiple_of(100)).then(|| Duration::from_millis(ms))
}

pub(super) struct Run {
    due: Instant,
    every: Duration,
    text: String,
    epoch: u64,
    id: u64,
    route: usize,
    applied: String,
    hex: bool,
    eol: usize,
    command: bool,
    qos: u8,
    retain: bool,
}

impl Run {
    pub(super) fn start(s: &Session, text: &str, value: &str, now: Instant) -> Option<Self> {
        let every = interval(value)?;
        s.validated_payload(s.epoch, text).ok()?;
        Some(Self {
            due: now + every,
            every,
            text: text.into(),
            epoch: s.epoch,
            id: s.id,
            route: s.route,
            applied: s.applied.clone(),
            hex: s.send_hex,
            eol: s.eol,
            command: s.command,
            qos: s.publish_qos,
            retain: s.retain,
        })
    }
    pub(super) fn matches(&self, s: &Session, text: &str) -> bool {
        s.can_send()
            && self.id == s.id
            && self.epoch == s.epoch
            && self.text == text
            && self.route == s.route
            && self.applied == s.applied
            && self.hex == s.send_hex
            && self.eol == s.eol
            && self.command == s.command
            && self.qos == s.publish_qos
            && self.retain == s.retain
    }
    fn poll(&mut self, s: &mut Session, text: &str, now: Instant, stamp: u64) -> bool {
        if !self.matches(s, text) {
            return false;
        }
        if now < self.due {
            return true;
        }
        // Rebase after a stall: never replay missed ticks in a burst.
        self.due = now + self.every;
        if let Err(e) = s.send(self.epoch, &self.text, stamp) {
            s.error = e;
            return false;
        }
        !s.simulate_timeout
    }
}
impl DeviceWorkspace {
    pub(crate) fn stop_repeats(&mut self) {
        for f in self.fields.values_mut() {
            f.repeat = None;
        }
    }
    pub(super) fn poll_repeats(
        &mut self,
        visible: Option<&str>,
        now: Instant,
        cx: &Cx<'_>,
    ) -> bool {
        let active = visible.and_then(|k| self.active_tab(k));
        let mut changed = false;
        for (&id, f) in &mut self.fields {
            let Some(run) = &mut f.repeat else { continue };
            changed |= now >= run.due;
            if active != Some(id)
                || !self
                    .mock
                    .sessions
                    .get_mut(&id)
                    .is_some_and(|s| run.poll(s, &f.draft.read(cx).value(), now, self.mock.time))
            {
                f.repeat = None;
                changed = true;
            }
        }
        changed
    }
}

pub(super) fn controls(
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> Option<Div> {
    let bar = line().flex_shrink_0().px_2();
    if let Some(run) = &f.repeat {
        let label = if en { "Repeating" } else { "循环发送中" };
        return Some(
            bar.child(text(
                format!("{label} · {} ms", run.every.as_millis()),
                t.accent,
            ))
            .child(
                action(
                    s,
                    Action::StopRepeat,
                    if en { "Stop" } else { "停止" },
                    false,
                    cx,
                )
                .with_variant(ButtonVariant::Primary),
            ),
        );
    }
    if !f.repeat_open {
        return None;
    }
    let label = if en {
        "Interval (ms)"
    } else {
        "循环间隔 (ms)"
    };
    let valid = interval(&f.interval.read(cx).value()).is_some();
    let err = s
        .validated_payload(s.epoch, &f.draft.read(cx).value())
        .err();
    let mut row = bar
        .child(text(label, t.ink))
        .child(
            div().w(px(104.)).child(
                NumberInput::new(&f.interval)
                    .accessibility_label(label)
                    .stepper(false),
            ),
        )
        .child(text(
            if en {
                "100–60000 · step 100"
            } else {
                "100–60000 · 步长 100"
            },
            if valid { t.ink_muted } else { t.danger },
        ))
        .child(
            action(
                s,
                Action::StartRepeat,
                if en { "Start" } else { "开始" },
                !valid || err.is_some(),
                cx,
            )
            .with_variant(ButtonVariant::Primary),
        );
    if let Some(e) = err {
        row = row.child(text(tr(en, e), t.warn))
    }
    Some(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guarded_repeat_deadlines_and_history() {
        let now = Instant::now();
        for (kind, target) in [
            ("uart", 0),
            ("ble", 0),
            ("ble", 3),
            ("tcp", 0),
            ("tcp", 1),
            ("mqtt", 0),
        ] {
            let mut s = Session::new(1, kind, target);
            if s.native_ble() || s.listener() {
                assert!(Run::start(&s, "41", "100", now).is_none());
                s.route = 1;
            }
            let before = s.tx;
            let mut run = Run::start(&s, "41", "100", now).unwrap();
            assert!(run.poll(&mut s, "41", now, 0));
            assert_eq!(s.tx, before);
            let later = now + Duration::from_secs(2);
            assert!(run.poll(&mut s, "41", later, 2000));
            let delta = s.tx - before;
            assert!(delta > 0);
            assert!(run.poll(&mut s, "41", later, 2000));
            assert_eq!(s.tx, before + delta);
            assert!(run.poll(&mut s, "41", later + Duration::from_millis(100), 2100));
            assert_eq!(s.history.len(), 1);
            assert!(!run.poll(&mut s, "42", later + Duration::from_secs(1), 3000));
            assert_eq!(s.tx, before + 2 * delta);
            s.disconnect();
            assert!(!run.matches(&s, "41"));
            s.reconnect();
            assert!(!run.matches(&s, "41"));
        }
    }
    #[test]
    fn no_empty_invalid_or_retargeted_repeat() {
        let now = Instant::now();
        for bad in ["", "0", "-1", "15", "125", "60100", "1e3"] {
            assert!(interval(bad).is_none());
        }
        let mut a = Session::new(1, "uart", 0);
        assert!(Run::start(&a, "", "1000", now).is_none());
        a.send_hex = true;
        assert!(Run::start(&a, "a", "1000", now).is_none());
        let run = Run::start(&a, "ab", "60000", now).unwrap();
        let mut b = Session::new(2, "uart", 0);
        b.send_hex = true;
        assert!(!run.matches(&b, "ab"));
        a.route += 1;
        assert!(!run.matches(&a, "ab"));
    }
}
