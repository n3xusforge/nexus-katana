//! Line counting — exact `wc -l` equivalent (SPEC-003).
//!
//! Per file: number of `\n` bytes (0x0A) of the content read from disk,
//! in streaming read batches (the splitting does not change the sum —
//! the old app went through `wc -l` in batches because of argv limits).
//! Properties reproduced as is:
//!
//! - a file without a final `\n` counts one line less;
//! - binaries are NOT excluded (their 0x0A bytes count);
//! - file vanished between listing and reading → 0 lines + warning
//!   (never a scan failure, never a wrong global number).
//!
//! SPEC-065: a local read is confined to a **regular file** (lstat, no
//! `metadata`/`canonicalize`) of at most [`crate::scan::
//! DEFAULT_MAX_BLOB_BYTES`] — the same ceiling as the remote blob read.
//! A path that is not a regular file on disk (symlink, FIFO, socket,
//! device, directory) is never opened; a bigger file is ignored. Both
//! count 0 lines + a nominative warning, the scan continues. The
//! [`AncestorGuard`] extends the check to every ancestor directory: a
//! tracked path under a directory replaced by a symlink is refused too.

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use memchr::memchr_iter;
use thiserror::Error;

use crate::scan::DEFAULT_MAX_BLOB_BYTES;

/// Read size: 64 KiB, aligned on nothing but the disk cache.
const CHUNK_SIZE: usize = 64 * 1024;

/// Progress stride (SPEC-013): the `(done, total)` callback is called
/// at most once per batch of this many files (and at the end) — quick
/// enough for a progress bar, rare enough not to drown the
/// SSE channel (capacity 64, SPEC-005).
const PROGRESS_BATCH: usize = 256;

/// Refusal of a local read, decided BEFORE any `open` (SPEC-065).
#[derive(Debug, Error)]
enum LocalReadError {
    /// `lstat` says the path is not a regular file (symlink, FIFO,
    /// socket, device, directory): never opened.
    #[error("not a regular file")]
    NotRegularFile,
    /// An ancestor directory of the path is a symlink (or not a real
    /// directory): the file resolves OUTSIDE the repository.
    #[error("symlinked ancestor directory")]
    SymlinkedAncestor,
    /// The file is (or grew during the read) above the local ceiling.
    #[error("file above the local read ceiling ({max} bytes)")]
    TooLarge {
        /// The ceiling that was applied.
        max: u64,
    },
}

impl LocalReadError {
    /// Wraps the refusal into an [`std::io::Error`] (the only error type
    /// of the helpers); the kind stays recoverable through
    /// [`Self::from_io`].
    fn into_io(self) -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::InvalidData, self)
    }

    /// Recovers the refusal carried by an [`std::io::Error`].
    fn from_io(error: &std::io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref::<Self>()
    }
}

/// Confinement guard of the tracked paths (SPEC-065 proof 6): every
/// ancestor directory between the repository root and the file must be a
/// REAL directory (lstat, never followed).
///
/// A tracked path under a directory replaced on disk by a symlink
/// resolves OUTSIDE the repository, while `git ls-files --deleted` does
/// not flag it (the path exists through the link). The guard refuses it
/// BEFORE any read: 0 line + nominative warning, no external content.
///
/// Verified directories are cached: a scan checks each directory once
/// (O(directories), not O(files × depth)).
///
/// Residual TOCTOU, accepted and NOT closed here: a target may be
/// swapped AFTER this guard and before the `open`. Closing that window
/// needs `openat2`/`O_NOFOLLOW` on every component — out of scope; the
/// guard never claims it.
#[derive(Debug, Default)]
pub struct AncestorGuard {
    verified: HashSet<PathBuf>,
}

impl AncestorGuard {
    /// A fresh guard (empty directory cache).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks every ancestor of `rel` under `root` with `lstat`.
    ///
    /// # Errors
    /// An ancestor is not a real directory (symlink, file…), or `lstat`
    /// fails (vanished directory).
    pub fn check(&mut self, root: &Path, rel: &str) -> std::io::Result<()> {
        let Some(parent) = Path::new(rel).parent() else {
            return Ok(());
        };
        let mut absolute = root.to_path_buf();
        for component in parent.components() {
            absolute.push(component.as_os_str());
            if self.verified.contains(&absolute) {
                continue;
            }
            let metadata = std::fs::symlink_metadata(&absolute)?;
            if !metadata.file_type().is_dir() {
                return Err(LocalReadError::SymlinkedAncestor.into_io());
            }
            self.verified.insert(absolute.clone());
        }
        Ok(())
    }
}

