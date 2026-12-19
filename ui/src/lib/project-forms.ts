/**
 * Project management form logic (SPEC-007, /settings route) — pure
 * functions, tested by vitest. The mirror validation on the server
 * side lives in `crates/core/src/glob.rs` (`Glob::compile`),
 * `crates/core/src/sources/github.rs` (`GithubSource::parse`) and
 * `crates/api/src/handlers.rs`: the same non-compilable pattern — or an
 * invalid GitHub source (SPEC-008) — is refused here (immediate
 * feedback) AND on the server side (422 `invalid_project` quoting the
 * reason), never diverging on the rule.
 *
 * SPEC-045: the error messages (composed by the FRONTEND for
 * display under the fields) go through the i18n catalogue — they are
 * UI strings. The SERVER 422 stays in English (out of scope):
 * displayed as is by the error banner. The keys follow the grammatical
 * form (owner/repo/ref have their own EN articles: no article
 * interpolation), no plural logic.
 */

import { t, type TKey } from "../i18n";

/**
 * The accepted globs are those of the single engine (`*`, `**`, rest
 * literal): brackets (character classes) and braces
 * (alternatives) are not interpreted by the engine — such a pattern
 * would match nothing, silently. Returns the reason, or `null` when the
 * pattern compiles (empty string tolerated: filtered before sending).
 */
export function globError(pattern: string): string | null {
  if (pattern.includes("[") || pattern.includes("]")) {
    return t("form.globCharClasses");
  }
  if (pattern.includes("{") || pattern.includes("}")) {
    return t("form.globBraces");
  }
  return null;
}

/**
 * Entered globs field (comma-separated, like the table's
 * display) → clean list: commas AND newlines accepted as
 * separators, `trim()`med entries, empty entries filtered out.
 */
export function parseGlobs(raw: string): string[] {
  return raw
    .split(/[,\n]/)
    .map((glob) => glob.trim())
    .filter((glob) => glob.length > 0);
}

/**
 * The same list, but refused at the first non-compilable entry (the
 * message quotes the faulty pattern, like the server 422).
 */
export function validateGlobsField(raw: string): string | null {
  for (const pattern of parseGlobs(raw)) {
    const error = globError(pattern);
    if (error) return t("form.globInvalid", { pattern, error });
  }
  return null;
}

/**
 * A path's default name (SPEC-007: basename), prefilled in the
 * form until the user types their own name. Empty
 * path or without a basename ("/"): empty suggestion — the server would
 * answer 422 anyway (non-git).
 */
export function suggestedName(path: string): string {
  const trimmed = path.trim().replace(/\/+$/, "");
  const base = trimmed.split("/").pop() ?? "";
  return base;
}

/**
 * The server is local: entering a GitHub URL into the path FIELD
 * stays refused with a clear message (adding a GitHub source
 * goes through the source selector, not the path field).
 */
export function githubEntryMessage(path: string): string | null {
  const trimmed = path.trim().toLowerCase();
  if (
    trimmed.startsWith("http://") ||
    trimmed.startsWith("https://") ||
    trimmed.startsWith("git@") ||
    trimmed.startsWith("ssh://")
  ) {
    return t("form.githubUrl");
  }
  return null;
}

/**
 * Validation of a GitHub source (SPEC-008, mirror of the server check
 * `nexus-core::sources::github::GithubSource::parse` — same bounds):
 * alphanumeric owner/repo + `. _ -` (never `..`, never a hidden or
 * relative component — the name qualifies a mirror path), optional ref
 * (branch/tag/sha, never a leading option nor a rev-parse separator).
 * Returns one error per faulty field.
 */
export function validateGithubForm(
  owner: string,
  repo: string,
  ref: string,
): GithubFormErrors {
  const errors: GithubFormErrors = {};
  // The four per-field messages each have their own key (the EN
  // articles "An owner" / "A repo" have no interpolable equivalent in
  // the other languages); every language keeps its grammar in its
  // data.
  const nameError = (keys: [TKey, TKey, TKey, TKey], value: string): string | null => {
    const trimmed = value.trim();
    if (trimmed.length === 0) {
      return t(keys[0]);
    }
    if (trimmed.startsWith(".") || trimmed.startsWith("-")) {
      return t(keys[1]);
    }
    if (!/^[A-Za-z0-9._-]+$/.test(trimmed)) {
      return t(keys[2]);
    }
    if (trimmed.includes("..")) {
      return t(keys[3]);
    }
    return null;
  };
  const ownerError = nameError(
    [
      "form.ownerRequired",
      "form.ownerStart",
      "form.ownerChars",
      "form.ownerDotDot",
    ],
    owner,
  );
  if (ownerError) errors.owner = ownerError;
  const repoError = nameError(
    [
      "form.repoRequired",
      "form.repoStart",
      "form.repoChars",
      "form.repoDotDot",
    ],
    repo,
  );
  if (repoError) errors.repo = repoError;
  const trimmedRef = ref.trim();
  if (trimmedRef.length > 0) {
    if (trimmedRef.startsWith("-") || trimmedRef.startsWith("/")) {
      errors.ref = t("form.refStart");
    } else if (
      trimmedRef.includes("..") ||
      trimmedRef.includes(":") ||
      trimmedRef.includes("@")
    ) {
      errors.ref = t("form.refChars");
    } else if (!/^[A-Za-z0-9._+/]+$/.test(trimmedRef)) {
      errors.ref = t("form.refAllowed");
    }
  }
  return errors;
}

/** Errors of the add/edit form, per field. */
export interface ProjectFormErrors {
  path?: string;
  name?: string;
  testsGlobs?: string;
  blacklist?: string;
  roadmapGlobs?: string;
}

/** Errors of a GitHub source's form, per field (SPEC-008). */
export interface GithubFormErrors {
  owner?: string;
  repo?: string;
  ref?: string;
}

/**
 * Full validation of the add form (client side, mirror of the
 * server checks): path required (directory/git, server verdict),
 * optional name (default = basename), optional compilable globs.
 */
export function validateProjectForm(
  path: string,
  // The name is deliberately in the signature (call shape): empty,
  // it means "default = basename" and never produces an error here.
  _name: string,
  testsGlobs: string,
  blacklist: string,
  roadmapGlobs: string,
): ProjectFormErrors {
  const errors: ProjectFormErrors = {};
  const trimmedPath = path.trim();
  if (trimmedPath.length === 0) {
    errors.path = t("form.pathRequired");
  } else {
    const github = githubEntryMessage(trimmedPath);
    if (github) errors.path = github;
  }
  // Empty name: basename default on the server side — no error here.
  for (const [field, raw] of [
    ["testsGlobs", testsGlobs],
    ["blacklist", blacklist],
    ["roadmapGlobs", roadmapGlobs],
  ] as const) {
    const globMessage = validateGlobsField(raw);
    if (globMessage) errors[field] = globMessage;
  }
  return errors;
}
