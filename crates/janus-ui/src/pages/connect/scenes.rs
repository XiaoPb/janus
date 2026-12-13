//! Exact offline screenshot fixtures. Unknown or unsupported routes never open a near match.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Choose,
    Scan,
    Empty,
    Failure,
    Ready,
    Hex,
    History,
    Lost,
    Advanced,
    Gatt,
    Subscribe,
}
use State::*;

#[derive(Clone, Copy, Debug)]
struct Scene {
    id: &'static str,
    kind: &'static str,
    target: usize,
    state: State,
    params: bool,
}
const fn scene(
    id: &'static str,
    kind: &'static str,
    target: usize,
    state: State,
    params: bool,
) -> Scene {
    Scene {
        id,
        kind,
        target,
        state,
        params,
    }
}
// The closed registry lists every R5.4 transport route explicitly.
const ALL: &[Scene] = &[
    scene("uart", "uart", 0, Ready, false),
    scene("uart-ports", "uart", 0, Choose, false),
    scene("uart-empty", "uart", 0, Empty, false),
    scene("uart-error", "uart", 2, Failure, false),
    scene("uart-advanced", "uart", 0, Advanced, false),
    scene("uart-hex", "uart", 0, Hex, false),
    scene("uart-history", "uart", 0, History, false),
    scene("uart-offline", "uart", 0, Lost, false),
    scene("uart-discover", "uart", 0, Choose, false),
    scene("uart-second", "uart", 1, Ready, false),
    scene("uart-params", "uart", 0, Ready, true),
    scene("uart-second-params", "uart", 1, Ready, true),
    scene("uart-hex-params", "uart", 0, Hex, true),
    scene("uart-history-params", "uart", 0, History, true),
    scene("uart-empty-params", "uart", 0, Empty, true),
    scene("uart-error-params", "uart", 2, Failure, true),
    scene("uart-offline-params", "uart", 0, Lost, true),
    scene("ble", "ble", 0, Ready, false),
    scene("ble-scan", "ble", 0, Scan, false),
    scene("ble-gatt", "ble", 0, Gatt, false),
    scene("ble-advanced", "ble", 0, Advanced, false),
    scene("ble-at", "ble", 3, Ready, false),
    scene("ble-discover", "ble", 0, Choose, false),
    scene("ble-second", "ble", 1, Ready, false),
    scene("ble-params", "ble", 0, Ready, true),
    scene("ble-second-params", "ble", 1, Ready, true),
    scene("ble-at-params", "ble", 3, Ready, true),
    scene("tcp", "tcp", 0, Ready, false),
    scene("tcp-server", "tcp", 1, Ready, false),
    scene("tcp-advanced", "tcp", 0, Advanced, false),
    scene("tcp-error", "tcp", 0, Lost, false),
    scene("tcp-new", "tcp", 0, Choose, false),
    scene("tcp-second", "tcp", 2, Ready, false),
    scene("tcp-params", "tcp", 0, Ready, true),
    scene("tcp-second-params", "tcp", 2, Ready, true),
    scene("tcp-server-params", "tcp", 1, Ready, true),
    scene("tcp-error-params", "tcp", 0, Lost, true),
    scene("mqtt", "mqtt", 0, Ready, false),
    scene("mqtt-advanced", "mqtt", 0, Advanced, false),
    scene("mqtt-subscribe", "mqtt", 0, Subscribe, false),
    scene("mqtt-error", "mqtt", 2, Failure, false),
    scene("mqtt-new", "mqtt", 0, Choose, false),
    scene("mqtt-second", "mqtt", 1, Ready, false),
    scene("mqtt-params", "mqtt", 0, Ready, true),
    scene("mqtt-second-params", "mqtt", 1, Ready, true),
    scene("mqtt-error-params", "mqtt", 2, Failure, true),
];

