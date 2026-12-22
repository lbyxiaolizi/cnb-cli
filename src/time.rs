//! Timestamp helpers: RFC 3339 parsing and human duration rendering.
//!
//! CNB returns timestamps as RFC 3339 strings, but some endpoints emit
//! second-precision values without a timezone; those are assumed UTC.

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::Offset;

pub fn now_secs() -> i64 {
    Timestamp::now().as_second()
}

/// Parse an RFC 3339 timestamp into a UNIX timestamp.
///
/// Handles `Z`, numeric offsets (such as `+08:00`), and naive values (assumed
/// UTC). Returns `None` rather than erroring so unreadable timestamps degrade
/// to showing the raw string instead of failing the command.
pub fn parse_rfc3339(input: &str) -> Option<i64> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(ts) = s.parse::<Timestamp>() {
        return Some(ts.as_second());
    }
    let dt = s.parse::<DateTime>().ok()?;
    Offset::UTC.to_timestamp(dt).ok().map(Timestamp::as_second)
}

/// Coarse relative duration, e.g. `2 hours ago`.
pub fn humanize_duration(secs: i64) -> String {
    if secs < 0 {
        return "in the future".to_string();
    }
    let (value, unit) = match secs {
        0..=59 => (secs, "second"),
        60..=3599 => (secs / 60, "minute"),
        3600..=86_399 => (secs / 3600, "hour"),
        86_400..=2_591_999 => (secs / 86_400, "day"),
        2_592_000..=31_535_999 => (secs / 2_592_000, "month"),
        _ => (secs / 31_536_000, "year"),
    };
    let plural = if value == 1 { "" } else { "s" };
    format!("{value} {unit}{plural} ago")
}

/// `YYYY-MM-DD HH:MM` in UTC, for table columns where width matters.
pub fn format_short(timestamp: i64) -> String {
    let ts = Timestamp::from_second(timestamp.max(0)).unwrap_or(Timestamp::UNIX_EPOCH);
    let dt = Offset::UTC.to_datetime(ts);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute()
    )
}

/// Present an API timestamp for human output: `2026-08-28 12:00 · 3 days ago`.
pub fn format_relative(iso: Option<&str>) -> String {
    let Some(iso) = iso.map(str::trim).filter(|s| !s.is_empty()) else {
        return "-".to_string();
    };
    match parse_rfc3339(iso) {
        Some(ts) => format!(
            "{} · {}",
            format_short(ts),
            humanize_duration(now_secs() - ts)
        ),
        None => iso.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_utc_and_offsets() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00+00:00"), Some(0));
        assert_eq!(parse_rfc3339("1970-01-01T08:00:00+08:00"), Some(0));
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00-01:00"), Some(3600));
    }

    #[test]
    fn parses_naive_as_utc_and_fractional_seconds() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00"), Some(0));
        assert!(parse_rfc3339("2026-08-28T12:34:56.789Z").is_some());
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse_rfc3339(""), None);
        assert_eq!(parse_rfc3339("not a date"), None);
        assert_eq!(parse_rfc3339("2026-13-45T99:99:99Z"), None);
    }

    #[test]
    fn duration_units_are_singular_and_plural() {
        assert_eq!(humanize_duration(1), "1 second ago");
        assert_eq!(humanize_duration(120), "2 minutes ago");
        assert_eq!(humanize_duration(7200), "2 hours ago");
        assert_eq!(humanize_duration(86_400 * 3), "3 days ago");
        assert_eq!(humanize_duration(86_400 * 40), "1 month ago");
        assert_eq!(humanize_duration(-5), "in the future");
    }

    #[test]
    fn short_format_is_stable() {
        assert_eq!(format_short(0), "1970-01-01 00:00");
        assert_eq!(format_short(86_400), "1970-01-02 00:00");
    }

    #[test]
    fn relative_format_handles_missing_values() {
        assert_eq!(format_relative(None), "-");
        assert_eq!(format_relative(Some("   ")), "-");
        assert!(format_relative(Some("garbage")).contains("garbage"));
    }
}
