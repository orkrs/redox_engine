//! Run naming: `<name>.<stamp>.<pid>` stems and UTC stamp formatting.
//!
//! Stamps are `yyMMdd-HHmmss` in UTC (years 2000..2099). The civil-date
//! conversion is Howard Hinnant's algorithm, implemented here so the crate
//! needs no time library. Stamps are diagnostics, not security tokens.

/// Seconds since the Unix epoch for `stamp_now`.
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Current stamp (`yyMMdd-HHmmss`, UTC).
pub fn stamp_now() -> String {
    format_stamp(now_secs())
}

/// Formats epoch seconds as `yyMMdd-HHmmss` (UTC).
pub fn format_stamp(secs: u64) -> String {
    let (year, month, day, hour, minute, second) = civil_from_secs(secs);
    format!(
        "{:02}{:02}{:02}-{:02}{:02}{:02}",
        year % 100,
        month,
        day,
        hour,
        minute,
        second
    )
}

/// Parses a `yyMMdd-HHmmss` stamp back to epoch seconds (years 2000..2099).
/// Validates by round-tripping through the civil conversion.
pub fn parse_stamp(stamp: &str) -> Option<u64> {
    let bytes = stamp.as_bytes();
    if bytes.len() != 13 || bytes[6] != b'-' {
        return None;
    }
    let digits = |at: usize, len: usize| -> Option<u32> { stamp.get(at..at + len)?.parse().ok() };
    let year = 2000 + digits(0, 2)?;
    let month = digits(2, 2)?;
    let day = digits(4, 2)?;
    let hour = digits(7, 2)?;
    let minute = digits(9, 2)?;
    let second = digits(11, 2)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let secs = days_from_civil(year, month, day) * 86_400
        + u64::from(hour) * 3_600
        + u64::from(minute) * 60
        + u64::from(second);
    // Round-trip: nonexistent dates (Feb 31) normalize to a different day.
    (civil_from_secs(secs) == (year, month, day, hour, minute, second)).then_some(secs)
}

/// ISO-8601 UTC timestamp with milliseconds, for log file lines.
pub fn iso_from_ms(ts_ms: u64) -> String {
    let secs = ts_ms / 1_000;
    let ms = ts_ms % 1_000;
    let (year, month, day, hour, minute, second) = civil_from_secs(secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

/// `<name>.<stamp>.<pid>`
pub fn run_stem(name: &str, stamp: &str, pid: u32) -> String {
    format!("{name}.{stamp}.{pid}")
}

/// `<stem>.log.ring`
pub fn ring_file_name(stem: &str) -> String {
    format!("{stem}.log.ring")
}

/// `<stem>.log`
pub fn log_file_name(stem: &str) -> String {
    format!("{stem}.log")
}

/// `<stem>.previous-crash.log`
pub fn crash_file_name(stem: &str) -> String {
    format!("{stem}.previous-crash.log")
}

/// The stem of a ring file `<name>.<stamp>.<pid>.log.ring` belonging to
/// `name`, when the stamp parses and the pid parses. Everything else
/// (foreign names, archive-shaped files) returns `None` and is never swept.
pub fn parse_ring_stem(name: &str, file_name: &str) -> Option<String> {
    parse_stem(name, file_name, ".log.ring")
}

/// The stem of a recovered-tail file `<name>.<stamp>.<pid>.previous-crash.log`.
pub fn parse_crash_stem(name: &str, file_name: &str) -> Option<String> {
    parse_stem(name, file_name, ".previous-crash.log")
}

fn parse_stem(name: &str, file_name: &str, suffix: &str) -> Option<String> {
    let stem = file_name.strip_suffix(suffix)?;
    let rest = stem.strip_prefix(name)?.strip_prefix('.')?;
    let (stamp, pid) = rest.rsplit_once('.')?;
    parse_stamp(stamp)?;
    pid.parse::<u32>().ok()?;
    Some(stem.to_string())
}

fn civil_from_secs(secs: u64) -> (u32, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    (
        year,
        month,
        day,
        (tod / 3_600) as u32,
        ((tod % 3_600) / 60) as u32,
        (tod % 60) as u32,
    )
}

/// Howard Hinnant's civil_from_days: days since 1970-01-01 -> (year, month, day).
fn civil_from_days(z_in: i64) -> (u32, u32, u32) {
    let z = z_in + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = if m <= 2 { y + 1 } else { y };
    (year as u32, m as u32, d as u32)
}

/// Howard Hinnant's days_from_civil: inverse of `civil_from_days`.
fn days_from_civil(year: u32, month: u32, day: u32) -> u64 {
    let mut y = i64::from(year);
    let m = i64::from(month);
    let d = i64::from(day);
    if m <= 2 {
        y -= 1;
    }
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = if m > 2 { m - 3 } else { m + 9 }; // [0, 11]
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_roundtrip() {
        // yy stamps only round-trip inside 2000..2099.
        for secs in [946_684_800, 1_700_000_000, 1_786_000_000, 4_078_118_400] {
            let stamp = format_stamp(secs);
            assert_eq!(parse_stamp(&stamp), Some(secs), "{stamp}");
        }
        assert_eq!(format_stamp(0), "700101-000000");
        assert_eq!(format_stamp(1_700_000_000), "231114-221320");
    }

    #[test]
    fn invalid_stamps_rejected() {
        assert_eq!(parse_stamp("261332-000000"), None, "month 13");
        assert_eq!(parse_stamp("260231-000000"), None, "Feb 31 does not exist");
        assert_eq!(parse_stamp("261215-250000"), None, "hour 25");
        assert_eq!(parse_stamp("261215000000"), None, "missing dash");
        assert_eq!(parse_stamp("garbage"), None);
    }

    #[test]
    fn iso_format_is_padded() {
        assert_eq!(iso_from_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_from_ms(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn stems_parse_strictly() {
        let stem = run_stem("redox", "261215-120000", 4242);
        assert_eq!(stem, "redox.261215-120000.4242");
        assert_eq!(
            parse_ring_stem("redox", &ring_file_name(&stem)).as_deref(),
            Some(stem.as_str())
        );
        assert_eq!(
            parse_crash_stem("redox", &crash_file_name(&stem)).as_deref(),
            Some(stem.as_str())
        );
        // Foreign names, other suffixes and unparseable stamps are never matched.
        assert_eq!(parse_ring_stem("other", &ring_file_name(&stem)), None);
        assert_eq!(parse_ring_stem("redox", &log_file_name(&stem)), None);
        assert_eq!(parse_ring_stem("redox", "redox.garbage.1.log.ring"), None);
        assert_eq!(
            parse_ring_stem("redox", "redox.261215-120000.x.log.ring"),
            None
        );
        assert_eq!(parse_ring_stem("redox", "redox.261215-120000.1.log"), None);
    }
}
