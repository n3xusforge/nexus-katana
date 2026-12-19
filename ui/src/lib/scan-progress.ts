/**
 * Scan progress on the UI side (SPEC-013, extended SPEC-023, bounded
 * SPEC-024): the SSE flow broadcasts the events (`scan.started`,
 * `scan.progress` with the steps `clone`/`files`/`log`/`roadmap`/`write`,
 * `scan.done`, `scan.failed` with `duration_ms`, each with its incremental
 * `id:`). This module carries the derived state, PURE (tested):
 *
 * - `scanProgressMap` — the live scans PER PROJECT (a creation or a
 *   running refresh: the Settings list shows each row in progress;
 *   server hydration covers pages loaded mid-scan via
 *   `projects.status === "running"`, here this is the real-time view);
 * - `scanJobsInFlight` — the global job counter (`scan.started` +1,
 *   `scan.done`/`scan.failed` −1): the RefreshButton stays at
 *   "Refreshing…" until it returns to zero — BOUNDED at the scan ceiling +
 *   margin (SPEC-024: verdict `settled | timed-out`, never a perpetual
 *   wait);
 * - `lastScanFailure` — the last failed end (ENTIRE message served
 *   by the server, never truncated, + `duration_ms`): the failure modal
 *   displays it;
 * - `lastScanEvent` — the last raw event: the detail page uses it
 *   to reload its numbers after `scan.done` (no polling);
 * - SPEC-024: `dropStaleProgress` (the watchdog removes a mute
 *   entry beyond the ceiling), `reconcileOnReconnect` (ghosts
 *   die on SSE reconnection, the counter re-calibrates on
 *   `activeScans`), the wave (`scanWave` + `waveTransition` — ONE single
 *   summary reload per transition >0 → 0) and the aggregated line
 *   (`aggregateStripLine` — never an invented "x of y").
 *
 * No mechanism on screen: labels come from the i18n catalogue
 * (`scan.step*`, `scan.strip*` — SPEC-045), the vocabulary is the same
 * on all screens (list, modal, detail).
 */

import { signal } from "@preact/signals";
import { t } from "../i18n";
import { fetchSettings } from "./api";

export interface ScanProgressState {
  /** Id of the project being scanned (API string). */
  projectId: string;
  /** Current step: `clone` | `files` | `log` | `roadmap` | `write`. */
  step: string;
  /** Files processed at this instant (0 outside `files`). */
  filesDone: number;
  /** Known total (`files` only, optional in the payload). */
  filesTotal?: number;
  /** Local instant of the `scan.started` seen in the session (epoch ms). */
  startedAt?: number;
  /** Local instant of the last event of the current step (epoch ms). */
  stepAt?: number;
}

/** The live scans, by project id. */
export type ScanProgressMap = Record<string, ScanProgressState>;

/** The shared signal: `{}` outside a scan — no DOM added. */
export const scanProgressMap = signal<ScanProgressMap>({});

/** Global counter of jobs in flight (SPEC-023 §5, counted on the SSE). */
export const scanJobsInFlight = signal(0);

/** The last failed end (failure modal, detail page). */
export interface ScanFailureState {
  projectId: string;
  /** ENTIRE message (the server never truncates; the list truncates
   *  the display in CSS 24ch, never the data). */
  error: string;
  /** Total run duration (`scan.failed.duration_ms`, same definition as
   *  `scan.done`). */
  durationMs: number;
  /** Local instant of the end (epoch ms). */
  at: number;
}
export const lastScanFailure = signal<ScanFailureState | null>(null);

/**
 * The sentence under the Projects list (mockup 04): when the creation
 * modal is CLOSED while a scan runs, the list carries the
 * message "the scan keeps going" until the jobs end. The server
 * has nothing to do with it — a session state, pure display.
 */
export const scanFollowHint = signal(false);

/** The last raw event (the detail page reloads after `scan.done`). */
export const lastScanEvent = signal<ScanServerEvent | null>(null);