fn lookup(id: &str) -> Option<Scene> {
    ALL.iter().copied().find(|s| s.id == id)
}
impl DeviceWorkspace {
    pub fn supports_scene(id: &str) -> bool {
        lookup(id).is_some()
    }
    pub fn stage_scene(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<JanusApp>,
    ) -> bool {
        let Some(scene) = lookup(id) else {
            return false;
        };
        // Construct on a clean scratch model; a failed request cannot disturb the current session.
        let mut next = Self::default();
        next.mock.next = self.mock.next;
        if !next.prepare(scene, window, cx) {
            return false;
        }
        *self = next;
        cx.notify();
        true
    }

    fn prepare(&mut self, scene: Scene, w: &mut Window, cx: &mut Context<JanusApp>) -> bool {
        let Scene {
            kind: k,
            target,
            state,
            params,
            ..
        } = scene;
        if params && state == Empty {
            self.editors.insert(
                (k, target),
                Editor::new(k, target, Profile::sample(k, target), w, cx),
            );
        }
        let l = self.mock.land.entry(k.to_owned()).or_default();
        l.selected = target;
        match state {
            Choose => return true,
            Empty => {
                l.empty = true;
                l.message = "未发现可用串口，请检查数据线和驱动后重新扫描。";
                return true;
            }
            Scan => {
                l.toggle_scan();
                l.results = 3;
                l.hold_scan = true;
                return l.scan;
            }
            Failure if params => {
                // A rejected open has no connected session. Keep the edit
                // controls made by begin(), not a synthetic RX/TX transcript.
                let Some(profile) = failure_profile(scene) else {
                    return false;
                };
                self.begin(k, sample_defaults(k, target, profile.clone()), w, cx);
                let Some((id, _, defaults)) = self.requests.remove(k) else {
                    return false;
                };
                if !retain_failed_draft(&mut self.mock, scene, id, profile) {
                    return false;
                }
                let Some(s) = self.mock.sessions.get_mut(&id) else {
                    return false;
                };
                defaults.apply(s);
                return self.fields.contains_key(&id);
            }
            Failure => {
                let Some(id) = self.mock.begin_profile(k, &Profile::sample(k, target)) else {
                    return false;
                };
                self.mock.complete(k, id);
                let l = &self.mock.land[k];
                return l.active.is_none() && targets(k)[target].failure == Some(l.message);
            }

            _ => {}
        }
        if target != 0 && self.open_sample(k, 0, w, cx).is_none() {
            return false;
        }
        let Some(id) = self.open_sample(k, target, w, cx) else {
            return false;
        };
        let Some(s) = self.mock.sessions.get_mut(&id) else {
            return false;
        };
        let Some(f) = self.fields.get_mut(&id) else {
            return false;
        };
        let Some(draft) = seed(s, state) else {
            return false;
        };
        // Only named offline screenshots may replace a draft, never a live tab.
        #[cfg(debug_assertions)]
        let draft = if state == Ready && !scene.params {
            std::env::var("JANUS_COMPOSER_FIXTURE")
                .ok()
                .and_then(|name| composer_fixture(&name))
                .unwrap_or(draft)
        } else {
            draft
        };
        f.tools.history = state == History;
        f.draft
            .update(cx, |input, cx| input.set_value(draft, w, cx));
        if state == Gatt {
            s.panel = Some(Panel::Gatt);
            s.ingest(s.epoch, false, vec![87], 1800, "180F / 2A19".into());
            f.tools.read_battery = true;
        }
        if state == Subscribe {
            s.panel = Some(Panel::Subscriptions);
            s.request_qos = 2;
            if s.subscribe_filter("lab/+/volt", 1700).is_err() {
                return false;
            }
            s.request_qos = 1;
            if s.subscribe_filter("test/#", 1750).is_ok() {
                return false;
            }
            if s.request_filter("lab/+/state", None).is_err() {
                return false;
            }
            f.tools.ack_done = s
                .lines
                .iter()
                .rev()
                .find(|line| line.tx)
                .map(|line| line.seq);
            s.ingest(
                s.epoch,
                true,
                b"status".to_vec(),
                1800,
                format!("{} · QoS 1", s.applied),
            );
            f.tools.ack_pending = Some(s.seq);
        }
        if params || state == Advanced {
            f.tools.advanced = state == Advanced;
            s.panel = Some(Panel::Config);
            s.config_epoch = s.epoch;
            s.staged = s.profile.clone();
        }
        self.mock.time = 2000;
        true
    }
    fn open_sample(
        &mut self,
        k: &'static str,
        target: usize,
        w: &mut Window,
        cx: &mut Context<JanusApp>,
    ) -> Option<u64> {
        self.mock.land.get_mut(k)?.selected = target;
        self.begin(
            k,
            sample_defaults(k, target, Profile::sample(k, target)),
            w,
            cx,
        );
        let (id, _, defaults) = self.requests.remove(k)?;
        self.mock.complete(k, id);
        let s = self.mock.sessions.get_mut(&id)?;
        defaults.apply(s);
        Some(id)
    }
}
fn sample_defaults(k: &str, target: usize, profile: Profile) -> MockDefaults {
    MockDefaults {
        profile: Some(profile),
        scroll: true,
        wrap: false,
        font: 13,
        lines: 2000,
        mib: 64,
        folder: r"D:\Janus\Fixture".into(),
        raw: true,
        text: false,
        stamp: true,
        rx_only: false,
        hex: false,
        eol: match (k, target) {
            ("ble", 3) => 3,
            ("ble" | "mqtt", _) => 0,
            _ => 1,
        },
    }
}

