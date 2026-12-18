//! SPEC-003 integration: small throwaway git repos (tempdir, no
//! network, all dates injected), exact expected counts.

mod common;

use chrono::DateTime;
use common::{
    add_index_symlink, commit_all, commit_index, commit_rebased, day, git, head_hash, init_repo,
    paris, scan, scan_expect_err, utc, window, write,
};
use nexus_core::{Glob, ProjectConfig, ScanError};

/// LOC stock files: missing final newline, empty file, CRLF,
/// binary counted as is; code/tests split on the globs.
#[test]
fn loc_stock_exact_counts_and_code_test_split() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "src/main.rs", b"fn a() {}\nfn b() {}\n"); // 2
    write(repo, "src/lib_no_nl.rs", b"x\ny"); // 1: no final \n
    write(repo, "empty.txt", b""); // 0
    write(repo, "crlf.rs", b"a\r\nb\r\n"); // 2
    write(repo, "data.bin", b"AB\nCD\x00"); // binary: 1 \n byte
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    let config = ProjectConfig::with_defaults();
    let config = ProjectConfig {
        tests_globs: Vec::new(), // everything classified code
        ..config
    };
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(result.total_lines, 6, "2+1+0+2+1");
    assert_eq!(result.code_lines, 6);
    assert_eq!(result.test_lines, 0);

    // Root commit: --root makes it count; the binary contributes 0/0 to
    // the flow but counts in files_changed. NB: git numstat counts the
    // last line without a final \n as a whole line (unlike wc -l) →
    // 2+2+0+2+0 = 6 added.
    assert_eq!(result.days.len(), 1);
    assert_eq!(result.days[0].commit_count, 1);
    assert_eq!(
        result.days[0].added, 6,
        "binary = 0/0, no final \\n = whole line"
    );
    assert_eq!(result.days[0].deleted, 0);
    assert_eq!(result.commits.len(), 1);
    assert_eq!(result.commits[0].files_changed, 5, "5 tracked files");
    assert_eq!(result.commits[0].hash, head_hash(repo));

    // Same repo, default tests globs: the *_test.* switch to the tests
    // side.
    write(repo, "tests/utils_test.ts", b"l\nl\n"); // 2
    let config = ProjectConfig::with_defaults();
    commit_all(repo, "add tests", "2026-01-06T10:00:00+01:00");
    let result = scan(repo, &config, &window(day(2026, 1, 6), day(2026, 1, 6)));
    assert_eq!(result.total_lines, 8, "6 + 2");
    assert_eq!(result.test_lines, 2);
    assert_eq!(result.code_lines, 6);
    // Tests commit: testAdded/testDeleted/testCommits.
    assert_eq!(result.days[0].test_added, 2);
    assert_eq!(result.days[0].test_commits, 1);
    assert_eq!(result.days[0].added, 2);
}

/// Blacklist: filtered files leave the LOC stock AND the numstat sums;
/// `dist/` and `dist/**` are equivalent (spec case). Patterns with
/// `/` stay anchored at both ends; `**/*.md` serves as the nested
/// witness (SPEC-025: a pattern without `/` such as `*.md` would now
/// filter at any depth — the parity gap #1 itself remains accepted on
/// the legacy oracle side).
#[test]
fn blacklist_filters_loc_and_numstat_trailing_slash_vs_doublestar() {
    for pattern in ["dist/", "dist/**"] {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        init_repo(repo);
        write(repo, "keep.rs", b"a\nb\n"); // 2
        write(repo, "dist/gen.js", b"1\n2\n3\n"); // 3 (blacklisted)
        write(repo, "docs/a.md", b"# doc\n"); // 1
        commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

        let config = ProjectConfig {
            blacklist_globs: vec![pattern.to_string(), "**/*.md".to_string()],
            ..ProjectConfig::with_defaults()
        };
        let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
        assert_eq!(result.total_lines, 2, "pattern {pattern}: keep.rs only");
        assert_eq!(
            result.days[0].added, 2,
            "flow after blacklist, pattern {pattern}"
        );
        assert_eq!(result.days[0].commit_count, 1);
        assert_eq!(result.commits[0].files_changed, 1);
    }
}

/// A commit touching only a blacklisted file: files_changed = 0 but it
/// still counts in commits (settled spec case).
#[test]
fn commit_only_blacklisted_files_still_counts_as_commit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "keep.rs", b"a\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");
    write(repo, "dist/gen.js", b"1\n2\n3\n");
    commit_all(repo, "only generated", "2026-01-06T10:00:00+01:00");

    let config = ProjectConfig {
        blacklist_globs: vec!["dist/".to_string()],
        ..ProjectConfig::with_defaults()
    };
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 6)));
    assert_eq!(result.commits.len(), 2);
    // Git order: newest to oldest.
    assert_eq!(result.commits[0].message, "only generated");
    assert_eq!(result.commits[0].files_changed, 0);
    assert_eq!(result.commits[0].additions, 0);
    assert_eq!(result.commits[1].files_changed, 1);
    // Days: chronological from first_day.
    assert_eq!(result.days.len(), 2);
    assert_eq!(result.days[0].date, "2026-01-05");
    assert_eq!(result.days[0].added, 1);
    assert_eq!(result.days[0].commit_count, 1);
    assert_eq!(result.days[1].date, "2026-01-06");
    assert_eq!(
        result.days[1].commit_count, 1,
        "100 % filtered commit: still counted"
    );
    assert_eq!(result.days[1].added, 0);
}

