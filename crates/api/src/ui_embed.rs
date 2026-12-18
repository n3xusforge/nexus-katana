//! The UI embedded in the binary (SPEC-016, decisions 1 and 3).
//!
//! The nexus-api build script generates `OUT_DIR/ui_assets.rs` (table
//! `&[(&str, &[u8])]` of `include_bytes!`, POSIX keys) and sets
//! `NEXUS_UI_EMBEDDED=full|none`. This module only exposes the READ of the
//! table: the source resolution (disk > embedded > nothing) lives in
//! [`crate::server::UiSource`], the serving in the handlers.
//!
//! Fresh clone or `rust` CI job (no Node, no `ui/dist`): the
//! generated table is EMPTY and [`UI_EMBEDDED`] is `none` — the compile
//! never blocks (visible degradation: `cargo:warning` at build,
//! clear message on `GET /`, named startup log).

/// `full` when assets are embedded, `none` otherwise — set by the
/// build script (`cargo:rustc-env`), read at compile time by `env!()`.
pub const UI_EMBEDDED: &str = env!("NEXUS_UI_EMBEDDED");

include!(concat!(env!("OUT_DIR"), "/ui_assets.rs"));

/// Is the embedded table non-empty (the embedding happened)?
/// Equivalent to `UI_EMBEDDED == "full"`, derived from the data themselves.
#[must_use]
pub fn ui_embedded_available() -> bool {
    !UI_EMBEDDED_ASSETS.is_empty()
}

/// The bytes of an embedded asset by its POSIX key (`assets/app.js`,
/// `index.html`), or `None` outside the table — same keys as the routes
/// served from disk.
#[must_use]
pub fn ui_embedded_asset(route: &str) -> Option<&'static [u8]> {
    UI_EMBEDDED_ASSETS
        .iter()
        .find(|(key, _)| *key == route)
        .map(|(_, bytes)| *bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    // -------------------------------------------------------------------
    // SPEC-016 — flag and table consistent: `full` ⇔ at least one asset.
    // The CONTENT depends on the state of `ui/dist` at compile time
    // (present here, absent in the CI `rust` job): the assertions
    // never assume either state.
    // -------------------------------------------------------------------
    #[test]
    fn embedded_flag_agrees_with_the_table() {
        assert_eq!(ui_embedded_available(), UI_EMBEDDED == "full");
        assert_eq!(
            ui_embedded_available(),
            !UI_EMBEDDED_ASSETS.is_empty(),
            "the flag derives from the table, never the other way around"
        );
    }

    #[test]
    fn asset_lookup_is_a_pure_table_read() {
        if ui_embedded_available() {
            // index.html is the ONLY file guaranteed by a Vite dist.
            assert!(
                ui_embedded_asset("index.html").is_some(),
                "index.html embedded"
            );
            assert!(ui_embedded_asset("definitively/not/there.x").is_none());
        } else {
            // Empty table: every read returns None (the resolver never
            // goes through it — `ui_embedded_available()` guards that).
            assert_eq!(ui_embedded_asset("index.html"), None);
        }
    }
}