fn failure_profile(scene: Scene) -> Option<Profile> {
    let mut profile = Profile::sample(scene.kind, scene.target);
    match scene.id {
        "uart-error-params" => profile.baud = "9600".into(),
        "mqtt-error-params" => profile.host = "broker.example.org".into(),
        _ => return None,
    }
    Some(profile)
}

fn retain_failed_draft(mock: &mut Mock, scene: Scene, id: u64, profile: Profile) -> bool {
    let k = scene.kind;
    if mock.land.get(k).and_then(|l| l.pending) != Some((id, scene.target))
        || mock.open_profiles.get(&id) != Some(&profile)
        || failure_profile(scene).as_ref() != Some(&profile)
    {
        return false;
    }
    mock.complete(k, id);
    let Some(land) = mock.land.get_mut(k) else {
        return false;
    };
    if land.active.is_some() || targets(k)[scene.target].failure != Some(land.message) {
        return false;
    }
    let mut s = Session::new(id, k, scene.target);
    s.configure(profile);
    s.lost();
    s.error = match k {
        "uart" => land.message,
        "mqtt" => s.mqtt_tls_failure().unwrap_or(land.message),
        _ => return false,
    };
    s.panel = Some(Panel::Config);
    s.config_epoch = s.epoch;
    land.message = s.error;
    land.active = Some(id);
    mock.sessions.insert(id, s);
    true
}
fn seed(s: &mut Session, state: State) -> Option<String> {
    s.clear();
    s.rx = 0;
    s.tx = 0;
    s.seq = 0;
    let mut draft = String::from("AT+STATUS?");
    let target = s.target;
    let add = |s: &mut Session, tx: bool, v: &str, route: &str| {
        s.ingest(
            s.epoch,
            tx,
            v.as_bytes().to_vec(),
            s.seq * 171,
            route.into(),
        );
    };
    match s.kind {
        "uart" => {
            for (tx, val) in [
                (true, "AT+STATUS?"),
                (false, "+STATUS: READY"),
                (true, "AT+STREAM=1"),
                (false, "OK"),
                (false, "TEMP=25.68"),
                (false, "VOLT=3.099"),
                (false, "TEMP=25.64"),
                (false, "VOLT=3.100"),
                (false, "TEMP=25.65"),
                (false, "VOLT=3.102"),
            ] {
                let value = if target == 1 {
                    val.replace("25.", "21.").replace("3.", "2.")
                } else {
                    val.to_string()
                };
                add(s, tx, &value, "UART");
            }
            if state == History {
                s.history = [
                    "AT",
                    "AT+STREAM=0",
                    "AT+VERSION?",
                    "AT+STREAM=1",
                    "AT+STATUS?",
                ]
                .into_iter()
                .map(str::to_string)
                .collect();
                s.pause();
            }
            if state == Hex {
                s.send_hex = true;
                s.eol = 0;
                draft = "41 54 0".into();
            }
        }
        "ble" if s.native_ble() => {
            s.route = 1;
            s.notify = true;
            s.send_hex = true;
            s.display_hex = true;
            draft = "01 00".into();
            let route = if target == 1 {
                "FFE1 · Notify"
            } else {
                "FFF1 · Notify"
            };
            for v in ["T=25.8", "T=25.7", "T=25.9", "T=25.6", "T=25.9"] {
                add(s, false, v, route);
            }
        }
        "ble" => {
            draft = "AT+STATE?".into();
            for (tx, val) in [
                (true, "AT+SCAN"),
                (false, "OK"),
                (false, "+SCAN: Sensor A, -45"),
                (false, "+SCAN: Sensor B, -62"),
                (false, "+SCAN: END"),
                (true, "AT+STATE?"),
                (false, "+STATE: IDLE"),
                (false, "OK"),
            ] {
                add(
                    s,
                    tx,
                    val,
                    if tx {
                        "AT"
                    } else if val.starts_with("+SCAN") {
                        "EVENT"
                    } else {
                        "RSP"
                    },
                );
            }
        }
        "tcp" => {
            if s.listener() {
                s.route = 1;
            }
            let route = s.route_label();
            draft = "GET TEMP".into();
            add(s, true, &draft, &route);
            for n in [47, 48, 50, 54, 52, 51] {
                add(
                    s,
                    false,
                    &format!("TEMP={}.{n}", if target == 0 { 25 } else { 21 }),
                    &route,
                );
            }
            if state == Lost {
                s.error = "对端已关闭连接";
            }
        }
        "mqtt" => {
            draft = r#"{"cmd":"status"}"#.into();
            s.request_qos = 1;
            let root = if target == 1 { "qa" } else { "lab" };
            s.subscribe_filter(&format!("{root}/+/temp"), 0).ok()?;
            for (sensor, n) in [("A", 64), ("B", 18), ("A", 65)] {
                add(
                    s,
                    false,
                    &format!("{{\"value\":{}.{n}}}", if target == 0 { 25 } else { 21 }),
                    &format!("{root}/{sensor}/temp"),
                );
            }
            s.send(s.epoch, &draft, 1650).ok()?;
        }
        _ => return None,
    }
    if state == Lost {
        s.lost();
    }
    Some(draft)
}

