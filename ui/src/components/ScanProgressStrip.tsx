import { useEffect, useState } from "preact/hooks";
import { useT } from "../i18n";
import {
  aggregateStripLine,
  dropStaleProgress,
  durationLabel,
  ensureScanCeiling,
  scanCeilingMs,
  scanCeilingMsSignal,
  scanJobsInFlight,
  scanProgressMap,
  scanWave,
  stripLabel,
} from "../lib/scan-progress";
import { projectsData } from "../lib/stores";

/**
 * The aggregated progress strip (SPEC-024, mockups 01–03): the SLOT
 * always exists between the title bar and the content — FIXED height
 * per width step (one line on desktop, two reserved at 360 px),
 * transparent outside a scan — the page never moves by a single pixel between 0, 1
 * and 4 scans (the pool rotations no longer push the content). The
 * label is aggregated: "Scanning 4 projects · reading history · 12 of
 * 31 done" + live chronometer; the announced count = the `running` projects
 * per the hydration (`projectsData`) — the SAME source as the row
 * dots: the strip and the table can no longer contradict each other
 * (D1 proof review); the "x of y" only appears if the wave was
 * opened locally (never invented). The per-project detail stays in
 * Settings — nothing is duplicated.
 *
 * The component ALSO installs the one-second tick (the chronometer advances) and the
 * watchdog (a mute entry beyond the ceiling is removed, the
 * counter decremented, the wave transition may trigger the
 * reload) — installed as long as the progress map is not empty.
 */
export default function ScanProgressStrip() {
  const t = useT();
  const map = scanProgressMap.value;
  const wave = scanWave.value;
  // SPEC-024 (D1 review): the strip count = the `running` projects
  // of the hydration — the same truth as the row dots.
  const runningCount = (projectsData.value ?? []).filter(
    (project) => project.status === "running",
  ).length;
  const [nowMs, setNowMs] = useState(() => Date.now());
  const busy = Object.keys(map).length > 0 || runningCount > 0;

  // SPEC-024: the chronometer really advances (a one-second tick makes
  // the clock re-read — it no longer freezes at the value of the last render)
  // and the watchdog removes the mute entries. Installed as long as the
  // map is not empty; the ceiling comes from the setting (read once).
  useEffect(() => {
    if (!busy) return;
    void ensureScanCeiling();
    const timer = setInterval(() => {
      const now = Date.now();
      setNowMs(now);
      const ceiling = scanCeilingMsSignal.value ?? scanCeilingMs(undefined);
      const { kept, dropped } = dropStaleProgress(scanProgressMap.value, Date.now(), ceiling);
      if (dropped.length > 0) {
        scanProgressMap.value = kept;
        scanJobsInFlight.value = Math.max(0, scanJobsInFlight.value - dropped.length);
      }
    }, 1000);
    return () => clearInterval(timer);
  }, [busy]);

  const line = aggregateStripLine({ map, wave, runningCount });
  return (
    <div class={`scan-slot${busy ? " busy" : ""}`} data-scan-slot>
      {line && (
        <div class="scan-strip" role="status" aria-live="polite">
          <span class="scan-dot" aria-hidden="true" />
          <span class="scan-strip-line">
            <b>{stripLabel(line).split(" · ")[0]}</b>
            {line.step !== null && (
              <>
                {" · "}
                {line.step}
              </>
            )}
            {line.total !== null && wave !== null && (
              <>
                {" · "}
                <span class="of">
                  {t("scan.doneOf", { done: line.done, total: line.total })}
                </span>
              </>
            )}
          </span>
          {wave !== null && (
            <span class="elapsed">
              {durationLabel(nowMs - wave.startedAt)}
            </span>
          )}
        </div>
      )}
    </div>
  );
}
