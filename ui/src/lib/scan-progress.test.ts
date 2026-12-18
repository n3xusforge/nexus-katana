import { describe, expect, it } from "vitest";
import {
  aggregateStripLine,
  dropStaleProgress,
  durationLabel,
  earliestStep,
  nextJobsInFlight,
  nextScanProgress,
  nextWaveState,
  progressLabel,
  projectTableState,
  reconcileOnReconnect,
  scanCeilingMs,
  SCAN_CEILING_MARGIN_MS,
  stepLabel,
  STEP_ORDER,
  stripLabel,
  upgradeWaveTotal,
  waitForJobsToSettle,
  waveTransition,
  type ScanProgressMap,
  type ScanServerEvent,
  type ScanWaveState,
} from "./scan-progress";

/** The server events (SPEC-013/023 formats). */
const started = (id: string): ScanServerEvent => ({
  event: "scan.started",
  project_id: id,
  kind: "cold",
});
const progress = (
  id: string,
  step: string,
  done = 0,
  total?: number,
): ScanServerEvent => ({
  event: "scan.progress",
  project_id: id,
  step,
  files_done: done,
  ...(total !== undefined ? { files_total: total } : {}),
});
const doneEv = (id: string): ScanServerEvent => ({
  event: "scan.done",
  project_id: id,
  duration_ms: 1234,
  snapshots_written: 2,
});
const failedEv = (id: string): ScanServerEvent => ({
  event: "scan.failed",
  project_id: id,
  error: "ref not found: main",
  duration_ms: 1500,
});

describe("nextScanProgress", () => {
  it("opens the progress on scan.started (per-project map)", () => {
    const state = nextScanProgress({}, started("3"), 1000);
    expect(state["3"]).toEqual({
      projectId: "3",
      step: "started",
      filesDone: 0,
      startedAt: 1000,
      stepAt: 1000,
    });
  });

  it("updates step and file counters on scan.progress, keeping the start time", () => {
    let state: ScanProgressMap = nextScanProgress({}, started("3"), 1000);
    state = nextScanProgress(state, progress("3", "clone"), 1200);
    expect(state["3"].step).toBe("clone");
    expect(state["3"].startedAt).toBe(1000);
    state = nextScanProgress(state, progress("3", "files", 128, 300), 1400);
    expect(state["3"]).toMatchObject({
      projectId: "3",
      step: "files",
      filesDone: 128,
      filesTotal: 300,
      startedAt: 1000,
    });
    // The total is optional (log/roadmap/write steps).
    state = nextScanProgress(state, progress("3", "log"), 1600);
    expect(state["3"]).toMatchObject({ step: "log", filesTotal: undefined });
  });

  it("tracks SEVERAL projects at once (a global scan runs many jobs)", () => {
    let state = nextScanProgress({}, started("1"), 1000);
    state = nextScanProgress(state, started("2"), 1100);
    expect(Object.keys(state).sort()).toEqual(["1", "2"]);
    state = nextScanProgress(state, progress("1", "files", 5, 9), 1200);
    expect(state["2"].step).toBe("started");
    expect(state["1"].step).toBe("files");
  });

  it("closes the progress on scan.done and scan.failed", () => {
    let state: ScanProgressMap = nextScanProgress({}, started("3"), 1000);
    state = nextScanProgress(state, progress("3", "files", 300, 300), 1200);
    state = nextScanProgress(state, doneEv("3"), 1400);
    expect(state).toEqual({});
    state = nextScanProgress(state, started("4"), 2000);
    state = nextScanProgress(state, failedEv("4"), 2200);
    expect(state).toEqual({});
  });

  it("ignores unknown events (tolerant to server evolution)", () => {
    const state: ScanProgressMap = nextScanProgress({}, started("3"), 1000);
    const unknown = {
      event: "scan.something",
      project_id: "3",
    } as unknown as ScanServerEvent;
    expect(nextScanProgress(state, unknown)).toBe(state);
  });
});

