//! Migration IMMUTABILITY guard — the checksums sqlx verifies at every
//! `Store::open` are PINNED here.
//!
//! `sqlx::migrate!("./migrations")` embeds a SHA-384 checksum per
//! migration file; at each startup sqlx compares them with the
//! `_sqlx_migrations` rows of the database it opens and REFUSES a
//! modified file ("migration N was previously applied but has been
//! modified"). The shipped migrations are therefore immutable FOREVER —
//! including comments and whitespace: a comment-only edit breaks every
//! existing database (this actually happened: SPEC-059 translated the
//! files' comments and the real bases refused to open until their
//! checksums were repaired).
//!
//! Two independent checks, so that neither a file drift NOR a change of
//! the embedded build input can pass silently:
//!
//! 1. the files ON DISK hash (SHA-384, the same digest sqlx computes)
//!    to the pinned values, one assertion per file;
//! 2. the EMBEDDED migrator (`sqlx::migrate!`) carries exactly the same
//!    pinned checksums — what the shipped binary actually validates
//!    against a database at startup.
//!
//! The pinned values were taken from sqlx itself: a fresh `nexus serve`
//! run on a throwaway data dir applied the six files and wrote its
//! checksums into `_sqlx_migrations`; they equal the SHA-384 of the
//! files (verified). If a migration must REALLY change: never edit a
//! shipped file — add a new numbered migration instead. The only way to
//! keep an edit is a conscious, documented repair of every existing
//! database's checksums plus a conscious update of these pinned values.

use sha2::{Digest, Sha384};

/// The shipped migration files, in version order.
const MIGRATION_FILES: [&str; 6] = [
    "0001_init.sql",
    "0002_commit_line_stats.sql",
    "0003_commit_snapshot_day.sql",
    "0004_scan_run_head_sha.sql",
    "0005_project_keep_offline.sql",
    "0006_status_running_and_cancelled.sql",
];
/// The pinned checksums (lowercase hex SHA-384), taken from sqlx itself
/// (fresh database, `_sqlx_migrations`) and equal to the digest of each
/// file — the versions 1..6 of `MIGRATION_FILES`, in the same order.
const PINNED_CHECKSUMS_HEX: [&str; 6] = [
    "d0b38f8eee7413a995591b830ae84c114e8ead3c4f10f5f2350f0e7db26b29e4f88d1d10291bd9617cad70fe1d803059",
    "77ef7893a31204207eda0f18d283cad80b2480723ca49ed37debac8aa0975f9165be67330fa9839564919fc442e5d979",
    "e3182d022fd6421a0765314569798c2c482bf55243c03ac33066b99d5a4664a83dad32bdb8975492fc7667eb367c08dd",
    "58eca48e1f14e51495e2eab8568529c31a1eeb539c945fffb708d357e1252376da06f70a4a84e986b0f9cc6532b7e5f2",
    "e85501e85d2a687e05ea2e8f612bd87377c7b9c8e4a1154f8ca6730a472e210d5bebc80d673ee8ed0fc5fc16662a44dc",
    "44facda1f131aeba7b00e506adf4b4ad48dece2458c428e8862931b0f254d9552af997fd1c3ea2be8b63feb6b5602951",
];

const IMMUTABILITY_MESSAGE: &str = "MIGRATION FILE MODIFIED — migrations are immutable once shipped (sqlx checksums lock existing databases). If truly intentional: repair existing DBs' checksums and update these pinned values consciously. See .dev/specs/README.md.";

/// The lowercase hex SHA-384 of `bytes` (the digest sqlx uses for
/// migration checksums).
fn sha384_hex(bytes: &[u8]) -> String {
    to_hex(&Sha384::digest(bytes))
}

/// The lowercase hex of raw bytes — a checksum BLOB rendered for
/// comparison against the pinned hex strings (NOT re-hashed).
fn to_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// Check 1 — every file on disk hashes to its pinned checksum.
#[test]
fn migration_files_match_the_pinned_checksums() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for (file, pinned) in MIGRATION_FILES.iter().zip(PINNED_CHECKSUMS_HEX.iter()) {
        let path = dir.join(file);
        let bytes = std::fs::read(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
        let actual = sha384_hex(&bytes);
        assert_eq!(
            actual, *pinned,
            "migration file {}: {IMMUTABILITY_MESSAGE}",
            file
        );
    }
}

/// Check 2 — the EMBEDDED migrator (what the shipped binary validates at
/// startup) carries exactly the pinned checksums, versions 1..6.
#[test]
fn embedded_migrator_matches_the_pinned_checksums() {
    let migrator = sqlx::migrate!("./migrations");
    assert_eq!(
        migrator.migrations.len(),
        MIGRATION_FILES.len(),
        "the migration count changed: update MIGRATION_FILES and the pinned checksums consciously ({IMMUTABILITY_MESSAGE})"
    );
    for (index, migration) in migrator.migrations.iter().enumerate() {
        assert_eq!(
            migration.version,
            (index + 1) as i64,
            "the migration order changed: update the pinned checksums consciously ({IMMUTABILITY_MESSAGE})"
        );
        // The checksum BLOB rendered as hex — the pinned value, NOT a
        // re-hash of the bytes.
        let actual = to_hex(&migration.checksum);
        assert_eq!(
            actual, PINNED_CHECKSUMS_HEX[index],
            "embedded migration {}: {IMMUTABILITY_MESSAGE}",
            migration.version
        );
    }
}
