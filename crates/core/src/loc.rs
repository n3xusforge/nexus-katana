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

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use memchr::memchr_iter;

/// Read size: 64 KiB, aligned on nothing but the disk cache.
const CHUNK_SIZE: usize = 64 * 1024;

/// Progress stride (SPEC-013): the `(done, total)` callback is called
/// at most once per batch of this many files (and at the end) — quick
/// enough for a progress bar, rare enough not to drown the
/// SSE channel (capacity 64, SPEC-005).
const PROGRESS_BATCH: usize = 256;

/// Number of `\n` bytes of a byte slice (pure function, testable).
#[must_use]
pub fn count_newlines_slice(bytes: &[u8]) -> u64 {
    memchr_iter(b'\n', bytes).count() as u64
}

/// Number of `\n` bytes of a file, read streaming (constant memory:
/// a big binary is never loaded whole).
///
/// # Errors
/// Any I/O error (vanished file, permission…) bubbles up:
/// the caller (`count_files`) converts it into "0 lines + warning".
pub fn count_file_newlines(path: &Path) -> std::io::Result<u64> {
    let mut file = File::open(path)?;
    let mut total = 0u64;
    let mut chunk = vec![0u8; CHUNK_SIZE];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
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
/// under `root`. A vanished or unreadable file counts 0 and pushes a
/// warning — the scan continues.
#[must_use]
pub fn count_files(root: &Path, files: &[String]) -> CountedFiles {
    count_files_with_progress(root, files, None)
}

/// Like [`count_files`], with a `(done, total)` progress callback
/// called in batches of [`PROGRESS_BATCH`] files (and once at the end).
/// SPEC-013: feeds the `/api/events` `scan.progress` events.
pub fn count_files_with_progress(
    root: &Path,
    files: &[String],
    progress: Option<&dyn Fn(u64, u64)>,
) -> CountedFiles {
    let mut result = CountedFiles::default();
    let total = files.len() as u64;
    for (index, rel) in files.iter().enumerate() {
        let absolute: PathBuf = root.join(rel);
        match count_file_newlines(&absolute) {
            Ok(lines) => result.counts.push((rel.clone(), lines)),
            Err(error) => {
                result.counts.push((rel.clone(), 0));
                result.warnings.push(format!(
                    "loc: unreadable file counted as 0 lines ({error}): {rel}"
                ));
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
}
