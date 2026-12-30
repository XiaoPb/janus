//! Invalid-value rules belong to a widget, never to the shared feed.
use super::{
    fields::{Kind, Source},
    model::Widget,
};
use janus_services::dashboard::Value;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

const MAX_BYTES: usize = 512;
const MAX_ITEMS: usize = 32;
const MAX_NUMBER_BYTES: usize = 64;

// A numeric readout may show a bounded label without changing its sample,
// invalid-filter membership, history, export, or clipboard representation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayLimits {
    pub min: String,
    pub max: String,
}

pub(super) struct CompiledLimits<'a> {
    low: Decimal,
    high: Decimal,
    setting: &'a DisplayLimits,
}

impl DisplayLimits {
    pub fn supported(w: &Widget) -> bool {
        matches!(w.kind, Kind::Latest | Kind::NumberRows)
            && w.panel.is_none()
            && w.series
                .iter()
                .any(|line| !matches!(line.field, Source::Text(_) | Source::Agc(_)))
    }

    pub fn compile(&self) -> Option<CompiledLimits<'_>> {
        let low = Decimal::parse(&self.min)?;
        let high = Decimal::parse(&self.max)?;
        (low.compare(&high) != Ordering::Greater).then_some(CompiledLimits {
            low,
            high,
            setting: self,
        })
    }

    // Blank input is an explicit disable; malformed input must leave the
    // previously committed board untouched.
    pub fn parse(text: &str) -> Option<Option<Self>> {
        if text.trim().is_empty() {
            return Some(None);
        }
        let (min, max) = text.split_once(',')?;
        let limits = Self {
            min: min.trim().into(),
            max: max.trim().into(),
        };
        limits.compile()?;
        Some(Some(limits))
    }

    pub fn valid_for(&self, w: &Widget) -> bool {
        Self::supported(w) && self.compile().is_some()
    }
}