describe("nextJobsInFlight (SPEC-023 §5: the RefreshButton counter)", () => {
  it("counts started (+1) and done/failed (−1), never negative", () => {
    let count = nextJobsInFlight(0, started("1"));
    expect(count).toBe(1);
    count = nextJobsInFlight(count, started("2"));
    expect(count).toBe(2);
    count = nextJobsInFlight(count, progress("1", "files", 1, 2));
    expect(count).toBe(2);
    count = nextJobsInFlight(count, doneEv("1"));
    expect(count).toBe(1);
    count = nextJobsInFlight(count, failedEv("2"));
    expect(count).toBe(0);
    // Clamped at zero: a page that missed a started never drops below 0.
    count = nextJobsInFlight(count, doneEv("3"));
    expect(count).toBe(0);
  });
});

describe("waitForJobsToSettle", () => {
  it("returns immediately when no job is in flight after the grace", async () => {
    const sleeps: number[] = [];
    const sleep = (ms: number): Promise<void> => {
      sleeps.push(ms);
      return Promise.resolve();
    };
    const verdict = await waitForJobsToSettle(() => 0, { sleep, graceMs: 100 });
    // The counter never rose: wait out the grace then exit.
    expect(sleeps.length).toBeGreaterThan(0);
    expect(verdict).toBe("settled");
  });

  it("waits for the counter to rise then fall back to zero", async () => {
    let count = 0;
    const sleeps: number[] = [];
    const sleep = (ms: number): Promise<void> => {
      sleeps.push(ms);
      // The counter rises after the first wait, falls back after the 3rd.
      if (sleeps.length === 1) count = 1;
      if (sleeps.length >= 3) count = 0;
      return Promise.resolve();
    };
    const verdict = await waitForJobsToSettle(() => count, { sleep, graceMs: 5_000 });
    expect(sleeps.length).toBeGreaterThanOrEqual(3);
    expect(verdict).toBe("settled");
  });

  it("gives up on the rise when no job starts within the grace", async () => {
    // A silent 409: the button must not stay a spinner forever.
    let now = 0;
    const sleep = (): Promise<void> => {
      now += 100;
      return Promise.resolve();
    };
    const verdict = await waitForJobsToSettle(() => 0, {
      sleep,
      now: () => now,
      graceMs: 500,
    });
    expect(now).toBeGreaterThanOrEqual(500);
    expect(verdict).toBe("settled");
  });

  it("jobs_in_flight_wait_is_bounded — renders the hand at the ceiling with the verdict timed-out", async () => {
    // SPEC-024 (client-side decision A): the Refresh button's perpetual
    // wait. The counter NEVER returns to zero: at the scan ceiling
    // + margin, the hand is returned with `timed-out` (the button exits in
    // an honest warning; scans keep going server-side).
    let now = 0;
    const sleep = (): Promise<void> => {
      now += 1_000;
      return Promise.resolve();
    };
    const ceilingMs = scanCeilingMs(300); // 300 s + margin
    const verdict = await waitForJobsToSettle(() => 4, {
      sleep,
      now: () => now,
      graceMs: 100,
      ceilingMs,
    });
    expect(verdict).toBe("timed-out");
    // The bound is indeed the ceiling (+ margin), not one second more:
    // the loop stops as soon as `now - start >= ceilingMs`.
    expect(now).toBeLessThanOrEqual(ceilingMs + 1_000);
    // The fixed margin sits above the scan ceiling.
    expect(SCAN_CEILING_MARGIN_MS).toBe(30_000);
    expect(scanCeilingMs(300)).toBe(300_000 + 30_000);
    expect(scanCeilingMs(undefined)).toBe(300_000 + 30_000);
  });
});

describe("progressLabel (dashboard, SPEC-013)", () => {
  it("shows the file counter when the total is known", () => {
    const label = progressLabel(
      {
        projectId: "3",
        step: "files",
        filesDone: 128,
        filesTotal: 300,
        startedAt: 0,
        stepAt: 0,
      },
      "basic",
    );
    expect(label).toContain("128/300");
    expect(label).toContain("basic");
  });

  it("falls back to the step name and the raw project id", () => {
    const label = progressLabel(
      {
        projectId: "7",
        step: "log",
        filesDone: 0,
        startedAt: 0,
        stepAt: 0,
      },
      undefined,
    );
    // SPEC-045: labels from the catalogue, EN source (the module's
    // historical French texts moved to the catalogue).
    expect(label).toContain("commit history");
    expect(label).toContain("project 7");
  });
});