/** The payload of each SSE event (server format SPEC-013/023). */
export type ScanServerEvent =
  | { event: "scan.started"; project_id: string; kind: string }
  | {
      event: "scan.progress";
      project_id: string;
      step: string;
      files_done: number;
      files_total?: number;
    }
  | { event: "scan.done"; project_id: string; duration_ms: number; snapshots_written: number }
  | { event: "scan.failed"; project_id: string; error: string; duration_ms: number };

/**
 * Pure transition: the current map + a server event → the new
 * map. `started` opens the project entry, `progress` updates it
 * (step, files), `done`/`failed` close it — the last step wins.
 * `now` is injected (local page clock: step durations are
 * approximate; the failure message carries the server truth).
 */
export function nextScanProgress(
  current: ScanProgressMap,
  event: ScanServerEvent,
  now: number = Date.now(),
): ScanProgressMap {
  switch (event.event) {
    case "scan.started":
      return {
        ...current,
        [event.project_id]: {
          projectId: event.project_id,
          step: "started",
          filesDone: 0,
          startedAt: now,
          stepAt: now,
        },
      };
    case "scan.progress": {
      const previous = current[event.project_id];
      return {
        ...current,
        [event.project_id]: {
          projectId: event.project_id,
          step: event.step,
          filesDone: event.files_done,
          filesTotal: event.files_total,
          startedAt: previous?.startedAt,
          stepAt: now,
        },
      };
    }
    case "scan.done":
    case "scan.failed": {
      const next = { ...current };
      delete next[event.project_id];
      return next;
    }
    default:
      // Unknown event: state unchanged (tolerant to server evolutions).
      return current;
  }
}

/**
 * The jobs-in-flight counter (SPEC-023 §5): `scan.started` +1,
 * `scan.done`/`scan.failed` −1, bounded at zero (a page refresh can
 * miss a `started`: the counter must never stay negative).
 */
export function nextJobsInFlight(current: number, event: ScanServerEvent): number {
  switch (event.event) {
    case "scan.started":
      return current + 1;
    case "scan.done":
    case "scan.failed":
      return Math.max(0, current - 1);
    default:
      return current;
  }
}

/**
 * The user-facing labels of the steps (the same vocabulary everywhere:
 * list, modal, detail page — SPEC-023 §6). SPEC-045: i18n keys —
 * `stepLabel` for standalone labels (Title Case), `stripStepLabel`
 * for strip and scan-marker continuations (casing owned
 * by each language, carried by the catalogue: no runtime
 * `toLowerCase()`, languages do not all case like English).
 */
export function stepLabel(step: string): string {
  const key: Record<string, Parameters<typeof t>[0]> = {
    clone: "scan.stepClone",
    files: "scan.stepFiles",
    log: "scan.stepLog",
    roadmap: "scan.stepRoadmap",
    write: "scan.stepWrite",
  };
  return key[step] !== undefined ? t(key[step]) : step;
}

/** The `started` step (before clone) is the earliest of all. */
export function stripStepLabel(step: string): string {
  const key: Record<string, Parameters<typeof t>[0]> = {
    clone: "scan.stripClone",
    files: "scan.stripFiles",
    log: "scan.stripLog",
    roadmap: "scan.stripRoadmap",
    write: "scan.stripWrite",
    started: "scan.stripStarted",
  };
  return key[step] !== undefined ? t(key[step]) : step;
}

/** The canonical order of the five steps of a job (GitHub; local: no
 *  `clone` — no download). */
export const STEP_ORDER = ["clone", "files", "log", "roadmap", "write"] as const;

/**
 * The readable label of the progress (DASHBOARD row, SPEC-013 —
 * historically in French: SPEC-045 goes through the catalogue, EN
 * becomes the source). No invented number: the total is omitted when
 * the server does not know it.
 */
