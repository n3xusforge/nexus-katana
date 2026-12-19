/// <reference types="vite/client" />

/** SPEC-017 — app version, injected at build time by the `define` of
 *  vite.config.ts. Since SPEC-044, the source is SINGLE:
 *  `[workspace.package].version` of the root Cargo.toml (no longer
 *  `ui/package.json`). Declared `string | undefined`: the build is
 *  supposed to set it, but the About pane (via the settings route, which
 *  passes it as a prop) keeps a displayed fallback if the constant is missing. */
declare const __APP_VERSION__: string | undefined;