/// All the rename forms of the SPEC-003 table, on a real repo.
#[test]
fn rename_numstat_forms_resolve_to_new_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "dir/sub/f.txt", b"a\nb\nc\n"); // pure rename (0/0)
    write(repo, "other/g.txt", b"l1\nl2\nl3\n"); // rename + edit
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    // dir/sub/f.txt → dir/f.txt: braces form with an empty right side
    // (`dir/{sub => }/f.txt` → path dir/f.txt).
    git(repo, &["mv", "dir/sub/f.txt", "dir/f.txt"], &[]);
    // other/g.txt → toto.txt with +1 line: standard braces form.
    write(repo, "other/g.txt", b"l1\nl2\nl3\nl4\n");
    git(repo, &["mv", "other/g.txt", "toto.txt"], &[]);
    commit_all(repo, "renames", "2026-01-06T10:00:00+01:00");

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 6), day(2026, 1, 6)));
    assert_eq!(result.commits.len(), 1);
    let commit = &result.commits[0];
    assert_eq!(commit.additions, 1, "pure rename 0/0 + edit +1/−0");
    assert_eq!(commit.deletions, 0);
    assert_eq!(commit.files_changed, 2);
    assert_eq!(commit.date, "2026-01-06T10:00:00+01:00");

    // Stock: no file disappeared, 3+4 = 7 lines.
    assert_eq!(result.total_lines, 7);
}

/// Binary: numstat `-\t-\t` → 0/0 but files_changed counts it; the LOC
/// stock counts its \n bytes as is.
#[test]
fn binary_file_zero_delta_but_counted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "app.bin", b"\x00\x01\x02\nDATA\n\x00");
    commit_all(repo, "binary", "2026-01-05T10:00:00+01:00");

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(result.total_lines, 2, "the 2 bytes 0x0A of the binary");
    assert_eq!(result.days[0].added, 0);
    assert_eq!(result.commits[0].additions, 0);
    assert_eq!(result.commits[0].deletions, 0);
    assert_eq!(result.commits[0].files_changed, 1);
}

/// Merge excluded (`--no-merges`), root commit included (`--root`).
#[test]
fn merge_commits_excluded_and_root_included() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "base.txt", b"1\n");
    let c1 = commit_all(repo, "root", "2026-01-05T10:00:00+01:00");
    git(repo, &["checkout", "-q", "-b", "feat"], &[]);
    write(repo, "feat.txt", b"f\n");
    let c2 = commit_all(repo, "feat", "2026-01-06T10:00:00+01:00");
    git(repo, &["checkout", "-q", "main"], &[]);
    write(repo, "main.txt", b"m\n");
    let c3 = commit_all(repo, "main", "2026-01-07T10:00:00+01:00");
    // Merge within the window (injected dates): excluded by --no-merges.
    git(
        repo,
        &["merge", "-q", "--no-ff", "-m", "merge", "feat"],
        &[
            ("GIT_AUTHOR_DATE", "2026-01-07T12:00:00+01:00"),
            ("GIT_COMMITTER_DATE", "2026-01-07T12:00:00+01:00"),
        ],
    );
    let merge_hash = head_hash(repo);

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 7)));
    assert_eq!(result.commits.len(), 3, "merge excluded even in the window");
    assert_eq!(result.head_hash, merge_hash);
    assert_ne!(result.head_hash, c1);
    // Git order: c3, c2, c1.
    assert_eq!(result.commits[0].hash, c3);
    assert_eq!(result.commits[1].hash, c2);
    assert_eq!(result.commits[2].hash, c1);
    assert_eq!(result.commits[2].files_changed, 1);

    let counts: Vec<u32> = result.days.iter().map(|d| d.commit_count).collect();
    assert_eq!(counts, [1, 1, 1], "merge day: no commit counted");
    assert_eq!(result.days[2].date, "2026-01-07");
}

/// Rebased and cherry-picked: the counted day is the author date's one.
#[test]
fn rebased_and_cherry_picked_commit_count_on_author_date() {
    // Rebased: written on the 6th, rebased on the 20th.
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "a.txt", b"1\n");
    commit_all(repo, "root", "2026-01-05T10:00:00+01:00");
    write(repo, "b.txt", b"2\n");
    let rebased = commit_rebased(
        repo,
        "rebased",
        "2026-01-06T10:00:00+01:00",
        "2026-01-20T10:00:00+01:00",
    );

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 20)));
    let counts: Vec<(String, u32)> = result
        .days
        .iter()
        .filter(|d| {
            ["2026-01-05", "2026-01-06", "2026-01-07", "2026-01-20"].contains(&d.date.as_str())
        })
        .map(|d| (d.date.clone(), d.commit_count))
        .collect();
    assert_eq!(
        counts,
        [
            ("2026-01-05".to_string(), 1),
            ("2026-01-06".to_string(), 1),
            ("2026-01-07".to_string(), 0),
            ("2026-01-20".to_string(), 0),
        ],
        "the rebased one stays on its author's day"
    );
    assert_eq!(result.commits.len(), 2);
    assert_eq!(result.commits[0].hash, rebased);
    assert_eq!(result.commits[0].date, "2026-01-06T10:00:00+01:00");

    // Cherry-pick: created on the 7th, applied on the 21st — same
    // verdict.
    let dir2 = tempfile::tempdir().expect("tempdir");
    let repo2 = dir2.path();
    init_repo(repo2);
    write(repo2, "a.txt", b"1\n");
    commit_all(repo2, "root", "2026-01-05T10:00:00+01:00");
    write(repo2, "b.txt", b"2\n");
    commit_rebased(
        repo2,
        "picked",
        "2026-01-07T10:00:00+01:00",
        "2026-01-21T10:00:00+01:00",
    );
    let result = scan(repo2, &config, &window(day(2026, 1, 5), day(2026, 1, 21)));
    let day7 = result
        .days
        .iter()
        .find(|d| d.date == "2026-01-07")
        .expect("day 07");
    assert_eq!(day7.commit_count, 1);
    let day21 = result
        .days
        .iter()
        .find(|d| d.date == "2026-01-21")
        .expect("day 21");
    assert_eq!(day21.commit_count, 0);
}

