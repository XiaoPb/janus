//! Shared wall-clock conversion for presentation. Stored Unix timestamps stay
//! timezone independent; elapsed times and deadlines belong to monotonic clocks.
use std::time::{SystemTime, UNIX_EPOCH};

use jiff::{Timestamp, Zoned, tz::TimeZone};

/// Current wall-clock instant, with Jiff's full timestamp precision.
pub fn wall_now() -> Timestamp {
    Timestamp::now()
}

/// Current wall-clock date and time in the operating system's time zone.
pub fn local_now() -> Zoned {
    wall_now().to_zoned(system_zone())
}

/// Current Unix epoch time in milliseconds, not an interval or deadline.
pub fn unix_now_ms() -> u64 {
    try_unix_now_ms().unwrap_or_default()
}

/// Read the Unix epoch milliseconds without synthesizing a value if the clock
/// is set before the epoch, or if its value cannot fit in a u64.
pub fn try_unix_now_ms() -> Option<u64> {
    wall_epoch_ms_at(SystemTime::now())
}

/// Get a raw Unix epoch millisecond value without overflow or wraparound.
pub fn wall_epoch_ms_at(at: SystemTime) -> Option<u64> {
    at.duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

/// Anchor a monotonic capture instant to the wall clock without replacing
/// the original monotonic timestamp or changing any elapsed-time calculation.
pub fn unix_ms_at_capture(capture: std::time::Instant) -> Option<u64> {
    SystemTime::now()
        .checked_sub(capture.elapsed())
        .and_then(wall_epoch_ms_at)
}

/// Time zone selected by the operating system (UTC is Jiff's fallback).
pub fn system_zone() -> TimeZone {
    TimeZone::system()
}

/// Convert an event at its own historical or DST offset, not today's offset.
/// Returns `None` if the epoch milliseconds cannot be represented by Jiff.
pub fn zoned_unix_ms(ms: u64, zone: &TimeZone) -> Option<Zoned> {
    Timestamp::from_millisecond(ms.try_into().ok()?)
        .ok()
        .map(|time| time.to_zoned(zone.clone()))
}

/// Interpret signed Unix epoch nanoseconds in the requested time zone.
pub fn zoned_unix_ns(ns: i64, zone: &TimeZone) -> Option<Zoned> {
    Timestamp::from_nanosecond(i128::from(ns))
        .ok()
        .map(|time| time.to_zoned(zone.clone()))
}

/// Interpret epoch milliseconds in the operating system's time zone.
pub fn system_zoned_unix_ms(ms: u64) -> Option<Zoned> {
    zoned_unix_ms(ms, &system_zone())
}

/// Interpret epoch milliseconds explicitly in UTC for UTC-defined formats.
pub fn utc_zoned_unix_ms(ms: u64) -> Option<Zoned> {
    zoned_unix_ms(ms, &TimeZone::UTC)
}

/// Reusable clock-only formatter; resolve a zone once for a list/render pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayClock {
    zone: TimeZone,
    twelve: bool,
    millis: bool,
}

impl DisplayClock {
    pub fn new(utc: bool, twelve: bool, millis: bool) -> Self {
        Self::in_zone(
            if utc { TimeZone::UTC } else { system_zone() },
            twelve,
            millis,
        )
    }

    pub fn in_zone(zone: TimeZone, twelve: bool, millis: bool) -> Self {
        Self {
            zone,
            twelve,
            millis,
        }
    }

    /// Render as HH:mm:ss with optional milliseconds and AM/PM.
    /// An out-of-range event is shown with no clock rather than an invented time.
    pub fn format(&self, ms: u64) -> String {
        let Some(at) = zoned_unix_ms(ms, &self.zone) else {
            return String::new();
        };
        let hour = at.hour();
        let shown_hour = if self.twelve {
            (hour + 11) % 12 + 1
        } else {
            hour
        };
        let mut clock = format!("{shown_hour:02}:{:02}:{:02}", at.minute(), at.second());
        if self.millis {
            use std::fmt::Write as _;
            let _ = write!(clock, ".{:03}", at.millisecond());
        }
        if self.twelve {
            clock.push_str(if hour < 12 { " AM" } else { " PM" });
        }
        clock
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::tz::offset;

    fn unix_ms(iso: &str) -> u64 {
        iso.parse::<Timestamp>()
            .unwrap()
            .as_millisecond()
            .try_into()
            .unwrap()
    }

    #[test]
    fn event_instant_controls_the_calendar_date_and_offset() {
        let east = offset(8).to_time_zone();
        let west = offset(-5).to_time_zone();
        assert_eq!(
            zoned_unix_ms(79_200_123, &east)
                .unwrap()
                .strftime("%F %T")
                .to_string(),
            "1970-01-02 06:00:00"
        );
        assert_eq!(
            zoned_unix_ms(1_000, &west)
                .unwrap()
                .strftime("%F %T")
                .to_string(),
            "1969-12-31 19:00:01"
        );
    }

    #[test]
    fn daylight_saving_offset_changes_at_the_event_instant() {
        let clock = DisplayClock::in_zone(TimeZone::get("America/New_York").unwrap(), false, true);
        assert_eq!(
            clock.format(unix_ms("2026-03-08T06:59:59.999Z")),
            "01:59:59.999"
        );
        assert_eq!(
            clock.format(unix_ms("2026-03-08T07:00:00Z")),
            "03:00:00.000"
        );
    }

    #[test]
    fn explicit_utc_and_display_options_are_preserved() {
        let utc = DisplayClock::new(true, true, true);
        assert_eq!(utc.format(45), "12:00:00.045 AM");
        assert_eq!(utc.format(12 * 3_600_000 + 45), "12:00:00.045 PM");
        assert_eq!(DisplayClock::new(true, false, false).format(45), "00:00:00");
    }

    #[test]
    fn unix_epoch_conversion_does_not_apply_a_timezone_or_wrap_before_epoch() {
        use std::time::Duration;

        assert_eq!(
            wall_epoch_ms_at(UNIX_EPOCH + Duration::from_millis(1_234)),
            Some(1_234)
        );
        assert_eq!(
            wall_epoch_ms_at(UNIX_EPOCH - Duration::from_millis(1)),
            None
        );
    }

    #[test]
    fn signed_plot_epoch_preserves_subsecond_precision_before_unix_epoch() {
        let at = zoned_unix_ns(-1, &TimeZone::UTC).unwrap();
        assert_eq!(at.timestamp().as_nanosecond(), -1);
        assert_eq!(at.strftime("%F %T").to_string(), "1969-12-31 23:59:59");
    }

    #[test]
    fn out_of_range_input_is_not_wrapped_to_a_false_time() {
        assert_eq!(DisplayClock::new(true, false, true).format(u64::MAX), "");
        assert!(zoned_unix_ms(u64::MAX, &TimeZone::UTC).is_none());
    }
}
