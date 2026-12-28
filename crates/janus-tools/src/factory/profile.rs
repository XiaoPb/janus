//! Read-only compilation of legacy factory YAML. No transport or file access.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Chip {
    Gh3036,
    Gh3220,
}
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Pathway {
    Probe,
    Mcu,
    App,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    project: String,
    version: String,
    chip: Chip,
    compute_mode: Option<Pathway>,
    #[serde(rename = "description")]
    _description: Option<String>,
    global: Global,
    tests: BTreeMap<Item, Test>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Global {
    default_operator: String,
    fail_action: FailAction,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Test {
    enabled: bool,
    mode: Option<u8>,
    channels: Option<usize>,
    unit: Option<String>,
    #[serde(rename = "description")]
    _description: Option<String>,
    #[serde(default)]
    compute: Compute,
    global_threshold: Option<Rule>,
    #[serde(default)]
    channel_rules: Vec<Rule>,
}
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Compute {
    pub sample_rate_hz: Option<u32>,
    pub min_number: Option<u32>,
    pub skip_number: Option<u32>,
    pub is_continuous: Option<bool>,
    pub timeout_ms: Option<u32>,
    pub gain_k: Option<f64>,
    pub led_current_ma: Option<f64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    channels: Option<Vec<usize>>,
    operator: Option<String>,
    value: Option<f64>,
    range: Option<[f64; 2]>,
    #[serde(rename = "description")]
    _description: Option<String>,
}
impl Rule {
    fn compile(&self, default: &str) -> Result<Threshold, String> {
        let op = self.operator.as_deref().unwrap_or(default);
        let t = match (op, self.value, self.range) {
            ("lt", Some(v), None) => Threshold::Lt(v),
            ("le", Some(v), None) => Threshold::Le(v),
            ("gt", Some(v), None) => Threshold::Gt(v),
            ("ge", Some(v), None) => Threshold::Ge(v),
            ("eq", Some(v), None) => Threshold::Eq(v),
            ("ne", Some(v), None) => Threshold::Ne(v),
            ("range", None, Some(r)) => Threshold::Range(r),
            ("present", None, None) => Threshold::Present,
            _ => return Err(format!("invalid operands for {op}")),
        };
        if !t.valid() {
            return Err("invalid threshold bounds".into());
        }
        Ok(t)
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct Profile {
    pub project: String,
    pub version: String,
    pub chip: Chip,
    pub pathway: Pathway,
    pub sha256: String,
    pub fail_action: FailAction,
    pub steps: Vec<Step>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Step {
    pub item: Item,
    pub mode: u8,
    pub unit: String,
    pub compute: Compute,
    pub thresholds: Vec<Threshold>,
    pub needs_environment: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct Channel {
    pub index: usize,
    pub value: Option<f64>,
    pub threshold: Threshold,
    pub passed: bool,
}
impl Step {
    pub fn evaluate(&self, values: &[Option<f64>]) -> Result<Vec<Channel>, String> {
        if values.len() != self.thresholds.len() {
            return Err(format!(
                "{:?}: expected {} channels, got {}",
                self.item,
                self.thresholds.len(),
                values.len()
            ));
        }
        Ok(self
            .thresholds
            .iter()
            .copied()
            .zip(values)
            .enumerate()
            .map(|(index, (threshold, &v))| {
                let value = v.filter(|x| x.is_finite());
                Channel {
                    index,
                    value,
                    threshold,
                    passed: value.is_some_and(|x| threshold.evaluate(x)),
                }
            })
            .collect())
    }
}
/// Read-only projection of the original YAML order, not effective per-channel
/// slots: later overlapping legacy rules must remain visible to the editor.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelRuleView {
    pub channels: Vec<usize>,
    pub threshold: Threshold,
}

impl Profile {
    pub fn channel_rule_views(
        bytes: &[u8],
        expected: Chip,
        item: Item,
    ) -> Result<Vec<ChannelRuleView>, String> {
        let plan = Self::parse(bytes, expected)?;
        if !plan.steps.iter().any(|step| step.item == item) {
            return Err("channel rules require an enabled measurement".into());
        }
        let yaml: serde_yaml::Value = serde_yaml::from_slice(bytes).map_err(|e| e.to_string())?;
        let mut doc: Document = serde_yaml::from_value(yaml).map_err(|e| e.to_string())?;
        let test = doc.tests.remove(&item).ok_or("missing measurement")?;
        test.channel_rules
            .into_iter()
            .map(|rule| {
                let threshold = rule.compile(&doc.global.default_operator)?;
                let channels = rule.channels.ok_or("missing selector")?;
                Ok(ChannelRuleView {
                    channels,
                    threshold,
                })
            })
            .collect()
    }

    pub fn parse(bytes: &[u8], expected: Chip) -> Result<Self, String> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err("YAML exceeds 128 KiB".into());
        }
        // Value rejects duplicate mapping keys before BTreeMap can replace them.
        let yaml: serde_yaml::Value = serde_yaml::from_slice(bytes).map_err(|e| e.to_string())?;
        let doc: Document = serde_yaml::from_value(yaml).map_err(|e| e.to_string())?;
        if doc.chip != expected || doc.project.trim().is_empty() || doc.version.trim().is_empty() {
            return Err("invalid project, version or chip".into());
        }
        let pathway = match (expected, doc.compute_mode) {
            (Chip::Gh3036, None | Some(Pathway::Probe)) => Pathway::Probe,
            (Chip::Gh3220, Some(mode @ (Pathway::Mcu | Pathway::App))) => mode,
            _ => return Err("missing or incompatible compute_mode".into()),
        };
        let default = &doc.global.default_operator;
        if !matches!(
            default.as_str(),
            "lt" | "le" | "gt" | "ge" | "eq" | "ne" | "range" | "present"
        ) {
            return Err("unknown default_operator".into());
        }
        let mut tests = doc.tests;
        let mut steps = Vec::new();
        for (index, item) in ITEMS.into_iter().enumerate() {
            let Some(test) = tests.remove(&item) else {
                if index < 2 {
                    return Err(format!("missing {item:?}"));
                }
                continue;
            };
            if !test.enabled {
                if index < 2 && !(item == Item::ChipUid && pathway == Pathway::App) {
                    return Err(format!("required {item:?} disabled"));
                }
                continue;
            }
            if item == Item::ChipUid && pathway == Pathway::App {
                return Err("GH3220 App cannot verify UID".into());
            }
            let step = compile_step(test, index, item, expected, pathway, default)
                .map_err(|e| format!("{item:?}: {e}"))?;
            steps.push(step);
        }
        Ok(Self {
            project: doc.project,
            version: doc.version,
            chip: expected,
            pathway,
            sha256: format!("{:x}", Sha256::digest(bytes)),
            fail_action: doc.global.fail_action,
            steps,
        })
    }
}
fn compile_step(
    test: Test,
    index: usize,
    item: Item,
    chip: Chip,
    pathway: Pathway,
    default: &str,
) -> Result<Step, String> {
    let mode = 1u8 << index;
    if test.mode != Some(mode) {
        return Err("unexpected mode".into());
    }
    let count = match (chip, item) {
        (_, Item::ChipInit) => 1,
        (Chip::Gh3036, Item::ChipUid) => 2,
        (Chip::Gh3220, _) if pathway == Pathway::Mcu => [1, 16, 4, 24, 24, 24][index],
        _ => test.channels.ok_or("missing channels")?,
    };
    if !(1..=MAX_CHANNELS).contains(&count) || test.channels.is_some_and(|n| n != count) {
        return Err(format!("invalid channels, expected {count}"));
    }
    let c = &test.compute;
    if c.timeout_ms
        .is_some_and(|t| !(1..=MAX_WAIT_MS).contains(&t))
        || c.min_number == Some(0)
        || c.sample_rate_hz == Some(0)
        || u64::from(c.min_number.unwrap_or(100)) + u64::from(c.skip_number.unwrap_or(0)) > 100_000
        || [c.gain_k, c.led_current_ma]
            .into_iter()
            .flatten()
            .any(|v| !v.is_finite() || v <= 0.)
    {
        return Err("invalid compute parameters".into());
    }
    let fallback = if let Some(r) = test.global_threshold {
        if r.channels.is_some() {
            return Err("global threshold has channels".into());
        }
        Some(r.compile(default)?)
    } else {
        match item {
            Item::ChipUid => Some(Threshold::Present),
            Item::ChipInit => Some(Threshold::Eq(1.)),
            _ => None,
        }
    };
    let mut slots = vec![None; count];
    for rule in test.channel_rules {
        let threshold = rule.compile(default)?;
        let channels = rule
            .channels
            .filter(|v| !v.is_empty())
            .ok_or("empty channel selector")?;
        for i in channels {
            slots
                .get_mut(i)
                .ok_or("channel index out of range")?
                .get_or_insert(threshold);
        }
    }
    let thresholds = slots
        .into_iter()
        .map(|v| v.or(fallback).ok_or("uncovered channel"))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Step {
        item,
        mode,
        unit: test.unit.unwrap_or_default(),
        compute: test.compute,
        thresholds,
        needs_environment: item == Item::Lplctr,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replay {
    source: String,
    items: Vec<Reading>,
    cancelled_item: Option<u8>,
    settled_at_ms: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    item: u8,
    words: Vec<u16>,
    retried: bool,
    sampling_ms: Option<u64>,
}

impl Profile {
    /// This input is untrusted, even when a caller claims a successful replay.
    pub fn evaluate_replay(&self, bytes: &[u8]) -> Result<serde_json::Value, String> {
        self.analyze(bytes).map(|(report, _)| report)
    }
    fn analyze(&self, bytes: &[u8]) -> Result<(serde_json::Value, Replay), String> {
        use serde_json::json;
        if self.chip != Chip::Gh3220
            || self.pathway != Pathway::Mcu
            || bytes.len() > MAX_INPUT_BYTES
        {
            return Err("expected a bounded GH3220 MCU replay".into());
        }
        let replay: Replay = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if replay.source != "offline"
            || replay.cancelled_item.is_some()
            || replay.items.len() != self.steps.len()
        {
            return Err("unexpected source, cancelled or incomplete replay".into());
        }
        let mut rows = vec![];
        let mut failed = false;
        for (step, r) in self.steps.iter().zip(&replay.items) {
            if ITEMS.get(usize::from(r.item)) != Some(&step.item)
                || (r.retried && step.item != Item::ChipUid)
                || r.words.len() != step.thresholds.len()
            {
                return Err(format!("wrong item, size or retry at {:?}", step.item));
            }
        }
        for (step, r) in self.steps.iter().zip(&replay.items) {
            let values = r
                .words
                .iter()
                .map(|&v| Some(f64::from(v)))
                .collect::<Vec<_>>();
            let channels = step.evaluate(&values)?;
            let fault = match step.item {
                Item::ChipInit if r.words != [1] => Some("initialization_failed"),
                Item::ChipUid if r.words.iter().all(|&v| v == 0) => Some("empty_uid"),
                _ if channels.iter().any(|v| !v.passed) => Some("threshold"),
                _ => None,
            };
            failed |= fault.is_some();
            let uid = (step.item == Item::ChipUid).then(|| {
                r.words
                    .iter()
                    .flat_map(|v| v.to_be_bytes())
                    .collect::<Vec<_>>()
            });
            rows.push(
                json!({"item":step.item,"unit":step.unit,"channels":channels,"uid":uid,
                "fault":fault,"retried":r.retried,"sampling_ms":r.sampling_ms}),
            );
            if failed && self.fail_action == FailAction::Stop {
                break;
            }
        }
        Ok((
            json!({"source":"offline","project":self.project,"version":self.version,"config_sha256":self.sha256,
            "settled_at_ms":replay.settled_at_ms,"thresholds_met":!failed,"evaluated":rows.len(),"planned":self.steps.len(),"rows":rows}),
            replay,
        ))
    }
}

impl Profile {
    /// Offline evidence has no wall clock or verified hardware identity. Only
    /// fixed labels and numbers are emitted, never user-supplied CSV fragments.
    pub fn replay_csv(&self, bytes: &[u8]) -> Result<String, String> {
        let (report, replay) = self.analyze(bytes)?;
        let evaluated = report["rows"].as_array().ok_or("invalid evaluation")?;
        let readings = &replay.items[..evaluated.len()];
        let names = [
            "chip_init",
            "chip_uid",
            "base_noise",
            "ppg_noise",
            "lpctr",
            "lplctr",
        ];
        let mut columns = Vec::new();
        let mut cells = Vec::new();
        let mut push = |name: String, value: String| {
            columns.push(name);
            cells.push(value)
        };
        let fault = evaluated
            .iter()
            .find_map(|r| r["fault"].as_str())
            .unwrap_or("");
        let words = |id| {
            readings
                .iter()
                .find(|r| r.item == id)
                .map_or(&[][..], |r| r.words.as_slice())
        };
        let value = |id, i: usize| words(id).get(i).map(u16::to_string).unwrap_or_default();
        let uid = words(1)
            .iter()
            .map(|v| format!("{v:04X}"))
            .collect::<String>();
        for (key, v) in [
            ("timestamp", String::new()),
            ("datetime", String::new()),
            (
                "overall_result",
                if fault.is_empty() {
                    "OFFLINE_OK"
                } else {
                    "OFFLINE_FAIL"
                }
                .into(),
            ),
            ("error_code", fault.into()),
            ("device_info", "offline".into()),
            ("chip_init_status", value(0, 0)),
            ("compute_mode", "mcu".into()),
            ("uuid", uid),
        ] {
            push(key.into(), v)
        }
        for i in 0..4 {
            push(format!("base_noise_{i}"), value(2, i))
        }
        for i in 0..32 {
            for id in 3..=5 {
                push(format!("{}_{i}", names[id as usize]), value(id, i))
            }
        }
        let counts = readings
            .iter()
            .map(|r| format!("{}={}", names[r.item as usize], r.words.len()))
            .collect::<Vec<_>>()
            .join(";");
        let elapsed = readings
            .iter()
            .try_fold(0u64, |sum, r| sum.checked_add(r.sampling_ms?));
        if elapsed.is_some_and(|ms| ms > replay.settled_at_ms) {
            return Err("sampling time exceeds trace".into());
        }
        push("mpt_counts".into(), counts);
        // A threshold violation is not a firmware/transport error.
        push("mpt_error".into(), String::new());
        push(
            "mpt_sampling_ms".into(),
            elapsed
                .filter(|&v| v > 0)
                .map(|v| v.to_string())
                .unwrap_or_default(),
        );
        Ok(format!("{}\r\n{}\r\n", columns.join(","), cells.join(",")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const YAML: &str = r#"
project: bench
version: "1.1"
chip: gh3220
compute_mode: mcu
global: {default_operator: lt, fail_action: continue}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
  base_noise:
    enabled: true
    mode: 4
    channels: 4
    global_threshold: {operator: range, range: [0, 10]}
    channel_rules:
      - {channels: [0], value: 5}
      - {channels: [0, 1], operator: present}
"#;
    fn parse(s: &str) -> Result<Profile, String> {
        Profile::parse(s.as_bytes(), Chip::Gh3220)
    }
    #[test]
    fn offline_csv_preserves_interleaving_and_blank_columns() {
        let mut yaml = YAML.to_string();
        for (id, key) in [(3, "ppg_noise"), (4, "lpctr"), (5, "lplctr")] {
            yaml.push_str(&format!(
                "  {key}: {{enabled: true, mode: {}, global_threshold: {{operator: present}}}}\n",
                1 << id
            ));
        }
        let profile = parse(&yaml).unwrap();
        let items = [1, 16, 4, 24, 24, 24]
            .into_iter()
            .enumerate()
            .map(|(i, n)| {
                json!({
                    "item":i,"words":vec![i+1;n],"retried":false,"sampling_ms":5
                })
            })
            .collect::<Vec<_>>();
        let bytes =
            serde_json::to_vec(&json!({"source":"offline","items":items,"settled_at_ms":99}))
                .unwrap();
        let csv = profile.replay_csv(&bytes).unwrap();
        let rows = csv
            .lines()
            .map(|s| s.split(',').collect::<Vec<_>>())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].len(), 111);
        assert_eq!(rows[1].len(), 111);
        assert_eq!(&rows[0][12..15], ["ppg_noise_0", "lpctr_0", "lplctr_0"]);
        assert_eq!(&rows[1][81..84], ["4", "5", "6"]);
        assert!(rows[1][84..108].iter().all(|s| s.is_empty()));
        assert_eq!(rows[1][2], "OFFLINE_OK");
        assert_eq!(rows[1][110], "30");
    }
    #[test]
    fn ordered_channel_rules_and_missing_data() {
        let p = parse(YAML).unwrap();
        let step = &p.steps[2];
        let v = step
            .evaluate(&[Some(5.), None, Some(10.), Some(0.)])
            .unwrap();
        assert_eq!(
            v.iter().map(|v| v.passed).collect::<Vec<_>>(),
            [false, false, true, true]
        );
        assert!(step.evaluate(&[Some(2.)]).is_err());
        assert!(!Threshold::Present.evaluate(f64::NAN));
        assert!(
            parse(
                &YAML
                    .replace("base_noise", "lplctr")
                    .replace("mode: 4", "mode: 32")
                    .replace("channels: 4", "channels: 24")
            )
            .unwrap()
            .steps[2]
                .needs_environment
        );
    }
    #[test]
    fn rejects_unusable_configuration() {
        for (a, b) in [
            ("gh3220", "gh3036"),
            ("mode: 4", "mode: 8"),
            ("channels: 4", "channels: 24"),
            ("[0, 10]", "[10, 0]"),
            ("value: 5", "value: .nan"),
            ("channels: [0]", "channels: [4]"),
            ("compute_mode: mcu", "compute_mode: app"),
            ("project: bench", "project: a\nproject: b"),
            ("global_threshold", "global_thresholdd"),
            ("operator: range", "operator: invalid"),
        ] {
            assert!(parse(&YAML.replace(a, b)).is_err(), "{b}")
        }
        assert!(Profile::parse(YAML.as_bytes(), Chip::Gh3036).is_err());
        assert!(Profile::parse(&vec![0; MAX_INPUT_BYTES + 1], Chip::Gh3036).is_err());
    }
    #[test]
    fn continued_failure_is_latched_and_uid_bytes_are_big_endian() {
        let mut replay = json!({"source":"offline","settled_at_ms":500,"cancelled_item":null,"items":[
            {"item":0,"words":[0],"retried":false},{"item":1,"words":vec![0x1234;16],"retried":true},
            {"item":2,"words":[1,2,3,4],"retried":false}]});
        let run = |config: &str, input: &serde_json::Value| {
            parse(config)
                .unwrap()
                .evaluate_replay(input.to_string().as_bytes())
        };
        let r = run(YAML, &replay).unwrap();
        assert_eq!(r["thresholds_met"], false);
        assert_eq!(r["evaluated"], 3);
        assert_eq!(r["rows"][1]["uid"][0], 18);
        assert_eq!(r["rows"][1]["uid"][1], 52);
        assert_eq!(
            run(&YAML.replace("continue", "stop"), &replay).unwrap()["evaluated"],
            1
        );
        replay["items"][0]["words"] = json!([1]);
        assert_eq!(run(YAML, &replay).unwrap()["thresholds_met"], true);
        replay["items"][1]["words"] = json!(vec![0; 16]);
        assert_eq!(run(YAML, &replay).unwrap()["thresholds_met"], false);
        replay["cancelled_item"] = json!(2);
        assert!(run(YAML, &replay).is_err());
    }
}
