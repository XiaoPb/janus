//! Bounded, deterministic, memory-only stand-in for DatasetApi/PlotApi.
//! No device, file, network, clipboard, or protocol parser access.

pub(super) const MAX_TRACES: usize = 4;
const NS: i64 = 1_000_000_000;
const NUMERIC_X_SCALE: u64 = 1_000_000;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Axis {
    Frames {
        function_id: u8,
        fps: f64,
        breaks: std::collections::BTreeSet<i64>,
    },
    Index,
    Numeric {
        name: String,
    },
    Regular {
        hz: f64,
    },
    Time {
        unix: bool,
        quantum: i64,
    },
}
impl Axis {
    pub fn unit(&self) -> &'static str {
        match self {
            Self::Index => "行",
            Self::Numeric { .. } => "单位",
            Self::Regular { .. } => "点",
            Self::Frames { .. } => "帧",
            Self::Time { .. } => "ms",
        }
    }
    pub fn display_at(&self, x: i64, zone: &jiff::tz::TimeZone) -> String {
        if matches!(self, Self::Time { unix: true, .. })
            && let Some(at) = janus_core::time::zoned_unix_ns(x, zone)
        {
            return at.strftime("%F %T%.f %:z").to_string();
        }
        self.display(x)
    }

    /// Relative quantities never acquire a calendar date or zone.
    pub fn display(&self, x: i64) -> String {
        match self {
            Self::Index => x.to_string(),
            Self::Numeric { .. } => numeric_x_display(x),
            Self::Frames { fps, .. } => format!("{x} · ≈{:.3} s", (x as f64 - 1.) / fps),
            Self::Regular { hz } => format!("{:.4} s", x as f64 / hz),
            Self::Time { .. } => format!(
                "{}{}.{:09} s",
                if x < 0 { "-" } else { "" },
                x.unsigned_abs() / NS as u64,
                x.unsigned_abs() % NS as u64
            )
            .replace(".000000000 ", " "),
        }
    }
    pub fn offset(&self, s: &str) -> Result<i64, String> {
        let s = s.trim();
        match self {
            Self::Time { quantum, .. } => {
                let delta = decimal(s, 6).ok_or("请输入有效毫秒数")?;
                if delta % quantum != 0 {
                    return Err("超出源时间精度".into());
                }
                Ok(delta)
            }
            Self::Numeric { .. } => numeric_x(s).ok_or("请输入有效的数字 X 偏移".into()),
            _ => s
                .parse::<i64>()
                .map_err(|_| format!("请输入整数{}", self.unit())),
        }
    }
    pub fn step(&self) -> i64 {
        match self {
            Self::Time { quantum, .. } => 1_000_000.max(*quantum),
            _ => 1,
        }
    }
    pub fn amount(&self, v: i64) -> String {
        match self {
            Self::Time { .. } => format!("{}", v as f64 / 1e6),
            Self::Numeric { .. } => numeric_x_display(v),
            _ => v.to_string(),
        }
    }
}

// Only exact seconds headers qualify; the flag distinguishes Unix from relative time.
fn seconds_header(name: &str) -> Option<bool> {
    match name.to_ascii_lowercase().as_str() {
        "time" | "time (s)" => Some(false),
        "timestamp" | "timestamp (s)" => Some(true),
        _ => None,
    }
}

// Decimal to integer ticks, without a floating-point round trip through Unix time.
fn decimal(s: &str, precision: u32) -> Option<i64> {
    let abs = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (whole, frac) = abs.split_once('.').unwrap_or((abs, ""));
    if whole.is_empty()
        || s.ends_with('.')
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let frac = frac.trim_end_matches('0');
    if frac.len() > precision as usize {
        return None;
    }
    let base = whole
        .parse::<i64>()
        .ok()?
        .checked_mul(10_i64.pow(precision))?;
    let tail = if frac.is_empty() {
        0
    } else {
        frac.parse::<i64>().ok()? * 10_i64.pow(precision - frac.len() as u32)
    };
    let v = base.checked_add(tail)?;
    if s.starts_with('-') {
        v.checked_neg()
    } else {
        Some(v)
    }
}

/// Exact fixed-point ticks (six decimal places) for arbitrary numeric X.
fn numeric_x(text: &str) -> Option<i64> {
    let sign = if text.starts_with('-') { -1_i128 } else { 1 };
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (coefficient, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
        None => (unsigned, 0),
    };
    let (whole, fraction) = coefficient.split_once('.').unwrap_or((coefficient, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let mut value = 0_i128;
    let mut zeroes = 0_u32;
    for digit in whole.bytes().chain(fraction.bytes()) {
        if !digit.is_ascii_digit() {
            return None;
        }
        if digit == b'0' {
            zeroes += 1;
        } else {
            if value != 0 {
                value = value.checked_mul(10_i128.checked_pow(zeroes + 1)?)?;
            }
            value = value.checked_add(i128::from(digit - b'0'))?;
            zeroes = 0;
        }
    }
    if value == 0 {
        return Some(0);
    }
    let power =
        6_i64 + i64::from(exponent) - i64::try_from(fraction.len()).ok()? + i64::from(zeroes);
    let ticks = value.checked_mul(10_i128.checked_pow(u32::try_from(power).ok()?)?)?;
    i64::try_from(sign.checked_mul(ticks)?).ok()
}

fn numeric_x_display(value: i64) -> String {
    let magnitude = value.unsigned_abs();
    let decimals = magnitude % NUMERIC_X_SCALE;
    let whole = magnitude / NUMERIC_X_SCALE;
    let sign = if value < 0 { "-" } else { "" };
    if decimals == 0 {
        format!("{sign}{whole}")
    } else {
        let fraction = format!("{decimals:06}");
        format!("{sign}{whole}.{}", fraction.trim_end_matches('0'))
    }
}

#[derive(Clone, Debug)]
pub(super) struct Dataset {
    pub axis: Axis,
    pub source_x: Option<(String, std::sync::Arc<[String]>)>,
    pub blank_cells: usize,
    pub na_cells: usize,
    pub x: Vec<i64>,
    pub names: Vec<String>,
    pub values: Vec<Vec<Option<f64>>>,
}
/// Metadata is always available once a document is accepted. It requires no
/// row storage and must never trigger I/O, even for an indexed CSV source.
pub(super) trait PlotMetadata {
    fn axis(&self) -> &Axis;
    fn names(&self) -> &[String];
    fn sample_count(&self) -> usize;
    /// First and last original coordinates, inclusive (possibly equal).
    fn coordinate_bounds(&self) -> Option<(i64, i64)>;
    /// Half-open chart domain, including the last coordinate's quantum.
    fn extent(&self) -> (i64, i64);
    fn missing_counts(&self) -> (usize, usize);
    fn raw_x_name(&self) -> Option<&str>;
    fn column_nonzero(&self, column: usize) -> bool;
}

/// Read-only projection contract for data already resident in memory.
///
/// A future indexed source prepares exact rows and viewport summaries off
/// the UI thread; pending/error results belong to its request state, not to
/// an empty WindowData or a missing sample. No method may perform file I/O.
/// Live capture remains a mutably owned Dataset, rather than going through
/// this read-only boundary.
pub(super) trait PlotSource: PlotMetadata {
    /// A zero-based original row, not a sampled/decimated display index.
    fn row(&self, row: usize, column: usize) -> Option<PlotRow<'_>>;
    fn nearest_row(&self, column: usize, x: i64, delta: i64) -> Option<PlotRow<'_>>;
    fn window(&self, column: usize, range: (i64, i64), delta: i64) -> WindowData;
    fn y_bounds(&self, column: usize, range: (i64, i64), delta: i64) -> Option<(f64, f64)>;
}

/// A row exists even when the selected Y cell is missing. The coordinate is
/// unshifted and the raw X spelling is borrowed when explicitly selected.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PlotRow<'a> {
    pub row: usize,
    pub x: i64,
    pub raw_x: Option<&'a str>,
    pub y: Option<f64>,
}

impl PlotMetadata for Dataset {
    fn axis(&self) -> &Axis {
        &self.axis
    }
    fn names(&self) -> &[String] {
        &self.names
    }
    fn sample_count(&self) -> usize {
        self.x.len()
    }
    fn coordinate_bounds(&self) -> Option<(i64, i64)> {
        Some((*self.x.first()?, *self.x.last()?))
    }
    fn extent(&self) -> (i64, i64) {
        Dataset::extent(self)
    }
    fn missing_counts(&self) -> (usize, usize) {
        (self.blank_cells, self.na_cells)
    }
    fn raw_x_name(&self) -> Option<&str> {
        self.source_x.as_ref().map(|(name, _)| name.as_str())
    }
    fn column_nonzero(&self, column: usize) -> bool {
        self.values
            .get(column)
            .is_some_and(|values| values.iter().flatten().any(|v| v.is_finite() && *v != 0.))
    }
}

impl PlotSource for Dataset {
    fn row(&self, row: usize, column: usize) -> Option<PlotRow<'_>> {
        Some(PlotRow {
            row,
            x: *self.x.get(row)?,
            raw_x: self
                .source_x
                .as_ref()
                .and_then(|(_, cells)| cells.get(row))
                .map(String::as_str),
            y: *self.values.get(column)?.get(row)?,
        })
    }
    fn nearest_row(&self, column: usize, x: i64, delta: i64) -> Option<PlotRow<'_>> {
        self.row(self.nearest(x, delta)?, column)
    }
    fn window(&self, column: usize, range: (i64, i64), delta: i64) -> WindowData {
        Dataset::window(self, column, range, delta)
    }
    fn y_bounds(&self, column: usize, range: (i64, i64), delta: i64) -> Option<(f64, f64)> {
        Dataset::y_bounds(self, column, range, delta)
    }
}

/// The disk source owns the immutable index and shared read handle. This
/// wrapper exposes only its accepted metadata and a display-only axis edit;
/// all row/range reads must be explicitly scheduled on a background worker.
struct IndexedData {
    source: std::sync::Arc<janus_services::indexed_csv::IndexedCsv>,
    axis: Axis,
}

impl std::fmt::Debug for IndexedData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexedData")
            .field("axis", &self.axis)
            .field("rows", &self.sample_count())
            .field("columns", &self.names().len())
            .finish_non_exhaustive()
    }
}

impl IndexedData {
    fn new(source: std::sync::Arc<janus_services::indexed_csv::IndexedCsv>) -> Self {
        use janus_services::indexed_csv::CsvAxis;
        let axis = match &source.metadata().axis {
            CsvAxis::Index => Axis::Index,
            CsvAxis::Regular { hz } => Axis::Regular { hz: *hz },
            CsvAxis::Numeric { name } => Axis::Numeric { name: name.clone() },
            CsvAxis::Time { unix, quantum } => Axis::Time {
                unix: *unix,
                quantum: *quantum,
            },
        };
        Self { source, axis }
    }
}

impl PlotMetadata for IndexedData {
    fn axis(&self) -> &Axis {
        &self.axis
    }
    fn names(&self) -> &[String] {
        &self.source.metadata().names
    }
    fn sample_count(&self) -> usize {
        // The index row limit is below usize::MAX on every supported platform.
        self.source.metadata().rows as usize
    }
    fn coordinate_bounds(&self) -> Option<(i64, i64)> {
        let (first, end) = self.extent();
        let step = match self.axis {
            Axis::Time { quantum, .. } => quantum,
            _ => 1,
        };
        Some((first, end.checked_sub(step)?))
    }
    fn extent(&self) -> (i64, i64) {
        self.source.metadata().extent
    }
    fn missing_counts(&self) -> (usize, usize) {
        let meta = self.source.metadata();
        (meta.blank_cells as usize, meta.na_cells as usize)
    }
    fn raw_x_name(&self) -> Option<&str> {
        self.source.metadata().source_x.as_deref()
    }
    fn column_nonzero(&self, column: usize) -> bool {
        self.source
            .metadata()
            .nonzero
            .get(column)
            .copied()
            .unwrap_or(false)
    }
}

pub(super) fn wheel_range(
    (a, b): (i64, i64),
    (left, right): (i64, i64),
    anchor: i64,
    up: bool,
) -> (i64, i64) {
    let width = b - a;
    let new_width = if up {
        width.saturating_sub((width / 5).max(1)).max(1)
    } else {
        width.saturating_add((width / 4).max(1)).min(right - left)
    };
    let anchor = anchor.clamp(a, b);
    let prefix = ((anchor - a) as i128 * new_width as i128 / width as i128) as i64;
    let start = anchor.saturating_sub(prefix).clamp(left, right - new_width);
    (start, start + new_width)
}
impl Dataset {
    pub fn extent(&self) -> (i64, i64) {
        let last = *self.x.last().expect("checked dataset");
        let step = match self.axis {
            Axis::Time { quantum, .. } => quantum,
            _ => 1,
        };
        (self.x[0], last.saturating_add(step))
    }
    pub fn window(&self, column: usize, range: (i64, i64), delta: i64) -> WindowData {
        self.window_with_breaks(column, range, delta, &[])
    }
    // Some protocols mark a discontinuity before an otherwise valid sample.
    // Keep those row ordinals separate from missing Y cells, even at equal X.
    pub(super) fn window_with_breaks(
        &self,
        column: usize,
        (start, end): (i64, i64),
        delta: i64,
        breaks: &[usize],
    ) -> WindowData {
        let mut output = WindowData::default();
        let shift = |v: i64| v as i128 + delta as i128;
        let first = self.x.partition_point(|&v| shift(v) < start as i128);
        let last = self.x.partition_point(|&v| shift(v) < end as i128);
        let mut gap = true;
        let mut breaks = &breaks[breaks.partition_point(|&i| i < first)..];
        for row in first..last {
            if breaks.first() == Some(&row) {
                gap = true;
                breaks = &breaks[1..];
            }
            let Some(v) = self.values[column][row].filter(|v| v.is_finite()) else {
                gap = true;
                continue;
            };
            let x = shift(self.x[row]) as i64;
            if let Axis::Frames { breaks, .. } = &self.axis
                && breaks.contains(&self.x[row])
            {
                gap = true;
            }
            output.points.push((x, v, gap));
            gap = false;
            output.stats.push(v);
        }
        output
    }