/// Day bounds in the project's timezone: the same commit changes day
/// between Europe/Paris and UTC — and the window follows.
#[test]
fn window_and_day_follow_project_timezone() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    // 23:30 UTC = 00:30 Paris the next day.
    write(repo, "a.txt", b"1\n");
    commit_all(repo, "late", "2026-01-05T23:30:00+00:00");

    let paris_config = ProjectConfig {
        timezone: paris(),
        ..ProjectConfig::with_defaults()
    };
    let result = scan(
        repo,
        &paris_config,
        &window(day(2026, 1, 6), day(2026, 1, 6)),
    );
    assert_eq!(result.days[0].date, "2026-01-06");
    assert_eq!(result.days[0].commit_count, 1);

    let result = scan(
        repo,
        &paris_config,
        &window(day(2026, 1, 5), day(2026, 1, 5)),
    );
    assert_eq!(
        result.days[0].commit_count, 0,
        "in Paris, the commit is already the 6th"
    );
    assert_eq!(result.commits.len(), 0);

    let utc_config = ProjectConfig {
        timezone: utc(),
        ..ProjectConfig::with_defaults()
    };
    let result = scan(repo, &utc_config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(
        result.days[0].commit_count, 1,
        "in UTC, the commit is the 5th"
    );
}

/// Submodule: gitlink excluded from the LOC stock; its numstat delta
/// (1/0) remains a file of the parent commit (oracle behavior verified
/// on a fixture).
#[test]
fn submodule_gitlink_excluded_from_loc() {
    let child_dir = tempfile::tempdir().expect("tempdir");
    let child = child_dir.path();
    init_repo(child);
    write(child, "c.txt", b"c\n");
    commit_all(child, "child init", "2026-01-04T10:00:00+01:00");

    let parent_dir = tempfile::tempdir().expect("tempdir");
    let parent = parent_dir.path();
    init_repo(parent);
    write(parent, "p.txt", b"p\n");
    commit_all(parent, "parent init", "2026-01-05T10:00:00+01:00");
    let child_path = child.to_string_lossy().to_string();
    git(
        parent,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &child_path,
            "child",
        ],
        &[],
    );
    commit_all(parent, "add submodule", "2026-01-06T10:00:00+01:00");

    let config = ProjectConfig::with_defaults();
    let result = scan(parent, &config, &window(day(2026, 1, 5), day(2026, 1, 6)));
    // Stock: p.txt (1) + .gitmodules (3). The `child` gitlink is
    // excluded: child/c.txt is never read.
    assert_eq!(result.total_lines, 4);
    assert_eq!(result.code_lines, 4, "default tests globs: nothing matches");
    // Flow of the add commit: .gitmodules +3, gitlink +1 (oracle).
    assert_eq!(result.days[1].added, 4);
    assert_eq!(result.commits[0].files_changed, 2);
    assert_eq!(result.warnings.len(), 0);
}

/// Tracked file deleted from the worktree: excluded from the list
/// (A − D).
#[test]
fn deleted_from_worktree_excluded_from_stock() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "a.txt", b"1\n2\n3\n");
    write(repo, "b.txt", b"1\n2\n3\n4\n5\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");
    std::fs::remove_file(repo.join("b.txt")).expect("rm b.txt");

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(
        result.total_lines, 3,
        "b.txt leaves (index without worktree)"
    );
    assert_eq!(result.warnings.len(), 0);
}

/// Untracked files ignored (`ls-files` = index only).
#[test]
fn untracked_files_are_ignored() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "a.txt", b"1\n2\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");
    write(repo, "untracked.txt", b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n");

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(result.total_lines, 2);
}

/// Empty repo: no readable HEAD → "no commits" error (settled case).
#[test]
fn empty_repository_fails_with_no_head() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    let config = ProjectConfig::with_defaults();
    match scan_expect_err(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5))) {
        ScanError::NoHead => {}
        other => panic!("expected NoHead, got {other:?}"),
    }
}

/// File vanished between listing and reading: 0 lines + warning.
#[test]
fn vanished_file_is_zero_lines_with_warning() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "a.txt", b"1\n2\n");
    write(repo, "b.txt", b"1\n2\n3\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    // Simulates the race: listing then disappearance before counting.
    let staged = nexus_core::git::ls_files_staged(repo).expect("ls-files");
    let paths: Vec<String> = staged.entries.into_iter().map(|e| e.path).collect();
    assert_eq!(paths.len(), 2);
    std::fs::remove_file(repo.join("b.txt")).expect("rm b.txt");

    let counted = nexus_core::loc::count_files(repo, &paths);
    assert_eq!(
        counted.counts,
        vec![("a.txt".to_string(), 2), ("b.txt".to_string(), 0),]
    );
    assert_eq!(counted.warnings.len(), 1);
    assert!(
        counted.warnings[0].contains("b.txt"),
        "{}",
        counted.warnings[0]
    );
}

