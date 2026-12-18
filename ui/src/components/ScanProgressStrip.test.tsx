// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "preact";
import ScanProgressStrip from "./ScanProgressStrip";
import { scanProgressMap, scanWave } from "../lib/scan-progress";
import { projectsData } from "../lib/stores";
import type { ProjectInfo } from "../lib/generated/ProjectInfo";
import type { ScanProgressMap, ScanWaveState } from "../lib/scan-progress";

/**
 * Component tests of the aggregate strip (SPEC-024, mockups 01–03): the
 * slot is ONE reserved-height single node — same node, same class,
 * no element added to the flow — for 0, 1 and 4 progress entries
 * (the constant height is guaranteed by the STRUCTURE, not by a
 * layout measurement); and the clock advances (a one-second tick makes
 * it re-read the clock — it no longer freezes at the last render's
 * value). D1 proof review: the announced count = the `running`
 * projects of `projectsData` (the same source as the chips), never the
 * pool's slots.
 */

function progress(id: string, step = "log"): ScanProgressMap[string] {
  return { projectId: id, step, filesDone: 0, stepAt: 0 };
}

function waveAt(startedAt: number): ScanWaveState {
  return { startedAt, total: null, done: 0 };
}

/** A minimal `ProjectInfo`: only the chip reads `id` + `status`. */
function runningProject(id: string): ProjectInfo {
  return {
    id,
    name: `p-${id}`,
    path: `/p/${id}`,
    sourceKind: "local",
    source: { kind: "local", path: `/p/${id}` },
    keepOffline: false,
    status: "running",
    error: null,
    timezone: "Europe/Paris",
    blacklist: [],
    testsGlobs: [],
    roadmapGlobs: [],
    color: null,
    legacyId: null,
    importedUntil: null,
    createdAt: "2026-12-10T00:00:00+00:00",
    updatedAt: "2026-12-10T00:00:00+00:00",
    available: true,
    hasReadme: false,
    headHash: null,
    hashFull: null,
    lastScannedAt: null,
  } as unknown as ProjectInfo;
}

describe("progress_strip_height_is_constant", () => {
  let container: HTMLElement;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    scanProgressMap.value = {};
    scanWave.value = null;
    projectsData.value = [];
  });

  afterEach(() => {
    render(null, container);
    container.remove();
    scanProgressMap.value = {};
    scanWave.value = null;
    projectsData.value = [];
  });

  const slots = () => container.querySelectorAll("[data-scan-slot]");

  it("renders ONE reserved slot at rest (transparent, nothing else in the flow)", () => {
    render(<ScanProgressStrip />, container);
    expect(slots().length).toBe(1);
    // The slot is empty out of scan — no content node added to the flow.
    expect(slots()[0].children.length).toBe(0);
    expect(slots()[0].classList.contains("busy")).toBe(false);
  });

  it("renders the SAME single slot with 1 entry — the strip lives INSIDE it", () => {
    scanProgressMap.value = { "1": progress("1") };
    scanWave.value = waveAt(0);
    projectsData.value = [runningProject("1")];
    render(<ScanProgressStrip />, container);
    // Still ONE slot node (not one more line in the flow): the
    // pool's rotations no longer change the page height.
    expect(slots().length).toBe(1);
    expect(slots()[0].classList.contains("busy")).toBe(true);
    expect(slots()[0].querySelector(".scan-strip")).not.toBeNull();
    expect(slots()[0].children.length).toBe(1);
  });

  it("renders the SAME single slot with 4 entries (the pool rotating)", () => {
    scanProgressMap.value = {
      "1": progress("1", "clone"),
      "2": progress("2", "files"),
      "3": progress("3", "log"),
      "4": progress("4", "write"),
    };
    scanWave.value = waveAt(0);
    projectsData.value = [
      runningProject("1"),
      runningProject("2"),
      runningProject("3"),
      runningProject("4"),
    ];
    render(<ScanProgressStrip />, container);
    expect(slots().length).toBe(1);
    expect(slots()[0].querySelectorAll(".scan-strip").length).toBe(1);
    // The aggregate line tells the table's truth: 4 `running` projects,
    // the earliest step.
    const label = slots()[0].querySelector(".scan-strip")?.textContent ?? "";
    expect(label).toContain("Scanning 4 projects");
    expect(label).toContain("download repository");
  });

  it("counts RUNNING projects, never pool slots (wave wider than the pool)", () => {
    // D1: 4 progress entries (the active slots) but 8 `running` projects
    // per hydration — the strip says "Scanning 8
    // projects", like the 8 chip rows.
    scanProgressMap.value = {
      "1": progress("1", "log"),
      "2": progress("2", "log"),
      "3": progress("3", "log"),
      "4": progress("4", "log"),
    };
    scanWave.value = { startedAt: 0, total: 8, done: 0 };
    projectsData.value = Array.from({ length: 8 }, (_, i) =>
      runningProject(String(i + 1)),
    );
    render(<ScanProgressStrip />, container);
    const label = slots()[0].querySelector(".scan-strip")?.textContent ?? "";
    expect(label).toContain("Scanning 8 projects");
  });

  it("stays visible (hydration transient) when entries are seen but statuses lag", () => {
    // A few-ms transient: entries seen, silent hydration — the
    // strip stays displayed with the entries count (never empty).
    scanProgressMap.value = { "1": progress("1") };
    scanWave.value = waveAt(0);
    projectsData.value = [];
    render(<ScanProgressStrip />, container);
    expect(slots()[0].classList.contains("busy")).toBe(true);
    const label = slots()[0].querySelector(".scan-strip")?.textContent ?? "";
    expect(label).toContain("Scanning 1 project");
  });

  it("comes back to the same empty slot when the wave closes", () => {
    scanProgressMap.value = { "1": progress("1") };
    scanWave.value = waveAt(0);
    projectsData.value = [runningProject("1")];
    render(<ScanProgressStrip />, container);
    scanProgressMap.value = {};
    scanWave.value = null;
    projectsData.value = [];
    render(<ScanProgressStrip />, container);
    expect(slots().length).toBe(1);
    expect(slots()[0].children.length).toBe(0);
  });
});

describe("elapsed_label_ticks_every_second", () => {
  let container: HTMLElement;

  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(0);
    container = document.createElement("div");
    document.body.appendChild(container);
    scanProgressMap.value = { "1": progress("1") };
    scanWave.value = waveAt(0);
    projectsData.value = [runningProject("1")];
  });

  afterEach(() => {
    render(null, container);
    container.remove();
    vi.useRealTimers();
    scanProgressMap.value = {};
    scanWave.value = null;
    projectsData.value = [];
  });

  it("the elapsed label re-renders each second without any SSE event", async () => {
    render(<ScanProgressStrip />, container);
    const elapsed = () =>
      container.querySelector(".scan-strip .elapsed")?.textContent ?? "";
    // At t=0: the clock just opened.
    expect(elapsed()).toBe("0 s");
    // A one-second tick makes the clock RE-READ: the displayed time
    // advances without any event (the bug: frozen at the last render).
    await vi.advanceTimersByTimeAsync(1_000);
    expect(elapsed()).toBe("1 s");
    await vi.advanceTimersByTimeAsync(60_000);
    expect(elapsed()).toBe("1 min");
  });
});
