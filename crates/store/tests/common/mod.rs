//! Common support for the `nexus-store` integration tests — temporary
//! SQLite base (`tempfile`). No network, no real file, no
//! environment value: everything is generated here.

#![allow(dead_code)] // each test binary consumes only part of it

use nexus_store::Store;

/// Injected timestamp (no real clock: determinism).
pub const NOW: &str = "2026-01-05T12:00:00+01:00";

/// Throwaway SQLite base (the `TempDir` lives as long as the `Store`).
pub struct TestDb {
    pub dir: tempfile::TempDir,
    pub store: Store,
}

pub async fn temp_store() -> TestDb {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Store::open(dir.path().join("test.db"))
        .await
        .expect("open store");
    TestDb { dir, store }
}
