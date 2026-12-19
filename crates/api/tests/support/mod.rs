//! Shared harness pieces of the nexus-api integration tests.
//!
//! SPEC-063: ONE nexus-binary resolver for every test file — no
//! per-file copies (the bare-name probe missed the built binary on
//! Windows: the platform exe name is part of the resolution).

pub mod nexus_bin;
pub mod serve_log;
pub mod shim_fixture;