    pub(super) fn y_bounds(
        &self,
        column: usize,
        (start, end): (i64, i64),
        delta: i64,
    ) -> Option<(f64, f64)> {
        let shift = |x: i64| i128::from(x) + i128::from(delta);
        let first = self.x.partition_point(|&x| shift(x) < i128::from(start));
        let last = self.x.partition_point(|&x| shift(x) < i128::from(end));
        let mut values = self
            .values
            .get(column)?
            .get(first..last)?
            .iter()
            .flatten()
            .copied()
            .filter(|v| v.is_finite());
        let first = values.next()?;
        Some(values.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v))))
    }
    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    pub(super) fn mcp_stats(
        &self,
        column: usize,
        (start, end): (i64, i64),
        delta: i64,
    ) -> Option<Stats> {
        if start >= end {
            return None;
        }
        let values = self.values.get(column)?;
        let shift = |x: i64| i128::from(x) + i128::from(delta);
        let first = self.x.partition_point(|&x| shift(x) < i128::from(start));
        let last = self.x.partition_point(|&x| shift(x) < i128::from(end));
        if last.checked_sub(first)? > janus_core::mcp_bridge::CHART_STATISTICS_MAX_SAMPLES as usize
        {
            return None;
        }
        let mut stats = Stats::default();
        for value in values
            .get(first..last)?
            .iter()
            .flatten()
            .copied()
            .filter(|v| v.is_finite())
        {
            stats.push(value);
        }
        Some(stats)
    }

    #[cfg(test)]
    fn mcp_stats_test_vector() -> Stats {
        let data = Dataset {
            axis: Axis::Regular { hz: 25. },
            x: (0..8).collect(),
            names: vec!["trace".into()],
            values: vec![vec![
                Some(99.),
                Some(2.),
                None,
                Some(4.),
                Some(6.),
                Some(8.),
                Some(10.),
                Some(100.),
            ]],
            source_x: None,
            blank_cells: 0,
            na_cells: 0,
        };
        data.mcp_stats(0, (2, 8), 1).expect("eligible trace")
    }

    // Return the original row, never an interpolated or display-decimated value.
    pub fn nearest(&self, x: i64, delta: i64) -> Option<usize> {
        let key = x as i128 - delta as i128;
        let (lo, hi) = self.extent();
        if !(lo as i128..hi as i128).contains(&key) {
            return None;
        }
        let i = self.x.partition_point(|&value| (value as i128) < key);
        if i == 0 {
            return Some(0);
        }
        if i == self.x.len() || key - self.x[i - 1] as i128 <= self.x[i] as i128 - key {
            Some(i - 1)
        } else {
            Some(i)
        }
    }
    #[cfg(test)]
    pub fn slice_csv(&self, column: usize, range: (i64, i64), delta: i64) -> String {
        self.slice_csv_channels(&[(column, delta)], range, false)
    }

    pub fn slice_csv_channels(
        &self,
        channels: &[(usize, i64)],
        (lo, hi): (i64, i64),
        include_stats: bool,
    ) -> String {
        let axis = match self.axis {
            Axis::Time { unix: true, .. } => "Timestamp",
            Axis::Time { .. } => "Time",
            Axis::Index => "Index",
            Axis::Frames { .. } => "Frame",
            Axis::Regular { .. } => "Time",
            Axis::Numeric { ref name } => name,
        };
        let name = self.source_x.as_ref().map_or(axis, |(name, _)| name);
        let mut s = String::new();
        csv_field(&mut s, name, matches!(self.axis, Axis::Numeric { .. }));
        for &(column, _) in channels {
            s.push(',');
            csv_field(&mut s, &self.names[column], true);
        }
        s.push('\n');
        let includes = |x: i64, delta: i64| {
            let shifted = i128::from(x) + i128::from(delta);
            i128::from(lo) <= shifted && shifted < i128::from(hi)
        };
        for (i, &x) in self.x.iter().enumerate() {
            if !channels.iter().any(|&(_, delta)| includes(x, delta)) {
                continue;
            }
            if let Some((_, cells)) = &self.source_x {
                csv_field(&mut s, &cells[i], false);
            } else {
                let key = match self.axis {
                    Axis::Index | Axis::Frames { .. } => x.to_string(),
                    Axis::Regular { hz } => (x as f64 / hz).to_string(),
                    Axis::Numeric { .. } => numeric_x_display(x),
                    Axis::Time { .. } => format!(
                        "{}{}.{:09}",
                        if x < 0 { "-" } else { "" },
                        x.unsigned_abs() / NS as u64,
                        x.unsigned_abs() % NS as u64
                    ),
                };
                s.push_str(&key);
            }
            for &(column, delta) in channels {
                s.push(',');
                if includes(x, delta)
                    && let Some(value) = self.values[column][i]
                {
                    s.push_str(&value.to_string());
                }
            }
            s.push('\n');
        }
        if include_stats {
            let stats: Vec<_> = channels
                .iter()
                .map(|&(col, delta)| self.window(col, (lo, hi), delta).stats)
                .collect();
            for (metric, label) in ["# Count", "# Min", "# Max", "# Mean", "# Diff"]
                .iter()
                .enumerate()
            {
                s.push_str(label);
                for stat in &stats {
                    s.push(',');
                    if metric == 0 {
                        s.push_str(&stat.n.to_string());
                    } else if stat.n != 0 {
                        s.push_str(
                            &[stat.min, stat.max, stat.mean, stat.max - stat.min][metric - 1]
                                .to_string(),
                        );
                    }
                }
                s.push('\n');
            }
        }
        s
    }
}

fn csv_field(output: &mut String, value: &str, quote: bool) {
    if quote || value.contains([',', '"', '\r', '\n']) {
        output.push('"');
        output.push_str(&value.replace('"', "\"\""));
        output.push('"');
    } else {
        output.push_str(value);
    }
}

#[derive(Debug, Default, Clone)]
pub(super) struct WindowData {
    pub points: Vec<(i64, f64, bool)>, // shifted x, raw y, start of a continuous segment
    pub stats: Stats,
}
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Stats {
    pub n: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
}
impl Stats {
    fn push(&mut self, v: f64) {
        if self.n == 0 {
            self.min = v;
            self.max = v;
        }
        self.n += 1;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        self.mean = self.mean * ((self.n - 1) as f64 / self.n as f64) + v / self.n as f64;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Import {
    pub raw: String,
    pub skip: String,
    pub rate: String,
    pub header: bool,
    pub allow_na: bool,
    pub auto_time: bool,
    pub time_column: Option<usize>,
    pub numeric_x: bool,
    pub columns: String,
}

// Keep locations structured until render: the language can change after preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CsvIssue {
    Message(String),
    Header(usize, usize),
    ReusedColumn(usize),
    NumericReusedColumn(usize),
    Width {
        line: usize,
        expected: usize,
        actual: usize,
    },
    InvalidNumber(usize, usize),
    TimeOrder(usize, usize),
    NumericOrder(usize, usize),
    NumericValue(usize, usize),
    InvalidQuote(usize),
    OpenQuote(usize),
}

impl From<&str> for CsvIssue {
    fn from(text: &str) -> Self {
        Self::Message(text.to_owned())
    }
}

impl Import {
    pub fn picked(raw: String) -> Self {
        Self {
            raw,
            skip: "0".into(),
            rate: String::new(),
            header: true,
            allow_na: false,
            auto_time: true,
            time_column: None,
            numeric_x: false,
            columns: String::new(),
        }
    }
    pub fn sample() -> Self {
        let mut raw = String::from("Janus · Demo\n100 Hz\nRed,IR,Green,Blue,AccX,AccY,AccZ\n");
        for i in 0..600 {
            let t = i as f64 / 100.;
            let row = (0..7)
                .map(|c| {
                    if (200..210).contains(&i) && c == 0 {
                        return String::new();
                    }
                    let k = c as f64;
                    let v = if c < 4 {
                        500. + k * 45.
                            + 30. * (t * std::f64::consts::TAU + k).sin()
                            + 10. * (2. * t * std::f64::consts::TAU).cos()
                    } else {
                        (t * 3. + k).sin()
                    };
                    format!("{v:.3}")
                })
                .collect::<Vec<_>>();
            raw.push_str(&row.join(","));
            raw.push('\n');
        }
        Self {
            raw,
            skip: "2".into(),
            rate: "100".into(),
            header: true,
            allow_na: false,
            auto_time: true,
            time_column: None,
            numeric_x: false,
            columns: String::new(),
        }
    }
    pub fn parse(&self) -> Result<Dataset, CsvIssue> {
        self.parse_with_header(None)
    }
    pub(super) fn parse_with_header(
        &self,
        resolved: Option<&[String]>,
    ) -> Result<Dataset, CsvIssue> {
        if self.raw.len() > janus_services::MAX_PLOT_CSV_BYTES {
            return Err("预览仅接受 8 MiB 以内的 CSV 文本".into());
        }
        let skip = self
            .skip
            .trim()
            .parse::<usize>()
            .map_err(|_| "跳过行数必须是非负整数")?;
        let mut src = self.raw.trim_start_matches('\u{feff}');
        for _ in 0..skip {
            src = src.split_once('\n').ok_or("跳过行数过多")?.1;
        }
        let rows = records(src, skip + 1)?;
        let Some((_, head)) = rows.first() else {
            return Err("缺少 CSV 数据".into());
        };
        if rows.len().saturating_sub(self.header as usize) > MAX_PLOT_ROWS {
            return Err("预览最多 100000 个样本".into());
        }
        let names = if self.header {
            if let Some(names) = resolved {
                names.to_vec()
            } else {
                use janus_services::indexed_csv::{HeaderEvidence, resolve_header};
                let mut evidence = HeaderEvidence::default();
                for (_, row) in rows.iter().skip(1) {
                    evidence.observe(row);
                }
                resolve_header(head, evidence.width(head), true)
                    .map_err(|i| CsvIssue::Header(skip + 1, i + 1))?
            }
        } else {
            (1..=head.len()).map(|n| format!("C{n}")).collect()
        };
        let width = names.len();
        // Count both physical overflow and implicit missing cells. Do not
        // materialize a padded matrix until this shared import budget fits.
        if rows
            .iter()
            .map(|(_, row)| width.max(row.len()))
            .sum::<usize>()
            > MAX_PLOT_CELLS
        {
            return Err("预览最多 2000000 个单元格".into());
        }
        let time = if self.numeric_x {
            Some(self.time_column.ok_or("请选择数字 X 列")?)
        } else {
            self.time_column.or_else(|| {
                names
                    .iter()
                    .position(|n| self.auto_time && seconds_header(n).is_some())
            })
        };
        if time.is_some_and(|i| i >= width) {
            return Err(if self.numeric_x {
                "数字 X 列超出范围"
            } else {
                "时间列超出范围"
            }
            .into());
        }
        let mut axis = if let Some(i) = time {
            if self.numeric_x {
                Axis::Numeric {
                    name: names[i].clone(),
                }
            } else {
                Axis::Time {
                    unix: seconds_header(&names[i]).unwrap_or(false),
                    quantum: NS,
                }
            }
        } else if self.rate.trim().is_empty() {
            Axis::Index
        } else {
            let hz = self
                .rate
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && *n > 0. && (10_000.0 / *n).is_finite())
                .ok_or("采样率必须为正数；未知请留空")?;
            Axis::Regular { hz }
        };
        let mut use_col = vec![self.columns.trim().is_empty(); width];
        if !self.columns.trim().is_empty() {
            for text in self.columns.split(',') {
                let index = text
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| i.checked_sub(1))
                    .filter(|&i| i < width)
                    .ok_or("数据列请填从 1 开始的列号，用逗号分隔")?;
                if use_col[index] || Some(index) == time {
                    return Err(if self.numeric_x {
                        CsvIssue::NumericReusedColumn(index + 1)
                    } else {
                        CsvIssue::ReusedColumn(index + 1)
                    });
                }
                use_col[index] = true;
            }
        }
        if let Some(i) = time {
            use_col[i] = false;
        }
        let source_name = self.time_column.map(|i| names[i].clone());
        let mut source_cells = Vec::new();
        let names: Vec<_> = names
            .into_iter()
            .zip(&use_col)
            .filter_map(|(name, used)| used.then_some(name))
            .collect();
        if names.is_empty() {
            return Err("至少选择一列数值".into());
        }
        let mut x = Vec::new();
        let mut values = vec![Vec::new(); names.len()];
        let (mut blank_cells, mut na_cells) = (0, 0);
        for (line, row) in rows.into_iter().skip(usize::from(self.header)) {
            if !janus_services::indexed_csv::plot_row_fits(&row, width, self.header, time) {
                return Err(CsvIssue::Width {
                    line,
                    expected: width,
                    actual: row.len(),
                });
            }
            let mut ts = x.len() as i64;
            let mut col = 0;
            for (i, &used) in use_col.iter().enumerate() {
                let cell = row.get(i).map_or("", String::as_str);
                let s = cell.trim();
                let err = || CsvIssue::InvalidNumber(line, i + 1);
                if time == Some(i) {
                    if source_name.is_some() {
                        source_cells.push(cell.to_owned());
                    }
                    ts = if self.numeric_x {
                        numeric_x(s).ok_or(CsvIssue::NumericValue(line, i + 1))?
                    } else {
                        decimal(s, 9).ok_or_else(err)?
                    };
                    if let Axis::Time {
                        ref mut quantum, ..
                    } = axis
                    {
                        let precision = s.split_once('.').map_or(0, |(_, p)| p.len().min(9));
                        *quantum = (*quantum).min(10_i64.pow(9 - precision as u32));
                    }
                    if x.last().is_some_and(|last| *last > ts) {
                        return Err(if self.numeric_x {
                            CsvIssue::NumericOrder(line, i + 1)
                        } else {
                            CsvIssue::TimeOrder(line, i + 1)
                        });
                    }
                } else if used {
                    let value = if s.is_empty() {
                        blank_cells += 1;
                        None
                    } else if self.allow_na && s == "N/A" {
                        na_cells += 1;
                        None
                    } else {
                        Some(
                            s.parse::<f64>()
                                .ok()
                                .filter(|n| n.is_finite())
                                .ok_or_else(err)?,
                        )
                    };
                    values[col].push(value);
                    col += 1;
                }
            }
            x.push(ts);
        }
        if x.is_empty() {
            return Err("缺少数据行".into());
        }
        let data = Dataset {
            axis,
            source_x: source_name.map(|name| (name, source_cells.into())),
            blank_cells,
            na_cells,
            x,
            names,
            values,
        };
        let (start, end) = data.extent();
        if end == i64::MAX || end.checked_sub(start).is_none() {
            return Err(if self.numeric_x {
                "数字 X 跨度超出范围"
            } else {
                "时间跨度超出范围"
            }
            .into());
        }
        Ok(data)
    }
}