export function progressLabel(
  progress: ScanProgressState,
  projectName: string | undefined,
): string {
  const target = projectName ?? t("scan.progressTarget", { id: progress.projectId });
  const steps: Record<string, Parameters<typeof t>[0]> = {
    clone: "scan.progressDownload",
    files: "scan.progressCounting",
    log: "scan.progressHistory",
    roadmap: "scan.progressRoadmap",
    write: "scan.progressWriting",
    started: "scan.progressStarting",
  };
  const step = steps[progress.step] !== undefined ? t(steps[progress.step]) : progress.step;
  if (progress.step === "files" && typeof progress.filesTotal === "number") {
    return t("scan.progressFilesDone", {
      target,
      done: progress.filesDone,
      total: progress.filesTotal,
    });
  }
  return t("scan.progressStep", { target, step });
}

/** The readable duration of a step/wait (local clock, approximate —
 *  the failure message carries the server truth): "12 s", "2 min". */
export function durationLabel(ms: number): string {
  const seconds = Math.max(0, Math.round(ms / 1000));
  if (seconds < 60) return `${seconds} s`;
  return `${Math.floor(seconds / 60)} min`;
}

/**
 * Waits for the jobs in flight to return to zero (SPEC-023 §5, bounded
 * SPEC-024): after a refresh is accepted (202), the SSE raises the counter
 * (`scan.started`) then brings it back down (`scan.done`/`scan.failed` —
 * the server closes every job in all cases). Returns as soon as the
 * counter is back to zero AFTER having risen — or as soon as `graceMs`
 * elapses without any start (no job triggered: empty base, all
 * locks held by jobs already counted elsewhere).
 *
 * SPEC-024 — the wait is BOUNDED: at the current scan ceiling + margin
 * (30 s), the function RETURNS with the verdict `"timed-out"` even if
 * the counter never returns to zero — the button exits with an honest
 * warning, never a perpetual wait (the scans continue on the
 * server side; the wave will end via the SSE and its wave reload, which
 * does NOT depend on the button).
 *
 * Pure by injection: `sleep` and `now` (the clock) are provided
 * (tested). `ceilingMs` is the scan ceiling + margin, read from the
 * `github_scan_timeout_s` setting by [`scanCeilingMs`] / [`ensureScanCeiling`].
 */
export type SettleVerdict = "settled" | "timed-out";

export interface WaitForJobsOptions {
  /** The injected sleep (the tests do not really wait). */
  sleep?: (ms: number) => Promise<void>;
  /** The injected clock (epoch ms). */
  now?: () => number;
  /** The wait window for the counter RISE (default 500 ms). */
  graceMs?: number;
  /** Scan ceiling + margin (default: 300 s + 30 s — the setting read
   *  locally when it exists, see [`scanCeilingMs`]). */
  ceilingMs?: number;
}

export async function waitForJobsToSettle(
  getCount: () => number,
  options: WaitForJobsOptions = {},
): Promise<SettleVerdict> {
  const sleep = options.sleep ?? ((ms) => new Promise((r) => setTimeout(r, ms)));
  const now = options.now ?? (() => Date.now());
  const graceMs = options.graceMs ?? 500;
  const ceilingMs = options.ceilingMs ?? scanCeilingMs(undefined);
  const start = now();
  // The 202 arrives BEFORE the SSE event `scan.started`: a small wait
  // window to see the counter rise (bounded by the same clock).
  while (getCount() === 0 && now() - start < graceMs) {
    await sleep(20);
  }
  if (getCount() === 0) return "settled";
  // The return to zero — bounded: at the ceiling + margin, control is handed back.
  while (getCount() > 0) {
    if (now() - start >= ceilingMs) return "timed-out";
    await sleep(50);
  }
  return "settled";
}

// ---------------------------------------------------------------------------
// SPEC-024 — the ceiling of the wait (the existing setting, + fixed margin)
// ---------------------------------------------------------------------------

/** The fixed margin above the scan ceiling (the job can close a little
 *  after the git kill: events and rendering take a few ms). */
export const SCAN_CEILING_MARGIN_MS = 30_000;

/** The default scan ceiling (setting absent or unreadable). */
export const DEFAULT_SCAN_TIMEOUT_S = 300;

/** Scan ceiling (seconds) → bound of the local wait (ms). */
export function scanCeilingMs(timeoutS: number | undefined): number {
  const seconds =
    typeof timeoutS === "number" && timeoutS > 0 ? timeoutS : DEFAULT_SCAN_TIMEOUT_S;
  return seconds * 1000 + SCAN_CEILING_MARGIN_MS;
}

