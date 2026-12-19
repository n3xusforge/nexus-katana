//! Project configuration and scan window (SPEC-003).

use std::str::FromStr;

use chrono::NaiveDate;
use chrono_tz::Tz;

use crate::error::ScanError;
use crate::metrics::DEFAULT_TIMEZONE;

/// Default test globs of a new project (SPEC-003).
pub const DEFAULT_TESTS_GLOBS: &[&str] = &[
    "**/tests/**",
    "**/test/**",
    "**/*.test.*",
    "**/*.spec.*",
    "**/*_test.*",
];

/// A project's glob configuration: a single engine for blacklist,
/// test globs and roadmaps (`GlobSet`).
#[derive(Debug, Clone)]
pub struct ProjectConfig {
    /// Files excluded from the LOC/code/tests computation and the numstat sums.
    pub blacklist_globs: Vec<String>,
    /// `tests` = Σ of files matching at least one of these globs.
    pub tests_globs: Vec<String>,
    /// Markdown files parsed as roadmaps.
    pub roadmap_globs: Vec<String>,
    /// IANA timezone of the day bounds (validated at construction).
    pub timezone: Tz,
}

impl ProjectConfig {
    /// New project: default test globs, no blacklist nor
    /// roadmap, `Europe/Paris` timezone (`SNAPSHOT_TIMEZONE` inheritance).
    #[must_use]
    pub fn with_defaults() -> Self {
        Self {
            blacklist_globs: Vec::new(),
            tests_globs: DEFAULT_TESTS_GLOBS.iter().map(|s| s.to_string()).collect(),
            roadmap_globs: Vec::new(),
            timezone: Tz::from_str(DEFAULT_TIMEZONE).expect("default timezone is valid IANA"),
        }
    }

    /// Validated IANA timezone: any unknown value is refused at
    /// construction (never the server's implicit timezone).
    pub fn timezone_from_str(value: &str) -> Result<Tz, ScanError> {
        Tz::from_str(value).map_err(|_| ScanError::Date(format!("unknown IANA timezone: {value}")))
    }
}

/// Scan window: **inclusive** calendar days in the project
/// timezone. The bounds passed to git are `midnight(first_day)` and
/// `midnight(last_day + 1)`, in ISO with explicit offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanWindow {
    /// First day of the window (inclusive).
    pub first_day: NaiveDate,
    /// Last day of the window (inclusive).
    pub last_day: NaiveDate,
}

impl ScanWindow {
    /// Single-day window.
    #[must_use]
    pub fn single_day(day: NaiveDate) -> Self {
        Self {
            first_day: day,
            last_day: day,
        }
    }

    /// Window days, chronological.
    #[must_use]
    pub fn days(&self) -> Vec<NaiveDate> {
        let mut days = Vec::new();
        let mut cursor = self.first_day;
        while cursor <= self.last_day {
            days.push(cursor);
            match cursor.succ_opt() {
                Some(next) => cursor = next,
                None => break,
            }
        }
        days
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_timezone_is_europe_paris() {
        let config = ProjectConfig::with_defaults();
        assert_eq!(config.timezone.name(), "Europe/Paris");
        assert_eq!(config.tests_globs.len(), 5);
        assert!(config.blacklist_globs.is_empty());
        assert!(config.roadmap_globs.is_empty());
    }

    #[test]
    fn unknown_timezone_is_rejected() {
        assert!(ProjectConfig::timezone_from_str("Europe/Paris").is_ok());
        assert!(ProjectConfig::timezone_from_str("Mars/Olympus").is_err());
        assert!(ProjectConfig::timezone_from_str("UTC").is_ok());
    }

    #[test]
    fn window_days_are_inclusive_and_chronological() {
        let window = ScanWindow {
            first_day: NaiveDate::from_ymd_opt(2026, 12, 30).unwrap(),
            last_day: NaiveDate::from_ymd_opt(2027, 1, 2).unwrap(),
        };
        let days: Vec<String> = window.days().iter().map(|d| d.to_string()).collect();
        assert_eq!(
            days,
            ["2026-12-30", "2026-12-31", "2027-01-01", "2027-01-02"]
        );
        assert_eq!(
            ScanWindow::single_day(NaiveDate::from_ymd_opt(2026, 1, 5).unwrap())
                .days()
                .len(),
            1
        );
    }
}
