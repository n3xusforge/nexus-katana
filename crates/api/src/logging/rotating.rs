//! Simple rotation of the DESKTOP log file (SPEC-013):
//! `logs/nexus.log`, at most 5 files of 5 MB — `nexus.log`,
//! `nexus.log.1` … `nexus.log.5` (the oldest is deleted). A
//! rotation triggers when the current write crosses
//! [`MAX_BYTES`]: the active file is renamed to `.1`, the chain
//! `.1`→`.2` … `.4`→`.5` slides, `.5` disappears, a new `nexus.log`
//! opens. No lock of its own: best-effort renames are
//! ignored (a rotation failure must never kill the app).

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Max size of a log file: 5 MB (SPEC-013).
pub const MAX_BYTES: u64 = 5 * 1_048_576;

/// Number of files kept IN TOTAL (SPEC-013 "5 files of
/// 5 MB"): the current one + 4 archives (`nexus.log.1` … `nexus.log.4`).
pub const KEEP_FILES: u32 = 5;

/// A rotating log file — [`io::Write`], to be handed to the `fmt` layer
/// behind a `Mutex` (`MakeWriter` impl of `tracing-subscriber`).
#[derive(Debug)]
pub struct RotatingLog {
    path: PathBuf,
    max_bytes: u64,
    keep: u32,
    file: Option<File>,
    written: u64,
}

impl RotatingLog {
    /// Opens (or creates) the active file; parent directories are created
    /// (`logs/` does not exist yet at first start).
    ///
    /// # Errors
    /// `logs/` not creatable or file not openable — the caller degrades
    /// to stdout alone.
    pub fn open(path: &Path, max_bytes: u64, keep: u32) -> io::Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let written = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            max_bytes,
            keep,
            file: Some(file),
            written,
        })
    }

    /// The archive chain slides by one and the active file
    /// becomes `.1`. Best-effort: any failure (file held by a
    /// watcher…) is ignored — the same file is reopened. At most
    /// [`KEEP_FILES`] - 1 archives: the maximum suffix is `.4`.
    fn rotate(&mut self) -> io::Result<()> {
        self.file = None;
        let last_archive = self.keep.saturating_sub(1).max(1);
        for index in (1..last_archive).rev() {
            let from = self.suffixed(index);
            let to = self.suffixed(index + 1);
            if from.exists() {
                let _ = std::fs::rename(&from, &to);
            }
        }
        if self.path.exists() {
            let _ = std::fs::rename(&self.path, self.suffixed(1));
        }
        self.file = Some(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)?,
        );
        self.written = 0;
        Ok(())
    }

    fn suffixed(&self, index: u32) -> PathBuf {
        let name = self
            .path
            .file_name()
            .map(|os| os.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut path = self.path.clone();
        path.set_file_name(format!("{name}.{index}"));
        path
    }
}

impl Write for RotatingLog {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Atomic write seen from the layer: `write` is only called after
        // a complete `write_all` of the fmt layer, but the flush is
        // guaranteed.
        let written = match self.file.as_ref() {
            Some(file) => {
                let mut file = file;
                io::Write::write_all(&mut file, buf)?;
                buf.len()
            }
            None => return Ok(buf.len()),
        };
        self.written += written as u64;
        if self.written >= self.max_bytes {
            self.rotate()?;
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_keeps_five_files_total() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nexus.log");
        let mut log =
            RotatingLog::open(&path, 1_024, 5).expect("open (reduced max_bytes: same chain)");

        let line = "x".repeat(200);
        // ~30 writes of 220 bytes: 6+ rotations cross the limit —
        // at most 5 files on disk (active + .1..4), the oldest
        // archive goes away at each rotation beyond that.
        for round in 0..30 {
            writeln!(log, "{line} round {round}").expect("write");
        }
        let suffixed = |index: u32| dir.path().join(format!("nexus.log.{index}"));
        assert!(path.exists(), "active file");
        assert!(suffixed(1).exists(), "first archive");
        assert!(suffixed(4).exists(), "fourth archive");
        assert!(!suffixed(5).exists(), "archives stop at .4 (5 files total)");
        let count = (0..=9)
            .filter(|index| dir.path().join(format!("nexus.log.{index}")).exists())
            .count();
        assert!(count <= 5, "5 files at most (saw {count})");
    }

    #[test]
    fn open_creates_the_logs_parent_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("logs").join("nexus.log");
        let mut log = RotatingLog::open(&path, MAX_BYTES, KEEP_FILES).expect("open");
        writeln!(log, "hello").expect("write");
        assert!(path.is_file(), "logs/ created on the fly");
    }
}
