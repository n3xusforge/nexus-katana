//! Shared Rust ↔ TypeScript DTOs (serde + ts-rs).
//!
//! `rename_all = "camelCase"` produces EXACTLY the legacy names consumed
//! by the UI and compared by the golden master (SPEC-002). The structs live
//! in `nexus-core` until `nexus-types` exists (SPEC-001: they will migrate
//! there as is, with their spec).

use ts_rs::TS;

/// Snapshot — the legacy snapshot fields (the first 9 are the
/// big numbers on the home screen and the sparklines).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// Calendar day in the project timezone (`YYYY-MM-DD`).
    pub date: String,
    /// Stock = last known state.
    #[ts(as = "u32")]
    pub total_lines: u64,
    /// `totalLines − testLines`.
    #[ts(as = "u32")]
    pub code_lines: u64,
    /// Test lines.
    #[ts(as = "u32")]
    pub test_lines: u64,
    /// Numstat flow of the window, tests included.
    #[ts(as = "u32")]
    pub added: u64,
    #[ts(as = "u32")]
    pub deleted: u64,
    /// Non-merge commits of the day.
    pub commit_count: u32,
    #[ts(as = "u32")]
    pub test_added: u64,
    #[ts(as = "u32")]
    pub test_deleted: u64,
    /// Commits touching ≥ 1 test file (after blacklist).
    pub test_commits: u32,
    /// HEAD sha at scan time.
    pub head_hash: String,
    /// RFC 3339 creation timestamp of the snapshot.
    pub created_at: String,
}

/// One non-merge commit of the window, numstat filtered by the blacklist.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    /// Full sha (`%H`) — the legacy oracle truncated to 7 characters for
    /// display; the DTO carries the whole sha (see SPEC-003 divergences).
    pub hash: String,
    /// Author (`%an`).
    pub author: String,
    /// Author date ISO 8601, original offset kept (`%aI` raw).
    pub date: String,
    /// Subject (`%s`).
    pub message: String,
    /// Numstat sum after blacklist (binary = 0).
    #[ts(as = "u32")]
    pub additions: u64,
    #[ts(as = "u32")]
    pub deletions: u64,
    /// Number of non-blacklisted files of the commit.
    pub files_changed: u32,
}

/// One roadmap section.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RoadmapSection {
    /// Title without the `# `.
    pub title: String,
    /// `- [x]` tasks.
    pub done: u32,
    /// `- [ ]` tasks.
    pub todo: u32,
}

/// Parsed roadmap. Raw mode (no literal checkbox): `sections = []`,
/// `percent = 0`, markdown served as is in `raw`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Roadmap {
    /// POSIX relative path of the roadmap file.
    pub file: String,
    /// Legacy `Math.round(100 × done / total)`; 0 in raw mode.
    pub percent: u8,
    /// Non-empty sections, in file order.
    pub sections: Vec<RoadmapSection>,
    /// Raw markdown — `Some` only in raw mode (legacy inheritance:
    /// `rawContent` is `null` otherwise).
    pub raw: Option<String>,
}

/// One day's flow of the window (aggregate feeding a snapshot).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DailyActivity {
    /// Calendar day in the project timezone (`YYYY-MM-DD`).
    pub date: String,
    #[ts(as = "u32")]
    pub added: u64,
    #[ts(as = "u32")]
    pub deleted: u64,
    /// Non-merge commits whose author date falls on this day.
    pub commit_count: u32,
    #[ts(as = "u32")]
    pub test_added: u64,
    #[ts(as = "u32")]
    pub test_deleted: u64,
    /// Commits of the day touching ≥ 1 test file (after blacklist).
    pub test_commits: u32,
}