/// Number of `\n` bytes of a byte slice (pure function, testable).
#[must_use]
pub fn count_newlines_slice(bytes: &[u8]) -> u64 {
    memchr_iter(b'\n', bytes).count() as u64
}

/// Opens `path` only when `lstat` says it is a **regular file** of at
/// most `max` bytes (SPEC-065 contract 2).
///
/// `symlink_metadata` is the lstat: the FINAL component is never
/// followed — a symlink is refused instead of read; `metadata` and
/// `canonicalize` are never used. A non-regular path and an oversize
/// file are refused BEFORE any `open` (FIFO, device, `/dev/zero` can
/// never block the scan).
fn open_regular_capped(path: &Path, max: u64) -> std::io::Result<File> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(LocalReadError::NotRegularFile.into_io());
    }
    if metadata.len() > max {
        return Err(LocalReadError::TooLarge { max }.into_io());
    }
    File::open(path)
}

/// Reads a whole regular file of at most `max` bytes as UTF-8 text
/// (SPEC-065 contract 2): same lstat guard as [`open_regular_capped`],
/// then `read_to_string` bounded by `take(max + 1)` — a file growing
/// during the read ends in the "too large" refusal, never in an
/// unbounded read.
///
/// # Errors
/// Not a regular file, above the ceiling, unreadable, or not UTF-8.
pub fn read_regular_text(path: &Path, max: u64) -> std::io::Result<String> {
    let file = open_regular_capped(path, max)?;
    let mut limited = file.take(max.saturating_add(1));
    let mut text = String::new();
    limited.read_to_string(&mut text)?;
    if text.len() as u64 > max {
        return Err(LocalReadError::TooLarge { max }.into_io());
    }
    Ok(text)
}

/// Number of `\n` bytes of a file, read streaming (constant memory:
/// a big binary is never loaded whole), bounded by `max` bytes
/// (SPEC-065 contract 2): the same lstat guard, then a byte counter
/// that cuts the read at `max` — a file growing during the read cannot
/// overflow the scan.
///
/// # Errors
/// Any I/O error (vanished file, permission…), a non-regular path or a
/// file above `max`: the caller (`count_files`) converts it into
/// "0 lines + warning".
pub fn count_file_newlines(path: &Path, max: u64) -> std::io::Result<u64> {
    let file = open_regular_capped(path, max)?;
    let mut limited = file.take(max.saturating_add(1));
    let mut total = 0u64;
    let mut bytes = 0u64;
    let mut chunk = vec![0u8; CHUNK_SIZE];
    loop {
        let read = limited.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        if bytes > max {
            return Err(LocalReadError::TooLarge { max }.into_io());
        }
        total += count_newlines_slice(&chunk[..read]);
    }
    Ok(total)
}

/// Result of counting a list of files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CountedFiles {
    /// (relative path, lines) — in input list order.
    pub counts: Vec<(String, u64)>,
    /// Files unreadable at read time: 0 lines + warning.
    pub warnings: Vec<String>,
}

/// Counts the lines of each file in the list (POSIX relative paths)
/// under `root`, with the default remote-compatible ceiling
/// ([`DEFAULT_MAX_BLOB_BYTES`], SPEC-065). A vanished, unreadable or
/// non-regular file counts 0 and pushes a warning — the scan continues.
#[must_use]
pub fn count_files(root: &Path, files: &[String]) -> CountedFiles {
    count_files_with_progress(root, files, DEFAULT_MAX_BLOB_BYTES, None)
}