/// Roadmaps: tasks before the first section ignored, empty sections
/// absent, `- [X]` ignored, raw mode, blacklist with no effect on the
/// parse.
#[test]
fn roadmap_parsing_end_to_end() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(
        repo,
        "ROADMAP.md",
        b"# Plan\n\
          - [ ] before section (ignored)\n\
          \n\
          ## Dev\n\
          - [x] done\n\
          - [ ] to do\n\
          - [X] ignored (uppercase)\n\
          \n\
          ## Empty\n\
          \n\
          ## Docs\n\
          - [x] doc1\n\
          - [x] doc2\n\
          - [ ] doc3\n",
    );
    write(repo, "NOTES.md", b"# Notes\nno checkbox here\n");
    write(repo, "code.rs", b"x\n");
    commit_all(repo, "roadmaps", "2026-01-05T10:00:00+01:00");

    let config = ProjectConfig {
        roadmap_globs: vec!["*.md".to_string()],
        blacklist_globs: vec!["*.md".to_string()], // blacklist != roadmap
        ..ProjectConfig::with_defaults()
    };
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(result.total_lines, 1, "*.md blacklisted from the LOC");
    assert_eq!(result.roadmaps.len(), 2, "but still parsed");

    let roadmap = result
        .roadmaps
        .iter()
        .find(|r| r.file == "ROADMAP.md")
        .expect("ROADMAP.md parsed");
    assert_eq!(roadmap.sections.len(), 2, "the Empty section disappears");
    assert_eq!(roadmap.sections[0].title, "Dev");
    assert_eq!(roadmap.sections[0].done, 1);
    assert_eq!(roadmap.sections[0].todo, 1);
    assert_eq!(roadmap.sections[1].title, "Docs");
    assert_eq!(roadmap.sections[1].done, 2);
    assert_eq!(roadmap.sections[1].todo, 1);
    assert_eq!(
        roadmap.percent, 60,
        "3/5: the task before the section does not count in the total"
    );
    assert_eq!(roadmap.raw, None);

    let raw = result
        .roadmaps
        .iter()
        .find(|r| r.file == "NOTES.md")
        .expect("NOTES.md parsed");
    assert_eq!(raw.percent, 0);
    assert_eq!(raw.sections.len(), 0);
    assert_eq!(raw.raw.as_deref(), Some("# Notes\nno checkbox here\n"));
}

/// Non-ASCII path quoted by git: unescaped before glob matching.
#[test]
fn quoted_non_ascii_paths_are_unescaped_for_globs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "sp éé.md", "# quoted doc\n".as_bytes());
    write(repo, "keep.rs", b"a\n");
    commit_all(repo, "quoted", "2026-01-05T10:00:00+01:00");

    let config = ProjectConfig {
        blacklist_globs: vec!["*.md".to_string()],
        ..ProjectConfig::with_defaults()
    };
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(
        result.total_lines, 1,
        "the quoted .md is indeed blacklisted"
    );
    assert_eq!(result.days[0].added, 1);

    // Deletion of the quoted path: the unescaped numstat matches the
    // blacklist → deleted stays at 0.
    std::fs::remove_file(repo.join("sp éé.md")).expect("rm");
    commit_all(repo, "remove quoted", "2026-01-06T10:00:00+01:00");
    let result = scan(repo, &config, &window(day(2026, 1, 6), day(2026, 1, 6)));
    assert_eq!(result.days[0].deleted, 0);
    assert_eq!(result.commits[0].deletions, 0);
    assert_eq!(result.commits[0].files_changed, 0);
}

/// The scan's head_hash is indeed the current HEAD (detached or not).
#[test]
fn head_hash_follows_checked_out_head() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "a.txt", b"1\n");
    let c1 = commit_all(repo, "c1", "2026-01-05T10:00:00+01:00");
    write(repo, "b.txt", b"2\n");
    let c2 = commit_all(repo, "c2", "2026-01-06T10:00:00+01:00");

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 6)));
    assert_eq!(result.head_hash, c2);

    // HEAD detached on c1: scanned as is (oracle = current HEAD).
    git(repo, &["checkout", "-q", "--detach", &c1], &[]);
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 6)));
    assert_eq!(result.head_hash, c1);
}

/// Extension-less files matched by the default tests globs (`tests/`,
/// `test/` directories) and the `*_test.*` case.
#[test]
fn default_test_globs_classify_paths() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "tests/integration.rs", b"a\nb\n"); // 2
    write(repo, "src/test/helper.rs", b"c\n"); // 1
    write(repo, "src/app.test.ts", b"d\ne\nf\n"); // 3
    write(repo, "src/app.spec.js", b"g\n"); // 1
    write(repo, "src/app_test.rs", b"h\ni\n"); // 2
    write(repo, "src/main.rs", b"x\ny\nz\n"); // 3
    commit_all(repo, "tests", "2026-01-05T10:00:00+01:00");

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(result.test_lines, 9, "2+1+3+1+2");
    assert_eq!(result.code_lines, 3);
    assert_eq!(result.total_lines, 12);
    assert_eq!(result.days[0].test_added, 9);
    assert_eq!(result.days[0].test_commits, 1);
    assert_eq!(result.commits[0].additions, 12);
}

