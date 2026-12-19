/**
 * Shared signals stores (SPEC-006: summary, projects, window). The window
 * lives in `shell-state.ts` (`periodDays`, persisted); these stores carry
 * the /api/summary and /api/projects data — consumed by the dashboard, the
 * detail page and the settings page. `quiet` reloads WITHOUT skeletons
 * (quiet resumption of SSE events).
 */
import { signal } from "@preact/signals";
import { ApiError, fetchProjects, fetchSettings, fetchSummary, networkFailure, type ApiFailure } from "./api";
import type { ProjectInfo } from "./generated/ProjectInfo";
import type { Settings } from "./generated/Settings";
import type { SummaryData } from "./generated/SummaryData";

// --- /api/summary -----------------------------------------------------------

export const summaryData = signal<SummaryData | null>(null);
export const summaryLoading = signal(false);
export const summaryError = signal<ApiFailure | null>(null);

let summarySeq = 0;

export function toFailure(error: unknown): ApiFailure {
  return error instanceof ApiError ? error.failure : networkFailure(error);
}

export async function loadSummary(
  days: number,
  opts: { quiet?: boolean } = {},
): Promise<void> {
  const seq = ++summarySeq;
  if (!opts.quiet) summaryLoading.value = true;
  try {
    const data = await fetchSummary(days);
    if (seq !== summarySeq) return;
    summaryData.value = data;
    summaryError.value = null;
  } catch (error) {
    if (seq !== summarySeq) return;
    summaryError.value = toFailure(error);
  } finally {
    if (seq === summarySeq) summaryLoading.value = false;
  }
}

// --- /api/projects ----------------------------------------------------------

export const projectsData = signal<ProjectInfo[] | null>(null);
export const projectsLoading = signal(false);
export const projectsError = signal<ApiFailure | null>(null);

let projectsSeq = 0;

export async function loadProjects(
  opts: { quiet?: boolean } = {},
): Promise<void> {
  const seq = ++projectsSeq;
  if (!opts.quiet) projectsLoading.value = true;
  try {
    const data = await fetchProjects();
    if (seq !== projectsSeq) return;
    projectsData.value = data;
    projectsError.value = null;
  } catch (error) {
    if (seq !== projectsSeq) return;
    projectsError.value = toFailure(error);
  } finally {
    if (seq === projectsSeq) projectsLoading.value = false;
  }
}

// --- /api/settings ----------------------------------------------------------

export const settingsData = signal<Settings | null>(null);
export const settingsError = signal<ApiFailure | null>(null);
export const settingsLoading = signal(false);

let settingsSeq = 0;

export async function loadSettings(
  opts: { quiet?: boolean } = {},
): Promise<void> {
  const seq = ++settingsSeq;
  if (!opts.quiet) settingsLoading.value = true;
  try {
    const data = await fetchSettings();
    if (seq !== settingsSeq) return;
    settingsData.value = data;
    settingsError.value = null;
  } catch (error) {
    if (seq !== settingsSeq) return;
    settingsError.value = toFailure(error);
  } finally {
    if (seq === settingsSeq) settingsLoading.value = false;
  }
}
