//! Day bounds and timezones (SPEC-003).
//!
//! - the `--since/--until` bounds are whole days of the project
//!   timezone (IANA, default `Europe/Paris`), passed to git in ISO with
//!   an **explicit offset** (`2026-12-05T00:00:00+01:00`) — never the
//!   server's timezone, never UTC by default;
//! - a commit's day = its **author date** (`%aI`, original
//!   offset kept then brought back to the project timezone) — not the committer date.

use chrono::{
    DateTime, Datelike, FixedOffset, LocalResult, NaiveDate, NaiveTime, SecondsFormat, TimeZone,
    Utc,
};
use chrono_tz::Tz;

use crate::error::ScanError;

/// A project's default timezone (inherited from the legacy `SNAPSHOT_TIMEZONE`).
pub const DEFAULT_TIMEZONE: &str = "Europe/Paris";

/// Local midnight (00:00) of the day in the project timezone, as an
/// offset-dated instant. Zones that skip midnight (extreme DST) are resolved by
/// advancing whole hours then, as a last resort, in UTC — a case
/// unreachable on common IANA timezones.
#[must_use]
pub fn local_midnight(day: NaiveDate, tz: Tz) -> DateTime<FixedOffset> {
    let naive = day.and_time(NaiveTime::MIN);
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(dt) => dt.fixed_offset(),
        LocalResult::Ambiguous(earliest, _) => earliest.fixed_offset(),
        LocalResult::None => {
            for hours in 1..=3 {
                if let Some(dt) = tz
                    .from_local_datetime(&(naive + chrono::Duration::hours(hours)))
                    .earliest()
                {
                    return dt.fixed_offset();
                }
            }
            Utc.with_ymd_and_hms(day.year(), day.month(), day.day(), 0, 0, 0)
                .earliest()
                .map(|dt| dt.with_timezone(&FixedOffset::east_opt(0).expect("offset 0 is valid")))
                .unwrap_or_else(|| {
                    FixedOffset::east_opt(0)
                        .expect("offset 0 is valid")
                        .with_ymd_and_hms(1970, 1, 1, 0, 0, 0)
                        .earliest()
                        .expect("unix epoch is valid")
                })
        }
    }
}

/// ISO 8601 with explicit offset: `2026-12-05T00:00:00+01:00`.
#[must_use]
pub fn iso_with_offset(dt: &DateTime<FixedOffset>) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// RFC 3339 timestamp (the snapshot's `createdAt`).
#[must_use]
pub fn rfc3339(dt: &DateTime<FixedOffset>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, false)
}

/// ISO bounds `[day midnight, day+1 midnight)` of the project timezone — as is
/// into `--since`/`--until`.
#[must_use]
pub fn day_bounds(day: NaiveDate, tz: Tz) -> (String, String) {
    let start = local_midnight(day, tz);
    let next = day.succ_opt().unwrap_or(day);
    let end = local_midnight(next, tz);
    (iso_with_offset(&start), iso_with_offset(&end))
}

/// Calendar day (in the project timezone) of an `%aI` author date.
///
/// # Errors
/// [`ScanError::BadAuthorDate`] when the string is not RFC 3339: without
/// a safe day, no number can be produced (strict failure).
pub fn day_of_commit(hash: &str, author_date: &str, tz: Tz) -> Result<NaiveDate, ScanError> {
    let dt = DateTime::parse_from_rfc3339(author_date).map_err(|_| ScanError::BadAuthorDate {
        hash: hash.to_string(),
        raw: author_date.to_string(),
    })?;
    Ok(dt.with_timezone(&tz).date_naive())
}

#[cfg(test)]
mod tests {
    use chrono_tz::Europe::Paris;
    use chrono_tz::UTC;

    use super::*;

    #[test]
    fn paris_winter_offset_is_plus_one() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let (since, until) = day_bounds(day, Paris);
        // Example from the spec, down to the string.
        assert_eq!(since, "2026-12-05T00:00:00+01:00");
        assert_eq!(until, "2026-12-06T00:00:00+01:00");
    }

    #[test]
    fn paris_summer_offset_is_plus_two() {
        let day = NaiveDate::from_ymd_opt(2026, 7, 5).unwrap();
        let (since, until) = day_bounds(day, Paris);
        assert_eq!(since, "2026-07-05T00:00:00+02:00");
        assert_eq!(until, "2026-07-06T00:00:00+02:00");
    }

    #[test]
    fn utc_bounds_have_zero_offset() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let (since, until) = day_bounds(day, UTC);
        assert_eq!(since, "2026-12-05T00:00:00+00:00");
        assert_eq!(until, "2026-12-06T00:00:00+00:00");
    }

    #[test]
    fn commit_day_follows_project_timezone_across_midnight() {
        // Night around midnight: 23:30 UTC belongs to the next day in
        // Paris.
        let late_utc = "2026-01-05T23:30:00+00:00";
        assert_eq!(
            day_of_commit("h", late_utc, UTC).unwrap().to_string(),
            "2026-01-05"
        );
        assert_eq!(
            day_of_commit("h", late_utc, Paris).unwrap().to_string(),
            "2026-01-06"
        );

        // And symmetrically, 00:30 Paris = previous day 23:30 UTC.
        let early_paris = "2026-01-06T00:30:00+01:00";
        assert_eq!(
            day_of_commit("h", early_paris, Paris).unwrap().to_string(),
            "2026-01-06"
        );
        assert_eq!(
            day_of_commit("h", early_paris, UTC).unwrap().to_string(),
            "2026-01-05"
        );
    }

    #[test]
    fn commit_exactly_at_midnight_belongs_to_that_day() {
        let dt = "2026-01-05T00:00:00+01:00";
        assert_eq!(
            day_of_commit("h", dt, Paris).unwrap().to_string(),
            "2026-01-05"
        );
    }

    #[test]
    fn original_offset_is_preserved_by_rfc3339_roundtrip() {
        // The DTO keeps the %aI string as is (original offset).
        let raw = "2026-01-05T23:30:00+00:00";
        let parsed = DateTime::parse_from_rfc3339(raw).unwrap();
        assert_eq!(parsed.format("%:z").to_string(), "+00:00");
    }

    #[test]
    fn bad_author_date_is_rejected() {
        assert!(day_of_commit("h", "not-a-date", Paris).is_err());
        assert!(day_of_commit("h", "2026-01-05 10:00", Paris).is_err());
    }

    #[test]
    fn rfc3339_created_at_format() {
        let dt = DateTime::parse_from_rfc3339("2026-01-05T09:30:00+01:00").unwrap();
        assert_eq!(rfc3339(&dt), "2026-01-05T09:30:00+01:00");
    }
}
