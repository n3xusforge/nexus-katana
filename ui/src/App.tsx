import { useEffect } from "preact/hooks";
import { LocationProvider, Router, Route, lazy } from "preact-iso";
import { LanguageProvider } from "./i18n";
import { startEvents } from "./lib/sse";
import {
  fetchProjects,
  fetchStorage,
} from "./lib/api";
import {
  loadProjects,
  loadSummary,
  projectsData,
} from "./lib/stores";
import {
  onWaveSettled,
  reconcileOnReconnect,
  scanJobsInFlight,
  scanProgressMap,
  trackJobsCounter,
} from "./lib/scan-progress";
import { periodDays } from "./lib/shell-state";

const Dashboard = lazy(() => import("./routes/dashboard"));
const Project = lazy(() => import("./routes/project"));
const Settings = lazy(() => import("./routes/settings"));
const Search = lazy(() => import("./routes/search"));
const NotFound = lazy(() => import("./routes/not-found"));

/**
 * "future night" SPA (SPEC-006): preact-iso client routing, no SSR.
 * The SSE flow `/api/events` lives at app level (SPEC-013): the FOUR scan
 * events feed the progress (aggregated strip with constant slot,
 * SPEC-024); the summary numbers reload on the wave
 * TRANSITION (>0 → 0) — ONCE per wave, not per
 * `scan.done` (SPEC-024: counters no longer dance). `loadProjects`
 * stays per event (row hydration: statuses, dots — it
 * does not touch the counters). On SSE reconnection, the
 * reconciliation (SPEC-024) removes ghosts, re-cals the counter on
 * `activeScans` and lets the transition trigger the reload.
 *
 * The preact-iso `<Router>` requires a parent `<LocationProvider>` (the
 * location context also feeds `useRoute`): without it the app does not
 * mount at all (blank page) — gap found by the SPEC-002 pixel proof.
 */
export function App() {
  useEffect(() => {
    // SPEC-024: the summary reload fires on the wave transition
    // (>0 → 0), whatever the cause of the descent.
    onWaveSettled(() => {
      void loadSummary(periodDays.value, { quiet: true });
    });
    const untrack = trackJobsCounter();
    startEvents({
      onScanStarted: () => {
        // SPEC-023: the `running` status is written by the job at
        // run open — a quiet reload moves the row to "in progress"
        // within THIS window too (a refresh triggered elsewhere is
        // visible here without a page reload).
        void loadProjects({ quiet: true });
      },
      onScanProgress: () => {
        // Step/files: local state only (no network spam).
      },
      onScanDone: () => {
        // SPEC-024: NO summary reload per `scan.done` anymore
        // (31 reloads observed on 2026-12-09: the animated
        // counters restarted 31 times). Row hydration stays
        // per event; the summary waits for the end of the wave.
        void loadProjects({ quiet: true });
      },
      onScanFailed: () => {
        // The project carries the error (projects.data): same quiet refresh.
        void loadProjects({ quiet: true });
      },
      onReconnect: () => {
        // SPEC-024: reconciliation on reconnection — ONE single pass:
        // projects + storage, ghosts removed, counter re-calibrated on
        // `activeScans`; if the local counter was > 0 and the server
        // truth is 0, the transition triggers the summary reload
        // EXACTLY once (never a blind reload).
        void (async () => {
          try {
            const [projects, storage] = await Promise.all([
              fetchProjects(),
              fetchStorage(),
            ]);
            projectsData.value = projects;
            const reconciliation = reconcileOnReconnect(
              scanProgressMap.value,
              scanJobsInFlight.value,
              new Set(
                projects
                  .filter((project) => project.status === "running")
                  .map((project) => project.id),
              ),
              storage.activeScans,
            );
            scanProgressMap.value = reconciliation.progress;
            // The counter write goes through the installed transition
            // (`trackJobsCounter`): the reload fires at most once,
            // on the actual descent.
            scanJobsInFlight.value = reconciliation.jobsInFlight;
          } catch {
            // Fallback: hydration only (the ghosts will wait for the
            // watchdog).
            void loadProjects({ quiet: true });
          }
        })();
      },
    });
    return untrack;
  }, []);

  return (
    <LanguageProvider>
      <LocationProvider>
        <Router>
          <Route path="/" component={Dashboard} />
          <Route path="/project/:id" component={Project} />
          {/* SPEC-047: global search is a PAGE — shell route,
              reachable from anywhere (rail + Ctrl+K), state in the
              URL (?q=&in=). */}
          <Route path="/search" component={Search} />
          <Route path="/settings" component={Settings} />
          {/* SPEC-021: the section lives in the URL — /settings/github is
              shareable, survives a refresh and the Back button.
              Same component as /settings (default: Projects). */}
          <Route path="/settings/:section" component={Settings} />
          <Route default component={NotFound} />
        </Router>
      </LocationProvider>
    </LanguageProvider>
  );
}
