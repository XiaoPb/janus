//! V1 engineering CSV is a long-form projection of a terminal JSON snapshot.
//! It is neither the offline 111-column replay nor a production release verdict.
use super::FactoryTask;
use crate::factory::{
    Item, Threshold,
    profile::{Chip, Pathway},
};
use serde::Deserialize;
use std::fmt::Write;

const MAX_FIELD: usize = 64 * 1024;
const COLUMNS: [&str; 31] = [
    "csv_schema",
    "source",
    "chip",
    "run_id",
    "started_unix_ms",
    "elapsed_ms",
    "project",
    "version",
    "config_sha256",
    "fault",
    "recovery",
    "cleanup_error",
    "failed_phase",
    "last_rejection_hex",
    "item",
    "mode_hex",
    "table_sha256",
    "register_pairs",
    "item_status",
    "item_fault",
    "item_elapsed_ms",
    "retried",
    "words_hex",
    "channel",
    "value_kind",
    "value",
    "unit",
    "operator",
    "limit",
    "upper_limit",
    "channel_status",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    schema: u8,
    source: String,
    run_id: u64,
    started_unix_ms: u64,
    elapsed_ms: u64,
    profile: Plan,
    rows: Vec<ResultRow>,
    fault: Option<String>,
    recovery: String,
    cleanup_error: Option<String>,
    last_rejection: Option<Vec<u8>>,
    downloads: Option<Vec<Download>>,
    failed_phase: Option<String>,
}
#[derive(Deserialize)]
struct Plan {
    chip: Chip,
    pathway: Pathway,
    project: String,
    version: String,
    sha256: String,
    steps: Vec<Step>,
}
#[derive(Deserialize)]
struct Step {
    item: Item,
    mode: u8,
    unit: String,
    thresholds: Vec<Threshold>,
}
#[derive(Deserialize)]
struct Download {
    item: Item,
    sha256: String,
    count: usize,
}
#[derive(Deserialize)]
struct ResultRow {
    item: Item,
    words: Vec<u16>,
    channels: Vec<Channel>,
    elapsed_ms: u64,
    retried: bool,
    fault: Option<String>,
}
#[derive(Deserialize)]
struct Channel {
    index: usize,
    value: Option<f64>,
    passed: bool,
    threshold: Threshold,
}

