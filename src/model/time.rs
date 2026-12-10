//! Pure UTC timestamp formatting and parsing helpers.
//!
//! Every timestamp stored in the database is an ISO-8601 UTC string with a
//! *fixed* width (`YYYY-MM-DDTHH:MM:SS.sssZ`). Fixed width matters: it makes
//! lexicographic comparison in SQL identical to chronological comparison.

pub use time::OffsetDateTime;

use time::format_description::FormatItem;
use time::macros::format_description;
use time::{Duration, PrimitiveDateTime, UtcOffset};

/// The canonical on-disk timestamp format. The trailing `Z` is a literal, so
/// parsing goes through [`PrimitiveDateTime`] and assumes UTC.
pub const ISO: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z");

/// The canonical on-disk date format (daily rollups).
pub const DAY: &[FormatItem<'static>] = format_description!("[year]-[month]-[day]");

/// Current UTC time.
pub fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

/// Format an instant for storage.
pub fn to_iso(t: OffsetDateTime) -> String {
    t.to_offset(UtcOffset::UTC)
        .format(ISO)
        .unwrap_or_else(|_| "1970-01-01T00:00:00.000Z".to_string())
}

/// Current instant, formatted for storage.
pub fn now_iso() -> String {
    to_iso(now())
}

/// Parse a stored timestamp. Returns `None` for malformed input.
pub fn parse_iso(s: &str) -> Option<OffsetDateTime> {
    PrimitiveDateTime::parse(s, ISO)
        .ok()
        .map(PrimitiveDateTime::assume_utc)
}

/// Parse user supplied timestamps leniently.
///
/// Accepted: the canonical storage format, `...:SSZ`, full RFC 3339 with an
/// offset, and a bare `YYYY-MM-DD` date (interpreted as midnight UTC).
pub fn parse_flexible(input: &str) -> Option<OffsetDateTime> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    // Accept "2030-01-02 03:04" as well as the canonical "2030-01-02T03:04:05Z".
    let owned;
    let input = if input.contains(' ') && !input.contains('T') {
        owned = input.split_whitespace().collect::<Vec<_>>().join("T");
        owned.as_str()
    } else {
        input
    };
    if let Some(parsed) = parse_iso(input) {
        return Some(parsed);
    }

    const SECONDS: &[FormatItem<'static>] =
        format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");
    if let Ok(parsed) = PrimitiveDateTime::parse(input, SECONDS) {
        return Some(parsed.assume_utc());
    }

    const MINUTES: &[FormatItem<'static>] =
        format_description!("[year]-[month]-[day]T[hour]:[minute]");
    if let Ok(parsed) = PrimitiveDateTime::parse(input, MINUTES) {
        return Some(parsed.assume_utc());
    }

    if let Ok(parsed) = OffsetDateTime::parse(input, &time::format_description::well_known::Rfc3339)
    {
        return Some(parsed.to_offset(UtcOffset::UTC));
    }

    if let Ok(date) = time::Date::parse(input, DAY) {
        return Some(date.midnight().assume_utc());
    }

    None
}

/// Format a date-only value for daily rollups.
pub fn to_day(t: OffsetDateTime) -> String {
    t.format(DAY).unwrap_or_else(|_| "1970-01-01".to_string())
}

/// `true` when `timestamp` is strictly in the past.
pub fn is_past(s: &str) -> bool {
    match parse_iso(s) {
        Some(t) => t < now(),
        // A malformed expiry must not silently keep a link alive.
        None => true,
    }
}

/// `now + hours`, formatted for storage.
pub fn iso_in_hours(hours: i64) -> String {
    to_iso(now() + Duration::hours(hours))
}

/// `now + minutes`, formatted for storage.
pub fn iso_in_minutes(minutes: i64) -> String {
    to_iso(now() + Duration::minutes(minutes))
}

/// `base + days`.
pub fn plus_days(base: OffsetDateTime, days: i64) -> OffsetDateTime {
    base + Duration::days(days)
}

/// `now - days`, formatted for storage.
pub fn iso_days_ago(days: i64) -> String {
    to_iso(now() - Duration::days(days))
}

/// `now - seconds`, formatted for storage.
pub fn iso_seconds_ago(seconds: i64) -> String {
    to_iso(now() - Duration::seconds(seconds))
}

/// `now - minutes`, formatted for storage.
pub fn iso_minutes_ago(minutes: i64) -> String {
    to_iso(now() - Duration::minutes(minutes))
}

/// First instant of the UTC day `days` ago (inclusive lower bound for charts).
pub fn day_start_days_ago(days: i64) -> String {
    let start = (now() - Duration::days(days)).replace_time(time::Time::MIDNIGHT);
    to_iso(start)
}

/// Day string for `days` ago.
pub fn day_days_ago(days: i64) -> String {
    to_day(now() - Duration::days(days))
}
