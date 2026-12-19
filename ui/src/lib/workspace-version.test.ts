import { readFileSync, statSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { workspaceVersion } from "./workspace-version";

/**
 * SPEC-044 — version parser guard (contract 4).
 *
 * Two levels:
 *
 * 1. Unit tests on synthetic TOML: the section opens and closes (a
 *    `version` key from ANOTHER section never leaks — each workspace
 *    crate carries its own), comments and quotes are handled, a missing
 *    key returns `null`.
 *
 * 2. Guard on the workspace's REAL Cargo.toml (read back from disk from
 *    the tests cwd — ui/ locally as in CI, falling back to the root if
 *    run from there; same pattern as scroll-port.test.tsx): the parser
 *    extracts a semver version from the REAL file, and the extraction is
 *    truly ANCHORED to `[workspace.package]` — removing the section from
 *    the file must return `null` (otherwise the parser matched by global
 *    coincidence and the guard would protect nothing). Moving the section
 *    or the key breaks this test — and the build (vite.config, which
 *    rejects a `null`) — instead of displaying a wrong version.
 */

/** Reads the real root Cargo.toml, depending on the test cwd (ui/ or root). */
function readRealCargoToml(): string {
  const candidates = [
    resolve(process.cwd(), "../Cargo.toml"),
    resolve(process.cwd(), "Cargo.toml"),
  ];
  const path = candidates.find((p) => {
    try {
      return statSync(p).isFile();
    } catch {
      return false;
    }
  });
  return readFileSync(path ?? candidates[0], "utf8");
}

describe("workspaceVersion — targeted parser (synthetic TOML)", () => {
  it("extracts the [workspace.package] version key, unwrapping quotes", () => {
    expect(workspaceVersion('[workspace.package]\nversion = "1.2.3"\n')).toBe(
      "1.2.3",
    );
    expect(workspaceVersion("[workspace.package]\nversion = 2.0.1\n")).toBe(
      "2.0.1",
    );
  });

  it("tolerates header spaces, comments and inline comments", () => {
    const toml = [
      "# workspace banner",
      "[ workspace.package ]  # commented header",
      "",
      "edition = \"2024\"",
      "version = \"9.9.9\" # inline comment",
    ].join("\n");
    expect(workspaceVersion(toml)).toBe("9.9.9");
  });

  it("the section closes: the version of ANOTHER section does not leak", () => {
    // Each workspace crate carries `[package] version` — the parser
    // must NEVER mistake it for the workspace one.
    expect(workspaceVersion('[package]\nversion = "0.1.0"\n')).toBeNull();
    expect(
      workspaceVersion(
        '[workspace.package]\nedition = "2024"\n[package]\nversion = "0.1.0"\n',
      ),
    ).toBeNull();
  });

  it("missing key or empty value: null (the guard breaks, nothing displays)", () => {
    expect(workspaceVersion('[workspace.package]\nedition = "2024"\n')).toBeNull();
    expect(workspaceVersion("[workspace.package]\nversion =\n")).toBeNull();
    expect(workspaceVersion("")).toBeNull();
  });
});

describe("workspaceVersion — guard on the real Cargo.toml", () => {
  const real = readRealCargoToml();

  it("the parser extracts a semver version from the workspace's REAL file", () => {
    // This is the value the Vite define injects and that Settings › About
    // displays: it must exist and have the shape of a version.
    expect(workspaceVersion(real)).toMatch(/^\d+\.\d+\.\d+/);
  });

  it("the extraction is anchored to [workspace.package] (not a global coincidence)", () => {
    // Same file, section removed: the parser MUST return null —
    // otherwise it would match the first `version` key it finds (a
    // crate, one day) and display a wrong version silently.
    const withoutSection = real.replace(
      /^[ \t]*\[[ \t]*workspace\.package[ \t]*\][^\n]*\n/m,
      "",
    );
    expect(workspaceVersion(withoutSection)).toBeNull();
  });
});
