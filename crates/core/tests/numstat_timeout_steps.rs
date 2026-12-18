//! The behavioral discriminator: the `git log --numstat` pass on a repo
//! with MANY commits takes hundreds of milliseconds, while
//! ls-tree/cat-file stay under 20 ms — a cap at one third of the real
//! duration of the numstat pass therefore makes the remote source fail
//! PRECISELY AT THE LOG PASS, while the local source (passes under the
//! 10 s legacy) scans the SAME repo successfully.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use nexus_core::config::ProjectConfig;
use nexus_core::error::ScanError;
use nexus_core::scan::{ScanCaps, ScanStep, scan_objects_progress, scan_project_progress};
use nexus_core::sources::github::GithubError;

/// A work repo + its bare, grown IN STEPS (incremental fast-import)
/// until the numstat pass exceeds `min_duration` — the firing window of
/// the cap must exist on ANY machine (a very fast machine finishes 8000
/// commits in < 100 ms: commits are added until there is real work to
/// cut).
struct BigRepo {
    _keep: tempfile::TempDir,
    work: PathBuf,
    bare: PathBuf,
}

/// The measured duration of the numstat pass (full window), used to set
/// the cap at one third — never a machine-dependent hard-coded value.
struct BigRepoTimed {
    repo: BigRepo,
    numstat_duration: Duration,
}