/// Public `Glob`: anchoring and `dist/` vs `dist/**` equivalence (spec
/// case).
#[test]
fn glob_engine_anchored_and_trailing_slash() {
    let glob = Glob::new("dist/");
    assert!(glob.is_match("dist/x.js"));
    assert!(glob.is_match("dist/a/b.js"));
    assert!(!glob.is_match("dist"));
    let glob = Glob::new("dist/**");
    assert!(glob.is_match("dist/x.js"));
    assert!(!glob.is_match("dist"));
    let glob = Glob::new("*.ts");
    assert!(glob.is_match("b.ts"));
    // SPEC-025: `*.ts` without `/` is prefixed `**/` (matches at any
    // depth); the both-ends anchoring only concerns patterns with `/`.
    assert!(glob.is_match("a/b.ts"));
    assert!(!glob.is_match("b.tsx"));
    let glob = Glob::new("src/*.ts");
    assert!(glob.is_match("src/b.ts"));
    assert!(!glob.is_match("a/src/b.ts"), "both-ends anchoring");
}

/// Reversed window: rejected before any git call.
#[test]
fn reversed_window_is_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "a.txt", b"1\n");
    commit_all(repo, "c", "2026-01-05T10:00:00+01:00");
    let config = ProjectConfig::with_defaults();
    match scan_expect_err(repo, &config, &window(day(2026, 1, 6), day(2026, 1, 5))) {
        ScanError::InvalidWindow => {}
        other => panic!("expected InvalidWindow, got {other:?}"),
    }
}

/// One single engine for blacklist, tests and roadmap: the same GlobSet
/// object serves the three lists (verified by a path matching two
/// roles).
#[test]
fn single_glob_engine_serves_all_lists() {
    let pattern = "**/helpers/**".to_string();
    let set = nexus_core::GlobSet::new(&[pattern.clone(), "extra/**".to_string()]);
    assert!(set.is_match("src/helpers/util.rs"));
    assert!(set.is_match("extra/x"));
    assert!(!set.is_match("src/other.rs"));
    assert_eq!(Glob::new(&pattern), Glob::new("**/helpers/**"));
}

// ---------------------------------------------------------------------------
// SPEC-025 — a pattern without `/` matches anywhere: configs imported
// from the old app (unanchored globs) get a true code/tests split back.
// ---------------------------------------------------------------------------

/// The `tests_globs` list imported EXACTLY from the old app (15 legacy
/// projects, base review of 2026-12-10) — unanchored.
fn imported_unanchored_tests_globs() -> Vec<String> {
    [
        "*.test.*",
        "*.spec.*",
        "*_test.*",
        "**/test_*",
        "**/__tests__/**",
        "__tests__/**",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// SPEC-025 — the end-to-end observed default (the real case in
/// miniature): a fixture repo with `apps/x/src/app_test.ts` (nested)
/// scanned with the exact unanchored imported config produces
/// `tests > 0` and `code + tests = total` — before the rule: 0 tests.
/// Red on the old code.
#[test]
fn imported_unanchored_config_counts_nested_tests() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "src/main.rs", b"fn a() {}\nfn b() {}\n"); // code 2
    write(repo, "apps/x/src/app_test.ts", b"t\nt\nt\nt\n"); // tests 4 (nested)
    write(repo, "app_test.ts", b"t\nt\n"); // tests 2 (root)
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    let config = ProjectConfig {
        tests_globs: imported_unanchored_tests_globs(),
        ..ProjectConfig::with_defaults()
    };
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert!(
        result.test_lines > 0,
        "before SPEC-025: 0 tests (root anchoring) — that is the default"
    );
    assert_eq!(result.test_lines, 6, "4 nested + 2 root");
    assert_eq!(result.code_lines, 2);
    assert_eq!(result.code_lines + result.test_lines, result.total_lines);
}

/// SPEC-025 — the split follows the FLOW: the same fixture sees
/// `test_added`/`test_deleted`/`test_commits` count the nested file
/// (after blacklist, SPEC-003 semantics unchanged).
#[test]
fn unanchored_config_split_sums_exactly() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "src/main.rs", b"fn a() {}\n"); // +1 code
    write(repo, "apps/x/src/app_test.ts", b"t1\nt2\n"); // +2 tests
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");
    write(repo, "apps/x/src/app_test.ts", b"t1\nt2\nt3\n"); // +1/−0 test
    write(repo, "apps/x/src/other_test.ts", b"u1\nu2\nu3\nu4\n"); // +4 tests
    commit_all(repo, "more tests", "2026-01-06T10:00:00+01:00");
    std::fs::remove_file(repo.join("apps/x/src/other_test.ts")).expect("rm");
    commit_all(repo, "drop other_test", "2026-01-07T10:00:00+01:00");

    let config = ProjectConfig {
        blacklist_globs: vec!["dist/".to_string()], // witness: nothing matches
        tests_globs: imported_unanchored_tests_globs(),
        ..ProjectConfig::with_defaults()
    };
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 7)));
    // Stock: main.rs (1) + app_test.ts (3) — other_test.ts, deleted from
    // the worktree, leaves the stock.
    assert_eq!(result.total_lines, 4);
    assert_eq!(result.test_lines, 3);
    assert_eq!(result.code_lines, 1);
    // Flow: day 1 = +3 (2 tests + 1 code); day 2 = +5 all tests;
    // day 3 = −4 all tests.
    assert_eq!(result.days[0].added, 3);
    assert_eq!(result.days[0].test_added, 2);
    assert_eq!(result.days[0].test_commits, 1);
    assert_eq!(result.days[1].added, 5);
    assert_eq!(result.days[1].test_added, 5);
    assert_eq!(result.days[1].test_commits, 1);
    assert_eq!(result.days[2].deleted, 4);
    assert_eq!(result.days[2].test_deleted, 4);
    assert_eq!(result.days[2].test_commits, 1);
}

