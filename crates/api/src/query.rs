//! Shared query parameters: `days`, pagination, dates.
//!
//! `days` accepts `Infinity` (the SPEC-002 harness sends it as-is) and
//! the `all` alias (SPEC-005) → **the full history** — accepted gap 2 of
//! SPEC-002 is NOT reproduced — and an integer `1..=365` bounded like the
//! legacy. Any other value is a `bad_request` (400).

use chrono::{Duration, NaiveDate};

use crate::error::ApiError;

/// Resolved window: inclusive days `[first, last]`, or the full history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// First day (inclusive) — `None` for `days=Infinity`.
    pub first: Option<NaiveDate>,
    /// Last day (inclusive): "today" in the reference timezone.
    pub last: NaiveDate,
    /// Legacy label: `Some(n)` for an integer, `None` for Infinity.
    pub requested: Option<u32>,
}

impl Window {
    /// Parses the `days` parameter and bounds the window to `[last-(n-1), last]`.
    pub fn parse_days(raw: Option<&str>, today: NaiveDate) -> Result<Self, ApiError> {
        let Some(raw) = raw else {
            // Without parameter: legacy default window = 30 days.
            return Ok(Self::days(30, today));
        };
        if raw == "Infinity" || raw == "all" {
            return Ok(Self {
                first: None,
                last: today,
                requested: None,
            });
        }
        let n: i64 = raw
            .parse()
            .map_err(|_| ApiError::bad_request(format!("invalid days parameter {raw:?}")))?;
        if n < 1 {
            return Err(ApiError::bad_request(format!(
                "invalid days parameter {raw:?} (expected >= 1, \"Infinity\" or \"all\")"
            )));
        }
        let n = u32::try_from(n.min(i64::from(MAX_DAYS)))
            .map_err(|_| ApiError::internal("days bound"))?;
        Ok(Self::days(n, today))
    }

    /// Window of `n` days (bounded to [`MAX_DAYS`], like the legacy).
    #[must_use]
    pub fn days(n: u32, today: NaiveDate) -> Self {
        let n = n.clamp(1, MAX_DAYS);
        let first = today - Duration::days(i64::from(n - 1));
        Self {
            first: Some(first),
            last: today,
            requested: Some(n),
        }
    }

    /// Does the window contain this day (`YYYY-MM-DD`)?
    #[must_use]
    pub fn contains(&self, day: &str) -> bool {
        let Some(parsed) = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok() else {
            return false;
        };
        self.first.is_none_or(|first| parsed >= first) && parsed <= self.last
    }

    /// The `days` label of the loc/commits endpoints: the requested integer,
    /// or **30** for Infinity (legacy label, accepted gap 2 — the data,
    /// for its part, carries the full history, SPEC-005 mission).
    #[must_use]
    pub fn legacy_label(&self) -> u32 {
        self.requested.unwrap_or(30)
    }
}

/// Legacy bound of integer windows (365 days outside `Infinity`).
pub const MAX_DAYS: u32 = 365;

/// A strict `YYYY-MM-DD` day (400 otherwise).
pub fn parse_day(raw: &str) -> Result<NaiveDate, ApiError> {
    let day = NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|_| {
        ApiError::bad_request(format!("invalid date {raw:?} (expected YYYY-MM-DD)"))
    })?;
    if day.format("%Y-%m-%d").to_string() != raw {
        return Err(ApiError::bad_request(format!(
            "invalid date {raw:?} (expected YYYY-MM-DD)"
        )));
    }
    Ok(day)
}

/// Legacy pagination: `page >= 1`, `limit` bounded `[1, 1000]` (default 200).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageParams {
    pub page: u32,
    pub limit: u32,
}

impl PageParams {
    pub fn parse(page: Option<&str>, limit: Option<&str>) -> Result<Self, ApiError> {
        let page = match page {
            None => 1,
            Some(raw) => raw
                .parse::<u32>()
                .ok()
                .filter(|p| *p >= 1)
                .ok_or_else(|| ApiError::bad_request(format!("invalid page {raw:?}")))?,
        };
        let limit = match limit {
            None => 200,
            Some(raw) => raw
                .parse::<u32>()
                .ok()
                .filter(|l| (1..=1000).contains(l))
                .ok_or_else(|| ApiError::bad_request(format!("invalid limit {raw:?}")))?,
        };
        Ok(Self { page, limit })
    }

    /// `pages = ceil(total / limit)`; `0` when `total = 0` (golden).
    #[must_use]
    pub fn pages(&self, total: u64) -> u32 {
        if total == 0 {
            0
        } else {
            u32::try_from(total.div_ceil(u64::from(self.limit))).unwrap_or(u32::MAX)
        }
    }
}

/// "Today" in an IANA timezone — never the server's local clock.
pub fn today_in(tz: chrono_tz::Tz, now: chrono::DateTime<chrono::FixedOffset>) -> NaiveDate {
    now.with_timezone(&tz).date_naive()
}

/// Calendar day (timezone `tz`) of an RFC 3339 author date.
pub fn day_of(date: &str, tz: chrono_tz::Tz) -> Option<NaiveDate> {
    chrono::DateTime::parse_from_rfc3339(date)
        .ok()
        .map(|dt| dt.with_timezone(&tz).date_naive())
}

/// The day as `YYYY-MM-DD`.
#[must_use]
pub fn iso_day(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use chrono_tz::Europe::Paris;

    use super::*;

    #[test]
    fn days_windows_are_inclusive_and_capped() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let w = Window::days(1, today);
        assert_eq!(w.first, Some(today));
        let w = Window::days(7, today);
        assert_eq!(
            w.first,
            Some(NaiveDate::from_ymd_opt(2026, 11, 29).unwrap())
        );
        let w = Window::days(4_000, today);
        assert_eq!(w.requested, Some(MAX_DAYS));
    }

    #[test]
    fn days_parse_accepts_infinity_and_all_only_as_full_history() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let w = Window::parse_days(Some("Infinity"), today).unwrap();
        assert_eq!(w.first, None);
        assert_eq!(w.legacy_label(), 30);
        let w = Window::parse_days(Some("all"), today).unwrap();
        assert_eq!(w.first, None);
        let w = Window::parse_days(Some("1"), today).unwrap();
        assert_eq!(w.first, Some(today));
        assert!(Window::parse_days(Some("0"), today).is_err());
        assert!(Window::parse_days(Some("-2"), today).is_err());
        assert!(Window::parse_days(Some("yesterday"), today).is_err());
    }

    #[test]
    fn pagination_pages_match_legacy() {
        let p = PageParams {
            page: 1,
            limit: 200,
        };
        assert_eq!(p.pages(0), 0);
        assert_eq!(p.pages(3), 1);
        assert_eq!(p.pages(200), 1);
        assert_eq!(p.pages(201), 2);
    }

    #[test]
    fn today_follows_project_timezone() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-05T23:30:00+11:00").unwrap();
        // 23:30+11:00 = 13:30 in Paris on the same day.
        assert_eq!(today_in(Paris, now).to_string(), "2026-12-05");
    }
}