/// Complete result of a project scan.
///
/// The stock (`total_lines`/`code_lines`/`test_lines`) is the state at scan
/// time ("last known state"); attributing a historical stock day by day
/// belongs to the backfill (SPEC-004, gap n°3), not to the engine.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    /// Full HEAD sha at scan time.
    pub head_hash: String,
    /// RFC 3339 creation timestamp (injected, never the real clock
    /// in tests).
    pub created_at: String,
    /// LOC stock at scan time (after blacklist, gitlinks excluded).
    #[ts(as = "u32")]
    pub total_lines: u64,
    #[ts(as = "u32")]
    pub code_lines: u64,
    #[ts(as = "u32")]
    pub test_lines: u64,
    /// One aggregate per day of the window, chronological (days without a
    /// commit = zeros) — "days outside the window are never present".
    pub days: Vec<DailyActivity>,
    /// All commits of the window (git order: newest to
    /// oldest), merges excluded.
    pub commits: Vec<Commit>,
    /// Roadmaps (`roadmap_globs`), in git listing order.
    pub roadmaps: Vec<Roadmap>,
    /// Vanished files, non-UTF-8 paths, ignored log lines…
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_serializes_exact_legacy_camel_case() {
        let snapshot = Snapshot {
            date: "2026-01-05".to_string(),
            total_lines: 1234,
            code_lines: 1200,
            test_lines: 34,
            added: 12,
            deleted: 4,
            commit_count: 3,
            test_added: 8,
            test_deleted: 2,
            test_commits: 1,
            head_hash: "503b81041aed17e691168d1550e9f204ac8a6e12".to_string(),
            created_at: "2026-01-05T18:00:00+01:00".to_string(),
        };
        let json = serde_json::to_string(&snapshot).unwrap();
        assert_eq!(
            json,
            r#"{"date":"2026-01-05","totalLines":1234,"codeLines":1200,"testLines":34,"added":12,"deleted":4,"commitCount":3,"testAdded":8,"testDeleted":2,"testCommits":1,"headHash":"503b81041aed17e691168d1550e9f204ac8a6e12","createdAt":"2026-01-05T18:00:00+01:00"}"#
        );
        let back: Snapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, snapshot);
    }

    #[test]
    fn commit_serializes_camel_case() {
        let commit = Commit {
            hash: "abc".to_string(),
            author: "A".to_string(),
            date: "2026-01-05T10:00:00+01:00".to_string(),
            message: "init".to_string(),
            additions: 5,
            deletions: 1,
            files_changed: 2,
        };
        let json = serde_json::to_string(&commit).unwrap();
        assert!(json.contains(r#""additions":5"#));
        assert!(json.contains(r#""deletions":1"#));
        assert!(json.contains(r#""filesChanged":2"#));
    }

    #[test]
    fn roadmap_serializes_camel_case_with_optional_raw() {
        let checked = Roadmap {
            file: "ROADMAP.md".to_string(),
            percent: 50,
            sections: vec![RoadmapSection {
                title: "Dev".to_string(),
                done: 1,
                todo: 1,
            }],
            raw: None,
        };
        let json = serde_json::to_string(&checked).unwrap();
        assert!(json.contains(r#""sections":[{"title":"Dev","done":1,"todo":1}]"#));
        assert!(json.contains(r#""raw":null"#));

        let raw_mode = Roadmap {
            file: "NOTES.md".to_string(),
            percent: 0,
            sections: Vec::new(),
            raw: Some("# raw".to_string()),
        };
        let json = serde_json::to_string(&raw_mode).unwrap();
        assert!(json.contains(r#""percent":0"#));
        assert!(json.contains(r#""sections":[]"#));
        assert!(json.contains(r#""raw":"#));
    }

    #[test]
    fn typescript_bindings_use_camel_case_and_number() {
        // In-memory export (no file written: the DTO disk export of
        // the core goes into ui/src/lib/generated/ with nexus-types,
        // SPEC-001).
        let config = ts_rs::Config::default();
        let ts = Snapshot::export_to_string(&config).unwrap();
        assert!(ts.contains("totalLines: number"), "{ts}");
        assert!(ts.contains("testCommits: number"), "{ts}");
        assert!(ts.contains("headHash: string"), "{ts}");
        assert!(!ts.contains("bigint"), "{ts}");

        let ts = Commit::export_to_string(&config).unwrap();
        assert!(ts.contains("filesChanged: number"), "{ts}");

        let ts = Roadmap::export_to_string(&config).unwrap();
        assert!(ts.contains("percent: number"), "{ts}");

        let ts = DailyActivity::export_to_string(&config).unwrap();
        assert!(ts.contains("commitCount: number"), "{ts}");

        let ts = ScanResult::export_to_string(&config).unwrap();
        assert!(ts.contains("totalLines: number"), "{ts}");
        assert!(ts.contains("days:"), "{ts}");
    }
}
