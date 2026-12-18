import { useEffect } from "preact/hooks";
import { useRoute } from "preact-iso";
import { useT } from "../i18n";
import {
  requestOpenReleasesPage,
  requestUpdateDownload,
  requestUpdateInstall,
  startUpdateFlow,
  updateBadge,
} from "../lib/update-flow";
import { startNativeCsvExport } from "../lib/shell-state";
import { isTauriDesktop } from "../lib/tauri";

// "//" logo: constant to avoid JSX comment ambiguity (same reason
// as in SectionTitle / AppShell).
const LOGO_GLYPH = "//";

/**
 * Inline SVG icons (stroke = currentColor) — simple glyphs, no
 * external dependency. Each icon is decorative: the accessible label is
 * carried by the parent button/link (aria-label).
 */
function IconDashboard() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <rect x="3" y="3" width="7" height="7" rx="1" />
      <rect x="14" y="3" width="7" height="7" rx="1" />
      <rect x="14" y="14" width="7" height="7" rx="1" />
      <rect x="3" y="14" width="7" height="7" rx="1" />
    </svg>
  );
}

/** The rail magnifier (SPEC-047): the EXACT glyph — `circle cx=11 cy=11
 *  r=7` + `line 21,21 → 16.5,16.5` — also shown by the project
 *  filter field (SPEC-048) and the collapsible magnifier button (SPEC-051,
 *  "same glyph as the rail"): ONE definition, imported by
 *  both. */
export function IconSearch() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <circle cx="11" cy="11" r="7" />
      <line x1="21" y1="21" x2="16.5" y2="16.5" />
    </svg>
  );
}

function IconExport() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d="M12 3v12" />
      <path d="M7 11l5 5 5-5" />
      <path d="M5 21h14" />
    </svg>
  );
}

function IconSettings() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <circle cx="12" cy="12" r="3" />
      {/* Wheel: 8-tooth body (root r=6.8, flat tops r=10) + hub
          r=3 — generated parametrically, geometry in [2,22]: no
          clipping of the stroke at 2, distinct teeth from 16 px. */}
      <path d="M 10.26 2.15 A 10 10 0 0 1 13.74 2.15 L 13.53 5.37 A 6.8 6.8 0 0 1 15.60 6.23 L 17.74 3.81 A 10 10 0 0 1 20.19 6.26 L 17.77 8.40 A 6.8 6.8 0 0 1 18.63 10.47 L 21.85 10.26 A 10 10 0 0 1 21.85 13.74 L 18.63 13.53 A 6.8 6.8 0 0 1 17.77 15.60 L 20.19 17.74 A 10 10 0 0 1 17.74 20.19 L 15.60 17.77 A 6.8 6.8 0 0 1 13.53 18.63 L 13.74 21.85 A 10 10 0 0 1 10.26 21.85 L 10.47 18.63 A 6.8 6.8 0 0 1 8.40 17.77 L 6.26 20.19 A 10 10 0 0 1 3.81 17.74 L 6.23 15.60 A 6.8 6.8 0 0 1 5.37 13.53 L 2.15 13.74 A 10 10 0 0 1 2.15 10.26 L 5.37 10.47 A 6.8 6.8 0 0 1 6.23 8.40 L 3.81 6.26 A 10 10 0 0 1 6.26 3.81 L 8.40 6.23 A 6.8 6.8 0 0 1 10.47 5.37 Z" />
    </svg>
  );
}

/**
 * SPEC-054 — the rail "update" icon (boards 01/03): the circular arrow
 * of the refresh vocabulary — the exact glyph of the "available" state
 * AND of the passive pacman badge (only the DOT changes: accent vs orange).
 * Decorative: the accessible label is carried by the button (aria-label).
 */
function IconUpdate() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d="M23 4v6h-6" />
      <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" />
    </svg>
  );
}

/**
 * SPEC-054 — the "restart to install" icon (board 02, state 3):
 * the ⏻ power symbol, rendered IN ACCENT (the only rail icon
 * in this colour at install click; it is only seen at that state).
 */
function IconRestart() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d="M18.36 6.64a9 9 0 1 1-12.73 0" />
      <line x1="12" y1="2" x2="12" y2="12" />
    </svg>
  );
}

interface RailProps {
  /** Shows the Export CSV action (dashboard only) — SPEC-047: the
      magnifier became a /search LINK rendered on ALL routes, only
      the export stays contextual to the dashboard (SPEC-043/046 intact). */
  showExport?: boolean;
}

/**
 * SPEC-054 — the rail "update" button (desktop only):
 * rendering DERIVED from the `lib/update-flow` state machine (the flow is
 * started ONCE per session by the mount effect):
 *
 * - `none` (neutral, error → neutral) or web: **nothing is rendered**;
 * - `external` (pacman / non-self-updatable channel): PASSIVE PERMANENT
 *   orange badge (no hiding, no network check), click = GitHub
 *   Releases page — board 03;
 * - `available`: ACCENT badge (corner dot), click = download —
 *   board 01;
 * - `downloading`: indeterminate ring, button NOT actionable — board
 *   02 (state 2);
 * - `readyToInstall`: ⏻ icon in accent, click = install + relaunch —
 *   board 02 (state 3).
 *
 * The insertion is BETWEEN the spacer and Settings (contract 1, boards
 * 01/04 — same place and same order in the ≤640 top bar).
 */