/// Structured presentation of an exported snapshot; saving uses the exact original bytes.
#[derive(Debug)]
pub(super) struct CsvSnapshot {
    pub text: String,
    pub header: Vec<String>,
    pub rows: std::sync::Arc<[Vec<String>]>,
    /// Indexed previews display a bounded prefix, never a complete export.
    /// Saving must stream this frozen selection, not the preview text.
    pub indexed_request: Option<janus_services::indexed_csv_export::PlotCsvExport>,
    pub preview_shown: u64,
    pub preview_truncated: bool,
}

impl CsvSnapshot {
    pub fn new(text: String) -> Self {
        // Snapshot output uses X and the selected traces, plus a header and five
        // optional statistics records. Its data remains bounded by the plot limit.
        let mut records = records_with_row_limit(&text, 1, MAX_PLOT_ROWS + 6)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, cells)| cells);
        let header = records.next().unwrap_or_default();
        Self {
            text,
            header,
            rows: records.collect(),
            indexed_request: None,
            preview_shown: 0,
            preview_truncated: false,
        }
    }

    pub fn from_indexed(
        request: janus_services::indexed_csv_export::PlotCsvExport,
        preview: janus_services::indexed_csv_export::PlotCsvPreview,
    ) -> Result<Self, String> {
        use janus_services::indexed_csv_export::{
            MAX_PLOT_CSV_PREVIEW_BYTES, MAX_PLOT_CSV_PREVIEW_ROWS,
        };
        if preview.text.len() > MAX_PLOT_CSV_PREVIEW_BYTES
            || preview.shown > MAX_PLOT_CSV_PREVIEW_ROWS
        {
            return Err("CSV preview exceeds the display limit.".into());
        }
        let mut records =
            records_with_row_limit(&preview.text, 1, MAX_PLOT_CSV_PREVIEW_ROWS as usize + 6)
                .map_err(|_| "CSV preview contains an invalid record.")?
                .into_iter()
                .map(|(_, cells)| cells);
        let header = records.next().ok_or("CSV preview has no header.")?;
        let rows: std::sync::Arc<[Vec<String>]> = records.collect();
        let shown = preview.shown as usize;
        if rows.len() != shown && rows.len() != shown + 5 {
            return Err("CSV preview row count does not match the selection.".into());
        }
        Ok(Self {
            text: preview.text,
            header,
            rows,
            indexed_request: Some(request),
            preview_shown: preview.shown,
            preview_truncated: preview.truncated,
        })
    }
}

use janus_services::{MAX_PLOT_CELLS, MAX_PLOT_COLUMNS, MAX_PLOT_ROWS};

// Skip physical metadata lines first, then parse quoted CSV records. Keep source locations.
pub(super) fn records(src: &str, start: usize) -> Result<Vec<(usize, Vec<String>)>, CsvIssue> {
    records_with_row_limit(src, start, MAX_PLOT_ROWS)
}

fn records_with_row_limit(
    src: &str,
    start: usize,
    row_limit: usize,
) -> Result<Vec<(usize, Vec<String>)>, CsvIssue> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut remaining = MAX_PLOT_CELLS;
    let mut push_field = |row: &mut Vec<String>, cell: String| -> Result<(), CsvIssue> {
        if row.len() >= MAX_PLOT_COLUMNS {
            return Err("预览最多 512 列".into());
        }
        remaining = remaining
            .checked_sub(1)
            .ok_or("预览最多 2000000 个单元格")?;
        row.push(cell);
        Ok(())
    };
    let (mut line, mut origin) = (start, start);
    let mut chars = src.chars().peekable();
    let (mut quoted, mut closed) = (false, false);
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                    closed = true
                }
            } else {
                if c == '\n' {
                    line += 1
                };
                field.push(c)
            }
            continue;
        }
        if c == ',' || c == '\n' || c == '\r' {
            push_field(&mut row, std::mem::take(&mut field))?;
            closed = false;
            if c != ',' {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                rows.push((origin, std::mem::take(&mut row)));
                line += 1;
                origin = line;
                if rows.len() > row_limit + 1 {
                    return Err("预览最多 100000 个样本".into());
                }
            }
        } else if c == '"' && field.is_empty() && !closed {
            quoted = true
        } else if c == '"' || closed {
            return Err(CsvIssue::InvalidQuote(line));
        } else {
            field.push(c)
        }
    }
    if quoted {
        return Err(CsvIssue::OpenQuote(origin));
    }
    if !field.is_empty() || !row.is_empty() || closed {
        push_field(&mut row, field)?;
        if rows.len() > row_limit {
            return Err("预览最多 100000 个样本".into());
        }
        rows.push((origin, row))
    }
    Ok(rows)
}