describe("the step vocabulary (SPEC-023)", () => {
  it("five steps, SSE keys and user labels aligned (EN catalogue)", () => {
    expect(STEP_ORDER).toEqual(["clone", "files", "log", "roadmap", "write"]);
    // SPEC-045: the labels come from the catalogue (stepLabel) — same
    // EN texts, different provenance.
    expect(stepLabel("clone")).toBe("Download repository");
    expect(stepLabel("files")).toBe("Reading files");
    expect(stepLabel("log")).toBe("Reading history");
    expect(stepLabel("roadmap")).toBe("Roadmaps");
    expect(stepLabel("write")).toBe("Writing snapshots");
    // An unknown step: the raw key (unchanged behavior).
    expect(stepLabel("mystery")).toBe("mystery");
  });

  it("durationLabel reads like the mockups (12 s, 2 min)", () => {
    expect(durationLabel(12_400)).toBe("12 s");
    expect(durationLabel(125_000)).toBe("2 min");
    expect(durationLabel(-5)).toBe("0 s");
  });
});

// ---------------------------------------------------------------------------
// SPEC-024 — client-side ghost-free scans
// ---------------------------------------------------------------------------

describe("reconnect_reconciles_the_counter_and_drops_phantom_progress", () => {
  it("drops the entries whose project is not running server-side", () => {
    // An SSE drop during a wave: on reconnect, the server
    // says `running` = {2} only — project 1's entry is a
    // ghost, it dies; project 2's stays.
    const progress: ScanProgressMap = {
      "1": { projectId: "1", step: "log", filesDone: 0, stepAt: 100 },
      "2": { projectId: "2", step: "files", filesDone: 3, filesTotal: 9, stepAt: 100 },
    };
    const r = reconcileOnReconnect(progress, 2, new Set(["2"]), 1);
    expect(Object.keys(r.progress)).toEqual(["2"]);
    expect(r.droppedPhantoms).toEqual(["1"]);
    // (b) the counter is realigned on `activeScans` — the server truth.
    expect(r.jobsInFlight).toBe(1);
  });

  it("fires the wave reload EXACTLY once when the local counter was > 0 and the server truth is 0", () => {
    const r = reconcileOnReconnect(
      { "1": { projectId: "1", step: "log", filesDone: 0, stepAt: 100 } },
      2,
      new Set(),
      0,
    );
    expect(r.waveReload).toBe(true);
    expect(r.jobsInFlight).toBe(0);
    expect(r.droppedPhantoms).toEqual(["1"]);
  });

  it("does not reload when nothing was in flight locally", () => {
    const r = reconcileOnReconnect({}, 0, new Set(), 0);
    expect(r.waveReload).toBe(false);
  });
});

describe("a_stale_progress_entry_is_dropped_after_the_scan_ceiling", () => {
  it("drops the entry silent beyond the ceiling and keeps the live ones", () => {
    // A job cannot exceed the scan ceiling: an entry with
    // no event since ceiling + margin is DEAD (the server will
    // say nothing more) — it is removed, live ones stay.
    const ceiling = scanCeilingMs(300);
    const progress: ScanProgressMap = {
      dead: { projectId: "dead", step: "log", filesDone: 0, stepAt: 0 },
      alive: { projectId: "alive", step: "files", filesDone: 1, filesTotal: 2, stepAt: 1_000 },
    };
    const { kept, dropped } = dropStaleProgress(progress, ceiling + 500, ceiling);
    expect(dropped).toEqual(["dead"]);
    expect(Object.keys(kept)).toEqual(["alive"]);
  });

  it("keeps an entry whose last event is still inside the ceiling", () => {
    const ceiling = scanCeilingMs(300);
    const progress: ScanProgressMap = {
      recent: { projectId: "recent", step: "write", filesDone: 0, stepAt: ceiling - 1 },
    };
    const { kept, dropped } = dropStaleProgress(progress, ceiling + 2_000, ceiling);
    expect(dropped).toEqual([]);
    expect(kept["recent"]).toBeDefined();
  });
});

