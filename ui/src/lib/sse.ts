/**
 * SSE flow `/api/events` (SPEC-005 extended SPEC-013/023) with quiet
 * reconnection: `EventSource` retries on its own and sends back `Last-Event-ID`
 * — the UI NEVER reloads the page. The events (`scan.started`,
 * `scan.progress` with the steps `clone`/`files`/`log`/`roadmap`/`write`,
 * `scan.done`, `scan.failed` + `duration_ms`) feed:
 * - the map of live scans (`scan-progress.ts`);
 * - the jobs-in-flight counter (the RefreshButton stays in progress until the
 *   return to zero, SPEC-023 §5);
 * - `lastScanFailure` / `lastScanEvent` (failure modal, detail page).
 * On reconnection, the stores are quietly refreshed (without
 * skeletons) to catch up with what may have changed during the cut — the
 * `running` rows come from the hydration (`projects.status`), not from the
 * replay. The `: ping` heartbeats are SSE comments, natively
 * ignored.
 */

import {
  lastScanEvent,
  lastScanFailure,
  nextJobsInFlight,
  nextScanProgress,
  nextWaveState,
  scanJobsInFlight,
  scanProgressMap,
  scanWave,
  type ScanServerEvent,
} from "./scan-progress";

export interface EventsHandlers {
  /** A scan starts: the progress opens (local state, no fetch). */
  onScanStarted: (event: ScanServerEvent) => void;
  /** Progress: step + files — local state only. */
  onScanProgress: (event: ScanServerEvent) => void;
  /** `scan.done`: the NUMBERS refresh without a reload. */
  onScanDone: (event: ScanServerEvent) => void;
  /** `scan.failed`: the progress closes, the project carries the error. */
  onScanFailed: (event: ScanServerEvent) => void;
  /** The connection has just been restored after a cut. */
  onReconnect: () => void;
}

let source: EventSource | null = null;
let disconnected = false;

export function startEvents(handlers: EventsHandlers): void {
  if (source) return;

  source = new EventSource("/api/events");

  const dispatch = (event: ScanServerEvent): void => {
    lastScanEvent.value = event;
    scanProgressMap.value = nextScanProgress(scanProgressMap.value, event);
    scanJobsInFlight.value = nextJobsInFlight(scanJobsInFlight.value, event);
    // SPEC-024: the wave state follows (counted ends — the closing and the
    // summary reload are the business of the counter TRANSITION, installed
    // in `trackJobsCounter`).
    scanWave.value = nextWaveState(scanWave.value, event);
    if (event.event === "scan.failed") {
      lastScanFailure.value = {
        projectId: event.project_id,
        error: event.error,
        durationMs: event.duration_ms,
        at: Date.now(),
      };
    }
    switch (event.event) {
      case "scan.started":
        handlers.onScanStarted(event);
        break;
      case "scan.progress":
        handlers.onScanProgress(event);
        break;
      case "scan.done":
        handlers.onScanDone(event);
        break;
      case "scan.failed":
        handlers.onScanFailed(event);
        break;
    }
  };

  for (const name of ["scan.started", "scan.progress", "scan.done", "scan.failed"]) {
    source.addEventListener(name, (event) => {
      try {
        const payload = JSON.parse((event as MessageEvent).data) as ScanServerEvent;
        // The name of the event TYPE comes from `event.type` (the listener):
        // we inject it because the payload does not repeat it.
        dispatch({ ...payload, event: name } as ScanServerEvent);
      } catch {
        // unreadable payload: silently ignored (no UI crash)
      }
    });
  }

  source.onopen = () => {
    if (disconnected) {
      disconnected = false;
      // Quiet resumption: no full reload, the data is quietly caught up.
      handlers.onReconnect();
    }
  };

  source.onerror = () => {
    // EventSource retries automatically (with Last-Event-ID); we just mark
    // the cut to distinguish a reconnection from an opening.
    disconnected = true;
  };
}