impl<'a> CompiledLimits<'a> {
    // Compare represented integer values against decimal endpoints without
    // first rounding either i64/u64 (or an integer f64) to a lossy f64.
    pub fn bound(&self, value: Value<'_>) -> Option<&'a str> {
        if self.low.order_of_value(value)? == Ordering::Less {
            Some(&self.setting.min)
        } else if self.high.order_of_value(value)? == Ordering::Greater {
            Some(&self.setting.max)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvalidFilters {
    #[serde(default, skip_serializing_if = "RuleSet::is_empty")]
    pub card: RuleSet,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<RuleSet>,
}
impl InvalidFilters {
    pub fn supported(w: &Widget) -> bool {
        w.kind != Kind::Terminal
            && w.panel.is_none()
            && w.series
                .iter()
                .any(|line| !matches!(line.field, Source::Text(_) | Source::Agc(_)))
    }
    pub fn is_empty(&self) -> bool {
        self.card.is_empty() && self.rows.is_empty()
    }
    pub fn valid_for(&self, w: &Widget) -> bool {
        self.is_empty()
            || (Self::supported(w)
                && (self.rows.is_empty() || super::families::numeric(w.kind))
                && self.rows.len() <= w.series.len()
                && self.card.valid()
                && self.rows.iter().all(RuleSet::valid))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleSet {
    pub enabled: bool,
    pub expression: String,
}
impl RuleSet {
    pub fn is_empty(&self) -> bool {
        !self.enabled && self.expression.is_empty()
    }
    pub fn valid(&self) -> bool {
        self.is_empty() || Compiled::parse(&self.expression).is_some()
    }
    pub fn compile(&self) -> Option<Compiled> {
        if !self.enabled {
            return None;
        }
        Compiled::parse(&self.expression)
    }
}

#[derive(Clone, Debug)]
pub struct Compiled(Vec<Interval>);
impl Compiled {
    fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_BYTES || text.chars().any(char::is_control) {
            return None;
        }
        let mut intervals = Vec::new();
        for item in text.split(';') {
            if intervals.len() == MAX_ITEMS {
                return None;
            }
            intervals.push(Interval::parse(item.trim())?);
        }
        Some(Self(intervals))
    }
    pub fn matches(&self, v: Value<'_>) -> bool {
        // Membership in the union short-circuits. No allocations, string
        // parsing or integer-to-float casts in the per-sample path.
        let integer = match v {
            Value::Signed(i) => i128::from(i),
            Value::Unsigned(i) => i128::from(i),
            Value::Number(x) if x.is_finite() => {
                if x.fract() != 0. || x.abs() > 18_446_744_073_709_551_616.0 {
                    return self.0.iter().any(|r| r.matches_float(x));
                }
                x as i128
            }
            _ => return false,
        };
        self.0.iter().any(|r| r.integers.contains(&integer))
    }
}

#[derive(Clone, Debug)]
struct Interval {
    integers: std::ops::RangeInclusive<i128>,
    low: f64,
    high: f64,
    left_closed: bool,
    right_closed: bool,
}
impl Interval {
    fn parse(text: &str) -> Option<Self> {
        let (lo, hi, left_closed, right_closed) = if text.starts_with(['[', '(']) {
            if !text.ends_with([']', ')']) {
                return None;
            }
            let (lo, hi) = text[1..text.len() - 1].split_once(',')?;
            (
                Decimal::parse(lo.trim())?,
                Decimal::parse(hi.trim())?,
                text.starts_with('['),
                text.ends_with(']'),
            )
        } else {
            let point = Decimal::parse(text)?;
            (point.clone(), point, true, true)
        };
        match lo.compare(&hi) {
            Ordering::Greater => return None,
            Ordering::Equal if !left_closed || !right_closed => return None,
            _ => {}
        }
        let (low, fraction_low) = lo.truncated();
        let (high, fraction_high) = hi.truncated();
        let first = low
            + i128::from(
                fraction_low == Ordering::Greater
                    || (fraction_low == Ordering::Equal && !left_closed),
            );
        let last = high
            - i128::from(
                fraction_high == Ordering::Less
                    || (fraction_high == Ordering::Equal && !right_closed),
            );
        Some(Self {
            integers: first..=last,
            low: lo.number,
            high: hi.number,
            left_closed,
            right_closed,
        })
    }
    fn matches_float(&self, n: f64) -> bool {
        (n > self.low || (self.left_closed && n == self.low))
            && (n < self.high || (self.right_closed && n == self.high))
    }
}

// Normalized decimal digits are needed only at compile time. In particular
// u64::MAX, its neighbour and 2^64 all round to the same f64. Keep the
// decimal point even for exponent notation or fractional integer bounds.
#[derive(Clone)]
struct Decimal {
    number: f64,
    digits: String,
    point: i32,
}
impl Decimal {
    fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_NUMBER_BYTES {
            return None;
        }
        let number = text.parse::<f64>().ok()?;
        if !number.is_finite() {
            return None;
        }
        let unsigned = text.trim_start_matches(['+', '-']);
        let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
            Some((m, e)) => (m, e.parse::<i32>().ok()?),
            None => (unsigned, 0),
        };
        let raw = mantissa.replace('.', "");
        let digits = raw.trim_start_matches('0');
        if number == 0. {
            // Never turn a nonzero value that underflowed into a zero rule.
            return digits.is_empty().then(|| Self {
                number: 0.,
                digits: String::new(),
                point: 0,
            });
        }
        let integer = mantissa.find('.').unwrap_or(mantissa.len());
        let point = exponent.checked_add(integer as i32 - (raw.len() - digits.len()) as i32)?;
        Some(Self {
            number,
            point,
            digits: digits.trim_end_matches('0').to_owned(),
        })
    }
    fn order_of_value(&self, value: Value<'_>) -> Option<Ordering> {
        let integer = match value {
            Value::Signed(i) => i128::from(i),
            Value::Unsigned(i) => i128::from(i),
            Value::Number(x) if x.is_finite() => {
                if x.fract() != 0. || x.abs() > 18_446_744_073_709_551_616.0 {
                    return x.partial_cmp(&self.number);
                }
                x as i128
            }
            _ => return None,
        };
        let (whole, fraction) = self.truncated();
        Some(integer.cmp(&whole).then_with(|| fraction.reverse()))
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.number
            .partial_cmp(&other.number)
            .unwrap()
            .then_with(|| {
                let cmp = (self.point, &self.digits).cmp(&(other.point, &other.digits));
                if self.number < 0. { cmp.reverse() } else { cmp }
            })
    }
    // Return truncation toward zero and the sign of the discarded fraction.
    // 21 whole decimal digits already exceed every supported integer sample.
    fn truncated(&self) -> (i128, Ordering) {
        let count = self.point.clamp(0, 21) as usize;
        let whole = self
            .digits
            .bytes()
            .chain(std::iter::repeat(b'0'))
            .take(count)
            .fold(0i128, |acc, digit| acc * 10 + i128::from(digit - b'0'));
        let frac = if count < self.digits.len() {
            Ordering::Greater
        } else {
            Ordering::Equal
        };
        if self.number < 0. {
            (-whole, frac.reverse())
        } else {
            (whole, frac)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(expression: &str) -> RuleSet {
        RuleSet {
            enabled: true,
            expression: expression.into(),
        }
    }
    fn matched(expression: &str, value: Value<'_>) -> bool {
        rule(expression).compile().unwrap().matches(value)
    }
    #[test]
    fn display_limits_validate_and_disable_without_rounded_integer_endpoints() {
        assert_eq!(DisplayLimits::parse("   "), Some(None));
        for bad in [
            "0",
            "0,",
            ",1",
            "0,1,2",
            "NaN,1",
            "0,inf",
            "2,1",
            "18446744073709551616,18446744073709551615",
            "1e-9999,1",
        ] {
            assert_eq!(DisplayLimits::parse(bad), None, "accepted {bad}");
        }
        assert!(DisplayLimits::parse("0,0").unwrap().is_some());
        assert_eq!(
            DisplayLimits::parse(" -2 , +3.0 ").unwrap().unwrap().max,
            "+3.0"
        );

        let high = DisplayLimits::parse("18446744073709551613,18446744073709551614")
            .unwrap()
            .unwrap();
        let c = high.compile().unwrap();
        assert_eq!(
            c.bound(Value::Unsigned(u64::MAX)),
            Some("18446744073709551614")
        );
        assert_eq!(c.bound(Value::Unsigned(u64::MAX - 1)), None);
        assert_eq!(c.bound(Value::Unsigned(u64::MAX - 2)), None);
        assert_eq!(
            c.bound(Value::Unsigned(u64::MAX - 3)),
            Some("18446744073709551613")
        );
        assert_eq!(
            c.bound(Value::Number(18446744073709551616.0)),
            Some("18446744073709551614")
        );

        let bounds = DisplayLimits::parse("-1.5,2.01").unwrap().unwrap();
        let c = bounds.compile().unwrap();
        assert_eq!(c.bound(Value::Signed(-2)), Some("-1.5"));
        assert_eq!(c.bound(Value::Signed(-1)), None);
        assert_eq!(c.bound(Value::Unsigned(2)), None);
        assert_eq!(c.bound(Value::Unsigned(3)), Some("2.01"));
        assert_eq!(c.bound(Value::Number(-1.500001)), Some("-1.5"));
        assert_eq!(c.bound(Value::Number(2.010001)), Some("2.01"));
        assert_eq!(c.bound(Value::Number(-1.5)), None);
        assert_eq!(c.bound(Value::Number(2.01)), None);
        assert_eq!(c.bound(Value::Number(f64::NAN)), None);
        assert_eq!(c.bound(Value::Number(f64::INFINITY)), None);
        assert_eq!(c.bound(Value::Text("100")), None);
        assert_eq!(c.bound(Value::Words(0, 999)), None);
    }

    #[test]
    fn display_limits_board_round_trip_and_unsupported_reset() {
        use super::super::{
            Card,
            model::{Board, Slot},
        };
        use janus_services::dashboard::Group;
        let mut board = Board::default();
        board.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "A".into(),
            max_age_ms: None,
        });
        let id = board.append(
            1,
            1,
            &Card {
                group: Group::Generic,
                source: Source::Signal("CH1".into()),
                kind: Kind::Latest,
                span: 12,
            },
        );
        assert!(board.valid());
        let original = serde_json::to_string(&board).unwrap();
        assert!(!original.contains("display_limits"));
        assert_eq!(serde_json::from_str::<Board>(&original).unwrap(), board);

        let limits = DisplayLimits::parse("-1.5,2.01").unwrap().unwrap();
        board.widget(id).unwrap().display_limits = Some(limits.clone());
        assert!(board.valid());
        let loaded: Board = serde_json::from_str(&serde_json::to_string(&board).unwrap()).unwrap();
        assert_eq!(loaded, board);
        let w = board.widget(id).unwrap();
        let mut second = w.series[0].clone();
        second.field = Source::Signal("CH2".into());
        assert!(super::super::families::append(w, second));
        assert_eq!(w.kind, Kind::NumberRows);
        assert_eq!(w.display_limits, Some(limits.clone()));
        assert!(board.valid());

        let w = board.widget(id).unwrap();
        w.remove_line(1);
        assert!(super::super::families::set_mode(
            w,
            super::super::families::Mode::Kind(Kind::Latest),
        ));
        assert_eq!(w.display_limits, Some(limits.clone()));
        assert!(super::super::families::set_mode(
            w,
            super::super::families::Mode::Kind(Kind::Sparkline),
        ));
        assert!(w.display_limits.is_none());
        assert!(super::super::families::set_mode(
            w,
            super::super::families::Mode::Kind(Kind::Latest),
        ));
        assert!(w.display_limits.is_none());
        w.display_limits = Some(limits.clone());
        assert!(board.valid());

        // Direct malformed persisted config is rejected, never silently
        // ignored or converted into a valid number/engineering setting.
        board.widget(id).unwrap().kind = Kind::Stats;
        assert!(!board.valid());
        board.widget(id).unwrap().reset_kind(Kind::Stats);
        assert!(board.get(id).unwrap().display_limits.is_none());
        assert!(board.valid());
        assert!(!limits.valid_for(board.get(id).unwrap()));

        let w = board.widget(id).unwrap();
        w.reset_kind(Kind::Latest);
        w.series[0].field = Source::Text("msg".into());
        assert!(!DisplayLimits::supported(w));
        w.display_limits = Some(limits);
        assert!(!board.valid());
    }

    #[test]
    fn ranges_points_and_overlaps_form_one_union() {
        for (text, left, right) in [
            ("[-2, 3]", true, true),
            ("(-2, 3]", false, true),
            ("[-2, 3)", true, false),
            ("(-2, 3)", false, false),
        ] {
            let r = rule(text).compile().unwrap();
            assert_eq!(r.matches(Value::Signed(-2)), left);
            assert_eq!(r.matches(Value::Unsigned(3)), right);
            assert!(r.matches(Value::Number(-1.25)));
            assert!(!r.matches(Value::Number(3.01)));
        }
        let r = rule(" -1.25e-1 ; (-3,-1.25) ; [-1.5, -1] ; [0, -0] ; +2E3 ")
            .compile()
            .unwrap();
        for n in [-2.0, -1.5, -1.25, -1., -0.125, 0., 2000.] {
            assert!(r.matches(Value::Number(n)))
        }
        for n in [-3., -0.5, 0.25, f64::NAN, f64::INFINITY] {
            assert!(!r.matches(Value::Number(n)))
        }
        assert!(!r.matches(Value::Text("0")));
        assert!(!r.matches(Value::Words(0, 0)));
        assert!(matched("(-1.5,-0.9)", Value::Signed(-1)));
        assert!(!matched("[-1.5,-1.01]", Value::Signed(-1)));
        assert!(matched("[.3,2.01)", Value::Unsigned(2)));
        assert!(!matched("[.3,2.01)", Value::Unsigned(0)));
    }
    #[test]
    fn integer_comparisons_keep_decimal_boundaries_and_exponents_exact() {
        let max = Value::Unsigned(u64::MAX);
        let next = Value::Unsigned(u64::MAX - 1);
        for text in [
            "18446744073709551615",
            "1.8446744073709551615e19",
            "(18446744073709551614,18446744073709551615]",
            "(18446744073709551614.99,18446744073709551615.1)",
        ] {
            assert!(matched(text, max), "{text}");
            assert!(!matched(text, next), "{text}");
            assert!(
                !matched(text, Value::Number(18_446_744_073_709_551_616.0)),
                "{text}"
            );
        }
        assert!(matched("[-1e100,1e100]", max));
        assert!(matched(
            "[-2147483648,-2147483647)",
            Value::Signed(i32::MIN)
        ));
        assert!(!matched(
            "(-2147483648,-2147483647]",
            Value::Signed(i32::MIN)
        ));
        assert!(!matched("9007199254740993", Value::Unsigned(1 << 53)));
        assert!(matched("9007199254740993", Value::Unsigned((1 << 53) + 1)));
        assert!(!matched("18446744073709551616", max));
    }
    #[test]
    fn invalid_expressions_fail_closed_even_when_disabled() {
        assert!(RuleSet::default().valid());
        assert!(RuleSet::default().compile().is_none());
        assert!(!rule("").valid());
        let disabled = RuleSet {
            enabled: false,
            ..rule("1;[-3,4]")
        };
        assert!(disabled.valid());
        assert!(disabled.compile().is_none());
        for bad in [
            "  ",
            ";1",
            "1;",
            "0;;1",
            "1,2",
            "(0)",
            "[1,2",
            "[1,2,3]",
            "[,3]",
            "[1,]",
            "NaN",
            "-inf",
            "[0,Infinity]",
            "[2,1]",
            "[0,0)",
            "(-0,0]",
            "(1e2,100.0)",
            "[18446744073709551615,18446744073709551614]",
            "1e500",
            "1e-500",
            "1\n;2",
            "1;token=x",
        ] {
            for enabled in [true, false] {
                let r = RuleSet {
                    enabled,
                    ..rule(bad)
                };
                assert!(!r.valid(), "{bad}");
                assert!(r.compile().is_none());
            }
        }
        let limit = std::iter::repeat_n("1", MAX_ITEMS)
            .collect::<Vec<_>>()
            .join(";");
        assert!(rule(&limit).valid());
        assert!(!rule(&format!("{limit};1")).valid());
        assert!(!rule(&"1".repeat(MAX_NUMBER_BYTES + 1)).valid());
        assert!(!rule(&format!("{}0", " ".repeat(MAX_BYTES))).valid());
    }
}