describe("one_summary_reload_per_scan_wave", () => {
  it("opens on the rise, reloads ONCE on the fall back to zero", () => {
    // The > 0 → 0 transition ("rise" guard) — once, whatever
    // causes the fall (SSE, reconciliation, watchdog).
    let open = false;
    let reloads = 0;
    const step = (count: number) => {
      const t = waveTransition(open, count);
      open = t.open;
      if (t.reload) reloads++;
    };
    step(0); // at rest: nothing
    step(1); // the wave opens
    step(2);
    step(1);
    step(1);
    step(0); // the wave closes: ONE reload
    step(0); // at rest: nothing more
    step(3); // a new wave
    step(0); // a second reload for the second wave
    expect(reloads).toBe(2);
  });

  it("never reloads on a flat zero (no mount, no reload)", () => {
    let open = false;
    let reloads = 0;
    for (let i = 0; i < 5; i++) {
      const t = waveTransition(open, 0);
      open = t.open;
      if (t.reload) reloads++;
    }
    expect(reloads).toBe(0);
  });

  it("the wave state counts the finishes and survives a missed started", () => {
    const started: ScanServerEvent = {
      event: "scan.started",
      project_id: "1",
      kind: "cold",
    };
    const done: ScanServerEvent = {
      event: "scan.done",
      project_id: "1",
      duration_ms: 12,
      snapshots_written: 1,
    };
    let wave: ScanWaveState | null = null;
    wave = nextWaveState(wave, started, 1_000);
    expect(wave).toEqual({ startedAt: 1_000, total: null, done: 0 });
    wave = nextWaveState(wave, done, 2_000);
    wave = nextWaveState(wave, done, 3_000);
    expect(wave).toEqual({ startedAt: 1_000, total: null, done: 2 });
    // A `done` without an open wave (page loaded mid-run) does not
    // invent it: the counter (`trackJobsCounter`) opens the wave.
    expect(nextWaveState(null, done, 4_000)).toBeNull();
    // An already-open wave does not reopen (the 202 keeps the total).
    const open: ScanWaveState = { startedAt: 1_000, total: 6, done: 0 };
    expect(nextWaveState(open, started, 5_000)).toBe(open);
  });

  it("upgradeWaveTotal — the local 202 fills a wave opened without a total", () => {
    // The `scan.started` of a wave triggered elsewhere can precede
    // the LOCAL 202 (jobs start before the answer): the 202's total is
    // true and fills the wave — without rewriting a known total, nor
    // touching the clock.
    const opened: ScanWaveState = { startedAt: 1_000, total: null, done: 2 };
    expect(upgradeWaveTotal(opened, 10)).toEqual({
      startedAt: 1_000,
      total: 10,
      done: 2,
    });
    const known: ScanWaveState = { startedAt: 1_000, total: 6, done: 0 };
    expect(upgradeWaveTotal(known, 10)).toBe(known);
    expect(upgradeWaveTotal(opened, null)).toBe(opened);
  });
});

describe("aggregate_line_never_invents_the_wave_total", () => {
  it("omits the \"x of y\" when the wave was not opened locally", () => {
    // Scan started ELSEWHERE (another tab's auto-refresh, another
    // machine's click): the wave is open without a total — the finish
    // count stays true, the total is OMITTED, never invented.
    const map: ScanProgressMap = {
      "1": { projectId: "1", step: "log", filesDone: 0, stepAt: 100 },
      "2": { projectId: "2", step: "files", filesDone: 3, filesTotal: 9, stepAt: 100 },
    };
    const line = aggregateStripLine({
      map,
      wave: { startedAt: 1_000, total: null, done: 5 },
      runningCount: 2,
    });
    expect(line).toEqual({
      scanning: 2,
      step: "reading files",
      done: 5,
      total: null,
    });
    const label = stripLabel(line!);
    expect(label).toBe("Scanning 2 projects · reading files");
    expect(label).not.toContain(" of ");
    expect(label).not.toContain("done");
  });

  it("shows the \"x of y\" only when the wave was opened locally", () => {
    const map: ScanProgressMap = {
      "1": { projectId: "1", step: "log", filesDone: 0, stepAt: 100 },
    };
    const line = aggregateStripLine({
      map,
      wave: { startedAt: 1_000, total: 31, done: 12 },
      runningCount: 1,
    });
    expect(line!.total).toBe(31);
    expect(stripLabel(line!)).toBe("Scanning 1 project · reading history · 12 of 31 done");
  });

  it("the earliest canonical step wins and the strip is null at rest", () => {
    const map: ScanProgressMap = {
      late: { projectId: "late", step: "write", filesDone: 0, stepAt: 100 },
      early: { projectId: "early", step: "clone", filesDone: 0, stepAt: 100 },
    };
    expect(earliestStep(map)).toBe("clone");
    const line = aggregateStripLine({
      map,
      wave: { startedAt: 0, total: 3, done: 1 },
      runningCount: 2,
    });
    expect(stripLabel(line!)).toBe("Scanning 2 projects · download repository · 1 of 3 done");
    // Out of scan: no line — the strip is transparent.
    expect(aggregateStripLine({ map: {}, wave: null, runningCount: 0 })).toBeNull();
  });

  it("omits the step when the page has seen NO entry (loaded mid-wave)", () => {
    // `running` projects (hydration) but no entry seen in session:
    // the count follows the table, the step is NOT invented.
    const line = aggregateStripLine({ map: {}, wave: null, runningCount: 3 });
    expect(line).toEqual({ scanning: 3, step: null, done: 0, total: null });
    expect(stripLabel(line!)).toBe("Scanning 3 projects");
  });
});

