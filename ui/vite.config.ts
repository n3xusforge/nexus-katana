import { defineConfig } from "vitest/config";
import preact from "@preact/preset-vite";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { workspaceVersion } from "./src/lib/workspace-version";

// SPEC-044 — app version: the SINGLE SOURCE is `[workspace.package].version`
// of the root Cargo.toml. `ui/package.json` is no longer read by the build
// (its `version` field remains for npm tooling, no display role) — a binary
// built from the workspace can no longer diverge from the displayed
// version. Read by the shared parser
// (src/lib/workspace-version.ts, zero npm dependencies — no TOML
// parser); its guard test re-reads the REAL file with the same code.
// A moved section or key yields `null`: the build stops HERE with a
// clear message (and the test breaks) instead
// of displaying a wrong version.
const cargoPath = fileURLToPath(new URL("../Cargo.toml", import.meta.url));
const APP_VERSION = workspaceVersion(readFileSync(cargoPath, "utf8"));
if (APP_VERSION === null) {
  throw new Error(
    "[vite.config] version not found: \"version\" key missing from the " +
      "root Cargo.toml's [workspace.package] section (" +
      cargoPath +
      ") — shared parser: ui/src/lib/workspace-version.ts (guard " +
      "test: workspace-version.test.ts).",
  );
}

// SPEC-006: in dev, the API (`nexus serve`) runs on 127.0.0.1:8311 —
// the proxy exposes /api (and /assets) on the Vite port without rewriting.
export default defineConfig({
  plugins: [preact()],
  // SPEC-017: app version injected at build time by this `define` — no
  // version hardcoded in the UI anymore. Declared in
  // src/vite-env.d.ts; the UI keeps a fallback if the constant is missing.
  // Source: SPEC-044 (root Cargo.toml, see above).
  define: {
    __APP_VERSION__: JSON.stringify(APP_VERSION),
  },
  server: {
    proxy: {
      "/api": "http://127.0.0.1:8311",
      "/assets": "http://127.0.0.1:8311",
    },
  },
  build: {
    outDir: "dist",
    sourcemap: false,
  },
  test: {
    environment: "node",
    include: ["src/**/*.test.{ts,tsx}"],
  },
});