/// SPEC-025 — non-regression of new projects: `with_defaults()`
/// (`DEFAULT_TESTS_GLOBS`, patterns already prefixed `**/…`) gives a
/// split UNCHANGED before/after the rule — the initial setting projects
/// stay correct.
#[test]
fn anchored_config_gives_identical_split() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "src/main.rs", b"c\nc\n"); // code 2
    write(repo, "tests/utils.ts", b"t\nt\nt\n"); // test 3 (**/tests/**, initial ** = 0)
    write(repo, "src/a/b.test.tsx", b"t\nt\nt\nt\n"); // test 4 (**/*.test.*)
    write(repo, "app_test.ts", b"t\nt\n"); // test 2 (**/*_test.* matches the root)
    write(repo, "src/lib.ts", b"c\n"); // code 1
    write(repo, "testing/helper.rs", b"c\n"); // code 1 (component ≠ tests/)
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    let result = scan(
        repo,
        &ProjectConfig::with_defaults(),
        &window(day(2026, 1, 5), day(2026, 1, 5)),
    );
    assert_eq!(
        result.test_lines, 9,
        "3+4+2 — identical before/after the rule"
    );
    assert_eq!(result.code_lines, 4, "2+1+1");
    assert_eq!(result.total_lines, 13);
}

/// SPEC-025 — the normalization lives in the compile constructor: a
/// pattern without `/` accepted at validation (SPEC-007, no 422) is
/// compiled the SAME for the scan — classified-test at validation is
/// classified-test at scan, on the same list. Catches a normalization
/// that would live only at scan time.
#[test]
fn globs_validate_and_scan_compile_the_same() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "apps/x/src/app_test.ts", b"t\nt\nt\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    // Validation (`Glob::compile` path, `validate_globs` SPEC-007):
    // every pattern of the imported list compiles without error and
    // classifies the nested file as a test.
    let list = imported_unanchored_tests_globs();
    let validated = list
        .iter()
        .map(|pattern| Glob::compile(pattern))
        .collect::<Result<Vec<_>, _>>()
        .expect("the imported list compiles entirely");
    let nested = "apps/x/src/app_test.ts";
    assert!(
        validated.iter().any(|glob| glob.is_match(nested)),
        "classified-test at validation"
    );
    // Scan (`GlobSet::new` path): same verdict on the same list.
    let config = ProjectConfig {
        tests_globs: list,
        ..ProjectConfig::with_defaults()
    };
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(result.test_lines, 3, "the scan classifies like validation");
    assert_eq!(result.code_lines, 0);
    // The refusal bears on the ENTERED pattern, before normalization
    // (SPEC-025): the 422 will quote what the user typed, not the
    // prefixed form.
    let error = Glob::compile("[a]*_test.*").expect_err("class refused");
    assert_eq!(error.pattern, "[a]*_test.*");
}

// ---------------------------------------------------------------------------
// SPEC-013 — progression: the three steps are reported in order
// (Files in batches, Log, Roadmap) and the file counter is honest.
// ---------------------------------------------------------------------------

#[test]
fn progress_reports_the_three_steps_in_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "src/main.rs", b"fn a() {}\n");
    write(repo, "ROADMAP.md", b"- [x] done\n- [ ] todo\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    let config = ProjectConfig::with_defaults();
    let steps = std::sync::Mutex::new(Vec::new());
    let now = DateTime::parse_from_rfc3339("2026-01-05T18:00:00+01:00").expect("fixed");
    let collector = |step: nexus_core::scan::ScanStep| {
        steps.lock().expect("steps").push(match step {
            nexus_core::ScanStep::Clone => "clone".to_string(),
            nexus_core::ScanStep::Files { done, total } => format!("files {done}/{total}"),
            nexus_core::ScanStep::Log => "log".to_string(),
            nexus_core::ScanStep::Roadmap => "roadmap".to_string(),
            nexus_core::ScanStep::Write => "write".to_string(),
        });
    };
    let progress: &(dyn Fn(nexus_core::scan::ScanStep) + Send + Sync) = &collector;
    let result = nexus_core::scan::scan_project_progress(
        repo,
        &config,
        &window(day(2026, 1, 5), day(2026, 1, 5)),
        now,
        Some(progress),
    )
    .expect("scan succeeds");
    let _ = result;

    let seen = steps.into_inner().expect("steps");
    assert!(
        seen.iter().any(|step| step.starts_with("files ")),
        "the files pass is reported: {seen:?}"
    );
    // The final counter = the number of counted files (2 tracked, the
    // LOC pass counts everything not blacklisted — the core defaults
    // have NO blacklist).
    let last_files = seen
        .iter()
        .rev()
        .find(|step| step.starts_with("files "))
        .expect("at least one files event");
    assert_eq!(last_files, "files 2/2", "exact final counter: {seen:?}");
    // Order: Files → Log → Roadmap (the roadmap is parsed, the step
    // reported).
    let log_position = seen
        .iter()
        .position(|step| step == "log")
        .expect("log reported");
    let roadmap_position = seen
        .iter()
        .position(|step| step == "roadmap")
        .expect("roadmap reported");
    assert!(
        seen.iter()
            .position(|step| step.starts_with("files"))
            .expect("files")
            < log_position
            && log_position < roadmap_position,
        "order Files → Log → Roadmap: {seen:?}"
    );
}