describe("strip_counts_running_projects_not_pool_slots (wave wider than the pool)", () => {
  it("the strip counts RUNNING projects (the table's truth), never progress entries", () => {
    // D1: four progress entries (the pool's active slots)
    // but EIGHT `running` projects per hydration — the strip says
    // "Scanning 8 projects", like the EIGHT chip rows.
    const map: ScanProgressMap = {
      "1": { projectId: "1", step: "log", filesDone: 0, stepAt: 100 },
      "2": { projectId: "2", step: "log", filesDone: 0, stepAt: 100 },
      "3": { projectId: "3", step: "log", filesDone: 0, stepAt: 100 },
      "4": { projectId: "4", step: "log", filesDone: 0, stepAt: 100 },
    };
    const line = aggregateStripLine({
      map,
      wave: { startedAt: 1_000, total: 8, done: 0 },
      runningCount: 8,
    });
    expect(line!.scanning).toBe(8);
    expect(stripLabel(line!)).toContain("Scanning 8 projects");
    // The strip and the table say the same thing: eight "Scanning"
    // chip rows ⇔ eight `running` projects ⇔ "Scanning 8 projects".
  });

  it("falls back to the seen entries only in the hydration transient (no contradiction)", () => {
    // A few-ms transient: the `scan.started` are seen but
    // hydration does not know the flips yet — the strip stays
    // displayed (it does not blink) with the entries count.
    const map: ScanProgressMap = {
      "1": { projectId: "1", step: "clone", filesDone: 0, stepAt: 100 },
    };
    const line = aggregateStripLine({ map, wave: null, runningCount: 0 });
    expect(line!.scanning).toBe(1);
  });
});

describe("running_project_keeps_its_last_numbers + n_a_badge_is_reserved_to_projects_without_any_data", () => {
  it("running maps to Scanning — N/A and \"—\" are gone from that state", () => {
    // Decision B in table view: a `running` project can no longer be N/A
    // or greyed — the word-chip carries the state.
    expect(projectTableState({ available: true }, "running")).toBe("scanning");
    // Even a `running` WITHOUT a snapshot (first indexing) is
    // `available` server-side (rule ok || running || snapshot) — and
    // client-side the chip follows the status, never the figures.
    expect(projectTableState({ available: false }, "running")).toBe("scanning");
  });

  it("an error WITH numbers maps to Failed (not N/A)", () => {
    expect(projectTableState({ available: true }, "error")).toBe("failed");
  });

  it("N/A is reserved to the two no-data cases", () => {
    // Failure without a snapshot OR never scanned: only these cases stay
    // N/A (greyed row, "—" cells).
    expect(projectTableState({ available: false }, "error")).toBe("na");
    expect(projectTableState({ available: false }, undefined)).toBe("na");
    // An `ok` has no chip at all.
    expect(projectTableState({ available: true }, "ok")).toBe("ok");
    // The reverse regression is locked: N/A never on `running`
    // nor on a failure with data.
    expect(projectTableState({ available: true }, "running")).not.toBe("na");
  });
});