function RailUpdateButton() {
  const t = useT();
  const badge = updateBadge.value;
  // The flow starts on mount (web: never — contract 5); the
  // "once per session" guard lives in lib/update-flow.
  useEffect(() => {
    startUpdateFlow();
  }, []);
  if (badge.kind === "none") return null;
  if (badge.kind === "external") {
    // STATIC PASSIVE badge: always rendered, orange tone distinct from the
    // actionable accent badge (contract 4); click = Releases page.
    return (
      <button
        type="button"
        class="rail-btn rail-update"
        aria-label={t("shell.update.aria")}
        title={t("shell.update.aria")}
        onClick={() => requestOpenReleasesPage()}
      >
        <IconUpdate />
        <span class="rail-update-dot rail-update-dot--external" aria-hidden="true" />
      </button>
    );
  }
  if (badge.kind === "downloading") {
    // Indeterminate progress (ring): not actionable (contract 2).
    return (
      <button
        type="button"
        class="rail-btn rail-update"
        aria-label={t("shell.update.downloading")}
        aria-busy="true"
        disabled
      >
        <IconUpdate />
        <svg class="rail-update-ring" viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="12" cy="12" r="10.5" />
        </svg>
      </button>
    );
  }
  if (badge.kind === "readyToInstall") {
    // Downloaded and verified: ⏻ icon IN ACCENT, click = install + relaunch.
    return (
      <button
        type="button"
        class="rail-btn rail-update rail-update--accent"
        aria-label={t("shell.update.restart")}
        onClick={() => requestUpdateInstall()}
      >
        <IconRestart />
      </button>
    );
  }
  // `available`: accent badge (corner dot), click = download.
  return (
    <button
      type="button"
      class="rail-btn rail-update"
      aria-label={t("shell.update.available")}
      title={t("shell.update.available")}
      onClick={() => requestUpdateDownload()}
    >
      <IconUpdate />
      <span class="rail-update-dot" aria-hidden="true" />
    </button>
  );
}

/**
 * Vertical icon rail (left). Gathers the existing actions:
 * - Dashboard: link to the dashboard.
 * - Search: LINK to the /search route (SPEC-047 — global search
 *   is a page, no longer a panel; rendered on ALL routes).
 * - Export: exports the summary CSV (one row per project — independent
 *   of the displayed period, SPEC-046); dashboard only.
 * - Update: the SPEC-054 button (desktop only, rendered per the
 *   channel and the state machine — see RailUpdateButton), BETWEEN the spacer
 *   and Settings.
 * - Settings: the /settings route exists in the SPA (SPEC-006) — the button
 *   is now active.
 * The links use the SPA router (preact-iso); `aria-current` follows the
 * current route (the magnifier is active on /search, the dashboard on /).
 */
export default function Rail({ showExport = false }: RailProps) {
  const t = useT();
  const { path } = useRoute();

  const handleExport = () => {
    // The CSV export is OF SUMMARY (SPEC-046): one row per project,
    // all windows — the URL is bare, it no longer depends on the displayed
    // period (a parameter would be refused 400).
    const query = "/api/export/csv";
    if (isTauriDesktop()) {
      // Desktop: the NATIVE save (SPEC-043) — bytes built by the
      // shared function (identical to web), OS save dialog
      // on the Rust side, confirmation by bottom-right TOAST (SPEC-051: the
      // inline row is removed). Failure: console.error + error
      // toast; dialog cancellation: no notification.
      startNativeCsvExport(query);
    } else {
      // Web: browser tab — same bytes as the desktop save.
      globalThis.open(query, "_blank");
    }
  };

  return (
    <nav class="rail" aria-label={t("shell.ariaPrimary")}>
      <a
        href="/"
        class="rail-logo"
        aria-label={t("shell.logoAria")}
      >
        {LOGO_GLYPH}
      </a>

      <a
        href="/"
        class="rail-btn"
        aria-current={path === "/" ? "page" : undefined}
        aria-label={t("shell.ariaDashboard")}
      >
        <IconDashboard />
      </a>

      {/* SPEC-047: the magnifier is a LINK to /search, on all
          routes — no more dashboard gate, no more panel. */}
      <a
        href="/search"
        class="rail-btn"
        aria-current={path === "/search" ? "page" : undefined}
        aria-label={t("shell.ariaSearch")}
      >
        <IconSearch />
      </a>

      {showExport && (
        <button
          type="button"
          class="rail-btn"
          aria-label={t("shell.exportCsv")}
          onClick={handleExport}
        >
          <IconExport />
        </button>
      )}

      <span class="rail-spacer" />

      {/* SPEC-054: the "update" button, BETWEEN the spacer and Settings
          (contract 1) — nothing is rendered on web or as long as there is
          nothing to say (neutral / error), passive orange badge on a pacman channel. */}
      <RailUpdateButton />

      <a
        href="/settings"
        class="rail-btn"
        aria-current={path.startsWith("/settings") ? "page" : undefined}
        aria-label={t("shell.ariaSettings")}
        title={t("shell.titleSettings")}
      >
        <IconSettings />
      </a>
    </nav>
  );
}