fn big_repo(name: &str, min_numstat: Duration) -> BigRepoTimed {
    let keep = tempfile::tempdir().expect("tempdir");
    let work = keep.path().join(format!("{name}-work"));
    let bare = keep.path().join(format!("{name}-bare.git"));
    std::fs::create_dir_all(&work).expect("mkdir");
    run(&work, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(work.join("src")).expect("mkdir src");
    std::fs::write(work.join("src/f.ts"), "first line\n").expect("write");
    run(&work, &["add", "-A"]);
    run(&work, &["commit", "-q", "-m", "init"]);
    let paris = chrono_tz::Europe::Paris;
    let today = chrono::Utc::now().with_timezone(&paris).date_naive();

    let mut per_pass = 8000_usize;
    let mut total = 0_usize;
    let mut numstat_duration = Duration::ZERO;
    for _round in 0..5 {
        let mut stream = String::new();
        for i in 0..per_pass {
            let day = today - chrono::Duration::days(i64::try_from(i % 60).unwrap_or(0));
            let noon = day
                .and_hms_opt(12, 0, 0)
                .expect("noon")
                .and_local_timezone(paris)
                .single()
                .expect("paris noon")
                .timestamp();
            let message = format!("commit {}\n", total + i);
            let content = format!("line {}\ntwo\nthree\nfour\n", total + i);
            stream.push_str("commit refs/heads/main\n");
            stream.push_str(&format!(
                "committer Ada Lovelace <ada@example.com> {noon} +0100\n"
            ));
            stream.push_str(&format!("data {}\n{message}", message.len()));
            // The FIRST commit of the stream attaches to the existing
            // tip; the following ones chain within the stream (parent =
            // previous commit).
            if i == 0 {
                stream.push_str("from refs/heads/main^0\n");
            }
            stream.push_str("M 644 inline src/f.ts\n");
            stream.push_str(&format!("data {}\n{content}", content.len()));
        }
        import(&work, &stream);
        total += per_pass;
        std::fs::create_dir_all(bare.parent().expect("parent")).expect("mkdir bare");
        if bare.exists() {
            run(&work, &["push", "-q", &bare.to_string_lossy(), "main"]);
        } else {
            run(
                keep.path(),
                &[
                    "clone",
                    "-q",
                    "--mirror",
                    &work.to_string_lossy(),
                    &bare.to_string_lossy(),
                ],
            );
        }
        // Measure the numstat pass of the bare (full window).
        let tz = chrono_tz::Europe::Paris;
        let (since_iso, _) =
            nexus_core::metrics::day_bounds(today - chrono::Duration::days(60), tz);
        let (_, until_iso) = nexus_core::metrics::day_bounds(today, tz);
        let started = Instant::now();
        let out = nexus_core::git::log_numstat_at(
            &bare,
            "HEAD",
            &since_iso,
            &until_iso,
            Duration::from_secs(30),
        );
        assert!(out.is_ok(), "measurement numstat pass: {out:?}");
        numstat_duration = started.elapsed();
        if numstat_duration >= min_numstat {
            break;
        }
        per_pass *= 4;
        assert!(
            per_pass <= 512_000,
            "the machine is too fast even at 512k commits"
        );
    }
    BigRepoTimed {
        repo: BigRepo {
            _keep: keep,
            work,
            bare,
        },
        numstat_duration,
    }
}

fn run(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        // SPEC-033: explicit identity through env — the CI container has
        // no global git config (`git commit` would require
        // user.name/email).
        .env("GIT_AUTHOR_NAME", "nexus-test")
        .env("GIT_AUTHOR_EMAIL", "test@nexus.local")
        .env("GIT_COMMITTER_NAME", "nexus-test")
        .env("GIT_COMMITTER_EMAIL", "test@nexus.local")
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn import(work: &Path, stream: &str) {
    use std::io::Write;
    let mut child = Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(work)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "nexus-test")
        .env("GIT_AUTHOR_EMAIL", "test@nexus.local")
        .env("GIT_COMMITTER_NAME", "nexus-test")
        .env("GIT_COMMITTER_EMAIL", "test@nexus.local")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("fast-import");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(stream.as_bytes())
        .expect("write stream");
    let output = child.wait_with_output().expect("fast-import wait");
    assert!(
        output.status.success(),
        "fast-import failed: {} (first of the stream: {:?})",
        String::from_utf8_lossy(&output.stderr),
        stream.chars().take(80).collect::<String>()
    );
}

fn window() -> nexus_core::config::ScanWindow {
    use chrono_tz::Europe::Paris;
    let today = chrono::Utc::now().with_timezone(&Paris).date_naive();
    nexus_core::config::ScanWindow {
        first_day: today - chrono::Duration::days(60),
        last_day: today,
    }
}

fn config() -> ProjectConfig {
    let mut config = ProjectConfig::with_defaults();
    config.roadmap_globs = Vec::new();
    config
}

/// The numstat pass and `rev_list_roots` of a remote source run under
/// the caps' ceiling — never again the 10 s legacy; the local source
/// keeps `DEFAULT_TIMEOUT` (SPEC-003 oracle intact).
#[test]
fn numstat_pass_uses_the_scan_cap_not_the_legacy_10s() {
    let BigRepoTimed {
        repo,
        numstat_duration,
    } = big_repo("caps", Duration::from_millis(150));
    let config = config();
    let window = window();
    let now = chrono::Utc::now().fixed_offset();

    // (1) Deadline discriminator at the git level: the pass honors ITS
    // parameter. An ALREADY PAST deadline (ZERO) is a Timeout; the
    // default ceiling (10 s) lets the same pass succeed on the same
    // repo. Under the old code (hard-coded 10 s), no deadline passed as
    // an argument existed — that is the signature that changed.
    let (since_iso, _) = nexus_core::metrics::day_bounds(window.first_day, config.timezone);
    let (_, until_iso) = nexus_core::metrics::day_bounds(window.last_day, config.timezone);
    let out = nexus_core::git::log_numstat_at(
        &repo.bare,
        "HEAD",
        &since_iso,
        &until_iso,
        Duration::from_secs(10),
    );
    assert!(
        out.is_ok(),
        "numstat pass under the default ceiling: {:?}",
        out.err().map(|e| e.to_string())
    );
    let out =
        nexus_core::git::log_numstat_at(&repo.bare, "HEAD", &since_iso, &until_iso, Duration::ZERO);
    assert!(
        matches!(out, Err(nexus_core::git::GitError::Timeout { .. })),
        "zero deadline: the pass is killed by ITS parameter"
    );
    // rev_list_roots follows the same rule (silent failure: empty set).
    let roots = nexus_core::git::rev_list_roots(&repo.bare, "HEAD", Duration::from_secs(10));
    assert!(!roots.is_empty(), "roots under the default ceiling");
    let roots = nexus_core::git::rev_list_roots(&repo.bare, "HEAD", Duration::ZERO);
    assert!(roots.is_empty(), "zero deadline: no root read");

    // (2) Behavioral discriminator: a cap at ONE THIRD of the real
    // duration of the numstat pass kills the remote scan — at the LOG
    // pass (ls-tree/cat-file are milliseconds there, measured well
    // below). The SAME repo scanned LOCALLY (passes under the 10 s
    // legacy) succeeds: the SPEC-003 oracle is intact on disk.
    let cap = numstat_duration / 3;
    // Sanity: the ls-tree pass must be FAR below the cap — otherwise
    // the discriminator does not target the log pass.
    let started = Instant::now();
    nexus_core::git::ls_tree(&repo.bare, "HEAD", Duration::from_secs(10)).expect("ls-tree");
    let tree_time = started.elapsed();
    assert!(
        tree_time < cap,
        "cap at one third of numstat ({cap:?}) must stay above ls-tree ({tree_time:?})"
    );
    let caps = ScanCaps {
        max_blob_bytes: Some(256 * 1_048_576),
        max_files: 200_000,
        timeout: cap,
    };
    let remote = scan_objects_progress(&repo.bare, "HEAD", &config, &window, now, &caps, None);
    match remote {
        Err(ScanError::GitTimeout { step }) => {
            assert!(
                step == ScanStep::Log.label(),
                "the cap must kill AT THE LOG PASS (ls-tree/cat-file are far shorter): {step}"
            );
        }
        other => panic!("the short cap must kill the remote scan: {other:?}"),
    }
    let local = scan_project_progress(&repo.work, &config, &window, now, None);
    assert!(
        local.is_ok(),
        "the LOCAL source keeps DEFAULT_TIMEOUT: the same repo passes (SPEC-003 oracle) — {:?}",
        local.err().map(|e| e.to_string())
    );

    // (3) The default caps ceiling (300 s) lets the remote scan
    // finish — the 10 s legacy default can no longer happen (the same
    // scan failed under 10 s before SPEC-023 on this volume).
    let remote = scan_objects_progress(
        &repo.bare,
        "HEAD",
        &config,
        &window,
        now,
        &ScanCaps::default(),
        None,
    );
    assert!(
        remote.is_ok(),
        "remote scan under the default ceiling (300 s): {:?}",
        remote.err().map(|e| e.to_string())
    );
}

/// The production message names the step that was running and the
/// applied ceiling, in user language (no setting identifier, no git
/// command) — and the real failure of a pass carries the real step.
#[test]
fn timeout_error_names_the_real_step_and_the_real_delay() {
    // The vocabulary of the five steps (SPEC-023), as the screens
    // display it: clone/files/log/roadmap/write.
    let cases = [
        (ScanStep::Clone.label(), "Download repository"),
        (
            ScanStep::Files { done: 0, total: 0 }.label(),
            "Reading files",
        ),
        (ScanStep::Log.label(), "Reading history"),
        (ScanStep::Roadmap.label(), "Roadmaps"),
        (ScanStep::Write.label(), "Writing snapshots"),
    ];
    for (step_label, expected_prefix) in cases {
        let message = GithubError::Timeout(300, step_label).to_string();
        assert!(
            message.starts_with(&format!(
                "{expected_prefix} took longer than the 300 s scan limit."
            )),
            "the real step and the REAL delay open the message: {message}"
        );
        assert!(
            message.contains("Raise the limit in Settings → Advanced, or keep a local copy to scan faster next time."),
            "the remedy follows: {message}"
        );
        // No setting identifier, no git command name.
        assert!(!message.contains("github_scan_timeout_s"), "{message}");
        assert!(!message.contains("timeout_s"), "{message}");
        assert!(!message.contains("git log"), "{message}");
        assert!(!message.contains("git clone"), "{message}");
        // And the displayed delay is the one that REALLY killed the
        // process (here 300 s — the old message announced 300 s while
        // killing at 10 s).
        assert!(message.contains("the 300 s scan limit"), "{message}");
    }

    // The REAL failure of a remote pass carries the step that was
    // running: cap at one third of the real numstat duration (the
    // discriminator of the test above) → the LOG pass is named
    // precisely by the variant, and the message builds the actually
    // applied delay.
    let BigRepoTimed {
        repo,
        numstat_duration,
    } = big_repo("truth", Duration::from_millis(150));
    let config = config();
    let window = window();
    let now = chrono::Utc::now().fixed_offset();
    let cap = numstat_duration / 3;
    let caps = ScanCaps {
        max_blob_bytes: Some(256 * 1_048_576),
        max_files: 200_000,
        timeout: cap,
    };
    let error = scan_objects_progress(&repo.bare, "HEAD", &config, &window, now, &caps, None)
        .expect_err("the short cap kills the scan");
    let step = match &error {
        ScanError::GitTimeout { step } => *step,
        other => panic!("GitTimeout expected: {other:?}"),
    };
    assert_eq!(
        step,
        ScanStep::Log.label(),
        "the pass that was running (the numstat history) is named"
    );
    let delay_s = cap.as_secs().max(1);
    let message = GithubError::Timeout(delay_s, step).to_string();
    assert!(
        message.contains(&format!(
            "{step} took longer than the {delay_s} s scan limit."
        )),
        "the ANNOUNCED delay is the applied delay (the test's cap, 300 s by default): {message}"
    );
    assert!(
        !message.contains("git numstat") && !message.contains("rev-list"),
        "no git command name on screen: {message}"
    );
}
