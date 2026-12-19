//! Tauri build anchor point (SPEC-010): generates the configuration
//! context (tauri.conf.json, capabilities, ACL schemas) at compile time.
//! No bundler invoked here — `tauri build`/SPEC-011 take care of that;
//! `cargo build` only produces the binary.
fn main() {
    // The ACL entries (capabilities/ and permissions/) must be declared
    // HERE: tauri-build only sets `rerun-if-changed` for tauri.conf.json
    // (its doc, Attributes::capabilities_path_pattern: "You must emit
    // rerun-if-changed instructions for your capabilities directory").
    // Without these two lines, a change to a permission or a capability
    // does NOT rerun the script on a warm target, and `generate_context!`
    // — which reads `gen/schemas/acl-manifests.json` from disk at macro
    // expansion (untracked by cargo) — would embed the OLD ACL into the
    // binary. pacman badge fix (SPEC-054): the
    // `update_channel`/`open_releases_page` commands were missing from
    // `commands.allow` (permissions/allow-desktop-commands.toml) and the
    // ACL manifest regeneration would not have followed on an already
    // populated target — same risk class as the PKGBUILD comment on
    // `option_env!`.
    println!("cargo:rerun-if-changed=capabilities");
    println!("cargo:rerun-if-changed=permissions");
    tauri_build::build()
}
