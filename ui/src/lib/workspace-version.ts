/**
 * SPEC-044 — workspace version: targeted read of the root Cargo.toml,
 * section `[workspace.package]`, key `version`. A few lines of Node,
 * ZERO npm dependencies (no TOML parser): the section is isolated (any
 * `[...]` header closes it, spaces around the name are tolerated),
 * full-line comments and empty lines are ignored, the
 * value is stripped of its quotes (a TOML inline comment is
 * cut off a bare value).
 *
 * The parser is SHARED: called by the Vite `define`
 * (`__APP_VERSION__`, vite.config.ts — single source of the displayed
 * version, `ui/package.json` is no longer read by the build) and by its
 * guard test (workspace-version.test.ts), which re-reads the REAL Cargo.toml with
 * this same code. A moved section or key yields `null` —
 * the build (vite.config) and the guard test break instead of displaying
 * a wrong version.
 */
export function workspaceVersion(cargoToml: string): string | null {
  let inSection = false;
  for (const raw of cargoToml.split("\n")) {
    const line = raw.trim();
    if (line === "" || line.startsWith("#")) continue;
    if (line.startsWith("[")) {
      inSection = /^\[\s*workspace\.package\s*\]/.test(line);
      continue;
    }
    if (!inSection) continue;
    const eq = line.indexOf("=");
    if (eq === -1 || line.slice(0, eq).trim() !== "version") continue;
    const value = line.slice(eq + 1).trim();
    const quoted = /^"([^"]*)"/.exec(value);
    if (quoted) return quoted[1];
    // Bare value (unquoted): cut at the inline comment.
    const bare = value.split(/\s+#/, 1)[0].trim();
    return bare === "" ? null : bare;
  }
  return null;
}