// ---------------------------------------------------------------------------
// SPEC-065 — local scans ignore symlinks (index mode 120000), exactly
// like the GitHub source; local reads are regular-file + size bounded.
// ---------------------------------------------------------------------------

/// Proof 1: `real.txt` (3 lines) + two 120000 entries on the same blob
/// → 3 lines, not 9. No warning (the index entry is filtered before any
/// read, like the remote source).
#[test]
fn symlink_entries_are_ignored_no_double_counting() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "real.txt", b"1\n2\n3\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");
    add_index_symlink(repo, "a.txt", "real.txt");
    add_index_symlink(repo, "b.txt", "real.txt");
    #[cfg(unix)]
    {
        // The legacy disk read would have followed these OS links.
        std::os::unix::fs::symlink("real.txt", repo.join("a.txt")).expect("symlink a");
        std::os::unix::fs::symlink("real.txt", repo.join("b.txt")).expect("symlink b");
    }
    commit_index(repo, "links", "2026-01-05T10:00:01+01:00");

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(result.total_lines, 3, "today: 9 (3 × real.txt)");
    assert_eq!(result.code_lines, 3);
    assert_eq!(result.test_lines, 0);
    assert!(
        result.warnings.is_empty(),
        "120000 entries stay silent: {:?}",
        result.warnings
    );
}