#[derive(Default, Debug)]
pub(super) struct Preview {
    pub revision: u64,
    pub ready: Option<(u64, Dataset)>,
    pub error: Option<CsvIssue>,
}
impl Preview {
    pub fn invalidate(&mut self) {
        self.revision += 1;
        self.ready = None;
        self.error = None;
    }
    pub fn resolve(&mut self, id: u64, result: Result<Dataset, CsvIssue>) {
        if id != self.revision {
            return;
        }
        match result {
            Ok(data) => {
                self.ready = Some((id, data));
                self.error = None;
            }
            Err(msg) => {
                self.error = Some(msg);
                self.ready = None;
            }
        }
    }
    pub fn take(&mut self) -> Option<Dataset> {
        let (token, data) = self.ready.take()?;
        if token != self.revision {
            return None;
        }
        self.revision += 1;
        Some(data)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Source {
    pub endpoint: String,
    pub route: String,
    pub binding: u64,
    pub revision: u64,
    pub epoch: u64,
    pub session: u64,
    pub channel: String,
}
impl Source {
    pub fn projection(&self) -> Option<janus_services::protocol_mock::Field> {
        janus_services::protocol_mock::Field::from_key(&self.channel)
    }
    // A second projection makes the current route ambiguous,
    // even if the original projection is still present while awaiting a frame.
    pub fn uniquely_published_by(&self, published: &[Self]) -> bool {
        let mut route = published
            .iter()
            .filter(|s| s.endpoint == self.endpoint && s.route == self.route);
        route.next() == Some(self) && route.next().is_none()
    }

    pub fn caption(&self, endpoint_label: &str) -> String {
        format!(
            "Mock · {} / {} · {} · v{} · {}",
            endpoint_label, self.route, self.binding, self.revision, self.channel
        )
    }

    pub fn demo() -> Self {
        Self {
            endpoint: "Mock / gateway".into(),
            route: "lab/a/data".into(),
            binding: 1,
            revision: 1,
            epoch: 1,
            session: 1,
            channel: "temp".into(),
        }
    }
}
#[derive(Debug, Clone)]
pub(super) struct Line {
    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    pub(super) mcp_id: Option<u64>,
    pub color: usize,
    pub col: usize,
    pub visible: bool,
    pub delta: i64,
    pub(super) y_group: Option<usize>,
}
impl Line {
    fn new(col: usize, color: usize) -> Self {
        Self {
            #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
            mcp_id: Self::next_mcp_id(),
            col,
            color,
            visible: true,
            delta: 0,
            y_group: None,
        }
    }

    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    fn next_mcp_id() -> Option<u64> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()
    }

    pub(super) fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
            {
                self.mcp_id = Self::next_mcp_id();
            }
        }
    }

    pub(super) fn set_delta(&mut self, delta: i64) {
        if self.delta != delta {
            self.delta = delta;
            #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
            {
                self.mcp_id = Self::next_mcp_id();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Chart {
    /// Document-local display number. Vec indices are transient action targets.
    pub number: usize,
    pub trace_limit: usize,
    pub lines: Vec<Line>,
    pub range: (i64, i64),
    pub offsets: bool,
    pub configure: bool,
    pub tools: bool,
    pub shared: bool,
    pub fixed: Option<(f64, f64)>,
    pub(super) read_y_col: Option<usize>,
    pub box_zoom: bool,
    pub(super) overview_visible: bool,
    pub height: f32,
    pub channel_draft: Option<Vec<usize>>,
    pub replacement: Option<(usize, usize)>,
    pub history: Vec<(i64, i64)>,
    pub redo: Vec<(i64, i64)>,
    pub error: Option<String>,
    pub selection: Option<(i64, i64)>,
    pub cursor: Option<i64>,
    pub scale: f64,
}
impl Chart {
    pub fn y_group(&self, col: usize) -> Option<usize> {
        self.lines.iter().find(|l| l.col == col)?.y_group
    }
    pub fn set_y_group(&mut self, col: usize, group: Option<usize>) -> bool {
        let Some(line) = self.lines.iter_mut().find(|l| l.col == col) else {
            return false;
        };
        let changed = line.y_group != group || self.shared || self.fixed.is_some();
        if changed {
            line.y_group = group;
            self.shared = false;
            self.fixed = None;
            self.scale = 1.;
        }
        changed
    }
    pub fn clear_y_groups(&mut self) {
        for line in &mut self.lines {
            line.y_group = None;
        }
    }
    pub fn new(data: &(impl PlotMetadata + ?Sized), cols: impl Iterator<Item = usize>) -> Self {
        let mut lines: Vec<Line> = Vec::new();
        for col in cols.take(MAX_TRACES) {
            let color = super::auto_channel_color(lines.iter().map(|l| l.color)).unwrap_or(0);
            lines.push(Line::new(col, color));
        }
        Self {
            number: 1,
            trace_limit: MAX_TRACES,
            lines,
            range: data.extent(),
            offsets: false,
            configure: false,
            tools: false,
            shared: false,
            fixed: None,
            read_y_col: None,
            box_zoom: false,
            overview_visible: true,
            height: 200.,
            channel_draft: None,
            replacement: None,
            history: vec![],
            redo: vec![],
            error: None,
            selection: None,
            cursor: None,
            scale: 1.0,
        }
    }
    pub fn numbered(mut self, number: usize) -> Self {
        self.number = number;
        self
    }
    pub fn compatible(&self, data: &(impl PlotMetadata + ?Sized)) -> bool {
        if matches!(data.axis(), Axis::Frames { .. }) {
            return false;
        }
        let mut unit = None;
        for l in &self.lines {
            let Some((_, u)) = data.names()[l.col]
                .strip_suffix(']')
                .and_then(|n| n.rsplit_once('['))
            else {
                return false;
            };
            let u = u.trim();
            if u.is_empty() || unit.is_some_and(|v| v != u) {
                return false;
            }
            unit = Some(u)
        }
        unit.is_some()
    }
    pub fn solo(&mut self, col: usize) {
        for l in &mut self.lines {
            l.set_visible(l.col == col);
        }
    }
    pub fn cycle_visibility(&mut self) {
        let show = self.lines.iter().any(|l| !l.visible);
        for l in &mut self.lines {
            l.set_visible(show);
        }
    }
    pub fn promote(&mut self, col: usize) {
        if let Some(i) = self.lines.iter().position(|l| l.col == col) {
            self.lines[..=i].rotate_right(1);
        }
    }
    pub fn draft_replacement(&mut self, old: usize, new: usize, total: usize) -> bool {
        if new >= total
            || old >= total
            || !self.lines.iter().any(|l| l.col == old)
            || self.lines.iter().any(|l| l.col == new)
        {
            return false;
        }
        self.error = None;
        self.replacement = Some((old, new));
        true
    }
    pub fn apply_replacement(&mut self, total: usize) -> bool {
        let Some((old, new)) = self.replacement.take() else {
            return false;
        };
        if new >= total || self.lines.iter().any(|l| l.col == new) {
            return false;
        }
        let color =
            super::auto_channel_color(self.lines.iter().filter(|l| l.col != old).map(|l| l.color))
                .unwrap_or(0);
        let Some(slot) = self.lines.iter_mut().find(|l| l.col == old) else {
            return false;
        };
        *slot = Line::new(new, color);
        if self.read_y_col == Some(old) {
            self.read_y_col = None;
        }
        self.shared = false;
        self.selection = None;
        self.cursor = None;
        self.error = None;
        true
    }
    pub fn toggle_channel(&mut self, col: usize, total: usize) {
        if col >= total {
            return;
        }
        let Some(cols) = self.channel_draft.as_mut() else {
            return;
        };
        if let Some(i) = cols.iter().position(|&n| n == col) {
            cols.remove(i);
        } else if cols.len() < self.trace_limit {
            cols.push(col);
        }
    }
    pub fn commit_channels(&mut self, total: usize) -> bool {
        let Some(cols) = self.channel_draft.take() else {
            return false;
        };
        if cols.is_empty()
            || cols.len() > self.trace_limit
            || cols
                .iter()
                .enumerate()
                .any(|(i, &col)| col >= total || cols[..i].contains(&col))
        {
            return false;
        }
        // Preserve existing order, color, visibility and offset of retained traces.
        let prior: Vec<_> = self.lines.iter().map(|l| l.col).collect();
        let mut changed = false;
        for &col in prior
            .iter()
            .filter(|n| !cols.contains(n))
            .chain(cols.iter().filter(|n| !prior.contains(n)))
        {
            self.assign(col);
            changed = true;
        }
        if changed {
            self.selection = None;
            self.cursor = None;
        }
        changed
    }
    pub fn assign(&mut self, col: usize) {
        self.replacement = None;
        self.shared = false;
        self.error = None;
        if let Some(i) = self.lines.iter().position(|l| l.col == col) {
            self.lines.remove(i);
            if self.read_y_col == Some(col) {
                self.read_y_col = None;
            }
        } else if self.lines.len() >= self.trace_limit {
            self.error = Some(format!(
                "每图限 {} 条。请先移除一条，或新建分图。",
                self.trace_limit
            ))
        } else {
            let color = super::auto_channel_color(self.lines.iter().map(|l| l.color)).unwrap_or(0);
            self.lines.push(Line::new(col, color))
        }
    }
    pub fn edit(&mut self, axis: &Axis, col: usize, input: &str) -> Result<(), String> {
        let proposed = axis.offset(input)?;
        let l = self
            .lines
            .iter_mut()
            .find(|l| l.col == col)
            .ok_or("通道已移除")?;
        l.set_delta(proposed);
        Ok(())
    }
    pub fn navigate(&mut self, new: (i64, i64)) {
        if new.0 >= new.1 || new == self.range {
            return;
        }
        if self.history.len() >= 32 {
            self.history.remove(0);
        }
        self.history.push(self.range);
        self.redo.clear();
        self.range = new;
        self.selection = None;
    }
}

#[derive(Clone, Debug)]
pub(super) struct CsvSegmentSelection {
    pub source: std::sync::Arc<janus_services::CsvSegments>,
    pub part: usize,
}

/// Dropping a document or replacing its pending preview cancels the worker.
/// The worker holds only a cloned token, not the document or its chart state.
#[derive(Debug)]
pub(super) struct PendingIndexedPreview(std::sync::Arc<std::sync::atomic::AtomicBool>);
impl Drop for PendingIndexedPreview {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }
}

const INDEXED_PREVIEW_NOTICE: &str = "正在生成 CSV 预览…";

#[derive(Debug)]
pub(super) struct Document {
    pub source_order: Vec<String>,
    pub chart_scroll: gpui_kit::ScrollHandle,
    pub reveal_chart: std::cell::Cell<Option<usize>>,
    /// Used only for in-memory CSV/example and live sources. Indexed files
    /// deliberately have no placeholder rows or replicated values here.
    pub data: Dataset,
    indexed: Option<IndexedData>,
    pub charts: Vec<Chart>,
    pub draft: Option<Chart>,
    pub linked: bool,
    pub source: Option<Source>,
    pub paused: bool,
    pub generation: u64,
    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    pub(super) mcp_view_revision: u64,
    pub stale: bool,
    pub show_stats: bool,
    pub is_example: bool,
    pub dashboard_snapshot: Option<DashboardSnapshot>,
    pub import: Option<(usize, bool)>,
    pub original_file: Option<Import>,
    pub segment: Option<CsvSegmentSelection>,
    pub playback_tools: bool,
    pub seconds: u32,
    pub uart: bool,
    pub(super) queued: Option<Dataset>,
    pub output: Option<CsvSnapshot>,
    pub indexed_preview_pending: Option<PendingIndexedPreview>,
    pub(super) indexed_save_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub saving: bool,
    pub notice: Option<String>,
    pub include_stats: bool,
    pub running: bool,
    pub playback_generation: u64,
    pub elapsed: f64,
    pub speed: f64,
    pub repeat: bool,
    pub follow: bool,
}
#[derive(Debug, Clone)]
pub(super) struct DashboardSnapshot {
    pub extent: (i64, i64),
    pub breaks: Vec<Vec<usize>>,
}

impl Document {
    pub fn build(data: Dataset) -> Self {
        Self::build_with(data, None)
    }

    pub fn build_indexed(source: std::sync::Arc<janus_services::indexed_csv::IndexedCsv>) -> Self {
        Self::build_with(
            Dataset {
                axis: Axis::Index,
                source_x: None,
                blank_cells: 0,
                na_cells: 0,
                x: Vec::new(),
                names: Vec::new(),
                values: Vec::new(),
            },
            Some(IndexedData::new(source)),
        )
    }

    fn build_with(data: Dataset, indexed: Option<IndexedData>) -> Self {
        let metadata: &dyn PlotMetadata = indexed
            .as_ref()
            .map_or(&data as &dyn PlotMetadata, |d| d as &dyn PlotMetadata);
        let len = metadata.names().len();
        let mut charts = if matches!(metadata.axis(), Axis::Frames { .. }) {
            vec![]
        } else {
            vec![Chart::new(metadata, 0..len)]
        };
        if len > 4 && !charts.is_empty() {
            charts.push(Chart::new(metadata, 4..len).numbered(2));
        }
        Self {
            data,
            indexed,
            charts,
            source_order: vec![],
            chart_scroll: Default::default(),
            reveal_chart: Default::default(),
            draft: None,
            linked: false,
            source: None,
            paused: false,
            generation: 0,
            #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
            mcp_view_revision: 0,
            stale: false,
            show_stats: true,
            is_example: false,
            dashboard_snapshot: None,
            import: None,
            original_file: None,
            segment: None,
            playback_tools: false,
            seconds: 10,
            uart: false,
            queued: None,
            output: None,
            indexed_preview_pending: None,
            indexed_save_cancel: None,
            saving: false,
            notice: None,
            include_stats: false,
            running: false,
            playback_generation: 0,
            elapsed: 0.,
            speed: 1.,
            repeat: false,
            follow: false,
        }
    }
    pub fn begin_indexed_preview(&mut self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.cancel_pending_preview();
        let token = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.indexed_preview_pending = Some(PendingIndexedPreview(token.clone()));
        self.notice = Some(INDEXED_PREVIEW_NOTICE.into());
        token
    }

    pub fn indexed_preview_matches(
        &self,
        token: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> bool {
        self.indexed_preview_pending
            .as_ref()
            .is_some_and(|pending| {
                std::sync::Arc::ptr_eq(&pending.0, token)
                    && !token.load(std::sync::atomic::Ordering::Acquire)
            })
    }

    pub fn cancel_pending_preview(&mut self) -> bool {
        let canceled = self.indexed_preview_pending.take().is_some();
        if canceled && self.notice.as_deref() == Some(INDEXED_PREVIEW_NOTICE) {
            self.notice = None;
        }
        canceled
    }

    pub fn metadata(&self) -> &dyn PlotMetadata {
        self.indexed
            .as_ref()
            .map_or(&self.data as &dyn PlotMetadata, |d| d as &dyn PlotMetadata)
    }
    pub fn axis(&self) -> &Axis {
        self.metadata().axis()
    }
    pub fn names(&self) -> &[String] {
        self.metadata().names()
    }
    pub fn sample_count(&self) -> usize {
        self.metadata().sample_count()
    }
    pub fn coordinate_bounds(&self) -> Option<(i64, i64)> {
        self.metadata().coordinate_bounds()
    }
    pub fn extent(&self) -> (i64, i64) {
        self.dashboard_snapshot
            .as_ref()
            .map_or_else(|| self.metadata().extent(), |snapshot| snapshot.extent)
    }
    pub fn missing_counts(&self) -> (usize, usize) {
        self.metadata().missing_counts()
    }
    pub fn raw_x_name(&self) -> Option<&str> {
        self.metadata().raw_x_name()
    }
    pub fn column_nonzero(&self, column: usize) -> bool {
        self.metadata().column_nonzero(column)
    }
    pub fn is_indexed(&self) -> bool {
        self.indexed.is_some()
    }
    pub fn indexed_source(
        &self,
    ) -> Option<&std::sync::Arc<janus_services::indexed_csv::IndexedCsv>> {
        self.indexed.as_ref().map(|d| &d.source)
    }
    /// Only the displayed rate changes; source row indices are not rewritten.
    pub fn set_indexed_rate(&mut self, rate: f64) -> bool {
        if !rate.is_finite() || rate <= 0. || !(10_000. / rate).is_finite() {
            return false;
        }
        let Some(indexed) = self.indexed.as_mut() else {
            return false;
        };
        if !matches!(indexed.axis, Axis::Index | Axis::Regular { .. }) {
            return false;
        }
        indexed.axis = Axis::Regular { hz: rate };
        self.running = false;
        self.output = None;
        if let Some(file) = self.original_file.as_mut() {
            file.rate = rate.to_string();
        }
        true
    }
    pub fn ordered_cols(&self) -> Vec<usize> {
        let mut cols: Vec<_> = (0..self.names().len()).collect();
        cols.sort_by_key(|&col| self.display_rank(col));
        cols
    }
    pub fn display_rank(&self, col: usize) -> (usize, usize) {
        (
            self.names()
                .get(col)
                .and_then(|name| self.source_order.iter().position(|key| key == name))
                .unwrap_or(usize::MAX),
            col,
        )
    }
    pub fn ordered_lines<'a>(&self, chart: &'a Chart) -> Vec<&'a Line> {
        let mut lines: Vec<_> = chart.lines.iter().collect();
        lines.sort_by_key(|line| self.display_rank(line.col));
        lines
    }
    pub fn begin_chart(&mut self) -> bool {
        if self.charts.len() >= 6 {
            self.notice = Some("最多六张分图".into());
            return false;
        }
        if self.draft.is_none() {
            // Charts are appended in order. Don't recycle a removed slot
            // while a later chart still displays its original number.
            let number = self.charts.last().map_or(1, |c| c.number + 1);
            let mut draft = Chart::new(self.metadata(), std::iter::empty()).numbered(number);
            draft.height = 200.;
            self.draft = Some(draft);
        }
        self.notice = None;
        true
    }
    pub fn commit_chart(&mut self) -> bool {
        let columns = self.names().len();
        let Some(draft) = self.draft.as_mut() else {
            return false;
        };
        if draft.lines.is_empty() {
            draft.error = Some("至少选择一个通道".into());
            return false;
        }
        if self.charts.len() >= 6
            || draft.lines.len() > draft.trace_limit
            || draft.lines.iter().any(|l| l.col >= columns)
        {
            return false;
        }
        let mut chart = self.draft.take().expect("draft verified");
        chart.error = None;
        if self.linked
            && let Some(first) = self.charts.first()
        {
            chart.history.clone_from(&first.history);
            chart.redo.clone_from(&first.redo);
        }
        chart.range = if (self.linked || self.source.is_some())
            && let Some(first) = self.charts.first()
        {
            first.range
        } else {
            self.extent()
        };
        self.reveal_chart.set(Some(self.charts.len()));
        self.charts.push(chart);
        if self.follow && !self.paused && matches!(self.axis(), Axis::Frames { .. }) {
            self.latest();
        }
        true
    }
    pub fn time_base(&self) -> Option<f64> {
        if self.source.is_some() {
            return None;
        }
        match self.axis() {
            Axis::Index | Axis::Frames { .. } | Axis::Numeric { .. } => None,
            Axis::Time { .. } => Some(NS as f64),
            Axis::Regular { hz } => Some(*hz),
        }
    }
    pub fn seek(&mut self, seconds: f64) {
        let Some(rate) = self.time_base() else { return };
        let (a, b) = self.extent();
        let playing = self.running;
        let repeat = self.repeat;
        self.elapsed = seconds.clamp(0., (b - a) as f64 / rate);
        self.repeat = false;
        self.running = true;
        self.tick(0.);
        self.running &= playing;
        self.repeat = repeat;
    }
    pub fn set_linked(&mut self, linked: bool) {
        if self.linked == linked {
            return;
        }
        self.linked = linked;
        if linked && let Some((lead, rest)) = self.charts.split_first_mut() {
            // Undo must share one target after independent zooms.
            // Y scales and trace edits stay local.
            lead.selection = None;
            for chart in rest {
                chart.range = lead.range;
                chart.history.clone_from(&lead.history);
                chart.redo.clone_from(&lead.redo);
                chart.selection = None;
            }
            self.output = None;
        }
    }
    pub fn undo(&mut self, id: usize) {
        self.step_range_history(id, false);
    }

    pub fn redo(&mut self, id: usize) {
        self.step_range_history(id, true);
    }

    fn step_range_history(&mut self, id: usize, forward: bool) {
        if self.charts.get(id).is_none() {
            return;
        }
        // A live source can evict the old extent before the user presses a key.
        // Prune obsolete entries rather than leaving a permanently unusable
        // history button or restoring an interval outside the retained data.
        let extent = self.extent();
        let valid =
            |range: &(i64, i64)| range.0 >= extent.0 && range.1 <= extent.1 && range.0 < range.1;
        for (i, chart) in self.charts.iter_mut().enumerate() {
            if i == id || self.linked {
                let from = if forward {
                    &mut chart.redo
                } else {
                    &mut chart.history
                };
                while from.last().is_some_and(|range| !valid(range)) {
                    from.pop();
                }
            }
        }
        let chart = &self.charts[id];
        let from = if forward { &chart.redo } else { &chart.history };
        let Some(&next) = from.last() else { return };
        self.running = false;
        self.follow = false;
        self.output = None;
        for (i, c) in self.charts.iter_mut().enumerate() {
            if i != id && !self.linked {
                continue;
            }
            let (from, to) = if forward {
                (&mut c.redo, &mut c.history)
            } else {
                (&mut c.history, &mut c.redo)
            };
            if from.last() == Some(&next) {
                from.pop();
            }
            if c.range != next {
                if to.len() >= 32 {
                    to.remove(0);
                }
                to.push(c.range);
                c.range = next;
            }
            c.selection = None;
            c.cursor = None;
        }
    }
    pub fn wheel(&mut self, id: usize, anchor: i64, up: bool, y: bool) {
        if y {
            let chart = &mut self.charts[id];
            chart.scale = (chart.scale * if up { 1.25 } else { 0.8 }).clamp(0.125, 32.);
            return;
        }
        let (start, end) = wheel_range(self.charts[id].range, self.extent(), anchor, up);
        self.running = false;
        self.navigate(id, start, end)
    }
    #[cfg(test)]
    pub fn reset_viewports(&mut self) {
        self.running = false;
        self.output = None;
        if !self.charts.is_empty() {
            let extent = self.extent();
            for chart in &mut self.charts {
                chart.navigate(extent);
                chart.box_zoom = false;
                chart.selection = None;
                chart.fixed = None;
                chart.scale = 1.;
                chart.cursor = None;
            }
        }
        if (self.source.is_some() || self.uart) && !self.paused {
            self.latest();
        }
    }
    pub fn stop(&mut self) {
        self.running = false;
        self.elapsed = 0.;
        self.output = None;
        if !self.charts.is_empty() {
            let extent = self.extent();
            for chart in &mut self.charts {
                chart.range = extent;
                chart.redo.clear();
                chart.selection = None;
            }
        }
    }
    // All panels share one playhead. Time is relative to the first original
    // coordinate, never a floating-point Unix timestamp.
    pub fn tick(&mut self, seconds: f64) {
        let Some(rate) = self.time_base() else {
            self.running = false;
            return;
        };
        if !self.running {
            return;
        }
        let (start, end) = self.extent();
        let duration = (end - start) as f64 / rate;
        self.elapsed += seconds * self.speed;
        if self.elapsed >= duration {
            if self.repeat {
                self.elapsed %= duration;
            } else {
                self.elapsed = duration;
                self.running = false;
            }
        }
        let hi = start
            .saturating_add((self.elapsed * rate).floor() as i64)
            .saturating_add(1)
            .min(end);
        let lo = hi
            .saturating_sub(((rate * 10.).ceil() as i64).max(1))
            .max(start);
        for chart in &mut self.charts {
            chart.range = (lo, hi);
            chart.redo.clear();
            chart.selection = None;
        }
        // A preview is a frozen export, not part of the moving playback viewport.
    }
    #[cfg(test)]
    pub fn live() -> Self {
        Self::live_for(Source::demo()).unwrap()
    }
    pub fn live_for(source: Source) -> Option<Self> {
        let names = source.projection()?.columns();
        let mut d = Self::build(Dataset {
            source_x: None,
            blank_cells: 0,
            na_cells: 0,
            axis: Axis::Regular { hz: 10. },
            x: vec![0],
            names: names.iter().map(|name| name.to_string()).collect(),
            values: vec![vec![None]; names.len()],
        });
        d.source = Some(source);
        d.follow = true;
        Some(d)
    }
    // Only previously decoded, scope-checked mock samples are accepted here.
    pub fn receive(&mut self, src: &Source, epoch: u64, value: f64) {
        self.receive_frame(src, epoch, &[value])
    }

    pub fn receive_frame(&mut self, src: &Source, epoch: u64, values: &[f64]) {
        if self.is_indexed()
            || self.stale
            || self.source.as_ref() != Some(src)
            || epoch != self.generation
            || values.len() != self.data.values.len()
            || values.iter().any(|v| !v.is_finite())
        {
            return;
        }
        let data = if self.paused {
            self.queued.get_or_insert_with(|| self.data.clone())
        } else {
            &mut self.data
        };
        let x = data.x.last().copied().unwrap_or(-1) + 1;
        data.x.push(x);
        for (column, &v) in data.values.iter_mut().zip(values) {
            column.push(Some(v));
        }
        if data.x.len() > (self.seconds as usize * 10).max(2000) {
            data.x.remove(0);
            for column in &mut data.values {
                column.remove(0);
            }
        }
        if self.follow && !self.paused {
            self.latest()
        }
    }
    /// A retired subscription becomes a snapshot of the view the user saw,
    /// not of any newer, hidden samples buffered while that view was paused.
    pub fn retire_if_changed(&mut self, published: &[Source]) -> bool {
        let Some(source) = self.source.as_ref() else {
            return false;
        };
        if self.stale || source == &Source::demo() {
            return false;
        }
        if source.uniquely_published_by(published) {
            return false;
        }
        self.stale = true;
        self.follow = false;
        self.queued = None;
        self.generation += 1;
        true
    }
    pub fn toggle_live_pause(&mut self) {
        if self.is_indexed() || (self.source.is_none() && !self.uart) || self.stale {
            return;
        }
        if self.paused {
            self.latest();
        } else {
            self.paused = true;
            #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
            {
                self.mcp_view_revision = self.mcp_view_revision.saturating_add(1);
            }
        }
    }
    pub fn latest(&mut self) {
        if self.is_indexed() || self.stale {
            return;
        }
        #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
        if self.paused {
            self.mcp_view_revision = self.mcp_view_revision.saturating_add(1);
        }
        self.paused = false;
        if let Some(data) = self.queued.take() {
            self.data = data;
        }
        self.follow = true;
        let (base, end) = self.extent();
        for chart in &mut self.charts {
            let span = match self.data.axis {
                Axis::Time { .. } => i64::from(self.seconds) * 1_000_000_000,
                Axis::Frames { fps, .. } => (fps * f64::from(self.seconds)).round().max(1.) as i64,
                _ => i64::from(self.seconds) * 10,
            };
            chart.range = (base.max(end.saturating_sub(span)), end);
            chart.redo.clear();
        }
    }
    pub fn navigate(&mut self, index: usize, start: i64, end: i64) {
        self.follow = false;
        let bounds = self.extent();
        let new = (start.max(bounds.0), end.min(bounds.1));
        for (i, c) in self.charts.iter_mut().enumerate() {
            if self.linked || index == i {
                c.navigate(new)
            }
        }
        self.output = None;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn arbitrary_columns_get_distinct_colors_and_retained_choices_are_stable() {
        let data = Import::picked(
            "a,b,c,d,e,f,g,h,i,j,k,l,m,n,o,p,q,r,s
1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19"
                .into(),
        )
        .parse()
        .unwrap();
        // Every one of these column indices used to wrap to the same color.
        for cols in [vec![0, 6, 12], vec![0, 6, 12, 18]] {
            let mut chart = Chart::new(&data, cols.into_iter());
            let colors: Vec<_> = chart.lines.iter().map(|l| l.color).collect();
            super::super::assert_distinct_chart_colors(&colors);

            // A manual color is never changed by edits to other traces.
            chart.lines[0].color = 5;
            chart.lines[0].visible = false;
            chart.lines[0].delta = 123;
            let old = chart.lines.last().unwrap().col;
            assert!(chart.draft_replacement(old, 1, data.names.len()));
            assert!(chart.apply_replacement(data.names.len()));
            assert_eq!(chart.lines[0].color, 5);
            assert!(!chart.lines[0].visible);
            assert_eq!(chart.lines[0].delta, 123);
            assert!(
                !chart.lines[..chart.lines.len() - 1]
                    .iter()
                    .any(|l| l.color == chart.lines.last().unwrap().color)
            );
            chart.assign(1);
            chart.assign(2);
            assert_eq!(chart.lines[0].color, 5);
            assert!(
                !chart.lines[..chart.lines.len() - 1]
                    .iter()
                    .any(|l| l.color == chart.lines.last().unwrap().color)
            );
            chart.promote(2);
            assert_eq!(chart.lines.iter().find(|l| l.col == 0).unwrap().color, 5);
        }
    }

    use super::*;
    fn fixture() -> Import {
        Import {
            raw: "sensor\n100 Hz\nRed,Blue\n10,1\n20,2\n,3\n40,4\n50,5".into(),
            skip: "2".into(),
            rate: "100".into(),
            header: true,
            allow_na: false,
            auto_time: true,
            time_column: None,
            numeric_x: false,
            columns: String::new(),
        }
    }
    #[test]
    fn csv_missing_headers_fixed_width_and_explicit_blanks() {
        let raw = "\u{feff}time,N/A,,N/A 2,\r\n0,1,2,3,,\r\n1,4,5,6,7,8\r\n";
        let mut file = Import::picked(raw.into());
        let d = file.parse().unwrap();
        assert_eq!(d.names, ["N/A", "N/A 3", "N/A 2", "N/A 4", "N/A 5"]);
        assert_eq!(d.values[4], [None, Some(8.)]);
        assert_eq!(file.raw, raw);
        file.columns = "6".into();
        assert_eq!(file.parse().unwrap().names, ["N/A 5"]);
        let file = Import::picked("a,b,,,\n1,2,\n3,4,,".into());
        assert_eq!(file.parse().unwrap().names, ["a", "b"]);
        let file = Import::picked("a,b\n1,2,3\n4,5".into());
        assert!(matches!(file.parse(), Err(CsvIssue::Width { .. })));
    }
    #[test]
    fn csv_missing_headers_memory_matrix() {
        for (raw, names, last) in [
            ("a,b\n1,2\n3,4", vec!["a", "b"], vec![Some(3.), Some(4.)]),
            ("a,b,,,\n1,2\n3,4", vec!["a", "b"], vec![Some(3.), Some(4.)]),
            (
                "a,b\n1,2,,,\n3,4,\"\",",
                vec!["a", "b"],
                vec![Some(3.), Some(4.)],
            ),
            (
                "a,,b,\n1,2,3,\n4,5,6",
                vec!["a", "N/A", "b"],
                vec![Some(4.), Some(5.), Some(6.)],
            ),
            (
                "a,\"\", ,b\n1,2,3,4\n5,6,7,8",
                vec!["a", "N/A", "N/A 2", "b"],
                vec![Some(5.), Some(6.), Some(7.), Some(8.)],
            ),
            (
                "a,b\n1,2,,,\n3,4,5,6",
                vec!["a", "b", "N/A", "N/A 2"],
                vec![Some(3.), Some(4.), Some(5.), Some(6.)],
            ),
            (
                "a,b\n1,2,3,\n4,5,6",
                vec!["a", "b", "N/A"],
                vec![Some(4.), Some(5.), Some(6.)],
            ),
            (
                "a,b,c\n1,2,3\n4,5",
                vec!["a", "b", "c"],
                vec![Some(4.), Some(5.), None],
            ),
            ("a,b\n1,2\n\n", vec!["a", "b"], vec![None, None]),
            (
                "\"a,b\",\"c\"\"d\",\"line\nname\"\r\n1,2,3\r\n4,5,6",
                vec!["a,b", "c\"d", "line\nname"],
                vec![Some(4.), Some(5.), Some(6.)],
            ),
        ] {
            let file = Import::picked(raw.into());
            let d = file.parse().unwrap();
            assert_eq!(d.names, names, "{raw:?}");
            assert_eq!(
                d.values
                    .iter()
                    .map(|column| *column.last().unwrap())
                    .collect::<Vec<_>>(),
                last,
                "{raw:?}"
            );
            assert_eq!(file.raw, raw);
        }
        for raw in [
            "a,b\n1,2,3\n4,5",
            "a,b\n1,2,3\n4,5,6,7",
            "a,a\n1,2",
            "a,b\n1,2, ",
            "a,b\n1,\"2",
            "x,time\n1",
            "a,b\n1,2,3",
        ] {
            assert!(Import::picked(raw.into()).parse().is_err(), "{raw:?}");
        }
        let mut file = Import::picked("axis,v\n1,2,10\n2,4,20".into());
        file.numeric_x = true;
        file.time_column = Some(2);
        file.columns = "2".into();
        let d = file.parse().unwrap();
        assert_eq!(d.source_x.unwrap().0, "N/A");
        assert_eq!(d.names, ["v"]);
        let mut file = Import::picked("1,2\n3,4".into());
        file.header = false;
        assert_eq!(file.parse().unwrap().names, ["C1", "C2"]);
        file.raw = "1,2\n3,4,5".into();
        assert!(file.parse().is_err());
    }

    #[test]
    fn csv_tail_176_columns_preserve_positions_and_time() {
        let mut names = ["TimeStamp", "FRAME_ID", "ACCX", "ACCY", "ACCZ"]
            .map(str::to_string)
            .to_vec();
        for (prefix, n) in [
            ("Ipd", 32),
            ("FLAG", 8),
            ("REF_RESULT", 16),
            ("ALGO_RESULT", 16),
            ("Rawdata", 32),
            ("AGC_INFO_CH", 32),
            ("LED_INFO_CH", 32),
        ] {
            names.extend((0..n).map(|i| format!("{prefix}{i}")));
        }
        names.extend(["GYRO_X", "GYRO_Y", "GYRO_Z"].map(str::to_string));
        assert_eq!(names.len(), 176);
        let mut row = (0..176).map(|i| i.to_string()).collect::<Vec<_>>();
        row[2].clear();
        let first = row.join(",");
        row[0] = "1".into();
        let second = row[..174].join(",");
        let raw = format!("{}\r\n{first},,\"\"\r\n{second}\r\n2", names.join(","));
        let mut file = Import::picked(raw.clone());
        let d = file.parse().unwrap();
        assert_eq!(d.x, [0, NS, NS * 2]);
        assert_eq!(d.names, names[1..]);
        assert_eq!(d.values[1], [None, None, None]);
        assert_eq!(d.values[2], [Some(3.), Some(3.), None]);
        assert_eq!(d.values[172], [Some(173.), Some(173.), None]);
        assert_eq!(d.values[173], [Some(174.), None, None]);
        assert_eq!(d.values[174], [Some(175.), None, None]);
        assert_eq!(d.blank_cells, 179);
        assert_eq!(file.raw, raw);
        file.columns = "2,175,176".into();
        let selected = file.parse().unwrap();
        assert_eq!(selected.names, ["FRAME_ID", "GYRO_Y", "GYRO_Z"]);
        assert_eq!(selected.blank_cells, 5);
        file.raw = format!("{}\n{first},,7,", names.join(","));
        assert!(matches!(file.parse(), Err(CsvIssue::Width { line: 2, .. })));
    }
    #[test]
    fn csv_tail_keeps_x_headerless_and_cell_limits_strict() {
        let mut file = Import::picked("y,time,z\n1,2,3\n4".into());
        assert!(file.parse().is_err());
        file.time_column = Some(1);
        file.numeric_x = true;
        assert!(file.parse().is_err());
        file.header = false;
        file.numeric_x = false;
        file.time_column = None;
        file.raw = "1,2\n3".into();
        assert!(file.parse().is_err());
        file.header = true;
        file.raw = (0..MAX_PLOT_COLUMNS)
            .map(|i| format!("C{i}"))
            .collect::<Vec<_>>()
            .join(",");
        file.raw
            .push_str(&"\n1".repeat(MAX_PLOT_CELLS / MAX_PLOT_COLUMNS));
        assert_eq!(
            file.parse().unwrap_err(),
            CsvIssue::from("预览最多 2000000 个单元格")
        );
    }
    #[test]
    fn na_is_a_reversible_gap_only_in_selected_channels() {
        for (heading, rate) in [("id", ""), ("id", "100"), ("time", "")] {
            let mut file = Import::picked(format!(
                "{heading},IR,Red,unused\n0,1,4,N/A\n1,\" N/A \",5,bad\n3,3,,4"
            ));
            file.columns = "2,3".into();
            file.rate = rate.into();
            let strict = file.parse().unwrap_err();
            assert_eq!(strict, CsvIssue::InvalidNumber(3, 2));
            file.allow_na = true;
            let data = file.parse().unwrap();
            assert_eq!(
                data.x,
                if heading == "time" {
                    [0, NS, 3 * NS]
                } else {
                    [0, 1, 2]
                }
            );
            assert_eq!(data.values[0], [Some(1.), None, Some(3.)]);
            assert_eq!(data.values[1], [Some(4.), Some(5.), None]);
            assert_eq!((data.na_cells, data.blank_cells), (1, 1));
            let window = data.window(0, data.extent(), 0);
            assert_eq!((window.stats.n, window.stats.mean), (2, 2.));
            assert!(window.points[1].2);
            file.allow_na = false;
            assert_eq!(file.parse().unwrap_err(), strict);
        }
    }
    #[test]
    fn na_never_relaxes_time_structure_or_other_invalid_values() {
        for row in [
            "2,bad", "2,NaN", "2,Inf", "2,-inf", "2,n/a", "2,NA", "2,N/A!", "2,N/A,3", "2,\"N/A",
            ",1", "N/A,1", "0,1", "bad,1",
        ] {
            let mut file = Import::picked(format!("time,IR\n1,2\n{row}"));
            for allow in [false, true] {
                file.allow_na = allow;
                assert!(file.parse().is_err(), "{row}, {allow}");
            }
        }
    }
    #[test]
    fn picked_csv_has_no_demo_assumptions() {
        let data = Import::picked("time,value\n0,11\n1,12\n2,13".into())
            .parse()
            .unwrap();
        assert_eq!(data.x, [0, NS, 2 * NS]);
        assert_eq!(data.names, ["value"]);
        assert_eq!(data.values[0], [Some(11.), Some(12.), Some(13.)]);
        assert_eq!(
            Import::picked("A,B\n0,1\n2,3".into()).parse().unwrap().axis,
            Axis::Index
        );
    }
    #[test]
    fn seconds_header_wins_over_rate_but_not_explicit_column() {
        let mut file = Import::picked("Time (s),Tick,Red\n0.25,2,10\n0.75,3,11".into());
        file.rate = "100".into();
        let data = file.parse().unwrap();
        assert_eq!(data.names, ["Tick", "Red"]);
        assert_eq!(data.x, [NS / 4, 3 * NS / 4]);
        assert!(matches!(data.axis, Axis::Time { unix: false, .. }));
        file.time_column = Some(1);
        let data = file.parse().unwrap();
        assert_eq!(data.names, ["Time (s)", "Red"]);
        assert_eq!(data.x, [2 * NS, 3 * NS]);

        let stamp = Import::picked(" A , TIMESTAMP (s) \n1,2.25\n2,3.25".into())
            .parse()
            .unwrap();
        assert!(matches!(stamp.axis, Axis::Time { unix: true, .. }));
        assert_eq!(stamp.x, [2 * NS + NS / 4, 3 * NS + NS / 4]);
        assert!(
            Import::picked("Time (s),A\n1,2\n0,1".into())
                .parse()
                .is_err()
        );
    }
    #[test]
    fn unsupported_units_never_infer_seconds() {
        for header in [
            "Time (ms)",
            "Timestamp (us)",
            "Time (ticks)",
            "Time (s) extra",
        ] {
            let mut file = Import::picked(format!("{header},A\n500,4\n1000,7"));
            let data = file.parse().unwrap();
            assert_eq!(data.axis, Axis::Index);
            assert_eq!(data.x, [0, 1]);
            assert_eq!(data.names, [header, "A"]);
            file.rate = "25".into();
            assert_eq!(file.parse().unwrap().axis, Axis::Regular { hz: 25. });
        }
    }
    #[test]
    fn mcp_shared_stats_uses_offset_visible_bounds_and_finite_rows() {
        let stats = Dataset::mcp_stats_test_vector();
        assert_eq!(
            (stats.n, stats.min, stats.max, stats.mean),
            (5, 2., 10., 6.)
        );
    }

    #[test]
    fn explicit_numeric_csv_axis_uses_exact_units_without_time_or_rate() {
        let mut file = Import::picked("time,signal\n-0.125,7\n.25,8\n2.5e-1,9\n3e+2,10".into());
        file.time_column = Some(0);
        file.numeric_x = true;
        file.rate = "not a rate".into();
        let data = file.parse().unwrap();
        assert_eq!(
            data.axis,
            Axis::Numeric {
                name: "time".into()
            }
        );
        assert_eq!(data.x, [-125_000, 250_000, 250_000, 300_000_000]);
        assert_eq!(data.names, ["signal"]);
        assert_eq!(
            data.axis.display_at(-125_000, &jiff::tz::TimeZone::UTC),
            "-0.125"
        );
        assert_eq!(data.axis.offset("1250.25").unwrap(), 1_250_250_000);
        assert_eq!(Axis::Index.offset("2500").unwrap(), 2500);
        assert_eq!(
            data.slice_csv(0, data.extent(), 0),
            "\"time\",\"signal\"\n-0.125,7\n.25,8\n2.5e-1,9\n3e+2,10\n"
        );
    }

    #[test]
    fn explicit_numeric_csv_axis_rejects_missing_unordered_or_unrepresentable_values() {
        let mut file = Import::picked("x,y\n1,2\n0,3".into());
        file.numeric_x = true;
        assert!(file.parse().is_err());
        file.time_column = Some(0);
        assert_eq!(file.parse().unwrap_err(), CsvIssue::NumericOrder(3, 1));
        for cell in ["NaN", "inf", "1e-7", "1e20", ""] {
            file.raw = format!("x,y\n{cell},3");
            assert_eq!(
                file.parse().unwrap_err(),
                CsvIssue::NumericValue(2, 1),
                "{cell}"
            );
        }
        assert_eq!(numeric_x("1000e-9"), Some(1));
    }

    #[test]
    fn csv_preview_transaction() {
        let mut preview = Preview::default();
        let data = fixture().parse().unwrap();
        assert_eq!(data.names, ["Red", "Blue"]);
        let old = preview.revision;
        preview.invalidate();
        preview.resolve(old, Ok(data));
        assert!(preview.take().is_none());
        preview.resolve(preview.revision, fixture().parse());
        assert_eq!(preview.take().unwrap().x.len(), 5);
        assert!(preview.take().is_none());
        let mut f = fixture();
        f.raw = f.raw.replace("40", "bad");
        assert_eq!(f.parse().unwrap_err(), CsvIssue::InvalidNumber(7, 1));
        for bad in ["a,a\n1,2", "Time,A\n2,9\n1,3", "a\nNaN", "a\n", "a\n1,2"] {
            f.skip = "0".into();
            f.raw = bad.into();
            assert!(f.parse().is_err());
        }
        assert_eq!(
            records("\"a,b\",\"quoted\nfield\"\r\n1,2", 1).unwrap()[1].0,
            3
        );
    }
    #[test]
    fn indexed_document_uses_metadata_without_placeholder_samples() {
        use janus_services::indexed_csv::{CsvOptions, IndexedCsv};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        };
        static ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "janus-plot-indexed-{}-{}.csv",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        let raw = b"A,B,C,D,E\n0,1,2,3,4\n5,,6,7,8\n9,10,11,12,13\n";
        std::fs::write(&path, raw).unwrap();
        let source = Arc::new(
            IndexedCsv::open(
                &path,
                &CsvOptions::default(),
                &AtomicBool::new(false),
                |_, _| {},
            )
            .unwrap(),
        );
        let mut doc = Document::build_indexed(source.clone());
        assert!(doc.is_indexed());
        assert!(Arc::ptr_eq(doc.indexed_source().unwrap(), &source));
        assert_eq!(doc.sample_count(), 3);
        assert_eq!(doc.names(), ["A", "B", "C", "D", "E"]);
        assert_eq!(doc.coordinate_bounds(), Some((0, 2)));
        assert_eq!(doc.extent(), (0, 3));
        assert_eq!(doc.missing_counts(), (1, 0));
        assert_eq!(doc.raw_x_name(), None);
        assert!(doc.column_nonzero(0));
        assert!(!doc.column_nonzero(5));
        assert!(doc.data.x.is_empty() && doc.data.names.is_empty() && doc.data.values.is_empty());
        assert_eq!(doc.charts.len(), 2);
        assert_eq!(doc.charts[0].lines.len(), MAX_TRACES);
        assert_eq!(doc.charts[1].lines[0].col, 4);
        assert_eq!(doc.charts[1].range, (0, 3));
        assert!(doc.set_indexed_rate(100.));
        assert_eq!(doc.time_base(), Some(100.));
        assert_eq!(doc.extent(), (0, 3));
        doc.navigate(0, 1, 3);
        assert_eq!(doc.charts[0].range, (1, 3));
        doc.stop();
        assert_eq!(doc.charts[0].range, (0, 3));
        assert!(doc.begin_chart());
        doc.draft.as_mut().unwrap().lines.push(Line::new(4, 0));
        assert!(doc.commit_chart());
        assert_eq!(doc.charts[2].range, (0, 3));
        // A protocol sample must never become a fabricated indexed row.
        doc.receive_frame(&Source::demo(), doc.generation, &[123.]);
        doc.latest();
        assert!(doc.data.x.is_empty());
        assert_eq!(doc.sample_count(), 3);
        drop(doc);
        drop(source);
        assert_eq!(std::fs::read(&path).unwrap(), raw);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn plot_source_keeps_duplicate_x_zero_missing_and_raw_rows() {
        let mut import =
            Import::picked("time,signal\n -0.125 ,7\n .25 ,0\n2.5e-1,\n3e+2,10\n".into());
        import.time_column = Some(0);
        import.numeric_x = true;
        let data = import.parse().unwrap();
        let source: &dyn PlotSource = &data;
        assert_eq!(
            source.axis(),
            &Axis::Numeric {
                name: "time".into()
            }
        );
        assert_eq!(source.names(), ["signal"]);
        assert_eq!(source.sample_count(), 4);
        assert_eq!(source.coordinate_bounds(), Some((-125_000, 300_000_000)));
        assert_eq!(source.extent(), (-125_000, 300_000_001));
        assert_eq!(source.raw_x_name(), Some("time"));
        assert_eq!(source.missing_counts(), (1, 0));

        // Exact duplicate coordinates choose the first original row. A point
        // after the duplicate chooses the last predecessor, including missing.
        let row = source.nearest_row(0, 250_008, 8).unwrap();
        assert_eq!(
            row,
            PlotRow {
                row: 1,
                x: 250_000,
                raw_x: Some(" .25 "),
                y: Some(0.)
            }
        );
        let row = source.nearest_row(0, 250_009, 8).unwrap();
        assert_eq!(
            row,
            PlotRow {
                row: 2,
                x: 250_000,
                raw_x: Some("2.5e-1"),
                y: None
            }
        );
        assert_eq!(source.row(0, 0).unwrap().raw_x, Some(" -0.125 "));
        assert!(source.row(4, 0).is_none());
        assert!(source.row(1, 1).is_none());
        assert!(source.nearest_row(0, i64::MAX, i64::MIN).is_none());

        let range = (250_008, 300_000_009);
        let window = source.window(0, range, 8);
        assert_eq!(
            window.points,
            [(250_008, 0., true), (300_000_008, 10., true)]
        );
        assert_eq!(
            (
                window.stats.n,
                window.stats.min,
                window.stats.max,
                window.stats.mean
            ),
            (2, 0., 10., 5.)
        );
        assert_eq!(source.y_bounds(0, range, 8), Some((0., 10.)));
        assert_eq!(source.y_bounds(0, (250_009, 250_010), 8), None);
    }

    #[test]
    fn plot_source_time_extent_uses_quantum_not_last_coordinate() {
        let mut import = Import::picked("time,signal\n1.25,1\n1.25,2\n".into());
        import.time_column = Some(0);
        let data = import.parse().unwrap();
        let source: &dyn PlotSource = &data;
        assert_eq!(
            source.coordinate_bounds(),
            Some((1_250_000_000, 1_250_000_000))
        );
        assert_eq!(source.extent(), (1_250_000_000, 1_260_000_000));
        assert_eq!(source.nearest_row(0, 1_250_000_000, 0).unwrap().row, 0);
    }

    #[test]
    fn shifted_hover_keeps_missing_points_and_original_coordinate() {
        let data = fixture().parse().unwrap();
        assert_eq!(data.nearest(0, 1), None);
        assert_eq!(data.nearest(1, 1), Some(0));
        assert_eq!(data.values[0][data.nearest(3, 1).unwrap()], None);
        assert_eq!(data.nearest(3, -1), Some(4));
        assert_eq!(data.nearest(3, i64::MIN), None);
    }
    #[test]
    fn raw_window_not_decimated() {
        let data = Import {
            raw: "X\n99\n-2\n\"\"\n4\n1\n88".into(),
            skip: "0".into(),
            ..fixture()
        }
        .parse()
        .unwrap();
        let w = data.window(0, (1, 5), 0);
        assert_eq!(
            (w.stats.n, w.stats.min, w.stats.max, w.stats.mean),
            (3, -2., 4., 1.)
        );
        assert!(w.points[1].2);
        assert_eq!(data.window(0, (2, 3), 0).stats.n, 0);
        assert_eq!(data.window(0, (3, 4), 0).stats.min, 4.);
    }
    #[test]
    fn dropdown_is_scoped_bounded_and_transactional() {
        let data = fixture().parse().unwrap();
        let mut chart = Chart::new(&data, 0..4);
        chart.lines[0].visible = false;
        chart.lines[0].delta = 17;
        chart.channel_draft = Some(vec![0, 1, 2, 3]);
        chart.toggle_channel(4, 5);
        assert_eq!(chart.channel_draft.as_ref().unwrap().len(), 4);
        chart.toggle_channel(1, 5);
        chart.toggle_channel(4, 5);
        assert_eq!(chart.lines[1].col, 1);
        assert!(chart.commit_channels(5));
        assert_eq!(
            chart.lines.iter().map(|l| l.col).collect::<Vec<_>>(),
            [0, 2, 3, 4]
        );
        assert!(!chart.lines[0].visible);
        assert_eq!(chart.lines[0].delta, 17);
        for invalid in [vec![], vec![0, 0], vec![5], vec![0, 1, 2, 3, 4]] {
            chart.channel_draft = Some(invalid);
            assert!(!chart.commit_channels(5));
            assert_eq!(chart.lines.len(), 4);
        }
    }
    #[test]
    fn offset_atomic_and_scoped() {
        let data = fixture().parse().unwrap();
        let mut a = Chart::new(&data, 0..2);
        let b = Chart::new(&data, 0..2);
        a.edit(&data.axis, 0, "+8").unwrap();
        assert_eq!(data.axis.display(8), "0.0800 s");
        for bad in ["3.2", "-", "999999999999999999999999"] {
            assert!(a.edit(&data.axis, 0, bad).is_err());
        }
        assert_eq!(a.lines[0].delta, 8);
        assert_eq!(b.lines[0].delta, 0);
        assert_eq!(data.axis.offset("1001"), Ok(1001));
        for (shift, mean) in [(0, 30.), (1, 15.), (-1, 45.)] {
            assert_eq!(data.window(0, (1, 4), shift).stats.mean, mean)
        }
        let tm = Axis::Time {
            unix: false,
            quantum: 1000,
        };
        assert_eq!(tm.offset("0.125"), Ok(125000));
        assert!(tm.offset("0.0001").is_err());
        assert!(Axis::Index.offset("1.2").is_err());
    }
    #[test]
    fn wide_csv_supports_indexed_plot_and_preserves_nonsecond_clock() {
        let mut raw = String::from("meta:1,meta:2\nTimestamp");
        for i in 1..176 {
            raw.push_str(&format!(",S{i}"));
        }
        raw.push('\n');
        raw.push_str(&("123456789012345".to_owned() + &",1".repeat(175) + "\n").repeat(4728));
        assert!(raw.len() > janus_services::MAX_CSV_PREVIEW_BYTES);
        let mut file = Import::picked(raw);
        file.skip = "1".into();
        file.auto_time = false;
        let dataset = file.parse().unwrap();
        assert!(matches!(dataset.axis, Axis::Index));
        assert_eq!(dataset.x.len(), 4728);
        assert_eq!(dataset.values.len(), 176);
        assert_eq!(dataset.values[0][0], Some(123456789012345.0));
        file.time_column = Some(0);
        assert_eq!(file.parse().unwrap_err(), CsvIssue::InvalidNumber(3, 1));
    }

    #[test]
    fn wide_csv_rejects_excess_cells_before_materializing_values() {
        let row = ",".repeat(199) + "\n";
        let raw = row.repeat(10_000) + "1";
        assert_eq!(
            records(&raw, 1).unwrap_err(),
            CsvIssue::from("预览最多 2000000 个单元格")
        );
    }

    #[test]
    #[ignore = "requires an explicitly selected local CSV"]
    fn real_wide_csv_fixture() {
        let path = std::env::var_os("JANUS_CSV_FIXTURE").unwrap();
        let raw = janus_services::read_plot_csv(std::path::Path::new(&path)).unwrap();
        let mut file = Import::picked(raw);
        file.skip = "1".into();
        file.auto_time = false;
        let dataset = file.parse().unwrap();
        assert_eq!(dataset.x.len(), 4728);
        assert_eq!(dataset.values.len(), 176);
        assert_eq!(dataset.blank_cells + dataset.na_cells, 0);
    }

    #[test]
    fn end_of_file_does_not_bypass_preview_budget() {
        let mut f = Import::picked("1\n".repeat(MAX_PLOT_ROWS) + "1");
        f.header = false;
        assert!(f.parse().is_err());
        f.header = true;
        assert_eq!(f.parse().unwrap().x.len(), MAX_PLOT_ROWS);
        f.raw = "1,".repeat(MAX_PLOT_COLUMNS) + "1";
        f.header = false;
        assert_eq!(f.parse().unwrap_err(), CsvIssue::from("预览最多 512 列"));
    }
    #[test]
    fn add_chart_is_a_draft_until_commit() {
        let mut d = Document::build(Import::sample().parse().unwrap());
        d.charts[0].range = (10, 100);
        d.linked = true;
        assert!(d.begin_chart());
        assert!(!d.commit_chart());
        assert_eq!(d.charts.len(), 2);
        let draft = d.draft.as_mut().unwrap();
        for col in 0..5 {
            draft.assign(col);
        }
        assert!(draft.error.is_some());
        assert_eq!(draft.lines.len(), 4);
        d.draft = None;
        assert!(!d.commit_chart());
        assert_eq!(d.charts.len(), 2);
        d.begin_chart();
        let draft = d.draft.as_mut().unwrap();
        draft.assign(2);
        draft.assign(4);
        assert!(d.commit_chart());
        assert!(!d.commit_chart());
        assert_eq!(d.charts.len(), 3);
        assert_eq!(d.charts[2].range, (10, 100));
        assert_eq!(d.charts[2].lines[1].col, 4);
        assert_eq!(d.charts[1].lines[0].col, 4);
    }
    #[test]
    fn replacing_a_line_is_a_local_transaction() {
        let mut d = Document::build(Import::sample().parse().unwrap());
        let c = &mut d.charts[0];
        c.lines[3].delta = 8;
        c.lines[0].delta = 3;
        c.range = (1, 10);
        assert!(!c.draft_replacement(3, 2, 7));
        assert!(!c.draft_replacement(3, 7, 7));
        assert!(c.draft_replacement(3, 4, 7));
        assert_eq!(c.lines[3].col, 3);
        c.replacement = None;
        assert!(!c.apply_replacement(7));
        assert_eq!(c.lines[3].delta, 8);
        assert!(c.draft_replacement(3, 4, 7));
        assert!(c.apply_replacement(7));
        assert_eq!(c.lines[3].col, 4);
        assert_eq!(c.lines[3].delta, 0);
        assert_eq!(c.lines[0].delta, 3);
        assert_eq!(c.range, (1, 10));
        assert_eq!(c.lines.len(), 4);
        assert_eq!(d.charts[1].lines[0].col, 4);
        assert_eq!(d.charts[1].range, (0, 600));
    }
    #[test]
    fn solo_and_order_preserve_identifiers_and_offsets() {
        let data = Import::sample().parse().unwrap();
        let mut c = Chart::new(&data, 0..4);
        c.edit(&data.axis, 2, "8").unwrap();
        c.solo(2);
        c.promote(2);
        assert_eq!(c.lines[0].col, 2);
        assert_eq!(c.lines[0].delta, 8);
        assert_eq!(c.lines.iter().filter(|l| l.visible).count(), 1);
        c.cycle_visibility();
        assert!(c.lines.iter().all(|l| l.visible));
        c.cycle_visibility();
        assert!(c.lines.iter().all(|l| !l.visible));
        c.assign(4);
        assert_eq!(c.lines.len(), 4);
        assert_eq!(c.lines[0].delta, 8);
    }
    #[test]
    fn visibility_does_not_release_slot() {
        let data = Import::sample().parse().unwrap();
        let mut a = Chart::new(&data, 0..4);
        a.lines[0].visible = false;
        a.assign(4);
        assert_eq!(a.lines.len(), 4);
        assert!(a.error.is_some());
        a.assign(0);
        a.assign(4);
        assert_eq!(a.lines.last().unwrap().col, 4);
    }
    #[test]
    fn playback_requires_real_time_and_respects_pause_loop_and_stop() {
        let mut doc = Document::build(fixture().parse().unwrap());
        doc.running = true;
        doc.speed = 2.;
        doc.tick(0.01);
        assert_eq!(doc.charts[0].range, (0, 3));
        doc.running = false;
        doc.tick(1.);
        assert_eq!(doc.charts[0].range, (0, 3));
        doc.running = true;
        doc.tick(0.05);
        assert!(!doc.running);
        doc.stop();
        assert_eq!(doc.charts[0].range, (0, 5));
        doc.running = true;
        doc.repeat = true;
        doc.tick(0.026);
        assert!(doc.running);
        assert_eq!(doc.charts[0].range, (0, 1));
        let mut input = fixture();
        input.rate.clear();
        let mut unknown = Document::build(input.parse().unwrap());
        unknown.running = true;
        unknown.tick(0.05);
        assert!(!unknown.running);
    }
    #[test]
    fn live_pauses_snapshot_and_only_applies_newest_window_on_restore() {
        let mut d = Document::live();
        d.seconds = 3;
        d.paused = true;
        for i in 0..2100 {
            d.receive(&Source::demo(), 0, i as f64);
        }
        assert_eq!(d.data.x, vec![0]);
        d.latest();
        assert_eq!(d.charts[0].range, (2071, 2101));
        assert_eq!(d.data.x.len(), 2000);
    }
    #[test]
    fn pause_keeps_visible_range_and_samples_stable_until_explicit_resume() {
        let mut d = Document::live();
        let src = Source::demo();
        for i in 0..140 {
            d.receive(&src, 0, i as f64);
        }
        d.navigate(0, 10, 45);
        let snapshot = (d.data.x.clone(), d.data.values.clone(), d.charts[0].range);
        d.toggle_live_pause();
        for i in 140..2300 {
            d.receive(&src, 0, i as f64);
        }
        assert!(d.paused);
        assert_eq!(
            snapshot,
            (d.data.x.clone(), d.data.values.clone(), d.charts[0].range)
        );
        assert_eq!(d.queued.as_ref().unwrap().x.len(), 2000);
        assert_eq!(d.queued.as_ref().unwrap().values[0].len(), 2000);
        d.toggle_live_pause();
        assert!(d.queued.is_none() && !d.paused && d.follow);
        assert_eq!(d.charts[0].range, (2201, 2301));
        assert_eq!(d.data.values[0].last(), Some(&Some(2299.)));
        d.receive(&src, 0, 2300.);
        assert_eq!(d.charts[0].range, (2202, 2302));
        d.stale = true;
        d.toggle_live_pause();
        assert!(!d.paused);
    }
    #[test]
    fn retiring_a_paused_route_seals_the_displayed_snapshot() {
        let original = Source {
            endpoint: "mqtt".into(),
            route: "lab/b/data".into(),
            binding: 5,
            ..Source::demo()
        };
        let sibling = Source {
            route: "lab/a/data".into(),
            binding: 4,
            ..original.clone()
        };
        let mut d = Document::live();
        d.source = Some(original.clone());
        d.receive(&original, 0, 1.);
        d.toggle_live_pause();
        d.receive(&original, 0, 2.);
        let snapshot = (d.data.x.clone(), d.data.values.clone(), d.charts[0].range);
        assert!(!d.retire_if_changed(&[sibling.clone(), original.clone()]));
        assert!(d.queued.is_some());
        assert!(d.retire_if_changed(&[sibling]));
        assert!(d.stale && d.queued.is_none() && !d.follow);
        assert_eq!(d.generation, 1);
        assert!(!d.retire_if_changed(std::slice::from_ref(&original)));
        d.toggle_live_pause();
        d.latest();
        d.receive(&original, 0, 3.);
        d.receive(&original, 1, 4.);
        assert_eq!(
            snapshot,
            (d.data.x.clone(), d.data.values.clone(), d.charts[0].range)
        );
        assert_eq!(d.generation, 1);
    }
    #[test]
    fn a_new_revision_or_ambiguous_publication_never_redirects_a_live_document() {
        let original = Source {
            endpoint: "uart".into(),
            route: "serial/rx".into(),
            ..Source::demo()
        };
        let changed = Source {
            revision: 2,
            ..original.clone()
        };
        for sources in [
            vec![changed.clone()],
            vec![original.clone(), changed.clone()],
        ] {
            let mut d = Document::live();
            d.source = Some(original.clone());
            d.receive(&original, 0, 12.);
            assert!(d.retire_if_changed(&sources));
            d.receive(&changed, 1, 13.);
            d.reset_viewports();
            assert_eq!(d.data.values[0].last(), Some(&Some(12.)));
            assert!(!d.follow && d.stale);
            assert_eq!(d.source.as_ref(), Some(&original));
        }
    }
    #[test]
    fn initial_time_slot_is_not_a_valid_sample() {
        let mut d = Document::live();
        for i in 0..4 {
            d.receive(&Source::demo(), 0, i as f64);
        }
        let range = d.charts[0].range;
        assert_eq!(range, (0, 5));
        assert_eq!(d.data.x.len(), 5);
        assert_eq!(d.data.window(0, range, 0).stats.n, 4);
    }
    #[test]
    fn select_numeric_columns_by_original_index() {
        let mut input = Import::picked("name,time,x,y\na,0,3,5\nb,1,4,6".into());
        input.columns = "4".into();
        let data = input.parse().unwrap();
        assert_eq!(data.names, ["y"]);
        assert_eq!(data.values[0], [Some(5.), Some(6.)]);
        for bad in ["2", "4,4", "0", "5", "x"] {
            input.columns = bad.into();
            assert!(input.parse().is_err())
        }
    }
    #[test]
    fn linking_adopts_lead_x_history_but_preserves_local_y_and_unlinks_cleanly() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        doc.navigate(0, 100, 500);
        doc.navigate(0, 150, 350);
        doc.navigate(1, 200, 400);
        doc.navigate(1, 250, 300);
        doc.charts[1].scale = 2.;
        doc.charts[1].selection = Some((260, 280));
        doc.set_linked(true);
        assert!(
            doc.charts
                .iter()
                .all(|c| c.range == (150, 350) && c.selection.is_none())
        );
        doc.undo(1);
        assert!(doc.charts.iter().all(|c| c.range == (100, 500)));
        assert_eq!(doc.charts[1].scale, 2.);
        assert!(doc.begin_chart());
        doc.draft.as_mut().unwrap().assign(0);
        assert!(doc.commit_chart());
        doc.undo(2);
        assert!(
            doc.charts
                .iter()
                .all(|c| c.range == (0, 600) && c.history.is_empty())
        );
        doc.set_linked(false);
        doc.navigate(1, 200, 300);
        doc.undo(0);
        assert_eq!(doc.charts[1].range, (200, 300));
        assert_eq!(doc.charts[0].range, (0, 600));
    }
    #[test]
    fn linked_range_redo_preserves_axes_and_independent_navigation_invalidates_only_its_stack() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        let original = doc.data.values.clone();
        doc.set_linked(true);
        doc.charts[1].scale = 2.;
        doc.navigate(0, 100, 500);
        doc.navigate(1, 180, 420);
        doc.undo(1);
        doc.undo(0);
        assert!(doc.charts.iter().all(|chart| chart.range == (0, 600)));
        assert!(doc.charts.iter().all(|chart| chart.redo.len() == 2));
        assert!(doc.begin_chart());
        doc.draft.as_mut().unwrap().assign(0);
        assert!(doc.commit_chart());
        doc.redo(2);
        assert!(doc.charts.iter().all(|chart| chart.range == (100, 500)));
        doc.redo(0);
        assert!(doc.charts.iter().all(|chart| chart.range == (180, 420)));
        assert_eq!(doc.charts[1].scale, 2.);
        doc.undo(0);
        doc.set_linked(false);
        doc.navigate(1, 220, 350);
        doc.redo(1);
        assert_eq!(doc.charts[1].range, (220, 350));
        doc.redo(0);
        assert_eq!(doc.charts[0].range, (180, 420));
        assert_eq!(doc.charts[2].range, (100, 500));
        assert_eq!(doc.data.values, original);
        // Direct playback movement must also invalidate the future.
        doc.undo(0);
        assert_eq!(doc.charts[0].redo.len(), 1);
        doc.seek(3.);
        assert!(doc.charts.iter().all(|chart| chart.redo.is_empty()));
    }
    #[test]
    fn stale_history_entries_are_skipped_without_reviving_an_expired_range() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        doc.charts[0].range = (200, 400);
        doc.charts[0].history = vec![(100, 500), (-20, 40)];
        doc.undo(0);
        assert_eq!(doc.charts[0].range, (100, 500));
        assert!(doc.charts[0].history.is_empty());
        assert_eq!(doc.charts[0].redo, [(200, 400)]);
        doc.charts[0].redo.push((400, 900));
        doc.redo(0);
        assert_eq!(doc.charts[0].range, (200, 400));
        assert!(doc.charts[0].redo.is_empty());
    }
    #[test]
    fn viewport_anchors_and_seek_do_not_rewrite_raw_samples() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        doc.linked = true;
        doc.wheel(0, 300, true, false);
        assert!(doc.charts.iter().all(|c| c.range == (60, 540)));
        doc.wheel(1, 100, false, true);
        assert_eq!(doc.charts[1].scale, 0.8);
        assert_eq!(doc.charts[1].range, (60, 540));
        doc.undo(1);
        assert!(
            doc.charts
                .iter()
                .all(|c| c.range == (0, 600) && c.history.is_empty())
        );
        doc.seek(3.);
        assert_eq!(doc.charts[0].range, (0, 301));
        assert!(!doc.running);
        let mut data = fixture().parse().unwrap();
        let chart = Chart::new(&data, 0..2);
        assert!(!chart.compatible(&data));
        data.names = vec!["x [V]".into(), "y [V]".into()];
        assert!(chart.compatible(&data));
        data.names[1] = "y [mV]".into();
        assert!(!chart.compatible(&data));
        assert_eq!(
            Axis::Time {
                unix: false,
                quantum: 1
            }
            .display(-500_000_000),
            "-0.500000000 s"
        );
    }
    #[test]
    fn unix_axis_calendar_preserves_signed_epoch_and_raw_csv() {
        let axis = Axis::Time {
            unix: true,
            quantum: 1,
        };
        let east = jiff::tz::offset(8).to_time_zone();
        let west = jiff::tz::offset(-5).to_time_zone();
        assert_eq!(
            axis.display_at(-1, &east),
            "1970-01-01 07:59:59.999999999 +08:00"
        );
        assert_eq!(
            axis.display_at(125_000_000, &west),
            "1969-12-31 19:00:00.125 -05:00"
        );
        assert_eq!(
            axis.display_at(125_000_000, &jiff::tz::TimeZone::UTC),
            "1970-01-01 00:00:00.125 +00:00"
        );
        assert_eq!(axis.display(125_000_000), "0.125000000 s");
        let data = Dataset {
            axis,
            x: vec![-1, 125_000_000],
            names: vec!["example".into()],
            values: vec![vec![Some(3.), Some(4.)]],
            source_x: None,
            blank_cells: 0,
            na_cells: 0,
        };
        assert_eq!(
            data.slice_csv(0, (-2, 200_000_000), 0),
            "Timestamp,\"example\"\n-0.000000001,3\n0.125000000,4\n"
        );
    }

    #[test]
    fn live_revision_race() {
        let mut d = Document::live();
        let mut src = Source::demo();
        src.route = "lab/b/data".into();
        d.receive(&src, 0, 1.);
        src = Source::demo();
        src.revision += 1;
        d.receive(&src, 0, 2.);
        src = Source::demo();
        src.session += 1;
        d.receive(&src, 0, 4.);
        src = Source::demo();
        src.epoch += 1;
        d.receive(&src, 0, 5.);
        d.receive(&Source::demo(), 1, 3.);
        assert_eq!(d.data.x.len(), 1);
        d.receive(&Source::demo(), 0, 4.);
        assert_eq!(d.data.values[0][1], Some(4.));
    }
    #[test]
    fn analysis_raw_export() {
        let data = fixture().parse().unwrap();
        assert_eq!(
            data.slice_csv(0, (1, 4), 1),
            "Time,\"Red\"\n0,10\n0.01,20\n0.02,\n"
        );
        let stamp = Import {
            raw: "Timestamp,V\n1704067200.000,5\n1704067200.125,8".into(),
            skip: "0".into(),
            ..fixture()
        }
        .parse()
        .unwrap();
        assert_eq!(stamp.x[1] - stamp.x[0], 125_000_000);
        assert!(
            stamp
                .slice_csv(0, stamp.extent(), 0)
                .contains("1704067200.125000000,8")
        );
    }
}
