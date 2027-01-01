use super::{CsvIssue, CsvSegmentSelection, Dataset, Import, PlotMetadata, records};
use janus_services::indexed_csv::{CsvOptions, IndexedCsv};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const PRESETS: [(&[&str], &str); 3] = [
    (&["ch", "ipd", "rawdata"], "0123"),
    (&["acc", ""], "xyz"),
    (&["algo", "algoresult"], "0123"),
];

fn normalized(name: &str) -> String {
    name.trim().to_ascii_lowercase().replace(['-', '_'], "")
}

fn matches_signal(name: &str, prefix: &str, suffix: char) -> bool {
    name.strip_prefix(prefix)
        .and_then(|value| value.strip_prefix(suffix))
        .is_some_and(|tail| {
            !tail.starts_with(|c: char| {
                c.is_ascii_digit() || (prefix.is_empty() && c.is_ascii_alphabetic())
            })
        })
}

fn known_signal(name: &str) -> bool {
    let name = normalized(name);
    PRESETS.iter().any(|(prefixes, suffixes)| {
        prefixes.iter().any(|prefix| {
            suffixes
                .chars()
                .any(|suffix| matches_signal(&name, prefix, suffix))
        })
    })
}

/// The exact first five physical lines, including blank and metadata lines.
/// Numbers here are one-based, as in the CSV editor and diagnostics.
pub(super) fn first_five_physical_lines(raw: &str) -> impl Iterator<Item = (usize, &str)> {
    raw.trim_start_matches('\u{feff}')
        .lines()
        .take(5)
        .enumerate()
        .map(|(index, line)| (index + 1, line))
}