/// Proof 2 (core side): a `docs/link.txt` 120000 entry pointing at an
/// external 4-line file changes nothing — the target is never read, its
/// content appears nowhere in the result (the DB/cache/API assertions
/// live in `github_sources.rs`).
#[test]
fn external_canary_is_never_read_by_the_local_scan() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("outside tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "src/app.rs", b"fn a() {}\n"); // 1 line
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    let canary = outside.path().join("canary.txt");
    std::fs::write(&canary, b"CANARY-1\nCANARY-2\nCANARY-3\nCANARY-4\n").expect("canary");
    std::fs::create_dir_all(repo.join("docs")).expect("docs dir");
    add_index_symlink(
        repo,
        "docs/link.txt",
        canary.to_str().expect("utf8 canary path"),
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(&canary, repo.join("docs/link.txt")).expect("symlink");
    commit_index(repo, "canary link", "2026-01-05T10:00:01+01:00");

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(result.total_lines, 1, "the link adds nothing");
    assert!(result.roadmaps.is_empty());
    let serialized = serde_json::to_string(&result).expect("serialize scan result");
    assert!(
        !serialized.contains("CANARY-"),
        "no trace of the canary in the scan result"
    );
}

/// Proof 4 (core side): a `ROADMAP.md` entry tracked as 120000 is
/// silently absent — no read, no warning (parity with the remote).
#[test]
fn roadmap_entry_mode_120000_is_silently_ignored() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("outside tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "src/app.rs", b"x\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    let canary = outside.path().join("roadmap-outside.md");
    std::fs::write(&canary, b"- [x] CANARY-1\n- [ ] CANARY-2\n- [x] CANARY-3\n").expect("canary");
    add_index_symlink(
        repo,
        "ROADMAP.md",
        canary.to_str().expect("utf8 canary path"),
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(&canary, repo.join("ROADMAP.md")).expect("symlink");
    commit_index(repo, "roadmap link", "2026-01-05T10:00:01+01:00");

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert!(result.roadmaps.is_empty(), "the 120000 roadmap is excluded");
    assert!(
        result.warnings.is_empty(),
        "index 120000 stays silent: {:?}",
        result.warnings
    );
    assert!(!serde_json::to_string(&result).unwrap().contains("CANARY"));
}

/// Proof 4 (core side): a `ROADMAP.md` tracked as 100644 but replaced on
/// disk by a symlink is refused by the regular-file guard — no roadmap,
/// the existing roadmap warning names the file.
#[cfg(unix)]
#[test]
fn roadmap_replaced_on_disk_by_a_symlink_is_ignored_with_warning() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("outside tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "src/app.rs", b"x\n");
    write(repo, "ROADMAP.md", b"- [x] one\n- [ ] two\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    let canary = outside.path().join("roadmap-outside.md");
    std::fs::write(&canary, b"- [x] CANARY-1\n- [ ] CANARY-2\n- [x] CANARY-3\n").expect("canary");
    std::fs::remove_file(repo.join("ROADMAP.md")).expect("rm ROADMAP.md");
    std::os::unix::fs::symlink(&canary, repo.join("ROADMAP.md")).expect("symlink");

    let config = ProjectConfig {
        roadmap_globs: vec!["ROADMAP.md".to_string()],
        ..ProjectConfig::with_defaults()
    };
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert!(
        result.roadmaps.is_empty(),
        "the external roadmap is not read"
    );
    assert!(
        result.warnings.iter().any(
            |warning| warning.contains("roadmap: unreadable file skipped")
                && warning.contains("ROADMAP.md")
        ),
        "nominative roadmap warning: {:?}",
        result.warnings
    );
    assert!(!serde_json::to_string(&result).unwrap().contains("CANARY"));
}

/// Proof 5: a tracked file replaced by a FIFO and another by a symlink to
/// `/dev/zero` → the scan TERMINATES (time guard) with 0 line and two
/// nominative warnings; neither path is opened.
#[cfg(unix)]
#[test]
fn fifo_and_dev_zero_replacements_are_skipped_and_the_scan_terminates() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "fifo.txt", b"1\n2\n");
    write(repo, "zero.txt", b"1\n2\n3\n");
    write(repo, "keep.txt", b"k\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    std::fs::remove_file(repo.join("fifo.txt")).expect("rm fifo.txt");
    let Ok(status) = std::process::Command::new("mkfifo")
        .arg(repo.join("fifo.txt"))
        .status()
    else {
        return; // no mkfifo on this Unix: skipped
    };
    if !status.success() {
        return; // mkfifo refused (restricted sandbox): skipped
    }
    if !std::path::Path::new("/dev/zero").exists() {
        return; // no /dev/zero: skipped (the FIFO covers the same path)
    }
    std::fs::remove_file(repo.join("zero.txt")).expect("rm zero.txt");
    std::os::unix::fs::symlink("/dev/zero", repo.join("zero.txt")).expect("symlink /dev/zero");

    let config = ProjectConfig::with_defaults();
    let started = std::time::Instant::now();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "the scan must terminate, not block on the FIFO/device"
    );
    assert_eq!(result.total_lines, 1, "keep.txt only");
    assert_eq!(result.warnings.len(), 2, "{:?}", result.warnings);
    assert!(
        result
            .warnings
            .iter()
            .any(|warning| warning.contains("not a regular file") && warning.contains("fifo.txt")),
        "{:?}",
        result.warnings
    );
    assert!(
        result
            .warnings
            .iter()
            .any(|warning| warning.contains("not a regular file") && warning.contains("zero.txt")),
        "{:?}",
        result.warnings
    );
}

/// Proof 6: a tracked directory replaced on disk by an external symlink.
/// `git ls-files --deleted` does not flag it (the link resolves), but the
/// ancestor guard refuses the tracked paths below it: 0 line, no external
/// read, no EISDIR.
#[cfg(unix)]
#[test]
fn tracked_directory_replaced_by_an_external_symlink_is_not_read() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("outside tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "docs/a.txt", b"a\nb\nc\n");
    write(repo, "keep.txt", b"k\n");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    let external = outside.path().join("external");
    std::fs::create_dir_all(&external).expect("external dir");
    std::fs::write(
        external.join("a.txt"),
        b"EXTERNAL-1\nEXTERNAL-2\nEXTERNAL-3\nEXTERNAL-4\n",
    )
    .expect("external a.txt");
    std::fs::remove_dir_all(repo.join("docs")).expect("rm docs");
    std::os::unix::fs::symlink(&external, repo.join("docs")).expect("symlink docs");

    // The audit's premise: git does NOT report the tracked files as
    // deleted (they resolve through the link).
    let deleted = nexus_core::git::ls_files_deleted(repo).expect("ls-files --deleted");
    assert!(
        deleted.entries.is_empty(),
        "git does not flag the replaced directory: {:?}",
        deleted.entries
    );

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(
        result.total_lines, 1,
        "keep.txt only: the external 4 lines are never read"
    );
    assert!(
        result
            .warnings
            .iter()
            .any(|warning| warning.contains("symlinked ancestor directory")
                && warning.contains("docs/a.txt")),
        "the skipped path is named: {:?}",
        result.warnings
    );
    assert!(
        !serde_json::to_string(&result)
            .unwrap()
            .contains("EXTERNAL-"),
        "no external content in the scan result"
    );
}

/// Proof 9: a sparse 257 MiB tracked file is ignored (warning, scan
/// continues); a file of exactly 256 MiB is accepted (inclusive bound).
#[test]
fn local_ceiling_ignores_257_mib_and_accepts_256_mib() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    init_repo(repo);
    write(repo, "keep.txt", b"k\n");
    write(repo, "big.bin", b"");
    write(repo, "exact.bin", b"");
    commit_all(repo, "init", "2026-01-05T10:00:00+01:00");

    let max = nexus_core::scan::DEFAULT_MAX_BLOB_BYTES;
    // Sparse files: `set_len` allocates no block, the ceiling is decided
    // by lstat (the 257 MiB one is never read).
    std::fs::OpenOptions::new()
        .write(true)
        .open(repo.join("big.bin"))
        .expect("open big.bin")
        .set_len(max + 1)
        .expect("set_len 257 MiB");
    std::fs::OpenOptions::new()
        .write(true)
        .open(repo.join("exact.bin"))
        .expect("open exact.bin")
        .set_len(max)
        .expect("set_len 256 MiB");

    let config = ProjectConfig::with_defaults();
    let result = scan(repo, &config, &window(day(2026, 1, 5), day(2026, 1, 5)));
    assert_eq!(result.total_lines, 1, "keep.txt only, the scan continues");
    assert_eq!(
        result.warnings,
        vec!["loc: file ignored (> 256 MiB): big.bin".to_string()],
        "only the 257 MiB file warns (the 256 MiB one is read)"
    );
}