#[cfg(any(debug_assertions, test))]
fn composer_fixture(name: &str) -> Option<String> {
    let count = match name {
        "three" => 3,
        "six" => 6,
        "overflow" => 10,
        "wrap" => return Some("sensor_01=24.50; sensor_02=41.20; ".repeat(40)),
        _ => return None,
    };
    Some(
        (1..=count)
            .map(|n| format!("READ SENSOR {n:02}"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oversized_drafts_keep_all_rows_and_restore_independently_across_sessions() {
        for (name, rows) in [("three", 3), ("six", 6), ("overflow", 10), ("wrap", 1)] {
            let text = composer_fixture(name).unwrap();
            assert_eq!(text.lines().count(), rows);
            let mut sessions: Vec<_> = ["uart", "ble", "tcp", "mqtt"]
                .into_iter()
                .enumerate()
                .map(|(i, k)| {
                    let mut s = Session::new(i as u64 + 1, k, 0);
                    s.history.push_back(format!("prior {k}"));
                    assert_eq!(
                        s.recall(true, format!("{k}:{text}")),
                        Some(format!("prior {k}"))
                    );
                    s
                })
                .collect();
            for s in sessions.iter_mut().rev() {
                assert_eq!(
                    s.recall(false, String::new()),
                    Some(format!("{}:{text}", s.kind))
                );
            }
        }
        assert!(composer_fixture("other").is_none());
    }
    #[test]
    fn r54_inventory_is_closed_and_unique() {
        let mut ids = std::collections::BTreeSet::new();
        for sc in ALL {
            assert!(ids.insert(sc.id));
            assert!(DeviceWorkspace::supports_scene(sc.id));
            assert!(sc.target < targets(sc.kind).len());
            assert_eq!(sc.params, sc.id.ends_with("-params"));
            assert!(!DeviceWorkspace::supports_scene(&format!(
                "{}-extra",
                sc.id
            )));
        }
        for (kind, n) in [("uart", 17), ("ble", 10), ("tcp", 10), ("mqtt", 9)] {
            assert_eq!(ALL.iter().filter(|sc| sc.kind == kind).count(), n);
        }
        assert_eq!(ids.len(), 46);
    }
    #[test]
    fn terminal_samples_are_distinct_and_never_start_recording() {
        for sc in ALL.iter().filter(|sc| {
            matches!(
                sc.state,
                Ready | Hex | History | Lost | Advanced | Gatt | Subscribe
            )
        }) {
            let mut s = Session::new(1, sc.kind, sc.target);
            let draft = seed(&mut s, sc.state).expect(sc.id);
            assert!(!draft.is_empty());
            assert_eq!(!s.online, sc.state == Lost);
            assert_eq!(s.paused.is_some(), sc.state == History);
            assert_eq!(s.send_hex, s.native_ble() || sc.state == Hex);
            assert_eq!(s.recording.phase, Phase::Idle);
            if sc.state == Hex {
                assert!(s.error.is_empty());
                assert_eq!(
                    s.hex_error(&draft),
                    Some("HEX 需要完整字节（每字节两位，如 41 42）")
                );
            }
            if s.native_ble() {
                assert!(s.notify && s.route == 1);
            }
            if s.listener() {
                assert_eq!(s.route, 1);
            }
            if s.kind == "mqtt" {
                assert_eq!(s.subscriptions.len(), 1);
            }
            assert!(s.rx > 0);
        }
    }
}

#[cfg(test)]
mod parity_coverage {
    use super::*;
    #[test]
    fn error_parameter_routes_keep_only_offline_drafts() {
        for id in ["uart-error-params", "mqtt-error-params"] {
            let scene = lookup(id).unwrap();
            let k = scene.kind;
            let mut mock = Mock::default();
            mock.land.entry(k.into()).or_default().selected = scene.target;
            let profile = failure_profile(scene).unwrap();
            let request = mock.begin_profile(k, &profile).unwrap();
            assert!(retain_failed_draft(&mut mock, scene, request, profile));
            assert_eq!(mock.land[k].active, Some(request));
            assert!(mock.land[k].recent.is_empty() && mock.open_profiles.is_empty());
            let s = mock.sessions.get_mut(&request).unwrap();
            assert_eq!(s.panel, Some(Panel::Config));
            assert_eq!(s.config_epoch, s.epoch);
            assert_eq!(s.staged, s.profile);
            if k == "uart" {
                assert_eq!(s.name(), "COM5");
                assert_eq!(s.applied, "9600");
            } else {
                assert_eq!(s.profile.host, "broker.example.org");
                assert!(s.profile.tls && s.error.contains("未发送凭据"));
            }
            s.tick(5000);
            assert!(s.lines.is_empty() && s.rx == 0 && s.tx == 0);
            assert!(!s.online && s.send(s.epoch, "test", 5001).is_err());
            s.reconnect();
            assert!(!s.online && s.lines.is_empty());
        }
        for id in [
            "uart-error",
            "mqtt-error",
            "uart-empty-params",
            "uart-params",
        ] {
            assert!(failure_profile(lookup(id).unwrap()).is_none());
        }
    }
    #[test]
    fn nine_extensions_never_fall_back_to_an_ordinary_session() {
        for (id, state) in [
            ("uart-advanced", Advanced),
            ("ble-advanced", Advanced),
            ("tcp-advanced", Advanced),
            ("mqtt-advanced", Advanced),
            ("ble-gatt", Gatt),
            ("mqtt-subscribe", Subscribe),
            ("uart-empty-params", Empty),
            ("uart-error-params", Failure),
            ("mqtt-error-params", Failure),
        ] {
            let sc = lookup(id).unwrap();
            assert_eq!(sc.state, state);
            if state == Failure {
                assert!(targets(sc.kind)[sc.target].failure.is_some());
            }
            if matches!(state, Empty | Failure) {
                assert!(sc.params);
            }
        }
    }
}
