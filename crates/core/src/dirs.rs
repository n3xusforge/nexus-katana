//! Creation of the app's private directories — a single place for the
//! semantics "create if absent, 0700 on Unix, NEVER re-touch the
//! permissions of a directory that already exists".
//!
//! Two needs, two contracts:
//!
//! - [`ensure_data_dir`] — the DATA directory (SQLite database + lock +
//!   logs, SPEC-010): created recursively at 0700 on first
//!   run (`nexus serve` on a fresh clone must start without a
//!   manual `mkdir`). If it already exists (previous installation, inherited
//!   permissions), it is left AS IS — nexus does not "fix" the
//!   user's permissions behind their back; only CREATION carries the
//!   private mode.
//! - [`crate::sources::github::ensure_private_dir`] — the CACHE
//!   directory (SPEC-014): same creations, but a pre-existing directory is
//!   re-tightened to 0700 (explicit spec guarantee on `mirrors/`
//!   and `tmp/`).
//!
//! Both share the creation primitive: on Unix,
//! recursive `DirBuilder::mode(0o700)` — the mode applies to EVERY
//! created component, never a 0755 window between a `create_dir_all` and
//! a `set_permissions`. On Windows: normal creation (the profile-inherited
//! ACL is the documented SPEC-014 guarantee).

use std::path::Path;

/// Creates `path` recursively when missing — at 0700 on Unix (every
/// created component, never a 0755 window). If it already exists (whatever
/// its permissions inherited from a previous installation), does
/// NOTHING: no failure, no permission fix. On other OSes:
/// normal creation.
///
/// An empty path (`""`, parent of a bare file name like `nexus.db`)
/// has nothing to create: `Ok(())` — same contract as
/// `std::fs::create_dir_all`.
///
/// # Errors
/// The creation I/O error (non-writable parent, path occupied
/// by a file…): the caller doubles it with the path in its message
/// (`StoreError::DataDir`, lock write, `doctor` lines,
/// desktop panels) — never a bare "unable to open database file".
pub fn ensure_data_dir(path: &Path) -> std::io::Result<()> {
    if path.as_os_str().is_empty() || path.is_dir() {
        // Existing (or nothing to create): the inherited permissions stay the
        // user's — "first run" mission decision.
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    }

    #[test]
    fn creates_a_missing_tree() {
        let root = tempfile::tempdir().expect("tempdir");
        let nested = root.path().join("data/nested/deeper");
        ensure_data_dir(&nested).expect("create");
        assert!(nested.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn every_created_component_is_private_at_0700() {
        let root = tempfile::tempdir().expect("tempdir");
        let nested = root.path().join("data/nested");
        ensure_data_dir(&nested).expect("create");
        for component in [root.path().join("data"), nested] {
            assert_eq!(
                mode_of(&component),
                0o700,
                "every created component at 0700: {component:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_directory_keeps_its_own_permissions() {
        // Mission "first run": a directory laid down by a previous
        // installation (inherited permissions) is NEVER re-chmoded
        // behind its back — and ensure does not fail for all that.
        let root = tempfile::tempdir().expect("tempdir");
        let legacy = root.path().join("legacy");
        std::fs::create_dir_all(&legacy).expect("mkdir");
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&legacy, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
        }
        ensure_data_dir(&legacy).expect("existing dir must be accepted");
        assert_eq!(mode_of(&legacy), 0o755, "permissions unchanged");
    }

    #[test]
    fn a_file_in_the_way_is_an_explicit_error() {
        let root = tempfile::tempdir().expect("tempdir");
        let file = root.path().join("occupant");
        std::fs::write(&file, b"not a dir").expect("write");
        let error = ensure_data_dir(&file.join("child")).expect_err("must fail");
        let text = error.to_string();
        assert!(
            text.contains("os error") || text.contains("File exists") || text.contains("directory"),
            "visible cause: {text}"
        );
    }

    #[test]
    fn an_empty_path_has_nothing_to_create() {
        ensure_data_dir(Path::new("")).expect("empty parent = cwd, already there");
    }
}
