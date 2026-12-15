//! Timestamp helpers: RFC 3339 parsing and human duration rendering.
//!
//! CNB returns timestamps as RFC 3339 strings, but some endpoints emit
//! second-precision values without a timezone; those are assumed UTC.

use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parse an RFC 3339 timestamp into a UNIX timestamp.
///
/// Handles `Z`, `+08:00` offsets, and naive values (assumed UTC). Returns
/// `None` rather than erroring: a timestamp we cannot read should degrade to
/// showing the raw string, never fail the command.
pub fn parse_rfc3339(input: &str) -> Option<i64> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    // Split date and time; the offset lives with the time part.
    let (date, rest) = s.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;

    // Time, with optional fractional seconds and offset.
    let (time, offset) = split_offset(rest);
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts
        .next()
        .unwrap_or("0")
        .split('.')
        .next()
        .unwrap_or("0")
        .parse()
        .ok()?;

    let days = days_from_civil(year, month, day)?;
    let mut secs = days * 86400 + hour * 3600 + minute * 60 + second;
    secs -= offset;
    Some(secs)
}

/// Split `"12:34:56Z"` into `("12:34:56", 0)` and `"12:34:56+08:00"` into
/// `("12:34:56", 28800)`.
fn split_offset(rest: &str) -> (&str, i64) {
    if let Some((time, _)) = rest.split_once('Z') {
        return (time, 0);
    }
    for sign in ['+', '-'] {
        if let Some(idx) = rest.find(sign) {
            let (time, off) = rest.split_at(idx);
            let off = &off[1..];
            let mut parts = off.split(':');
            let hours: i64 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
            let minutes: i64 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
            let total = hours * 3600 + minutes * 60;
            return (time, if sign == '+' { total } else { -total });
        }
    }
    (rest, 0)
}

/// Howard Hinnant's `days_from_civil`, valid for the whole proleptic
/// Gregorian calendar; avoids depending on libc `timegm`.
fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - (month <= 2) as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (month + (if month > 2 { -3 } else { 9 })) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

/// Coarse relative duration, e.g. `about 2 hours ago`.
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
    let secs = timestamp.max(0) as u64;
    let days = secs / 86400;
    let time_of_day = secs % 86400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        year,
        month,
        day,
        time_of_day / 3600,
        (time_of_day % 3600) / 60
    )
}

/// Inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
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
        // +08:00 local midnight is the previous day in UTC.
        assert_eq!(parse_rfc3339("1970-01-01T08:00:00+08:00"), Some(0));
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00-01:00"), Some(3600));
    }

    #[test]
    fn parses_fractional_seconds() {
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
        assert_eq!(humanize_duration(86400 * 3), "3 days ago");
        assert_eq!(humanize_duration(86400 * 40), "1 month ago");
        assert_eq!(humanize_duration(-5), "in the future");
    }

    #[test]
    fn civil_round_trip() {
        for (y, m, d) in [(1970, 1, 1), (2026, 8, 28), (2000, 2, 29), (1999, 12, 31)] {
            let days = days_from_civil(y, m, d).unwrap();
            assert_eq!(civil_from_days(days), (y, m, d));
        }
    }

    #[test]
    fn short_format_is_stable() {
        assert_eq!(format_short(0), "1970-01-01 00:00");
        assert_eq!(format_short(86400), "1970-01-02 00:00");
    }

    #[test]
    fn relative_format_handles_missing_values() {
        assert_eq!(format_relative(None), "-");
        assert_eq!(format_relative(Some("   ")), "-");
        assert!(format_relative(Some("garbage")).contains("garbage"));
    }
}