/** The current ceiling, read once from the server setting (failure →
 *  default 300 s). The signal avoids asking the question again at every wave. */
export const scanCeilingMsSignal = signal<number | null>(null);

/** Reads `values.github_scan_timeout_s` (default 300 s if the read fails)
 *  and puts the ceiling in [`scanCeilingMsSignal`]. Returns the ceiling (ms). */
export async function ensureScanCeiling(): Promise<number> {
  const cached = scanCeilingMsSignal.value;
  if (cached !== null) return cached;
  try {
    const settings = await fetchSettings();
    const raw = settings.values.github_scan_timeout_s;
    const timeoutS = typeof raw === "number" ? raw : Number(raw);
    const ceiling = scanCeilingMs(Number.isFinite(timeoutS) ? timeoutS : undefined);
    scanCeilingMsSignal.value = ceiling;
    return ceiling;
  } catch {
    const ceiling = scanCeilingMs(undefined);
    scanCeilingMsSignal.value = ceiling;
    return ceiling;
  }
}

// ---------------------------------------------------------------------------
// SPEC-024 — the watchdog (a mute entry beyond the ceiling)
// ---------------------------------------------------------------------------

/**
 * Removes progress entries with NO event since
 * `ceilingMs` (scan ceiling + margin): a job cannot exceed the
 * scan ceiling — beyond it, the entry is dead, the server will say
 * nothing more (jobs waiting for a permit have no entry: `scan.started`
 * only leaves at scan entry). Pure: the current map + the clock →
 * the kept map and the removed ids (the caller decrements the counter,
 * bounded at 0, and the wave transition may trigger the reload).
 */
export function dropStaleProgress(
  current: ScanProgressMap,
  now: number,
  ceilingMs: number,
): { kept: ScanProgressMap; dropped: string[] } {
  const kept: ScanProgressMap = {};
  const dropped: string[] = [];
  for (const [projectId, entry] of Object.entries(current)) {
    const lastEvent = entry.stepAt ?? entry.startedAt;
    if (lastEvent !== undefined && now - lastEvent > ceilingMs) {
      dropped.push(projectId);
    } else {
      kept[projectId] = entry;
    }
  }
  return { kept, dropped };
}

// ---------------------------------------------------------------------------
// SPEC-024 — the reconciliation on SSE reconnection
// ---------------------------------------------------------------------------

export interface ReconnectReconciliation {
  /** The map of live scans, ghosts removed. */
  progress: ScanProgressMap;
  /** The counter re-calibrated on `activeScans` (the server truth). */
  jobsInFlight: number;
  /** The removed ids (the project is not `running` on the server side). */
  droppedPhantoms: string[];
  /** `true` when the wave reload must fire EXACTLY once:
   *  the LOCAL counter was > 0 and the server truth is 0. */
  waveReload: boolean;
}

/**
 * A single pass when the connection returns after a cut: `GET
 * /api/projects` + `GET /api/storage` then (a) any progress entry
 * whose project is not `running` on the server side is REMOVED (the
 * ghosts die); (b) the counter is re-calibrated on `activeScans`; (c)
 * the wave reload fires exactly once if the local counter
 * was > 0 and the server truth is 0. Entries whose project is
 * `running` stay — the next event or the watchdog will see to them.
 * Pure (tested): network reads belong to the caller.
 */
export function reconcileOnReconnect(
  progress: ScanProgressMap,
  jobsInFlight: number,
  runningProjectIds: ReadonlySet<string>,
  activeScans: number,
): ReconnectReconciliation {
  const kept: ScanProgressMap = {};
  const droppedPhantoms: string[] = [];
  for (const [projectId, entry] of Object.entries(progress)) {
    if (runningProjectIds.has(projectId)) {
      kept[projectId] = entry;
    } else {
      droppedPhantoms.push(projectId);
    }
  }
  return {
    progress: kept,
    jobsInFlight: Math.max(0, activeScans),
    droppedPhantoms,
    waveReload: jobsInFlight > 0 && activeScans === 0,
  };
}