// Spreadsheet text only. Numeric fields come from typed values. Never insert
// untrusted strings verbatim, even inside quotes: Excel evaluates quoted formulas.
fn text(value: &str) -> Option<String> {
    if value.len() > MAX_FIELD {
        return None;
    }
    let mut result = String::new();
    let first = value.trim_start_matches(|c: char| {
        c.is_whitespace()
            || c.is_control()
            || matches!(c, '\u{feff}' | '\u{200b}' | '\u{200c}' | '\u{200d}')
    });
    if first.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠']) {
        result.push('\'')
    }
    for c in value.chars() {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            result.extend(c.escape_default())
        } else {
            result.push(c)
        }
    }
    if result.len() > MAX_FIELD {
        return None;
    }
    if result.contains([',', '"']) {
        result = format!("\"{}\"", result.replace('"', "\"\""));
    }
    Some(result)
}
fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|v| v.is_ascii_hexdigit())
}
fn token(value: &Option<String>) -> Option<&str> {
    let Some(s) = value else { return Some("") };
    (!s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
        .then_some(s)
}
fn describe(item: Item) -> (&'static str, u8, usize) {
    match item {
        Item::ChipInit => ("chip_init", 1, 1),
        Item::ChipUid => ("chip_uid", 2, 16),
        Item::BaseNoise => ("base_noise", 4, 4),
        Item::PpgNoise => ("ppg_noise", 8, 24),
        Item::Lpctr => ("lpctr", 16, 24),
        Item::Lplctr => ("lplctr", 32, 24),
    }
}
fn rule(threshold: Threshold) -> (&'static str, String, String) {
    let (op, limit) = match threshold {
        Threshold::Lt(v) => ("lt", v),
        Threshold::Le(v) => ("le", v),
        Threshold::Gt(v) => ("gt", v),
        Threshold::Ge(v) => ("ge", v),
        Threshold::Eq(v) => ("eq", v),
        Threshold::Ne(v) => ("ne", v),
        Threshold::Range([a, b]) => return ("range", a.to_string(), b.to_string()),
        Threshold::Present => return ("present", String::new(), String::new()),
    };
    (op, limit.to_string(), String::new())
}
impl FactoryTask {
    /// Convert a snapshot returned by `engineering_report` on a worker thread.
    /// Does not open files or consult the live task. None indicates incompatible
    /// input or exceeded CSV limits. Conversion cannot authenticate a snapshot.
    pub fn engineering_csv(report: &[u8]) -> Option<Vec<u8>> {
        if report.len() > crate::MAX_PLOT_CSV_BYTES {
            return None;
        }
        let report: Report = serde_json::from_slice(report).ok()?;
        let p = &report.profile;
        let chip = match (report.source.as_str(), p.chip, p.pathway) {
            ("engineering_rpc_mcu", Chip::Gh3036, Pathway::Probe) => "gh3036",
            ("engineering_mpt", Chip::Gh3220, Pathway::Mcu) => "gh3220",
            _ => return None,
        };
        let rpc = p.chip == Chip::Gh3036;
        let n = p.steps.len();
        if report.schema != 1
            || !(2..=6).contains(&n)
            || p.steps[0].item != Item::ChipInit
            || p.steps[1].item != Item::ChipUid
            || p.steps.windows(2).any(|v| v[0].item >= v[1].item)
            || p.project.trim().is_empty()
            || p.version.trim().is_empty()
            || !digest(&p.sha256)
            || report.rows.len() > n
            || (report.rows.len() < n && report.fault.is_none())
            || !matches!(
                report.recovery.as_str(),
                "confirmed" | "unknown" | "not_entered"
            )
            || report.downloads.as_ref().map(Vec::len) != rpc.then_some(n - 2)
            || report
                .last_rejection
                .as_ref()
                .is_some_and(|v| v.len() > 255)
        {
            return None;
        }
        let project = text(&p.project)?;
        let version = text(&p.version)?;
        let rejection = report
            .last_rejection
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|b| format!("0x{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        let head = [
            "1",
            &report.source,
            chip,
            &report.run_id.to_string(),
            &report.started_unix_ms.to_string(),
            &report.elapsed_ms.to_string(),
            &project,
            &version,
            &p.sha256,
            token(&report.fault)?,
            &report.recovery,
            token(&report.cleanup_error)?,
            token(&report.failed_phase)?,
            &rejection,
        ]
        .join(",");
        let mut csv = format!("\u{feff}{}\r\n", COLUMNS.join(","));
        for (i, step) in p.steps.iter().enumerate() {
            let (item, mode, mpt_width) = describe(step.item);
            let half_uid = rpc && step.item == Item::ChipUid;
            let channels = step.thresholds.len();
            let width = if !rpc {
                mpt_width
            } else if half_uid {
                2
            } else if i == 0 {
                1
            } else {
                channels
            };
            if step.mode != mode || channels != width || (rpc && !(1..=20).contains(&channels)) {
                return None;
            }
            let table = if rpc && i >= 2 {
                let d = report.downloads.as_ref()?.get(i - 2)?;
                if d.item != step.item || !digest(&d.sha256) || !(1..=300).contains(&d.count) {
                    return None;
                }
                Some(d)
            } else {
                None
            };
            let row = report.rows.get(i);
            let mut words = String::new();
            let (item_status, item_fault) = if let Some(r) = row {
                if r.item != step.item
                    || r.channels.len() != channels
                    || r.words.len() > if rpc { 20 } else { 24 }
                    || (r.fault.is_none() && r.words.len() != if half_uid { 16 } else { channels })
                {
                    return None;
                }
                for &word in &r.words {
                    if !words.is_empty() {
                        words.push(' ')
                    }
                    write!(words, "0x{word:04X}").ok()?;
                }
                (
                    if r.fault.is_some() {
                        "failed"
                    } else {
                        "completed"
                    },
                    token(&r.fault)?,
                )
            } else {
                ("unreported", "")
            };
            let unit = text(&step.unit)?;
            let value_kind = if half_uid { "uid_half_valid" } else { "word" };
            let detail = [
                item,
                &format!("0x{mode:02X}"),
                table.map_or("", |d| &d.sha256),
                &table.map(|d| d.count.to_string()).unwrap_or_default(),
                item_status,
                item_fault,
                &row.map(|r| r.elapsed_ms.to_string()).unwrap_or_default(),
                &row.map(|r| r.retried.to_string()).unwrap_or_default(),
                &words,
            ]
            .join(",");
            for (index, &threshold) in step.thresholds.iter().enumerate() {
                let (op, limit, upper) = rule(threshold);
                let (value, status) = if let Some(r) = row {
                    let channel = &r.channels[index];
                    if channel.index != index || channel.threshold != threshold {
                        return None;
                    }
                    match channel.value {
                        Some(v) => (
                            v.to_string(),
                            if channel.passed { "met" } else { "not_met" },
                        ),
                        None if !channel.passed => (String::new(), "missing"),
                        _ => return None,
                    }
                } else {
                    (String::new(), "not_evaluated")
                };
                write!(csv,"{head},{detail},{index},{value_kind},{value},{unit},{op},{limit},{upper},{status}\r\n").ok()?;
                if csv.len() > crate::MAX_PLOT_CSV_BYTES {
                    return None;
                }
            }
        }
        Some(csv.into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Gh3220Command as Mpt, GhRpcCommand as Rpc, ProtocolDescriptor, SessionKey, StreamBinding,
        TransportType, TypedPhase, TypedStatus,
        csv_replay::{Cell, CsvConfig, CsvReplay},
        factory_mpt::{self, Owner},
        factory_rpc,
    };
    use std::io::Cursor;

    const PLAN: &str = r#"
project: bench
version: '2'
chip: gh3220
compute_mode: mcu
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
"#;
    fn owner(protocol: &'static str) -> Owner {
        Owner {
            session: SessionKey {
                session_id: 73,
                epoch: 2,
            },
            binding: StreamBinding {
                device_id: 73,
                transport: TransportType::Tcp,
                generation: 11,
                protocol: ProtocolDescriptor {
                    id: protocol,
                    version: 1,
                    name: "test",
                    max_frame_bytes: 240,
                },
            },
            route: "never-export-this-route".into(),
            run_id: 99,
        }
    }
    fn ack(id: &str, request_id: u64, value: Vec<u8>) -> TypedStatus {
        TypedStatus {
            id: id.into(),
            request_id,
            elapsed_ms: 0,
            phase: TypedPhase::Matched,
            value: Some(value),
        }
    }
    fn mpt_report() -> Vec<u8> {
        let o = owner("gh-uprotocol");
        let plan = format!(
            "{PLAN}  base_noise: {{enabled: true, mode: 4, unit: uV, global_threshold: {{operator: range, range: [-1.25, 2.5]}}}}\n  ppg_noise: {{enabled: true, mode: 8, global_threshold: {{value: 80}}}}\n"
        );
        let mut run = factory_mpt::Run::new(o.clone(), plan.as_bytes()).unwrap();
        assert!(run.engineering_report().is_none());
        let mut item = 0;
        for i in 0..24 {
            let now = i * 400;
            let mut cmd = None;
            run.poll(&o, now, |v| {
                cmd = Some(v.clone());
                Some(i + 1)
            });
            let Some(cmd) = cmd else { continue };
            let reply = match cmd {
                Mpt::MptEnter | Mpt::MptExit => vec![0],
                Mpt::MptStart { item: id } => {
                    item = id;
                    vec![0]
                }
                Mpt::MptStatus => vec![255, 0],
                Mpt::MptResult => match item {
                    0 => vec![0, 1, 1, 0],
                    1 => [vec![1, 16], vec![0xaa; 32]].concat(),
                    2 => vec![2, 4, 0, 0, 1, 0, 2, 0, 3, 0],
                    _ => panic!(),
                },
                _ => panic!(),
            };
            run.observe(&o, now, &ack(cmd.id(), i + 1, reply));
        }
        FactoryTask::Mpt(run).engineering_report().unwrap()
    }
    fn rpc_report(uid: &[u16]) -> Vec<u8> {
        let o = owner("gh-rpc");
        let yaml = PLAN.replace("gh3220", "gh3036").replace("mcu", "probe");
        rpc_snapshot(o, yaml.as_bytes(), &[], uid)
    }
    fn rpc_snapshot(
        o: Owner,
        yaml: &[u8],
        tables: &[crate::factory::registers::Table],
        uid: &[u16],
    ) -> Vec<u8> {
        let mut run = factory_rpc::Run::new(o.clone(), yaml, tables).unwrap();
        for i in 0..24 {
            let now = i * 600;
            let mut cmd = None;
            run.poll(&o, now, |v| {
                cmd = Some(v.clone());
                Some(i + 1)
            });
            let Some(cmd) = cmd else { continue };
            let reply = match cmd {
                Rpc::FactoryGet { mode: 1 } => vec![1, 0],
                Rpc::FactoryGet { mode: 2 } => uid.iter().flat_map(|v| v.to_le_bytes()).collect(),
                Rpc::FactoryGet { mode: 4 } => vec![1, 0, 2, 0],
                _ => vec![],
            };
            run.observe(&o, now, &ack(cmd.id(), i + 1, reply));
        }
        FactoryTask::Rpc(run).engineering_report().unwrap()
    }
    fn csv(report: &[u8]) -> String {
        let result = FactoryTask::engineering_csv(report).unwrap();
        assert_eq!(FactoryTask::engineering_csv(report).unwrap(), result);
        let s = String::from_utf8(result).unwrap();
        assert!(s.starts_with("\u{feff}csv_schema,source,chip,"));
        assert!(s.ends_with("\r\n"));
        assert!(!s.contains("never-export-this-route"));
        assert!(!s.contains("PASS"));
        s
    }
    fn field<'a>(record: &'a str, key: &str) -> &'a str {
        assert_eq!(record.split(',').count(), COLUMNS.len());
        record
            .split(',')
            .nth(COLUMNS.iter().position(|&v| v == key).unwrap())
            .unwrap()
    }
    #[test]
    fn mpt_threshold_failure_retains_zeros_and_unreported_channels() {
        let data = csv(&mpt_report());
        let rows = data.lines().skip(1).collect::<Vec<_>>();
        assert_eq!(rows.len(), 1 + 16 + 4 + 24);
        let first = rows[17];
        assert_eq!(field(first, "item"), "base_noise");
        assert_eq!(field(first, "source"), "engineering_mpt");
        assert_eq!(field(first, "fault"), "threshold");
        assert_eq!(field(first, "recovery"), "confirmed");
        assert_eq!(field(first, "value"), "0");
        assert_eq!(field(first, "channel_status"), "met");
        assert_eq!(field(first, "operator"), "range");
        assert_eq!(field(first, "limit"), "-1.25");
        assert_eq!(field(first, "upper_limit"), "2.5");
        assert_eq!(field(rows[20], "channel_status"), "not_met");
        assert_eq!(field(rows[21], "channel_status"), "not_evaluated");
        assert_eq!(field(rows[21], "value"), "");
        assert_eq!(field(rows[21], "words_hex"), "");
    }
    #[test]
    fn rpc_register_digest_and_pair_count_belong_to_the_corresponding_measurement() {
        use crate::factory::{profile::Profile, registers};
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../janus-protocols/examples/fixtures/gh3036");
        let yaml = std::fs::read(dir.join("project.yaml")).unwrap();
        let tables = registers::load(&Profile::parse(&yaml, Chip::Gh3036).unwrap(), &dir).unwrap();
        let bytes = rpc_snapshot(owner("gh-rpc"), &yaml, &tables, &[1; 16]);
        let data = csv(&bytes);
        let rows = data.lines().skip(1).collect::<Vec<_>>();
        assert_eq!(rows.len(), 5);
        assert_eq!(field(rows[2], "table_sha256"), "");
        assert_eq!(field(rows[3], "table_sha256"), tables[0].sha256);
        assert_eq!(field(rows[4], "register_pairs"), "1");
        assert_eq!(field(rows[4], "words_hex"), "0x0001 0x0002");
        assert_eq!(field(rows[4], "channel_status"), "not_met");
        let mut invalid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        invalid["downloads"][0]["item"] = "lpctr".into();
        assert!(FactoryTask::engineering_csv(&serde_json::to_vec(&invalid).unwrap()).is_none());
    }
    #[test]
    fn rpc_uid_halves_never_substitute_raw_words_for_validity() {
        let mut uid = [0; 16];
        uid[..8].fill(0xaaaa);
        let data = csv(&rpc_report(&uid));
        let rows = data.lines().skip(1).collect::<Vec<_>>();
        assert_eq!(rows.len(), 3);
        assert_eq!(field(rows[1], "value_kind"), "uid_half_valid");
        assert_eq!(field(rows[1], "value"), "1");
        assert_eq!(field(rows[2], "value"), "");
        assert_eq!(field(rows[2], "channel_status"), "missing");
        assert_eq!(field(rows[2], "item_fault"), "threshold");
        assert_eq!(field(rows[2], "words_hex").split(' ').count(), 16);
        let empty = csv(&rpc_report(&[]));
        let row = empty.lines().last().unwrap();
        assert_eq!(field(row, "item_fault"), "unpublished");
        assert_eq!(field(row, "words_hex"), "");
        assert_eq!(field(row, "channel_status"), "missing");
    }
    #[test]
    fn cancelled_snapshot_preserves_failure_and_cleanup_separately() {
        let o = owner("gh-uprotocol");
        let mut run = factory_mpt::Run::new(o.clone(), PLAN.as_bytes()).unwrap();
        run.poll(&o, 0, |_| Some(1));
        run.observe(&o, 1, &ack(Mpt::MptEnter.id(), 1, vec![0]));
        run.cancel(&o, 2);
        run.disconnect(&o, 3);
        let s = csv(&run.engineering_report().unwrap());
        let row = s.lines().nth(1).unwrap();
        assert_eq!(field(row, "fault"), "cancelled");
        assert_eq!(field(row, "cleanup_error"), "disconnected");
        assert_eq!(field(row, "recovery"), "unknown");
        assert_eq!(field(row, "item_status"), "unreported");
        assert_eq!(field(row, "channel_status"), "not_evaluated");
    }
    #[test]
    fn formula_prefixes_quotes_and_line_breaks_keep_the_table_rectangular() {
        let mut report: serde_json::Value = serde_json::from_slice(&mpt_report()).unwrap();
        report["profile"]["project"] = " =1+1,\"工位\"\r\n第二行".into();
        report["profile"]["version"] = "+3".into();
        report["profile"]["steps"][2]["unit"] = "@unit".into();
        let out = csv(&serde_json::to_vec(&report).unwrap());
        assert!(out.contains("\"' =1+1,\"\"工位\"\"\\r\\n第二行\",'+3"));
        assert!(out.contains(",'@unit,"));
        assert_eq!(out.lines().count(), 46);
        let mut reader = CsvReplay::new(
            Cursor::new(out.as_bytes()),
            CsvConfig {
                skip: 0,
                time: None,
                columns: vec![COLUMNS.iter().position(|&k| k == "value").unwrap()],
            },
        )
        .unwrap();
        let mut values = vec![];
        while let Some(r) = reader.next_row().unwrap() {
            values.push(r.values)
        }
        assert_eq!(values.len(), 45);
        assert_eq!(values[17], [Cell::Value(0.)]);
        assert_eq!(values[21], [Cell::Missing]);
        for prefix in ["-", " +", "\u{feff}=", "\u{200b}@", "＝"] {
            assert!(text(prefix).unwrap().starts_with('\''));
        }
    }
    #[test]
    fn bad_schema_layout_and_oversized_snapshots_are_never_exported() {
        let bytes = mpt_report();
        for (path, value) in [
            ("/schema", 2.into()),
            ("/source", "offline".into()),
            ("/profile/chip", "gh3036".into()),
            ("/profile/project", "a".repeat(MAX_FIELD + 1).into()),
            ("/profile/version", "a".repeat(65000).into()),
            ("/rows/0/channels/0/index", 5.into()),
            ("/rows/0/item", "ppg_noise".into()),
            ("/rows/0/words", serde_json::json!([])),
            ("/fault", "=1".into()),
        ] {
            let mut r: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            *r.pointer_mut(path).unwrap() = value;
            if path == "/profile/version" {
                r["profile"]["project"] = "b".repeat(65000).into();
                for step in r["profile"]["steps"].as_array_mut().unwrap() {
                    step["unit"] = "c".repeat(64000).into()
                }
            }
            assert!(
                FactoryTask::engineering_csv(&serde_json::to_vec(&r).unwrap()).is_none(),
                "{path}"
            );
        }
        assert!(FactoryTask::engineering_csv(b"{}").is_none());
        assert!(FactoryTask::engineering_csv(&vec![0; crate::MAX_PLOT_CSV_BYTES + 1]).is_none());
    }
}
