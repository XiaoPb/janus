//! V1 engineering CSV is a long-form projection of a terminal JSON snapshot.
//! It is neither the offline 111-column replay nor a production release verdict.
use super::FactoryTask;
use crate::factory::{
    Item, Threshold,
    archive::{ArchiveError, ArchivedReport, Provenance, ReportSource},
    profile::{Chip, Compute, Pathway},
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
    #[serde(default, deserialize_with = "present_measurements")]
    measurements: Option<Vec<AppMeasurement>>,
}

fn present_measurements<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<AppMeasurement>>, D::Error> {
    Vec::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppMeasurement {
    analysis: Analysis,
    discarded: Discarded,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Analysis {
    item: Item,
    unit: String,
    frames: usize,
    duplicates: usize,
    gaps: usize,
    channels: Vec<Channel>,
    invalid: Vec<Option<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Discarded {
    other_source: usize,
    before_start: usize,
    stale_ordinal: usize,
    not_measurement: usize,
    duplicate: usize,
    old_counter: usize,
}

impl Discarded {
    fn total(&self) -> Option<usize> {
        [
            self.other_source,
            self.before_start,
            self.stale_ordinal,
            self.not_measurement,
            self.duplicate,
            self.old_counter,
        ]
        .into_iter()
        .try_fold(0, usize::checked_add)
    }
}
#[derive(Deserialize)]
struct Plan {
    chip: Chip,
    pathway: Pathway,
    project: String,
    version: String,
    sha256: String,
    steps: Vec<Step>,
    fail_action: Option<crate::factory::FailAction>,
}
#[derive(Deserialize)]
struct Step {
    item: Item,
    mode: u8,
    unit: String,
    thresholds: Vec<Threshold>,
    compute: Option<Compute>,
    needs_environment: Option<bool>,
}

impl Step {
    fn validated_channels(&self, row: &ResultRow) -> Option<Vec<crate::factory::profile::Channel>> {
        let step = crate::factory::profile::Step {
            item: self.item,
            mode: self.mode,
            unit: self.unit.clone(),
            compute: self.compute.clone()?,
            thresholds: self.thresholds.clone(),
            needs_environment: self.needs_environment?,
        };
        let values = row.channels.iter().map(|c| c.value).collect::<Vec<_>>();
        step.evaluate(&values).ok()
    }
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
#[derive(Deserialize, PartialEq)]
struct Channel {
    index: usize,
    value: Option<f64>,
    passed: bool,
    threshold: Threshold,
}

fn validate_app(report: &Report) -> Option<()> {
    let action = report.profile.fail_action?;
    let fault = report.fault.as_deref();
    if report.run_id == 0
        || report.profile.steps.len() < 3
        || report
            .rows
            .iter()
            .any(|r| r.elapsed_ms > report.elapsed_ms || r.retried)
        || report.rows.iter().enumerate().any(|(i, row)| {
            row.fault.is_some()
                && i + 1 < report.rows.len()
                && !(row.fault.as_deref() == Some("threshold")
                    && action == crate::factory::FailAction::Continue)
        })
        || (fault.is_none()
            && (report.recovery != "confirmed"
                || report.failed_phase.is_some()
                || report.cleanup_error.is_some()
                || report.rows.iter().any(|r| r.fault.is_some())))
        || (report.recovery == "not_entered" && !report.rows.is_empty())
        || (report.cleanup_error.is_some() && report.recovery != "unknown")
        || (report.failed_phase.is_none()
            && fault != report.rows.iter().find_map(|r| r.fault.as_deref()))
        || report.failed_phase.as_deref().is_some_and(|p| {
            !matches!(
                p,
                "enter"
                    | "stop_all"
                    | "identity"
                    | "collect"
                    | "evaluate"
                    | "begin"
                    | "list"
                    | "end"
                    | "start"
                    | "stop"
                    | "environment"
                    | "cleanup"
                    | "exit"
            )
        })
        || [fault, report.cleanup_error.as_deref()]
            .into_iter()
            .flatten()
            .any(|f| {
                !matches!(
                    f,
                    "cancelled"
                        | "disconnected"
                        | "rejected"
                        | "transport"
                        | "invalid_reply"
                        | "idle_timeout"
                        | "environment_timeout"
                        | "initialization"
                        | "empty_uid"
                        | "threshold"
                )
            })
    {
        return None;
    }
    for (index, row) in report.rows.iter().take(2).enumerate() {
        if row.words.len() != if index == 0 { 1 } else { 16 } || row.channels.len() != index + 1 {
            return None;
        }
        let evaluated = report.profile.steps[index].validated_channels(row)?;
        for (channel, value) in row.channels.iter().enumerate() {
            let expected = if index == 0 {
                Some(f64::from(row.words[0]))
            } else {
                row.words[channel * 8..channel * 8 + 8]
                    .iter()
                    .any(|&v| v != 0)
                    .then_some(1.)
            };
            if expected != value.value || value.passed != evaluated[channel].passed {
                return None;
            }
        }
        let fault = if index == 0 && row.words != [1] {
            Some("initialization")
        } else if index == 1 && row.words.iter().all(|&v| v == 0) {
            Some("empty_uid")
        } else if row.channels.iter().any(|c| !c.passed) {
            Some("threshold")
        } else {
            None
        };
        if fault != row.fault.as_deref() {
            return None;
        }
    }
    Some(())
}

fn validate_app_step(
    step: &Step,
    row: Option<&ResultRow>,
    evidence: Option<&AppMeasurement>,
) -> Option<()> {
    let compute = step.compute.as_ref()?;
    let noise = matches!(step.item, Item::BaseNoise | Item::PpgNoise);
    let minimum = compute.min_number.unwrap_or(100) as usize;
    let skip = compute.skip_number.unwrap_or(if noise { 200 } else { 0 }) as usize;
    let required = minimum.checked_add(skip)?;
    let width = step.thresholds.len();
    if minimum == 0
        || required > 100_000
        || required.checked_mul(width)? > 1_000_000
        || compute.sample_rate_hz == Some(0)
        || (noise && (minimum < 2 || compute.sample_rate_hz.unwrap_or(100) < 2))
        || !(1..=600_000).contains(&compute.timeout_ms.unwrap_or(10_000))
        || [compute.gain_k, compute.led_current_ma]
            .into_iter()
            .flatten()
            .any(|v| v <= 0.)
        || step.needs_environment != Some(step.item == Item::Lplctr)
        || step
            .thresholds
            .iter()
            .any(|v| matches!(v, Threshold::Range([lo, hi]) if lo > hi))
    {
        return None;
    }
    let Some(row) = row else {
        return evidence.is_none().then_some(());
    };
    let evidence = evidence?;
    let a = &evidence.analysis;
    if !row.words.is_empty()
        || row.retried
        || a.item != step.item
        || a.unit != step.unit
        || a.channels != row.channels
        || a.invalid.len() != width
        || a.frames < required
        || a.frames > 100_000
        || a.frames.checked_mul(width)? > 1_000_000
        || (a.frames > required && (!compute.is_continuous.unwrap_or(noise) || a.gaps == 0))
        || a.gaps >= a.frames
        || a.duplicates != 0
        || (compute.is_continuous.unwrap_or(noise) && a.gaps > a.frames - minimum)
    {
        return None;
    }
    evidence.discarded.total()?;
    let expected = step.validated_channels(row)?;
    for ((actual, expected), invalid) in row.channels.iter().zip(expected).zip(&a.invalid) {
        if actual.passed != expected.passed || actual.value.is_none() != invalid.is_some() {
            return None;
        }
        match invalid.as_deref() {
            None if !noise || actual.value? > 0. => {}
            Some("missing_raw" | "non_finite") => {}
            Some("flat_signal") if noise => {}
            Some("missing_gain" | "missing_current" | "invalid_current") if !noise => {}
            _ => return None,
        }
    }
    let fault = if a.invalid.iter().any(Option::is_some) {
        Some("invalid_reply")
    } else if row.channels.iter().any(|c| !c.passed) {
        Some("threshold")
    } else {
        None
    };
    (row.fault.as_deref() == fault).then_some(())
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
        Self::validated_csv(report).map(|(_, bytes)| bytes)
    }

    fn validated_csv(report: &[u8]) -> Option<(Report, Vec<u8>)> {
        if report.len() > crate::MAX_PLOT_CSV_BYTES {
            return None;
        }
        let report: Report = serde_json::from_slice(report).ok()?;
        let p = &report.profile;
        let chip = match (report.source.as_str(), p.chip, p.pathway) {
            ("engineering_rpc_mcu" | "engineering_rpc_app", Chip::Gh3036, Pathway::Probe) => {
                "gh3036"
            }
            ("engineering_mpt", Chip::Gh3220, Pathway::Mcu) => "gh3220",
            _ => return None,
        };
        let rpc = p.chip == Chip::Gh3036;
        let app = report.source == "engineering_rpc_app";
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
            || report.measurements.as_ref().map(Vec::len)
                != app.then_some(report.rows.len().saturating_sub(2))
            || report
                .last_rejection
                .as_ref()
                .is_some_and(|v| v.len() > 255)
        {
            return None;
        }
        if app {
            validate_app(&report)?;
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
        let extra = if app {
            ",frames,duplicates,gaps,discarded,invalid_reason"
        } else {
            ""
        };
        let mut csv = format!("\u{feff}{}{extra}\r\n", COLUMNS.join(","));
        for (i, step) in p.steps.iter().enumerate() {
            let (item, mode, mpt_width) = describe(step.item);
            let half_uid = rpc && step.item == Item::ChipUid;
            let computed = app && i >= 2;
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
            let maximum = if computed { 32 } else { 20 };
            if step.mode != mode || channels != width || (rpc && !(1..=maximum).contains(&channels))
            {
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
            let evidence = if computed {
                let evidence = report.measurements.as_ref()?.get(i - 2);
                validate_app_step(step, row, evidence)?;
                evidence
            } else {
                None
            };
            let mut words = String::new();
            let (item_status, item_fault) = if let Some(r) = row {
                if r.item != step.item
                    || r.channels.len() != channels
                    || r.words.len() > if rpc { 20 } else { 24 }
                    || (!computed
                        && r.fault.is_none()
                        && r.words.len() != if half_uid { 16 } else { channels })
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
            let value_kind = if computed {
                "computed"
            } else if half_uid {
                "uid_half_valid"
            } else {
                "word"
            };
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
                write!(csv,"{head},{detail},{index},{value_kind},{value},{unit},{op},{limit},{upper},{status}").ok()?;
                if let Some(evidence) = evidence {
                    let a = &evidence.analysis;
                    write!(
                        csv,
                        ",{},{},{},{},{}",
                        a.frames,
                        a.duplicates,
                        a.gaps,
                        evidence.discarded.total()?,
                        a.invalid[index].as_deref().unwrap_or_default()
                    )
                    .ok()?;
                } else if app {
                    csv.push_str(",,,,,");
                }
                csv.push_str("\r\n");
                if csv.len() > crate::MAX_PLOT_CSV_BYTES {
                    return None;
                }
            }
        }
        Some((report, csv.into_bytes()))
    }
}

pub(super) struct DailyCsv {
    name: String,
    day: String,
    project: String,
    source: ReportSource,
    origin: Provenance,
    csv: String,
}

fn base_width(source: ReportSource) -> usize {
    match source {
        ReportSource::Mpt => 4,
        ReportSource::RpcMcu => 20,
        ReportSource::RpcApp => 32,
    }
}

fn projection(record: &ArchivedReport) -> Result<Report, ArchiveError> {
    FactoryTask::validated_csv(record.report())
        .map(|(report, _)| report)
        .ok_or(ArchiveError::InvalidReport)
}

impl DailyCsv {
    pub(super) fn new(selected: &ArchivedReport) -> Result<Self, ArchiveError> {
        let report = projection(selected)?;
        let summary = selected.summary();
        let day = janus_core::time::system_zoned_unix_ms(summary.started_unix_ms)
            .ok_or(ArchiveError::InvalidReport)?
            .date()
            .to_string();
        let project = report.profile.project;
        let chip = match summary.source {
            ReportSource::Mpt => "gh3220",
            ReportSource::RpcMcu | ReportSource::RpcApp => "gh3036",
        };
        let suffix = match summary.provenance {
            Provenance::Simulator => "_simulator",
            Provenance::EngineeringUnverified => "",
        };
        if project.len() > 160
            || project
                .chars()
                .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
        {
            return Err(ArchiveError::UnsafePath);
        }
        let mode = if summary.source == ReportSource::RpcApp {
            "_app"
        } else {
            ""
        };
        let name = format!("factory_{chip}_{project}_{day}{mode}{suffix}.csv");
        let mut csv = String::from(
            "\u{feff}timestamp,datetime,overall_result,error_code,device_info,chip_init_status,compute_mode,uuid",
        );
        let base_width = base_width(summary.source);
        for i in 0..base_width {
            write!(csv, ",base_noise_{i}").unwrap();
        }
        for i in 0..32 {
            write!(csv, ",ppg_noise_{i},lpctr_{i},lplctr_{i}").unwrap();
        }
        csv.push_str(",mpt_counts,mpt_error,mpt_sampling_ms,archive_id,source,project,version,config_sha256,recovery,cleanup_error\r\n");
        Ok(Self {
            name,
            day,
            project,
            source: summary.source,
            origin: summary.provenance,
            csv,
        })
    }

    pub(super) fn push(&mut self, record: &ArchivedReport) -> Result<(), ArchiveError> {
        let report = projection(record)?;
        let summary = record.summary();
        let time = janus_core::time::system_zoned_unix_ms(summary.started_unix_ms)
            .ok_or(ArchiveError::InvalidReport)?;
        if summary.source != self.source
            || summary.provenance != self.origin
            || report.profile.project != self.project
            || time.date().to_string() != self.day
        {
            return Ok(());
        }
        let words = |item| {
            report
                .rows
                .iter()
                .find(|r| r.item == item && r.fault.as_deref() != Some("invalid_reply"))
                .map_or(&[][..], |r| r.words.as_slice())
        };
        let value = |item, index: usize| {
            if self.source == ReportSource::RpcApp && item != Item::ChipInit {
                return report
                    .rows
                    .iter()
                    .find(|r| r.item == item)
                    .and_then(|r| r.channels.get(index))
                    .and_then(|c| c.value)
                    .map(|v| v.to_string())
                    .unwrap_or_default();
            }
            words(item)
                .get(index)
                .map(u16::to_string)
                .unwrap_or_default()
        };
        let uid = words(Item::ChipUid)
            .iter()
            .map(|w| format!("{w:04X}"))
            .collect::<String>();
        let status = if report.fault.is_some()
            || report.cleanup_error.is_some()
            || report.recovery != "confirmed"
        {
            "ENGINEERING_FAULT"
        } else {
            "ENGINEERING_COMPLETE"
        };
        let origin = match self.origin {
            Provenance::Simulator => "simulator",
            Provenance::EngineeringUnverified => "engineering_unverified",
        };
        let fault = report.fault.as_deref().unwrap_or_default();
        let datetime = time.strftime("%Y-%m-%d %H:%M:%S%.3f %:z");
        let mode = if self.source == ReportSource::RpcApp {
            "app"
        } else {
            "mcu"
        };
        write!(
            self.csv,
            "{},{datetime},{status},{fault},{origin},{},{mode},{uid}",
            summary.started_unix_ms,
            value(Item::ChipInit, 0)
        )
        .unwrap();
        let base_width = base_width(self.source);
        for i in 0..base_width {
            write!(self.csv, ",{}", value(Item::BaseNoise, i)).unwrap();
        }
        for i in 0..32 {
            for item in [Item::PpgNoise, Item::Lpctr, Item::Lplctr] {
                write!(self.csv, ",{}", value(item, i)).unwrap();
            }
        }
        let counts = report
            .rows
            .iter()
            .map(|r| format!("{}={}", describe(r.item).0, r.words.len()))
            .collect::<Vec<_>>()
            .join(";");
        let error = match fault {
            "threshold" | "initialization" | "empty_uid" | "cancelled" => "",
            _ => fault,
        };
        let (counts, error) = if self.source == ReportSource::Mpt {
            (counts.as_str(), error)
        } else {
            ("", "")
        };
        write!(
            self.csv,
            ",{counts},{error},,{},{},{},{},{},{},{}\r\n",
            summary.key.id(),
            report.source,
            text(&self.project).ok_or(ArchiveError::InvalidReport)?,
            text(&report.profile.version).ok_or(ArchiveError::InvalidReport)?,
            report.profile.sha256,
            report.recovery,
            report.cleanup_error.as_deref().unwrap_or_default()
        )
        .unwrap();
        if self.csv.len() > crate::MAX_PLOT_CSV_BYTES {
            return Err(ArchiveError::TooLarge);
        }
        Ok(())
    }

    pub(super) fn finish(self) -> (String, Vec<u8>) {
        (self.name, self.csv.into_bytes())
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
    fn gh3036_app_round_trip_and_rejects_mismatched_evidence() {
        use crate::factory::{
            archive::{ArchiveInstance, ArchivedReport, Provenance},
            capture::{CaptureAnalysis, Discarded},
            compute::{Analysis, Invalid},
            profile::Profile,
            registers,
        };
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../janus-protocols/examples/fixtures/gh3036");
        let yaml = std::fs::read_to_string(dir.join("project.yaml"))
            .unwrap()
            .replace("channels: 2", "channels: 32");
        let profile = Profile::parse(yaml.as_bytes(), Chip::Gh3036).unwrap();
        let tables = registers::load(&profile, &dir).unwrap();
        let o = owner("gh-rpc");
        let mut run = factory_rpc::Run::new_app(o.clone(), yaml.as_bytes(), &tables).unwrap();
        let mut cancelled = factory_rpc::Run::new_app(o.clone(), yaml.as_bytes(), &tables).unwrap();
        cancelled.cancel(&o, 0);
        let cancelled_csv = csv(&cancelled.engineering_report().unwrap());
        assert!(cancelled_csv.contains(",computed,,uV,"));
        assert!(cancelled_csv.contains(",not_evaluated,,,,,"));
        for i in 0..60 {
            let now = i * 100;
            match run.phase() {
                factory_rpc::Phase::Collect => run.collected(&o, now, Ok(true)),
                factory_rpc::Phase::Evaluate => {
                    let step = &profile.steps[2];
                    let mut values = vec![Some(1.25); 32];
                    values[31] = None;
                    let mut invalid = (0..32).map(|_| None).collect::<Vec<_>>();
                    invalid[31] = Some(Invalid::MissingRaw);
                    run.evaluated(
                        &o,
                        now,
                        Some(CaptureAnalysis {
                            analysis: Analysis {
                                item: step.item,
                                unit: step.unit.clone(),
                                frames: 300,
                                gaps: 0,
                                duplicates: 0,
                                channels: step.evaluate(&values).unwrap(),
                                invalid,
                            },
                            discarded: Discarded::default(),
                        }),
                    );
                }
                factory_rpc::Phase::Finished => break,
                _ => {
                    let mut cmd = None;
                    run.poll(&o, now, |v| {
                        cmd = Some(v.clone());
                        Some(i + 1)
                    });
                    let Some(cmd) = cmd else { continue };
                    let reply = match cmd {
                        Rpc::LinkStatus { .. } => vec![0],
                        Rpc::RegRead { addr: 0x20, .. } => 0x2919u16.to_le_bytes().to_vec(),
                        Rpc::RegRead { addr: 0x5a6, .. } => vec![1, 0],
                        Rpc::RegRead { addr: 0x59e, .. } => vec![1; 8],
                        Rpc::RegRead { .. } => vec![0, 0],
                        _ => vec![],
                    };
                    run.observe(&o, now, &ack(cmd.id(), i + 1, reply));
                }
            }
        }
        let report = run.engineering_report().unwrap();
        let long = csv(&report);
        assert!(long.contains(",computed,1.25,uV,"));
        assert!(long.contains(",missing_raw"));
        assert_eq!(long.lines().count(), 1 + 1 + 2 + 32);
        let record = ArchivedReport::new(
            ArchiveInstance::new().unwrap(),
            Provenance::Simulator,
            &report,
        )
        .unwrap();
        let root = std::env::temp_dir().join(record.summary().key.id());
        std::fs::create_dir(&root).unwrap();
        FactoryTask::archive_save(&root, &record).unwrap();
        let history = FactoryTask::archive_history(&root).unwrap();
        assert_eq!(history, [record.summary().clone()]);
        assert_eq!(
            FactoryTask::archive_read(&root, &history[0]).unwrap(),
            report
        );
        let (name, day) = FactoryTask::archive_daily_csv(&root, &history[0]).unwrap();
        assert!(name.contains("_app_"));
        let wide = String::from_utf8(day).unwrap();
        assert!(wide.contains(",app,"));
        assert!(wide.contains(",1.25,1.25,"));
        assert!(wide.contains("base_noise_31"));
        let mut mcu: serde_json::Value = serde_json::from_slice(&rpc_report(&[1; 16])).unwrap();
        mcu["profile"]["project"] = profile.project.clone().into();
        mcu["started_unix_ms"] = record.summary().started_unix_ms.into();
        let mcu = ArchivedReport::new(
            ArchiveInstance::new().unwrap(),
            Provenance::Simulator,
            &serde_json::to_vec(&mcu).unwrap(),
        )
        .unwrap();
        FactoryTask::archive_save(&root, &mcu).unwrap();
        let (mcu_name, mcu_day) = FactoryTask::archive_daily_csv(&root, mcu.summary()).unwrap();
        assert_ne!(name, mcu_name);
        assert_eq!(String::from_utf8(mcu_day).unwrap().lines().count(), 2);
        assert_eq!(
            FactoryTask::archive_daily_csv(&root, &history[0])
                .unwrap()
                .1,
            wide.as_bytes()
        );
        let forged = ArchivedReport::new(
            record.summary().key.instance,
            Provenance::EngineeringUnverified,
            &report,
        )
        .unwrap();
        assert!(matches!(
            FactoryTask::archive_save(&root, &forged),
            Err(ArchiveError::Conflict)
        ));
        assert_eq!(
            FactoryTask::archive_read(&root, &history[0]).unwrap(),
            report
        );
        std::fs::remove_dir_all(root).unwrap();
        for (path, value) in [
            ("/source", "engineering_rpc_mcu".into()),
            ("/source", "engineering_rpc_sample".into()),
            ("/fault", serde_json::Value::Null),
            ("/rows/0/words/0", 2.into()),
            ("/rows/1/channels/0/value", serde_json::Value::Null),
            ("/measurements/0/analysis/frames", 1.into()),
            ("/measurements/0/analysis/channels/0/value", 2.5.into()),
            ("/measurements/0/analysis/unit", "mV".into()),
            (
                "/measurements/0/analysis/invalid/31",
                serde_json::Value::Null,
            ),
            ("/rows/2/words", serde_json::json!([1])),
            ("/rows/2/channels/0/passed", false.into()),
            ("/measurements", serde_json::json!([])),
        ] {
            let mut data: serde_json::Value = serde_json::from_slice(&report).unwrap();
            *data.pointer_mut(path).unwrap() = value;
            assert!(
                FactoryTask::engineering_csv(&serde_json::to_vec(&data).unwrap()).is_none(),
                "{path}"
            );
        }
    }
    #[test]
    fn rpc_daily_preserves_twenty_words_and_omits_mpt_metadata() {
        use crate::factory::archive::ArchiveInstance;
        let mut data: serde_json::Value = serde_json::from_slice(&rpc_report(&[1; 16])).unwrap();
        let mut step = data["profile"]["steps"][0].clone();
        step["item"] = "base_noise".into();
        step["mode"] = 4.into();
        let threshold = step["thresholds"][0].clone();
        step["thresholds"] = serde_json::json!(vec![threshold.clone(); 20]);
        data["profile"]["steps"].as_array_mut().unwrap().push(step);
        data["downloads"] = serde_json::json!([{
            "item":"base_noise","sha256":"a".repeat(64),"count":1
        }]);
        data["rows"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "item":"base_noise", "words":(0..20).collect::<Vec<_>>(),
                "channels":(0..20).map(|i| serde_json::json!({
                    "index":i, "value":i, "passed":true, "threshold":threshold
                })).collect::<Vec<_>>(),
                "elapsed_ms":250,"retried":false,"fault":null
            }));
        let record = ArchivedReport::new(
            ArchiveInstance::new().unwrap(),
            Provenance::EngineeringUnverified,
            &serde_json::to_vec(&data).unwrap(),
        )
        .unwrap();
        let mut daily = DailyCsv::new(&record).unwrap();
        daily.push(&record).unwrap();
        let (name, bytes) = daily.finish();
        assert!(name.starts_with("factory_gh3036_bench_"));
        let data = String::from_utf8(bytes).unwrap();
        let mut lines = data.lines();
        let header = lines.next().unwrap().split(',').collect::<Vec<_>>();
        let row = lines.next().unwrap().split(',').collect::<Vec<_>>();
        assert_eq!(row.len(), header.len());
        assert_eq!(
            row[header.iter().position(|s| *s == "base_noise_19").unwrap()],
            "19"
        );
        assert_eq!(
            row[header.iter().position(|s| *s == "mpt_counts").unwrap()],
            ""
        );
        assert_eq!(
            row[header.iter().position(|s| *s == "uuid").unwrap()],
            "0001".repeat(16)
        );
    }
    #[test]
    fn daily_projection_preserves_width_and_rotates_by_day_project_and_origin() {
        use crate::factory::archive::{ArchiveInstance, ArchivedReport, Provenance};
        let instance = ArchiveInstance::new().unwrap();
        let record = |run_id: u64, time: u64, project: &str, origin| {
            let mut data: serde_json::Value = serde_json::from_slice(&mpt_report()).unwrap();
            data["run_id"] = run_id.into();
            data["started_unix_ms"] = time.into();
            data["profile"]["project"] = project.into();
            let row = data["rows"][2].clone();
            let mut wide = row.clone();
            wide["item"] = "ppg_noise".into();
            wide["words"] = serde_json::json!((0..24).collect::<Vec<_>>());
            let threshold = data["profile"]["steps"][3]["thresholds"][0].clone();
            wide["channels"] = serde_json::json!(
                (0..24)
                    .map(|i| serde_json::json!({
                        "index":i,"value":i,"passed":true,"threshold":threshold
                    }))
                    .collect::<Vec<_>>()
            );
            data["rows"].as_array_mut().unwrap().push(wide);
            ArchivedReport::new(instance, origin, &serde_json::to_vec(&data).unwrap()).unwrap()
        };
        let time = 1_767_225_600_000;
        let first = record(1, time, "bench", Provenance::Simulator);
        let mut daily = DailyCsv::new(&first).unwrap();
        daily.push(&first).unwrap();
        for other in [
            record(2, time + 86_400_000, "bench", Provenance::Simulator),
            record(3, time, "other", Provenance::Simulator),
            record(4, time, "bench", Provenance::EngineeringUnverified),
            record(5, time + 1, "bench", Provenance::Simulator),
        ] {
            daily.push(&other).unwrap();
        }
        let (name, bytes) = daily.finish();
        assert!(name.starts_with("factory_gh3220_bench_"));
        let data = String::from_utf8(bytes).unwrap();
        let lines = data.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 3);
        let header = lines[0].split(',').collect::<Vec<_>>();
        let row = lines[1].split(',').collect::<Vec<_>>();
        assert_eq!(header.len(), row.len());
        let field = |name: &str| row[header.iter().position(|v| *v == name).unwrap()];
        assert_eq!(field("ppg_noise_0"), "0");
        assert_eq!(field("ppg_noise_23"), "23");
        assert_eq!(field("ppg_noise_24"), "");
        assert_eq!(field("ppg_noise_31"), "");
        assert_eq!(
            field("mpt_counts"),
            "chip_init=1;chip_uid=16;base_noise=4;ppg_noise=24"
        );
        assert_eq!(field("mpt_error"), "");
        assert_eq!(field("mpt_sampling_ms"), "");
        assert_eq!(field("overall_result"), "ENGINEERING_FAULT");
        assert!(
            lines[2].contains(
                &record(5, time + 1, "bench", Provenance::Simulator)
                    .summary()
                    .key
                    .id()
            )
        );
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