// ---------------------------------------------------------------------------
// SPEC-024 — the wave: ONE single summary reload per transition
// ---------------------------------------------------------------------------

/** The state of the current wave: opened at the first job seen (or at the
 *  local 202), closed when the counter returns to zero. `total` is known
 *  ONLY if the wave was opened locally (the 202 `triggered`) —
 *  never invented (auto-refresh triggered elsewhere, scan started elsewhere:
 *  the end count stays accurate, the total is omitted). */
export interface ScanWaveState {
  /** Local instant of the wave opening (epoch ms) — the chronometer. */
  startedAt: number;
  /** The total of the 202, or `null` (unknown total — never invented). */
  total: number | null;
  /** The number of counted ends (`scan.done` + `scan.failed`). */
  done: number;
}

export const scanWave = signal<ScanWaveState | null>(null);

/** Opens (or leaves open) the wave. Called by the local 202 with the
 *  `triggered`, or by the counter rise (unknown total). The original
 *  `startedAt` wins — an already open wave does not re-open; the local
 *  total COMPLETES an open wave without a total (the
 *  `scan.started` events of a wave triggered elsewhere can precede the
 *  local 202: the 202 total is true, nothing is invented). */
export function waveOpened(total: number | null, now: number = Date.now()): ScanWaveState {
  const current = scanWave.value;
  if (current) {
    const upgraded = upgradeWaveTotal(current, total);
    scanWave.value = upgraded;
    return upgraded;
  }
  const wave: ScanWaveState = { startedAt: now, total, done: 0 };
  scanWave.value = wave;
  return wave;
}

/** Pure: the local total fills an open wave without a total (never
 *  the other way around — a known total is not rewritten). */
export function upgradeWaveTotal(
  state: ScanWaveState,
  total: number | null,
): ScanWaveState {
  if (state.total === null && total !== null) return { ...state, total };
  return state;
}

/**
 * The transition of the job counter (pure): opened at > 0 (rising
 * guard — a 0 → 0 does not count), the reload fires EXACTLY
 * once on the return to zero, whatever the cause of the descent
 * (SSE event, reconciliation, watchdog).
 */
export function waveTransition(
  wasOpen: boolean,
  count: number,
): { open: boolean; reload: boolean } {
  if (count > 0) return { open: true, reload: false };
  return { open: false, reload: wasOpen };
}

/** The local (module) wave counter: `true` as soon as the counter has
 *  risen — the reload only fires once per wave. */
let waveOpenLocal = false;

/** The wave reload installed by the app ([`trackJobsCounter`]). */
let waveSettledHandler: (() => void) | null = null;

/** The app registers WHAT reloads the summary (a single call). */
export function onWaveSettled(handler: () => void): void {
  waveSettledHandler = handler;
}

/**
 * The job counter watcher (installed ONCE by the app): opens the wave
 * on the rise (outside the local 202 — unknown total), closes on the descent
 * and triggers the reload EXACTLY once. Returns the unsubscribe.
 */
export function trackJobsCounter(): () => void {
  return scanJobsInFlight.subscribe((count) => {
    const transition = waveTransition(waveOpenLocal, count);
    waveOpenLocal = transition.open;
    if (transition.open) {
      waveOpened(null);
    }
    if (transition.reload) {
      scanWave.value = null;
      waveSettledHandler?.();
    }
  });
}

/** The wave state follows the events (pure): opened at the first job
 *  seen, one more end at `scan.done`/`scan.failed` (the counter —
 *  `scanJobsInFlight` — governs the closing, not this count). */
export function nextWaveState(
  state: ScanWaveState | null,
  event: ScanServerEvent,
  now: number = Date.now(),
): ScanWaveState | null {
  switch (event.event) {
    case "scan.started":
      return state ?? { startedAt: now, total: null, done: 0 };
    case "scan.done":
    case "scan.failed":
      return state ? { ...state, done: state.done + 1 } : state;
    default:
      return state;
  }
}

