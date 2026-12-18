//! Build script of nexus-api (SPEC-016): embeds `ui/dist` into the
//! binary through `include_bytes!` codegen — documented std mechanisms,
//! zero new dependency (decision 1).
//!
//! 1. enumeration of `../../ui/dist` (the cwd of a build script is the
//!    crate directory) — logic shared in [`build_assets`];
//! 2. generation of `OUT_DIR/ui_assets.rs` (table `&[(&str, &[u8])]`,
//!    each entry by `include_bytes!` of an absolute path);
//! 3. `cargo:rerun-if-changed`: cargo re-runs this script (and
//!    recompiles nexus-api, relinks the binaries) at any
//!    change of the UI tree — dev-only cost (decision 5);
//! 4. `ui/dist` ABSENT (fresh clone, `rust` CI job without Node):
//!    EMPTY table + exact warning + `NEXUS_UI_EMBEDDED=none` — NEVER
//!    a compile failure (decision 3), visible degradation.
//!
//! I/O errors OTHER than the missing directory (permissions, files
//! appearing/disappearing during the read): left to bubble up —
//! a LOUD build failure beats a silently amputated binary.
use std::path::PathBuf;

#[path = "build_assets.rs"]
mod build_assets;

fn main() {
    let manifest = PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo"),
    );
    // The crate lives in <root>/crates/api; the UI at the repo root.
    let Some(repo_root) = manifest.parent().and_then(|crates| crates.parent()) else {
        panic!(
            "unexpected CARGO_MANIFEST_DIR layout: {}",
            manifest.display()
        );
    };
    let dist = repo_root.join("ui").join("dist");
    // Recache (decision 5): any change under `ui/` re-runs the
    // script (recursive scan, mtime per file). We watch `ui/` and
    // not `ui/dist` because cargo does NOT detect the absent→present
    // transition of a watched path (cargo 1.100, verified empirically:
    // build without ui/dist, dist created afterwards, next build 0.10 s
    // fresh — amputated and silent binary). `ui/` always exists
    // (versioned); the price of the choice: an `npm ci` (node_modules
    // churn) also triggers a recompile — dev-only cost, npm ci is rare.
    println!("cargo:rerun-if-changed={}", repo_root.join("ui").display());

    // ABSOLUTE path for the `include_bytes!` (the cwd of rustc is not
    // guaranteed): `manifest` is already absolute, `repo_root.join`
    // therefore is too. Literals escaped by `escape_rust_string` — hostile
    // names OK (build_assets tests).
    let collected = match build_assets::collect_assets(&dist) {
        Ok(collected) => collected,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Contractual "without UI" case: empty table, never a compile
            // failure, VISIBLE degradation (decision 3).
            Default::default()
        }
        Err(error) => panic!("ui/dist unreadable at {}: {error}", dist.display()),
    };
    if collected.skipped > 0 {
        println!(
            "cargo:warning=nexus-api: {skipped} file(s) from ui/dist excluded from embedding (non-UTF-8 path or directory symlink)",
            skipped = collected.skipped
        );
    }
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    std::fs::write(
        out_dir.join("ui_assets.rs"),
        build_assets::generate_ui_assets_rs(&collected.entries),
    )
    .expect("write ui_assets.rs");
    // Flag read at runtime by `env!()` (ui_embed.rs): `full` ⇔ non-empty
    // table — the "without UI" build is also readable in the finished
    // binary.
    println!(
        "cargo:rustc-env=NEXUS_UI_EMBEDDED={}",
        if collected.entries.is_empty() {
            "none"
        } else {
            "full"
        }
    );
    // The exact warning is placed AFTER the file write: a write
    // failure would stay loud even if the warning had already scrolled
    // by.
    if collected.entries.is_empty() {
        println!("cargo:warning={}", build_assets::absent_warning());
    }
}