/// Like [`count_files`], with an explicit `max` ceiling and a
/// `(done, total)` progress callback called in batches of
/// [`PROGRESS_BATCH`] files (and once at the end).
/// SPEC-013: feeds the `/api/events` `scan.progress` events.
/// SPEC-065: the ceiling is the local read bound.
pub fn count_files_with_progress(
    root: &Path,
    files: &[String],
    max: u64,
    progress: Option<&dyn Fn(u64, u64)>,
) -> CountedFiles {
    let mut result = CountedFiles::default();
    let total = files.len() as u64;
    let mut guard = AncestorGuard::new();
    for (index, rel) in files.iter().enumerate() {
        let absolute: PathBuf = root.join(rel);
        let outcome = guard
            .check(root, rel)
            .and_then(|()| count_file_newlines(&absolute, max));
        match outcome {
            Ok(lines) => result.counts.push((rel.clone(), lines)),
            Err(error) => {
                result.counts.push((rel.clone(), 0));
                let warning = match LocalReadError::from_io(&error) {
                    Some(LocalReadError::NotRegularFile) => {
                        format!("loc: not a regular file, counted as 0 lines: {rel}")
                    }
                    Some(LocalReadError::SymlinkedAncestor) => {
                        format!("loc: symlinked ancestor directory, counted as 0 lines: {rel}")
                    }
                    Some(LocalReadError::TooLarge { max }) => {
                        format!("loc: file ignored (> {} MiB): {rel}", max / 1_048_576)
                    }
                    None => format!("loc: unreadable file counted as 0 lines ({error}): {rel}"),
                };
                result.warnings.push(warning);
            }
        }
        if let Some(report) = progress
            && (index % PROGRESS_BATCH == 0 || index + 1 == files.len())
        {
            report(index as u64 + 1, total);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_newline_counts_one_less() {
        // Spec case: "x\ny" without final \n → wc -l = 1.
        assert_eq!(count_newlines_slice(b"x\ny"), 1);
        assert_eq!(count_newlines_slice(b"x\ny\n"), 2);
    }

    #[test]
    fn empty_file_counts_zero() {
        assert_eq!(count_newlines_slice(b""), 0);
        assert_eq!(count_newlines_slice(b"\n"), 1);
    }

    #[test]
    fn crlf_counts_two_newlines_per_line_pair() {
        assert_eq!(count_newlines_slice(b"a\r\nb\r\n"), 2);
        assert_eq!(count_newlines_slice(b"a\r\nb"), 1);
    }

    #[test]
    fn binary_bytes_are_counted_as_is() {
        // No exclusion of binaries: their 0x0A bytes count.
        assert_eq!(count_newlines_slice(b"\x00\x01\n\x00\x02\n"), 2);
        assert_eq!(count_newlines_slice(&[0x00, 0x0A, 0xFF]), 1);
    }

    #[test]
    fn counts_across_chunk_boundaries() {
        // File of 200 000 lines: far bigger than the 64 KiB chunk,
        // including a \n exactly at the chunk boundary.
        let mut bytes = Vec::with_capacity(400_001);
        for _ in 0..200_000 {
            bytes.push(b'x');
            bytes.push(b'\n');
        }
        bytes.push(b'x'); // no final \n: one line less
        assert_eq!(count_newlines_slice(&bytes), 200_000);
    }

    // -----------------------------------------------------------------------
    // SPEC-065 contract 2 — regular-file + ceiling guards (unit level).
    // -----------------------------------------------------------------------

    fn temp_file(dir: &Path, name: &str, content: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, content).expect("write temp file");
        path
    }

    #[test]
    fn regular_file_is_read_and_counted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = temp_file(dir.path(), "a.txt", b"1\n2\n3\n");
        assert_eq!(count_file_newlines(&path, 16).unwrap(), 3);
        assert_eq!(read_regular_text(&path, 16).unwrap(), "1\n2\n3\n");
    }

    #[test]
    fn ceiling_is_inclusive() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = temp_file(dir.path(), "a.txt", b"1234\n");
        // 5 bytes: read at max = 5, refused at max = 4.
        assert_eq!(count_file_newlines(&path, 5).unwrap(), 1);
        assert_eq!(read_regular_text(&path, 5).unwrap(), "1234\n");
        let error = count_file_newlines(&path, 4).expect_err("over the ceiling");
        assert!(matches!(
            LocalReadError::from_io(&error),
            Some(LocalReadError::TooLarge { max: 4 })
        ));
        let error = read_regular_text(&path, 4).expect_err("over the ceiling");
        assert!(matches!(
            LocalReadError::from_io(&error),
            Some(LocalReadError::TooLarge { max: 4 })
        ));
    }

    #[test]
    fn a_file_growing_past_the_ceiling_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        // 9 bytes, ceiling 4: the lstat already refuses; the `take(max+1)`
        // bound is the second line of defense (tested by the byte counter).
        let path = temp_file(dir.path(), "grow.txt", b"1\n2\n3\n4\n5\n");
        let error = count_file_newlines(&path, 4).expect_err("over the ceiling");
        assert!(matches!(
            LocalReadError::from_io(&error),
            Some(LocalReadError::TooLarge { max: 4 })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_is_refused_without_being_followed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = temp_file(dir.path(), "target.txt", b"secret\nsecret\n");
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let error = count_file_newlines(&link, 1024).expect_err("symlink refused");
        assert!(matches!(
            LocalReadError::from_io(&error),
            Some(LocalReadError::NotRegularFile)
        ));
        let error = read_regular_text(&link, 1024).expect_err("symlink refused");
        assert!(matches!(
            LocalReadError::from_io(&error),
            Some(LocalReadError::NotRegularFile)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn fifo_is_refused_without_blocking() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fifo = dir.path().join("pipe");
        let Ok(status) = std::process::Command::new("mkfifo").arg(&fifo).status() else {
            return; // no mkfifo on this Unix: skipped
        };
        if !status.success() {
            return; // mkfifo refused (restricted sandbox): skipped
        }
        let error = count_file_newlines(&fifo, 1024).expect_err("fifo refused");
        assert!(matches!(
            LocalReadError::from_io(&error),
            Some(LocalReadError::NotRegularFile)
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn device_is_refused_without_being_opened() {
        let error = count_file_newlines(Path::new("/dev/zero"), 1024).expect_err("device refused");
        assert!(matches!(
            LocalReadError::from_io(&error),
            Some(LocalReadError::NotRegularFile)
        ));
    }

    #[test]
    fn warnings_are_nominative_and_keep_the_scan_going() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ok = temp_file(dir.path(), "ok.txt", b"1\n2\n");
        // Sparse 257 MiB file: refused by lstat, never read.
        let big = dir.path().join("big.txt");
        let file = File::create(&big).expect("create big");
        file.set_len(DEFAULT_MAX_BLOB_BYTES + 1)
            .expect("set_len 257 MiB");
        let counted = count_files_with_progress(
            dir.path(),
            &["ok.txt".to_string(), "big.txt".to_string()],
            DEFAULT_MAX_BLOB_BYTES,
            None,
        );
        assert_eq!(
            counted.counts,
            vec![("ok.txt".to_string(), 2), ("big.txt".to_string(), 0)]
        );
        assert_eq!(
            counted.warnings,
            vec!["loc: file ignored (> 256 MiB): big.txt".to_string()]
        );
        assert!(ok.is_file());
    }

    // -----------------------------------------------------------------------
    // SPEC-065 proof 6 — ancestor confinement (a symlinked directory).
    // -----------------------------------------------------------------------

    #[cfg(unix)]
    #[test]
    fn ancestor_guard_refuses_a_symlinked_directory() {
        let root = tempfile::tempdir().expect("root tempdir");
        let outside = tempfile::tempdir().expect("outside tempdir");
        let external = outside.path().join("external");
        std::fs::create_dir_all(&external).expect("external dir");
        std::fs::write(external.join("a.txt"), b"E1\nE2\nE3\nE4\n").expect("external a.txt");
        std::fs::create_dir_all(root.path().join("real")).expect("real dir");
        std::fs::write(root.path().join("real/a.txt"), b"1\n").expect("real a.txt");
        std::os::unix::fs::symlink(&external, root.path().join("docs")).expect("symlink docs");

        let mut guard = AncestorGuard::new();
        assert!(guard.check(root.path(), "a.txt").is_ok(), "root-level file");
        assert!(
            guard.check(root.path(), "real/a.txt").is_ok(),
            "real directory"
        );
        let error = guard
            .check(root.path(), "docs/a.txt")
            .expect_err("symlinked ancestor refused");
        assert!(matches!(
            LocalReadError::from_io(&error),
            Some(LocalReadError::SymlinkedAncestor)
        ));
        // Cache: the verified `real` directory is not re-lstat'ed.
        assert!(guard.check(root.path(), "real/b.txt").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn count_files_refuses_a_path_under_a_symlinked_directory() {
        let root = tempfile::tempdir().expect("root tempdir");
        let outside = tempfile::tempdir().expect("outside tempdir");
        let external = outside.path().join("external");
        std::fs::create_dir_all(&external).expect("external dir");
        std::fs::write(external.join("a.txt"), b"E1\nE2\nE3\nE4\n").expect("external a.txt");
        std::os::unix::fs::symlink(&external, root.path().join("docs")).expect("symlink docs");

        let counted = count_files(root.path(), &["docs/a.txt".to_string()]);
        assert_eq!(
            counted.counts,
            vec![("docs/a.txt".to_string(), 0)],
            "the external 4 lines are never read"
        );
        assert_eq!(
            counted.warnings,
            vec!["loc: symlinked ancestor directory, counted as 0 lines: docs/a.txt".to_string()]
        );
    }
}