// ---------------------------------------------------------------------------
// SPEC-024 — the aggregated line and the table state
// ---------------------------------------------------------------------------

/** The derived aggregated line (the dashboard strip): how many projects
 *  of the wave are REALLY in progress (what the table shows —
 *  `projects.status = running`, the hydration), the earliest step in
 *  flight, the end count and the total ONLY if it is known
 *  locally. Amended (D1 proof review): the announced count = the
 *  `running` projects, NEVER the number of progress entries (the
 *  active pool slots) — the strip and the rows can no longer
 *  contradict each other. */
export interface AggregateLine {
  /** How many projects are scanning (the label says "1 project"). */
  scanning: number;
  /** The user-facing label of the earliest step in flight — `null` when
   *  the page has seen NO entry (loaded mid-scan: the step is not
   *  invented). */
  step: string | null;
  /** The end count of the wave (accurate even without a total). */
  done: number;
  /** The total of the wave — `null` if the wave was not opened
   *  locally: the "x of y" is OMITTED, never invented. */
  total: number | null;
}

/** The strip computation input (pure). */
export interface AggregateLineInput {
  map: ScanProgressMap;
  wave: ScanWaveState | null;
  /** The `running` projects per the hydration (`projectsData`): the
   *  same source as the row dots — the strip and the table
   *  can no longer contradict each other. */
  runningCount: number;
}

/** The earliest step (canonical order `clone → files → log → roadmap →
 *  write`) among the scans in flight; `started` (before all) precedes. */
export function earliestStep(map: ScanProgressMap): string {
  let best: string | null = null;
  let bestRank = Number.POSITIVE_INFINITY;
  for (const entry of Object.values(map)) {
    // `started` is not in the canonical order: it PRECEDES it (-1).
    const rank = entry.step === "started" ? -1 : STEP_ORDER.indexOf(entry.step as (typeof STEP_ORDER)[number]);
    if (rank < bestRank) {
      bestRank = rank;
      best = entry.step;
    }
  }
  return best ?? "started";
}

/** The current aggregated line (pure): `null` outside a scan — the strip
 *  is transparent (the slot itself stays reserved). The count comes from
 *  `runningCount`; the progress entries only serve as transient
 *  fallback (entries seen in session before the hydration knows the
 *  toggles — a few ms) and for the step. */
export function aggregateStripLine(
  input: AggregateLineInput,
): AggregateLine | null {
  const entries = Object.keys(input.map).length;
  const scanning = input.runningCount > 0 ? input.runningCount : entries;
  if (scanning === 0) return null;
  return {
    scanning,
    step: entries > 0 ? stripStepLabel(earliestStep(input.map)) : null,
    done: input.wave?.done ?? 0,
    total: input.wave?.total ?? null,
  };
}

/** The full strip label: "Scanning 4 projects · reading
 *  history · 12 of 31 done" — the "x of y" APPEARS only if the total
 *  is known locally, the step only if the page has seen one (never
 *  invented). SPEC-045: labels from the catalogue. */
export function stripLabel(line: AggregateLine): string {
  const noun = line.scanning === 1
    ? t("scan.scanningOne")
    : t("scan.scanningMany", { n: line.scanning });
  const parts = [noun];
  if (line.step !== null) parts.push(line.step);
  if (line.total !== null) {
    parts.push(t("scan.doneOf", { done: line.done, total: line.total }));
  }
  return parts.join(" · ");
}

/** The state of a TABLE row (and of the detail page, same rule):
 *  the state comes from `projectsData` (`/api/projects`, `status`), not from
 *  a heuristic on the numbers. `scanning` and `failed` keep the
 *  numbers of the last scan (never greyed out); `na` is RESERVED for
 *  the absence of any data (never scanned, failure without snapshot —
 *  greyed row, "—" cells); `ok` has no dot. */
export type ProjectTableState = "scanning" | "failed" | "na" | "ok";

export function projectTableState(
  pc: { available: boolean },
  status: string | undefined,
): ProjectTableState {
  if (status === "running") return "scanning";
  if (!pc.available) return "na";
  if (status === "error") return "failed";
  return "ok";
}
