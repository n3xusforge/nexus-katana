import { describe, expect, it } from "vitest";
import { readFileSync, statSync } from "node:fs";
import { resolve } from "node:path";

/**
 * Focus of the filter/search fields — accent border, no offset ring.
 *
 * base.css's global :focus-visible (offset 2 px accent ring) stays
 * the default treatment of ALL controls; the contract only covers
 * the three filter/search fields, where the focus indication is the
 * discreet accent border of the validated mockups (dashboard
 * `.projects-filter`, Settings › Projects `.settings-filter`, /search
 * view `.search-form .filter-input`). The indication stays
 * keyboard-perceptible: on the first two the input is bare inside a
 * bordered box, `:focus-within` switches the container's border to the
 * accent while typing.
 *
 * SOURCE guard on the stylesheets: happy-dom does not compute styles,
 * this guard freezes the rules, not the pixels — same posture as
 * scroll-port.test.tsx (and, behind it, SPEC-027/SPEC-028); the manual
 * keyboard pass stays the proof of the real rendering. The files are
 * read from disk from the tests cwd (ui/ locally as in CI,
 * working-directory: ui — fallback to ui/ if run from the root),
 * the `.css?raw` import being rendered empty by vitest's CSS stubbing.
 */
function readStyle(relative: string): string {
  const path = [
    resolve(process.cwd(), relative),
    resolve(process.cwd(), "ui", relative),
  ].find((p) => {
    try {
      return statSync(p).isFile();
    } catch {
      return false;
    }
  });
  return readFileSync(path ?? resolve(process.cwd(), relative), "utf8");
}

/** A rule = flattened selector + flattened declarations (the guard
 *  freezes the rules, not their indentation nor their relative order). */
interface Rule {
  selector: string;
  decls: string[];
}

function rules(css: string): Rule[] {
  const out: Rule[] = [];
  for (const [, selector, body] of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    // The stylesheets' comments (often glued to the selector or the
    // body) are not part of the rule.
    const strip = (s: string) => s.replace(/\/\*[\s\S]*?\*\//g, "");
    out.push({
      selector: strip(selector).replace(/\s+/g, " ").trim(),
      decls: strip(body)
        .split(";")
        .map((d) => d.replace(/\s+/g, " ").trim())
        .filter(Boolean),
    });
  }
  return out;
}

const find = (rs: Rule[], selector: string): Rule | undefined =>
  rs.find((r) => r.selector === selector);

/** The rules touching the filter inputs/selects' focus — the
 *  EXACT list of what may write there, any addition is a failure. */
function filterFieldFocusRules(rs: Rule[]): string[] {
  return rs
    .filter(
      (r) => /:focus-visible/.test(r.selector) && /\.filter-(input|select)\b/.test(r.selector),
    )
    .map((r) => r.selector)
    .sort();
}

const base = rules(readStyle("src/styles/base.css"));
const components = rules(readStyle("src/styles/components.css"));
const settings = rules(readStyle("src/styles/settings.css"));

describe("filter/search fields focus — accent border, no offset ring", () => {
  it("the global :focus-visible (base.css) stays the offset accent ring for everything else", () => {
    expect(find(base, ":focus-visible")?.decls.sort()).toEqual(
      [
        "outline: 2px solid var(--accent)",
        "outline-offset: 2px",
      ].sort(),
    );
  });

  it("dashboard \"// Projects\" filter: ring neutralized on the bare input, container border to the accent", () => {
    expect(
      find(components, ".projects-filter .filter-input:focus-visible")?.decls,
    ).toEqual(["outline: none"]);
    expect(find(components, ".projects-filter:focus-within")?.decls).toEqual([
      "border-color: var(--accent)",
    ]);
  });

  it("Settings › Projects filter: same treatment as the dashboard (mirror)", () => {
    expect(
      find(settings, ".settings-filter .filter-input:focus-visible")?.decls,
    ).toEqual(["outline: none"]);
    expect(find(settings, ".settings-filter:focus-within")?.decls).toEqual([
      "border-color: var(--accent)",
    ]);
  });

  it("/search view text field: accent border on the field itself, no outline", () => {
    expect(
      find(components, ".search-form .filter-input:focus-visible")?.decls.sort(),
    ).toEqual(["border-color: var(--accent)", "outline: none"]);
  });

  it("scope: no OTHER focus rule on .filter-input/.filter-select (Settings forms, modals, selects keep the ring)", () => {
    expect(filterFieldFocusRules(components)).toEqual([
      ".projects-filter .filter-input:focus-visible",
      ".search-form .filter-input:focus-visible",
    ]);
    expect(filterFieldFocusRules(settings)).toEqual([
      ".settings-filter .filter-input:focus-visible",
    ]);
    expect(filterFieldFocusRules(base)).toEqual([]);
  });
});
