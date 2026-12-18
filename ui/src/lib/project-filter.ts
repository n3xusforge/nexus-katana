import type { ProjectInfo } from "./generated/ProjectInfo";

/**
 * Project filter semantics, shared by Settings › Projects
 * (SPEC-021) and the dashboard "// Projects" grid (SPEC-048):
 * ONE implementation, two callers. Live client-side — no network
 * call, no server state; case- and whitespace-insensitive
 * end to end (trim); the search covers the `name + source`
 * concatenation (local absolute path or `owner/repo@ref` — the source
 * matches even when the displayed row does not show it); empty
 * needle = show everything.
 */

/** Display threshold of the filter (SPEC-021 contract: "from 6
 *  projects"; SPEC-048 carries the same threshold on the dashboard). */
export const FILTER_THRESHOLD = 6;

/** The monospace source of a project: absolute path or `owner/repo@ref`. */
export function projectSourceLine(
  project: Pick<ProjectInfo, "source" | "path">,
): string {
  if (project.source.kind === "github") {
    return `${project.source.owner}/${project.source.repo}@${project.source.ref}`;
  }
  return project.path;
}

/**
 * The filter, pure: true when `project` matches the raw needle
 * (`needle` is trimmed/normalised HERE — the callers pass the field
 * value as-is).
 */
export function matchesProjectFilter(
  project: Pick<ProjectInfo, "name" | "source" | "path">,
  needle: string,
): boolean {
  const trimmed = needle.trim().toLowerCase();
  if (!trimmed) return true;
  return `${project.name} ${projectSourceLine(project)}`
    .toLowerCase()
    .includes(trimmed);
}
