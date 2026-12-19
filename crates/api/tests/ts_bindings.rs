//! Export of the TypeScript bindings to `ui/src/lib/generated/` (SPEC-005,
//! non-negotiable n°6).
//!
//! Reproducible: rerun this test, `git status --porcelain
//! ui/src/lib/generated` stays empty as long as the DTOs haven't diverged
//! (CI reruns the export and fails on any gap). No file is written
//! outside that directory.
//!
//! ```bash
//! cargo test -p nexus-api --test ts_bindings
//! ```

use nexus_api::dto::{
    ActivityData, ActivityDay, CommitLine, CommitPageData, CreatedProject, DailyCount,
    DeviceFlowPoll, DeviceFlowStart, DeviceFlowStatus, DirEntryDto, DirListing, GithubAuthStatus,
    GithubRepoInfo, GithubRepoPage, GithubRepoSummary, GlobalCommitLine, GlobalCommitsData,
    LocData, LocPoint, Pagination, ProjectDoc, ProjectInfo, ProjectSource, ProjectSummary,
    RoadmapSummary, ScanAccepted, ScanAllOutcome, Settings, SnapshotDetail, StorageMirror,
    StoragePurge, StorageView, SummaryData, Totals,
};
use ts_rs::TS;

/// Output directory: `ui/src/lib/generated/`, resolved from the crate
/// manifest (`crates/api`) — tests run with the crate's CWD.
/// Created as needed: the test stays reproducible **from zero** (directory
/// moved or deleted → ALL files, `serde_json/JsonValue.ts`
/// included, reappear identically).
fn output_dir() -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/src/lib/generated");
    std::fs::create_dir_all(&dir).expect("create ui/src/lib/generated");
    dir.canonicalize()
        .expect("canonicalize ui/src/lib/generated")
}

#[test]
fn export_bindings_to_ui_generated() {
    let dir = output_dir();

    // One file per DTO, named as ts-rs references them (`import type {
    // X } from "./X"`): parity DTOs and new endpoints, plus the DTOs
    // reused from nexus-core (the same types on the Rust and TS sides).
    // The content comes from `export_to_string` (ts-rs 12: `T::export(&Config)`
    // requires the `#[ts(export)]` attribute, absent by choice — the
    // file name is decided here).
    macro_rules! export {
        ($file:literal => $ty:ty) => {{
            let config = ts_rs::Config::default();
            let ts = <$ty as TS>::export_to_string(&config).expect("ts-rs export");
            let path = dir.join($file);
            // Possible subdirectory (`serde_json/`) created as needed.
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create binding directory");
            }
            std::fs::write(&path, ts).expect("write binding");
        }};
    }
    export!("SummaryData.ts" => SummaryData);
    export!("Totals.ts" => Totals);
    export!("ProjectSummary.ts" => ProjectSummary);
    export!("RoadmapSummary.ts" => RoadmapSummary);
    export!("ActivityData.ts" => ActivityData);
    export!("ActivityDay.ts" => ActivityDay);
    export!("LocData.ts" => LocData);
    export!("LocPoint.ts" => LocPoint);
    export!("CommitPageData.ts" => CommitPageData);
    export!("CommitLine.ts" => CommitLine);
    export!("DailyCount.ts" => DailyCount);
    export!("Pagination.ts" => Pagination);
    export!("GlobalCommitsData.ts" => GlobalCommitsData);
    export!("GlobalCommitLine.ts" => GlobalCommitLine);
    export!("CreatedProject.ts" => CreatedProject);
    export!("ProjectInfo.ts" => ProjectInfo);
    // SPEC-008: a project's typed source (`local` | `github`).
    export!("ProjectSource.ts" => ProjectSource);
    export!("SnapshotDetail.ts" => SnapshotDetail);
    export!("ProjectDoc.ts" => ProjectDoc);
    // SPEC-023: a scan's acceptance (202, detached job) replaces
    // `ScanOutcome` (issue of the synchronous scan, no consumer left).
    export!("ScanAccepted.ts" => ScanAccepted);
    export!("ScanAllOutcome.ts" => ScanAllOutcome);
    export!("Settings.ts" => Settings);
    // SPEC-014: Storage view (mirrors, tmp, purges) + GitHub estimate.
    export!("StorageView.ts" => StorageView);
    export!("StorageMirror.ts" => StorageMirror);
    export!("StoragePurge.ts" => StoragePurge);
    export!("GithubRepoInfo.ts" => GithubRepoInfo);
    // SPEC-021: repo selector (page of `/api/github/repos`) and
    // directory listing (`/api/fs/list`).
    export!("GithubRepoPage.ts" => GithubRepoPage);
    export!("GithubRepoSummary.ts" => GithubRepoSummary);
    export!("DirListing.ts" => DirListing);
    export!("DirEntryDto.ts" => DirEntryDto);
    // SPEC-009: GitHub auth — device flow display (user_code + link,
    // NEVER a token nor a device_code in these DTOs) and boolean state.
    export!("DeviceFlowStart.ts" => DeviceFlowStart);
    export!("DeviceFlowPoll.ts" => DeviceFlowPoll);
    export!("DeviceFlowStatus.ts" => DeviceFlowStatus);
    export!("GithubAuthStatus.ts" => GithubAuthStatus);
    // `serde_json::Value` (feature `serde-json-impl`): referenced by
    // `Settings.values`, ts-rs names it `JsonValue` and expects it in
    // `serde_json/JsonValue.ts` (the `./serde_json/JsonValue` import of
    // Settings.ts). Without this write, the generated directory is not
    // reproducible from zero — SPEC-006 had to complete the file
    // by hand for the UI to compile.
    export!("serde_json/JsonValue.ts" => serde_json::Value);
    // nexus-core DTOs embedded in the responses (snapshot detail). The
    // core types keep their exact name so the ts-rs imports follow.
    export!("Snapshot.ts" => nexus_core::Snapshot);
    export!("Commit.ts" => nexus_core::Commit);
    export!("Roadmap.ts" => nexus_core::Roadmap);
    export!("DailyActivity.ts" => nexus_core::DailyActivity);
    export!("RoadmapSection.ts" => nexus_core::RoadmapSection);
}
