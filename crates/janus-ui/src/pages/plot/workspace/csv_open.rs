use super::{CsvIssue, CsvSegmentSelection, Dataset, Import, records};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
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
        if cells
            .iter()
            .all(|s| !s.trim().is_empty() && s.trim().parse::<f64>().is_err())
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
                        cells.iter().all(|s| s.trim().parse::<f64>().is_ok())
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
pub(super) fn initial_large_options(file: &mut Import, path: &Path) -> Result<(), CsvIssue> {
    file.raw = janus_services::read_plot_csv_head(path).map_err(CsvIssue::Message)?;
    detect_options(file);
    Ok(())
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
            (parse_selected(file), Some(selection))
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
    let result = file.parse();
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
        if let Ok(data) = file.parse() {
            return Ok(data);
        }
        file.auto_time = true;
    }
    result
}

pub(super) fn charts(data: &Dataset) -> Vec<super::Chart> {
    let names: Vec<_> = data.names.iter().map(|name| normalized(name)).collect();
    let nonzero: Vec<_> = data
        .values
        .iter()
        .map(|v| v.iter().flatten().any(|n| n.is_finite() && *n != 0.))
        .collect();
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
        let mut ordinary = Import::picked("a,b\nx,y,z\n1,2,3\n4,5,6".into());
        assert!(matches!(
            prepare(&mut ordinary),
            Err(CsvIssue::Width { line: 2, .. })
        ));
        assert_eq!(ordinary.skip, "0");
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