// Never skip past a plausible table or hunt beyond the first five physical lines.
fn header(raw: &str) -> Option<usize> {
    let mut key_width = None;
    for (number, line) in first_five_physical_lines(raw) {
        let line = line.trim();
        if line.starts_with('{') {
            let info =
                serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(line).ok()?;
            if info.is_empty() || info.keys().any(|key| key.trim().is_empty()) {
                return None;
            }
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (_, cells) = records(line, 1).ok()?.pop()?;
        if cells.iter().all(|s| {
            s.split_once([':', '='])
                .is_some_and(|(k, v)| k.chars().any(char::is_alphabetic) && !v.trim().is_empty())
        }) {
            key_width = Some(cells.len());
            continue;
        }
        let has_signal = cells.iter().any(|s| known_signal(s));
        if key_width == Some(cells.len()) && !has_signal {
            return None;
        }
        if cells.len() == 1 && !has_signal && cells[0].chars().any(char::is_alphabetic) {
            continue;
        }
        if cells.iter().any(|s| !s.trim().is_empty())
            && cells
                .iter()
                .all(|s| s.trim().is_empty() || s.trim().parse::<f64>().is_err())
        {
            return Some(number - 1);
        }
        break;
    }
    None
}

#[derive(Clone)]
pub(super) struct Accepted {
    content: (u64, usize),
    options: Import,
}

impl Accepted {
    pub(super) fn new(file: &mut Import) -> Self {
        let content = fingerprint(&file.raw);
        let raw = std::mem::take(&mut file.raw);
        let options = file.clone();
        file.raw = raw;
        Self { content, options }
    }

    pub(super) fn restore(&self, file: &mut Import) -> bool {
        if self.content != fingerprint(&file.raw) {
            return false;
        }
        let raw = std::mem::take(&mut file.raw);
        *file = self.options.clone();
        file.raw = raw;
        true
    }
}

fn fingerprint(raw: &str) -> (u64, usize) {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    raw.hash(&mut hasher);
    (hasher.finish(), raw.len())
}

pub(super) fn picked_for_workspace() -> Import {
    let mut file = Import::picked(String::new());
    file.rate = "25".into();
    file
}

fn detect_options(file: &mut Import) {
    if !file.header {
        return;
    }
    let detected = header(&file.raw);
    file.skip = detected.unwrap_or(0).to_string();
    if detected.is_none()
        && file
            .raw
            .trim_start_matches('\u{feff}')
            .lines()
            .next()
            .is_some_and(|line| {
                records(line, 1).is_ok_and(|rows| {
                    rows.first().is_some_and(|(_, cells)| {
                        cells.iter().any(|s| s.trim().parse::<f64>().is_ok())
                            && cells
                                .iter()
                                .all(|s| s.trim().is_empty() || s.trim().parse::<f64>().is_ok())
                    })
                })
            })
    {
        file.header = false;
    }
}

pub(super) fn prepare(file: &mut Import) -> Result<Dataset, CsvIssue> {
    if !file.header {
        return file.parse();
    }
    let original = file.skip.clone();
    detect_options(file);
    let result = parse_selected(file);
    if result.is_err() && file.time_column.is_some() {
        file.skip = original;
    }
    result
}

/// Keep ordinary imports unchanged. Only an explicit budget failure enters the
/// segment path; syntax, numeric and ordering errors must not be hidden.
fn budget_issue(issue: &CsvIssue) -> bool {
    matches!(issue, CsvIssue::Message(message) if matches!(
        message.as_str(),
        "预览最多 100000 个样本" | "预览最多 2000000 个单元格"
    ))
}

pub(super) fn is_large_read_error(error: &str) -> bool {
    error == "CSV exceeds the 8 MiB preview limit."
}

/// Preserve the reader's local-path gate. In particular, a rejected UNC or
/// relative path must never trigger an extra filesystem resolution request.
pub(super) fn resolve_initial_path(
    path: PathBuf,
    loaded: Result<String, String>,
    resolve: impl FnOnce(&Path) -> Option<PathBuf>,
) -> Result<(PathBuf, Result<String, String>), String> {
    if let Err(error) = &loaded
        && !is_large_read_error(error)
    {
        return Err(error.clone());
    }
    let path = resolve(&path).unwrap_or(path);
    Ok((path, loaded))
}
/// A plot input is either the legacy bounded in-memory data or a validated
/// read-only indexed source. Explicit segment compatibility stays separate.
#[derive(Debug)]
pub(super) enum PlotInput {
    Memory(Dataset),
    Indexed(Arc<IndexedCsv>),
}

fn indexed_options(file: &Import) -> Result<CsvOptions, CsvIssue> {
    let skip = file
        .skip
        .trim()
        .parse::<usize>()
        .map_err(|_| CsvIssue::from("跳过行数必须是非负整数"))?;
    if file.numeric_x && file.time_column.is_none() {
        return Err("请选择数字 X 列".into());
    }
    if file
        .time_column
        .is_some_and(|i| i >= janus_services::MAX_PLOT_COLUMNS)
    {
        return Err(if file.numeric_x {
            "数字 X 列超出范围"
        } else {
            "时间列超出范围"
        }
        .into());
    }
    // Explicit and auto-detected time take precedence over the rate, exactly as
    // in Import::parse. Only the indexed schema can know whether an automatic
    // time column exists beyond the five physical preview lines. Preserve an
    // invalid nonblank rate as NaN for that schema to reject if rate is used.
    let rate = if file.time_column.is_some() || file.rate.trim().is_empty() {
        None
    } else {
        let hz = file.rate.trim().parse::<f64>().unwrap_or(f64::NAN);
        if hz.is_finite() && hz > 0. && (10_000.0 / hz).is_finite() {
            Some(hz)
        } else if file.auto_time {
            Some(f64::NAN)
        } else {
            return Err("采样率必须为正数；未知请留空".into());
        }
    };
    let mut columns = Vec::new();
    if !file.columns.trim().is_empty() {
        for token in file.columns.split(',') {
            let i = token
                .trim()
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .filter(|&i| i < janus_services::MAX_PLOT_COLUMNS)
                .ok_or("数据列请填从 1 开始的列号，用逗号分隔")?;
            if columns.contains(&i) || file.time_column == Some(i) {
                return Err(if file.numeric_x {
                    CsvIssue::NumericReusedColumn(i + 1)
                } else {
                    CsvIssue::ReusedColumn(i + 1)
                });
            }
            columns.push(i);
        }
    }
    Ok(CsvOptions {
        skip,
        header: file.header,
        rate,
        allow_na: file.allow_na,
        auto_time: file.auto_time,
        time_column: file.time_column,
        numeric_x: file.numeric_x,
        columns,
    })
}

/// Build the large-file index on a worker. Only a bounded head is retained in
/// Import; full file contents stay in the read-only service source.
pub(super) fn load_indexed(
    file: &mut Import,
    path: &Path,
    initial: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<Arc<IndexedCsv>, CsvIssue> {
    // Do not retain an earlier full in-memory attempt on this path.
    file.raw = String::new();
    if cancel.load(Ordering::Acquire) {
        return Err("CSV operation canceled.".into());
    }
    IndexedCsv::validate_local_path(path).map_err(CsvIssue::Message)?;
    file.raw = janus_services::read_plot_csv_head(path).map_err(CsvIssue::Message)?;
    if initial {
        detect_options(file);
    }
    let options = indexed_options(file)?;
    let source = IndexedCsv::open(path, &options, cancel, progress).map_err(CsvIssue::Message)?;
    if cancel.load(Ordering::Acquire) {
        return Err("CSV operation canceled.".into());
    }
    // Preview and source are opened separately. Never show the earlier header
    // beside a newly indexed source if the file changed between those opens.
    if janus_services::read_plot_csv_head(path).map_err(CsvIssue::Message)? != file.raw {
        file.raw.clear();
        return Err("CSV file changed while indexing; select it again.".into());
    }
    source.verify_current(cancel).map_err(CsvIssue::Message)?;
    Ok(Arc::new(source))
}

/// Preserve the ordinary parser (including its established options inference)
/// unless its explicit memory budget is exhausted. An indexed parse never
/// retries invalid values/decreasing X under different options.
pub(super) fn parse_small_or_index(
    file: &mut Import,
    path: &Path,
    initial: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<PlotInput, CsvIssue> {
    let parsed = if initial {
        prepare(file)
    } else {
        parse_selected(file)
    };
    match parsed {
        Ok(data) => Ok(PlotInput::Memory(data)),
        Err(error)
            if budget_issue(&error)
                || matches!(&error, CsvIssue::Message(message)
            if message == "预览仅接受 8 MiB 以内的 CSV 文本") =>
        {
            load_indexed(file, path, initial, cancel, progress).map(PlotInput::Indexed)
        }
        Err(error) => Err(error),
    }
}

/// Load a selected logical part. An option change rebuilds the index and
/// resets the selected part; a changed source must be explicitly reselected.
pub(super) fn load_segment(
    file: &mut Import,
    path: &Path,
    previous: Option<CsvSegmentSelection>,
    cancel: &AtomicBool,
) -> (Result<Dataset, CsvIssue>, Option<CsvSegmentSelection>) {
    let skip = match file.skip.trim().parse::<usize>() {
        Ok(skip) => skip,
        Err(_) => return (Err("跳过行数必须为非负整数".into()), previous),
    };
    if let Some(current) = previous.as_ref()
        && let Err(error) = current.source.verify_current()
    {
        file.raw.clear();
        return (Err(CsvIssue::Message(error)), previous);
    }
    let selection = if let Some(current) = previous
        .as_ref()
        .filter(|current| current.source.skip == skip && current.source.header == file.header)
    {
        current.clone()
    } else {
        match janus_services::index_plot_csv(path, skip, file.header, cancel) {
            Ok(source) => CsvSegmentSelection {
                source: Arc::new(source),
                part: 0,
            },
            Err(error) => {
                if previous.is_some() {
                    file.raw.clear();
                }
                return (Err(CsvIssue::Message(error)), None);
            }
        }
    };
    match janus_services::read_plot_csv_segment(&selection.source, selection.part, cancel) {
        Ok(raw) => {
            file.raw = raw;
            (
                parse_selected_with_header(file, selection.source.resolved_header()),
                Some(selection),
            )
        }
        Err(error) => {
            file.raw.clear();
            (Err(CsvIssue::Message(error)), Some(selection))
        }
    }
}

pub(super) fn parse_or_segment(
    file: &mut Import,
    path: &Path,
    initial: bool,
    cancel: &AtomicBool,
) -> (Result<Dataset, CsvIssue>, Option<CsvSegmentSelection>) {
    let parsed = if initial {
        prepare(file)
    } else {
        parse_selected(file)
    };
    if parsed.as_ref().is_err_and(|error| budget_issue(error)) {
        load_segment(file, path, None, cancel)
    } else {
        (parsed, None)
    }
}

pub(super) fn parse_selected(file: &mut Import) -> Result<Dataset, CsvIssue> {
    parse_selected_with_header(file, None)
}
fn parse_selected_with_header(
    file: &mut Import,
    resolved: Option<&[String]>,
) -> Result<Dataset, CsvIssue> {
    let result = file.parse_with_header(resolved);
    if result.is_ok() {
        return result;
    }
    if file.auto_time
        && file.time_column.is_none()
        && matches!(
            &result,
            Err(CsvIssue::InvalidNumber(..) | CsvIssue::TimeOrder(..))
        )
    {
        // Large millisecond counters and unordered timestamps aren't a seconds axis.
        file.auto_time = false;
        if let Ok(data) = file.parse_with_header(resolved) {
            return Ok(data);
        }
        file.auto_time = true;
    }
    result
}

pub(super) fn charts(data: &(impl PlotMetadata + ?Sized)) -> Vec<super::Chart> {
    let names: Vec<_> = data.names().iter().map(|name| normalized(name)).collect();
    let nonzero: Vec<_> = (0..names.len()).map(|i| data.column_nonzero(i)).collect();
    let mut known = false;
    let mut charts = vec![];
    for (slot, (prefixes, suffixes)) in PRESETS.into_iter().enumerate() {
        let mut cols = Vec::new();
        for suffix in suffixes.chars() {
            let found = prefixes.iter().find_map(|p| {
                names.iter().enumerate().find_map(|(index, name)| {
                    if !matches_signal(name, p, suffix) {
                        return None;
                    }
                    known = true;
                    nonzero[index].then_some(index)
                })
            });
            if let Some(index) = found {
                cols.push(index);
            }
        }
        cols.sort_unstable();
        if !cols.is_empty() {
            charts.push(super::Chart::new(data, cols.into_iter()).numbered(slot + 1));
        }
    }
    if !known {
        let ordinary: Vec<_> = (0..names.len()).filter(|&i| nonzero[i]).take(8).collect();
        for (index, cols) in ordinary.chunks(4).enumerate() {
            charts.push(super::Chart::new(data, cols.iter().copied()).numbered(index + 1));
        }
    }
    charts
}

#[cfg(test)]
mod tests {
    #[test]
    fn csv_default_grouping_chooses_separated_colors_not_column_ordinals() {
        let mut file = Import::picked(
            "rawdata0,a,b,c,d,e,rawdata1,accx,f,g,h,i,rawdata2,accy,j,k,l,m,rawdata3,accz
1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20"
                .into(),
        );
        let data = prepare(&mut file).unwrap();
        let groups = charts(&data);
        assert_eq!(groups.len(), 2);
        assert_eq!(
            groups[0].lines.iter().map(|l| l.col).collect::<Vec<_>>(),
            [0, 6, 12, 18]
        );
        assert_eq!(groups[1].lines.len(), 3);
        for chart in &groups {
            let colors: Vec<_> = chart.lines.iter().map(|l| l.color).collect();
            super::super::super::assert_distinct_chart_colors(&colors);
        }

        let mut ordinary = Import::picked(
            "a,b,c,d,e,f,g,h
1,2,3,4,5,6,7,8"
                .into(),
        );
        let groups = charts(&prepare(&mut ordinary).unwrap());
        assert_eq!(groups.len(), 2);
        for chart in groups {
            let colors: Vec<_> = chart.lines.iter().map(|l| l.color).collect();
            assert_eq!(colors.len(), 4);
            super::super::super::assert_distinct_chart_colors(&colors);
        }
    }

    use super::*;

    #[test]
    fn fresh_workspace_csv_defaults_to_25_hz_unless_an_x_column_is_selected() {
        use super::super::Axis;

        let mut regular = picked_for_workspace();
        regular.raw = "signal,smoothed\n1,2\n3,4".into();
        let parsed = prepare(&mut regular).unwrap();
        assert_eq!(parsed.axis, Axis::Regular { hz: 25. });
        assert!(!charts(&parsed).is_empty());

        let mut time = picked_for_workspace();
        time.raw = "time,signal\n0,2\n0.1,4".into();
        assert!(matches!(
            prepare(&mut time).unwrap().axis,
            Axis::Time { .. }
        ));

        let mut numeric = picked_for_workspace();
        numeric.raw = "axis,signal\n0.5,2\n2.25,4".into();
        numeric.numeric_x = true;
        numeric.time_column = Some(0);
        assert_eq!(
            prepare(&mut numeric).unwrap().axis,
            Axis::Numeric {
                name: "axis".into()
            }
        );
    }

    #[test]
    fn acceptance_restores_live_parser_options_only_for_matching_bytes() {
        let mut original = Import::picked("# meta\na,b\n1,2\n3,4".into());
        original.skip = "1".into();
        original.rate = "40".into();
        original.auto_time = false;
        original.columns = "2".into();
        original.numeric_x = true;
        original.time_column = Some(0);
        let accepted = Accepted::new(&mut original);
        assert!(accepted.options.raw.is_empty());

        let mut same_bytes = Import::picked(original.raw.clone());
        assert!(accepted.restore(&mut same_bytes));
        assert_eq!(same_bytes, original);
        assert!(parse_selected(&mut same_bytes).is_ok());

        let mut changed = Import::picked("# meta\na,b\n1,2\n3,5".into());
        let expected = changed.clone();
        assert!(!accepted.restore(&mut changed));
        assert_eq!(changed, expected);
    }

    #[test]
    fn preview_keeps_first_five_physical_lines_including_blanks() {
        let raw = "\u{feff}# note\r\n\r\na,b\r\n1,2\r\n3,4\r\n5,6\r\n";
        let rows: Vec<_> = first_five_physical_lines(raw).collect();
        assert_eq!(
            rows,
            [(1, "# note"), (2, ""), (3, "a,b"), (4, "1,2"), (5, "3,4")]
        );
        assert_eq!(header(raw), Some(2));
        assert!(first_five_physical_lines("").next().is_none());
    }

    #[test]
    fn json_preamble_can_contain_commas_and_empty_values() {
        let mut file =
            Import::picked("{\"kind\":\"x,y\",\"id\":\"\"}\ntime,a,b\n2,1,2\n1,3,4".into());
        let data = prepare(&mut file).unwrap();
        assert_eq!(data.x, [0, 1]);
        assert!(!file.auto_time);
    }

    #[test]
    fn json_preamble_field_count_need_not_differ_from_csv_width() {
        let mut file = Import::picked("{\"id\":1,\"version\":2}\ntime,a\n1,2\n2,3".into());
        let data = prepare(&mut file).unwrap();
        assert_eq!(file.skip, "1");
        assert_eq!(data.values[0], [Some(2.0), Some(3.0)]);
    }

    #[test]
    fn logger_retains_counter_without_guessing_units() {
        for times in [["1000000000000", "1000000000001"], ["2", "1"]] {
            let mut file = Import::picked(format!(
                "\u{feff}\"kind:x,y\",\"id:b\"\r\ntime,a,b\r\n{},1,2\r\n{},3,4\r\n",
                times[0], times[1]
            ));
            let data = prepare(&mut file).unwrap();
            assert_eq!(file.skip, "1");
            assert!(!file.auto_time);
            assert_eq!(data.x, [0, 1]);
            assert_eq!(data.names, ["time", "a", "b"]);
            assert_eq!(data.values[0][0], Some(times[0].parse().unwrap()));
        }
    }

    #[test]
    fn ordinary_csv_and_explicit_time_remain_strict() {
        // A stable extra column is now legal, but invalid numeric cells must
        // still fail at the original physical row without skipping a table.
        let mut ordinary = Import::picked("a,b\nx,y,z\n1,2,3\n4,5,6".into());
        assert!(matches!(
            prepare(&mut ordinary),
            Err(CsvIssue::InvalidNumber(2, 1))
        ));
        assert_eq!(ordinary.skip, "0");
        let mut irregular = Import::picked("a,b\n1,2,3\n4,5".into());
        assert!(matches!(
            prepare(&mut irregular),
            Err(CsvIssue::Width { line: 2, .. })
        ));
        assert_eq!(irregular.skip, "0");
        let mut explicit = Import::picked("id:a,type:b\ntime,a,b\n2,1,2\n1,3,4".into());
        explicit.time_column = Some(0);
        assert_eq!(
            prepare(&mut explicit).unwrap_err(),
            CsvIssue::TimeOrder(4, 1)
        );
        assert_eq!(explicit.skip, "0");
        assert!(explicit.auto_time);
    }

    #[test]
    fn valid_seconds_and_all_rows_survive() {
        let mut file = Import::picked("id:a,type:b\ntime,a,b\n1,2,3\n2,3,4".into());
        let data = prepare(&mut file).unwrap();
        assert_eq!(data.x, [1_000_000_000, 2_000_000_000]);
        assert_eq!(data.names, ["a", "b"]);
        assert!(file.auto_time);
    }
}

#[cfg(test)]
mod indexed_import_tests {
    use super::*;
    use std::io::Write;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(write: impl FnOnce(&mut std::fs::File)) -> Self {
            // Windows wall-clock resolution can repeat across concurrent
            // tests. PID + monotonic per-process sequence avoids collisions.
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "janus-indexed-import-{}-{}-{}.csv",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
            ));
            let mut out = std::fs::File::create_new(&path).unwrap();
            write(&mut out);
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn indexed_options_match_explicit_selection_and_rate_precedence() {
        let mut file = picked_for_workspace();
        file.skip = " 2 ".into();
        file.header = false;
        file.allow_na = true;
        file.auto_time = false;
        file.columns = " 3, 1 ".into();
        let opts = indexed_options(&file).unwrap();
        assert_eq!(opts.skip, 2);
        assert!(!opts.header && opts.allow_na && !opts.auto_time);
        assert_eq!(opts.columns, [2, 0]);
        assert_eq!(opts.rate, Some(25.));
        file.rate = " ".into();
        assert_eq!(indexed_options(&file).unwrap().rate, None);
        for value in ["0", "-1", "NaN", "inf", "bad", "1e-310"] {
            file.rate = value.into();
            assert!(indexed_options(&file).is_err(), "{value}");
        }
        file.auto_time = true;
        assert!(indexed_options(&file).unwrap().rate.unwrap().is_nan());
        file.numeric_x = true;
        assert!(indexed_options(&file).is_err());
        file.time_column = Some(1);
        let opts = indexed_options(&file).unwrap();
        assert_eq!(opts.time_column, Some(1));
        assert_eq!(opts.rate, None, "explicit X ignores even an invalid rate");
        file.columns = "1,2".into();
        assert_eq!(
            indexed_options(&file).unwrap_err(),
            CsvIssue::NumericReusedColumn(2)
        );
        file.columns = "1,1".into();
        assert_eq!(
            indexed_options(&file).unwrap_err(),
            CsvIssue::NumericReusedColumn(1)
        );
        for value in ["0", "513", "1,", "non-number"] {
            file.columns = value.into();
            assert!(indexed_options(&file).is_err(), "{value}");
        }
    }

    #[test]
    fn small_errors_never_enter_the_indexed_reader() {
        let missing = Path::new("not-an-existing-source.csv");
        let cancel = AtomicBool::new(false);
        for (raw, explicit) in [
            ("a,b\n1,\"2", false),
            ("a,b\n1,invalid", false),
            ("seq,a\n2,3\n1,4", true),
        ] {
            let mut file = Import::picked(raw.into());
            file.numeric_x = explicit;
            file.time_column = explicit.then_some(0);
            let expected = parse_selected(&mut file.clone()).unwrap_err();
            let actual = parse_small_or_index(&mut file, missing, false, &cancel, |_, _| {
                panic!("syntax/value/order errors must never start indexing")
            });
            assert_eq!(actual.unwrap_err(), expected);
        }
    }

    #[test]
    fn invalid_rate_is_rejected_only_when_the_schema_needs_it() {
        let timed = Fixture::new(|out| write!(out, "time,signal\n0,3\n1,4\n").unwrap());
        let ordinary = Fixture::new(|out| write!(out, "sample,signal\n0,3\n1,4\n").unwrap());
        let mut file = picked_for_workspace();
        file.rate = "invalid".into();
        let stop = AtomicBool::new(false);
        let source = load_indexed(&mut file, &timed.0, true, &stop, |_, _| {}).unwrap();
        assert!(matches!(
            source.metadata().axis,
            janus_services::indexed_csv::CsvAxis::Time { .. }
        ));
        let issue = load_indexed(&mut file, &ordinary.0, true, &stop, |_, _| {}).unwrap_err();
        assert_eq!(issue, CsvIssue::Message("Invalid CSV sample rate.".into()));
    }

    #[test]
    fn indexed_reverse_x_does_not_retry_with_auto_time_disabled() {
        let fixture = Fixture::new(|out| write!(out, "time,signal\n2,3\n1,4\n").unwrap());
        let mut file = picked_for_workspace();
        let err = load_indexed(
            &mut file,
            &fixture.0,
            true,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .unwrap_err();
        assert!(
            matches!(&err, CsvIssue::Message(message) if message.contains("nondecreasing")),
            "{err:?}"
        );
        assert!(file.auto_time);
        // The user may choose row-index plotting deliberately, never silently.
        file.auto_time = false;
        let source = load_indexed(
            &mut file,
            &fixture.0,
            false,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .unwrap();
        assert_eq!(source.metadata().names, ["time", "signal"]);
    }

    #[test]
    fn csv_missing_headers_workspace_auto_detect_and_segments() {
        let mut file = Import::picked("metadata\nseq,,signal,\n1,2,3,\n4,5,6,7".into());
        let d = prepare(&mut file).unwrap();
        assert_eq!(file.skip, "1");
        assert!(file.header);
        assert_eq!(d.names, ["seq", "N/A", "signal", "N/A 2"]);
        let mut headerless = Import::picked("1,2,\n3,4,".into());
        let d = prepare(&mut headerless).unwrap();
        assert!(!headerless.header);
        assert_eq!(d.names, ["C1", "C2", "C3"]);
        assert_eq!(d.values[0], [Some(1.), Some(3.)]);
        let fixture = Fixture::new(|out| {
            writeln!(out, "seq,value").unwrap();
            for i in 0..70_000 {
                writeln!(
                    out,
                    "{},0.{},{}",
                    i,
                    "0".repeat(120),
                    if i == 69_999 { "77" } else { "" }
                )
                .unwrap();
            }
        });
        let c = AtomicBool::new(false);
        let mut file = picked_for_workspace();
        let (data, selection) = load_segment(&mut file, &fixture.0, None, &c);
        assert_eq!(data.unwrap().names, ["seq", "value", "N/A"]);
        let mut selection = selection.unwrap();
        selection.part = selection.source.segments.len() - 1;
        let (data, _) = load_segment(&mut file, &fixture.0, Some(selection), &c);
        let data = data.unwrap();
        assert_eq!(data.names, ["seq", "value", "N/A"]);
        assert_eq!(data.values[2].last(), Some(&Some(77.)));
    }

    #[test]
    fn row_budget_selects_indexed_source_and_retains_only_bounded_head() {
        let fixture = Fixture::new(|out| {
            writeln!(out, "seq,CH0").unwrap();
            for n in 0..=janus_services::MAX_PLOT_ROWS {
                writeln!(out, "{n},{}", n + 1).unwrap();
            }
        });
        let mut file = picked_for_workspace();
        file.raw = janus_services::read_plot_csv_content(&fixture.0).unwrap();
        file.numeric_x = true;
        file.time_column = Some(0);
        let cancel = AtomicBool::new(false);
        let mut last_progress = 0;
        let result = parse_small_or_index(&mut file, &fixture.0, true, &cancel, |bytes, total| {
            assert!(bytes >= last_progress && bytes <= total);
            last_progress = bytes;
        })
        .unwrap();
        let PlotInput::Indexed(source) = result else {
            panic!("explicit row budget must use one indexed source")
        };
        assert_eq!(
            source.metadata().rows,
            janus_services::MAX_PLOT_ROWS as u64 + 1
        );
        assert_eq!(source.metadata().names, ["CH0"]);
        assert_eq!(source.metadata().nonzero, [true]);
        let last = source
            .row(janus_services::MAX_PLOT_ROWS as u64, &cancel)
            .unwrap()
            .unwrap();
        assert_eq!(last.raw_x, Some(janus_services::MAX_PLOT_ROWS.to_string()));
        assert_eq!(
            last.values,
            [Some((janus_services::MAX_PLOT_ROWS + 1) as f64)]
        );
        assert_eq!(file.raw.lines().count(), 5);
        assert!(file.raw.len() < 128);
        assert_eq!(last_progress, std::fs::metadata(&fixture.0).unwrap().len());
    }
}

#[cfg(test)]
mod defaults_tests {
    use super::*;
    #[test]
    fn logger_grouping_uses_whole_columns_and_keeps_zeros_available() {
        let mut file=Import::picked("{\"name\":\"test\"}\nTimeStamp,CH1,CH10,raw_data-0,IpD_2,acc_y,X,ACC-Z,Algo_Result-3(percent),Algo0\n1786412142000,0,1,0,0,0,1,0,5,0\n1786412141999,0,1,-1,2,3,0,4,1,0".into());
        let d = prepare(&mut file).unwrap();
        assert_eq!(file.skip, "1");
        assert_eq!(d.names.len(), 10);
        let groups: Vec<Vec<_>> = charts(&d)
            .iter()
            .map(|c| c.lines.iter().map(|l| l.col).collect())
            .collect();
        assert_eq!(groups, [vec![3, 4], vec![5, 6, 7], vec![8]]);
    }
    #[test]
    fn invalid_metadata_is_not_skipped_and_headerless_keeps_first_row() {
        let mut broken = Import::picked("{\"invalid\":\nCH0,CH1\n1,2\n3,4".into());
        assert!(prepare(&mut broken).is_err());
        let mut simple = Import::picked("a\n3\n4".into());
        assert_eq!(
            prepare(&mut simple).unwrap().values[0],
            [Some(3.), Some(4.)]
        );
        let mut headerless = Import::picked("\u{feff}1,2\n3,4".into());
        assert_eq!(prepare(&mut headerless).unwrap().x, [0, 1]);
    }
    #[test]
    fn matching_width_metadata_and_single_signal_headers_are_recognized() {
        for raw in ["Device:demo,Rate:25\nCH0,CH1\n1,2\n3,4", "#meta\nCH0\n1\n2"] {
            let mut file = Import::picked(raw.into());
            let data = prepare(&mut file).unwrap();
            assert_eq!(file.skip, "1");
            assert_eq!(data.names[0], "CH0");
            assert_eq!(
                data.values[0],
                [Some(1.), Some(if data.names.len() == 1 { 2. } else { 3. })]
            );
        }
    }

    #[test]
    fn fifth_line_header_only_and_no_frame_fallback() {
        let mut file =
            Import::picked("Device\nInfo\nA\nB\nFRAME_ID,CH0,Algo1\n4,0,0\n5,0,0".into());
        let d = prepare(&mut file).unwrap();
        assert!(charts(&d).is_empty());
        assert_eq!(file.skip, "4");
        file.raw.insert_str(0, "Extra\n");
        assert!(prepare(&mut file).is_err());
        file.skip = "5".into();
        assert!(file.parse().is_ok());
        file.raw =
            "Extra\nDevice\nInfo\nA\nB\nTimeStamp,CH0\n1786412142000,1\n1786412141999,2".into();
        assert_eq!(parse_selected(&mut file).unwrap().x, [0, 1]);
        assert_eq!(file.skip, "5");
    }
}

#[cfg(test)]
mod segmented_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn rejected_nonlocal_paths_never_invoke_canonicalize() {
        let paths = [
            PathBuf::from("relative.csv"),
            PathBuf::from(r"\\not-a-local-path.invalid\test\file.csv"),
        ];
        for path in paths {
            let result = resolve_initial_path(
                path,
                Err("Select an absolute local CSV file.".into()),
                |_| panic!("rejected path must not be resolved"),
            );
            assert!(result.is_err());
        }
        let original = std::env::temp_dir().join("fixture.csv");
        let resolved = original.with_file_name("canonical.csv");
        for loaded in [
            Ok("a,b\n1,2".into()),
            Err("CSV exceeds the 8 MiB preview limit.".into()),
        ] {
            let (path, output) = resolve_initial_path(original.clone(), loaded.clone(), |path| {
                assert_eq!(path, original);
                Some(resolved.clone())
            })
            .unwrap();
            assert_eq!(path, resolved);
            assert_eq!(output, loaded);
        }
    }
    #[test]
    fn workspace_loads_record_budget_tail_and_preserves_raw_x_values() {
        let path = std::env::temp_dir().join(format!(
            "janus-workspace-segment-{}-{}.csv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut out = std::fs::File::create_new(&path).unwrap();
        writeln!(out, "seq,CH0").unwrap();
        for n in 0..=janus_services::MAX_PLOT_ROWS {
            writeln!(out, "{n},{}", n + 1).unwrap();
        }
        drop(out);
        let stop = AtomicBool::new(false);
        let mut file = picked_for_workspace();
        file.raw = janus_services::read_plot_csv_content(&path).unwrap();
        file.numeric_x = true;
        file.time_column = Some(0);
        let (first, part) = parse_or_segment(&mut file, &path, true, &stop);
        let first = first.unwrap();
        assert_eq!(first.values[0].len(), janus_services::MAX_PLOT_ROWS);
        let mut part = part.expect("row limit must select bounded segments");
        assert_eq!(part.source.segments.len(), 2);
        assert_eq!(first.names, ["CH0"]);
        part.part = 1;
        let (tail, selected) = load_segment(&mut file, &path, Some(part), &stop);
        let tail = tail.unwrap();
        assert_eq!(selected.unwrap().part, 1);
        assert_eq!(tail.names, first.names);
        assert_eq!(
            tail.values[0],
            [Some((janus_services::MAX_PLOT_ROWS + 1) as f64)]
        );
        assert_eq!(
            tail.source_x.as_ref().unwrap().1[0],
            janus_services::MAX_PLOT_ROWS.to_string()
        );
        let old_index = janus_services::index_plot_csv(&path, 0, true, &stop).unwrap();
        let mut append = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(
            append,
            "{},{}",
            janus_services::MAX_PLOT_ROWS + 1,
            janus_services::MAX_PLOT_ROWS + 2
        )
        .unwrap();
        drop(append);
        let (stale, _) = load_segment(
            &mut file,
            &path,
            Some(CsvSegmentSelection {
                source: Arc::new(old_index),
                part: 1,
            }),
            &stop,
        );
        assert!(stale.is_err());
        assert!(
            file.raw.is_empty(),
            "stale part must not show old segment bytes"
        );
        // Explicit reindex does not silently switch an existing document;
        // returns a new bounded preview for the caller to accept.
        let (_, fresh) = load_segment(&mut file, &path, None, &stop);
        let mut fresh = fresh.expect("explicit reindex");
        fresh.part = 1;
        let (tail, _) = load_segment(&mut file, &path, Some(fresh), &stop);
        assert_eq!(tail.unwrap().values[0].len(), 2);
        std::fs::remove_file(path).unwrap();
    }
}
