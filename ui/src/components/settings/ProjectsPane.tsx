import { useSignal } from "@preact/signals";
import { useEffect, useRef } from "preact/hooks";
import { useT, type TFunc } from "../../i18n";
import PaneHeader from "./PaneHeader";
import { SkLine } from "../Skeleton";
import { projectDotColor } from "../DashboardView";
import { relativeTime } from "../../lib/relative-time";
import {
  durationLabel,
  scanFollowHint,
  scanProgressMap,
  stripStepLabel,
} from "../../lib/scan-progress";
import {
  FILTER_THRESHOLD,
  matchesProjectFilter,
  projectSourceLine,
} from "../../lib/project-filter";
import type { ProjectInfo } from "../../lib/generated/ProjectInfo";

/** Threshold and filter semantics: EXTRACTED to `lib/project-filter.ts`
 *  (SPEC-048 shares it with the dashboard — ONE implementation, two
 *  callers); re-exported here for the pane's historic API. */
export { FILTER_THRESHOLD, projectSourceLine };

/**
 * Projects pane (SPEC-021, scan states SPEC-023) — default view of
 * the page. Project row: coloured dot carrying the state, name + chip
 * `local` / `github · <ref>`, source in monospace (absolute path or
 * `owner/repo@ref`), then the scan state — THREE states distinguishable without
 * colour alone:
 * - in progress: ring + "Scanning — <step>" + elapsed time when
 *   `scan.started` was seen in the session (else the word alone after
 *   hydration);
 * - failed: `failed` chip + ⚠ glyph + message truncated in CSS
 *   (24ch, full text in tooltip — the data is never truncated);
 * - done: relative time as before.
 * `⋯` menu (Edit project… / Delete…). Local filter (no network call)
 * displayed from SIX projects; empty and loading states unchanged.
 */

const SKELETON_ROWS = 6;

/** Id of the "New project" primary button (focus restoration, SPEC-021). */
export const NEW_PROJECT_BUTTON_ID = "settings-new-project";

/** The source chip: `local` or `github · <ref>` (SPEC-045:
 *  catalogue — called during rendering, it follows the language). */
function sourceChip(t: TFunc, project: ProjectInfo): string {
  return project.source.kind === "github"
    ? t("set.projects.chipGithub", { ref: project.source.ref })
    : t("set.projects.chipLocal");
}

interface ProjectsPaneProps {
  projects: ProjectInfo[];
  /** Initial loading (skeletons, no counter nor filter). */
  loading: boolean;
  onAdd: () => void;
  onEdit: (project: ProjectInfo) => void;
  onDelete: (project: ProjectInfo) => void;
}

export default function ProjectsPane(
  { projects, loading, onAdd, onEdit, onDelete }: ProjectsPaneProps,
) {
  const menuFor = useSignal<string | null>(null);
  // Flip: true → the menu opens above the row (bottom edge
  // of the window too close). Measured at opening (see the effect).
  const menuUp = useSignal(false);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const filter = useSignal("");

  // Row menu: closed on outside click and on Escape (contract);
  // Escape gives the focus back to the `⋯` button (the menu no longer exists).
  useEffect(() => {
    if (menuFor.value === null) return;
    const close = () => {
      menuFor.value = null;
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // The button is captured BEFORE the closing (the menu is about to be
      // unmounted, the anchor and the button stay mounted).
      const button = menuRef.current?.parentElement?.querySelector("button");
      menuFor.value = null;
      button?.focus();
    };
    document.addEventListener("click", close);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("click", close);
      document.removeEventListener("keydown", onKey);
    };
  }, [menuFor.value]);

  // Flip, at every opening: not enough room under the button
  // down to the bottom of the window, and more room above than below
  // → the menu opens above (otherwise it would be cut off by the window).
  // (Real measurements: without layout — tests — the menu stays below.)
  useEffect(() => {
    if (menuFor.value === null) {
      menuUp.value = false;
      return;
    }
    const menu = menuRef.current;
    const anchor = menu?.parentElement;
    if (!menu || !anchor) return;
    const anchorRect = anchor.getBoundingClientRect();
    const below = window.innerHeight - anchorRect.bottom;
    const above = anchorRect.top;
    menuUp.value = below < menu.offsetHeight + 6 && above > below;
  }, [menuFor.value]);

  const t = useT();
  const visible = projects.filter((project) =>
    matchesProjectFilter(project, filter.value),
  );

  return (
    <>
      <PaneHeader
        title={t("set.projects.title")}
        sub={t("set.projects.sub")}
        actions={
          <button
            type="button"
            id={NEW_PROJECT_BUTTON_ID}
            class="settings-btn primary"
            onClick={onAdd}
          >
            {t("set.projects.newProject")}
          </button>
        }
      />

      {!loading && projects.length >= FILTER_THRESHOLD && (
        <div class="settings-filter">
          <svg
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            aria-hidden="true"
          >
            <circle cx="11" cy="11" r="7" />
            <line x1="21" y1="21" x2="16.5" y2="16.5" />
          </svg>
          <input
            type="text"
            class="filter-input"
            placeholder={t("set.projects.filterPlaceholder")}
            aria-label={t("set.projects.filterAria")}
            value={filter.value}
            onInput={(e) => {
              filter.value = e.currentTarget.value;
            }}
          />
        </div>
      )}

      <div class="settings-list">
        {loading
          ? (
            Array.from({ length: SKELETON_ROWS }, (_, i) => (
              <div key={i} class="settings-project-row" aria-hidden="true">
                <span class="project-dot" />
                <div class="settings-project-identity">
                  <SkLine />
                  <SkLine />
                </div>
              </div>
            ))
          )
          : projects.length === 0
          ? (
            <div class="settings-empty">
              <p class="settings-empty-title">{t("set.projects.emptyTitle")}</p>
              <p class="settings-empty-sub">
                {t("set.projects.emptySub")}
              </p>
              <button
                type="button"
                class="settings-btn primary"
                onClick={onAdd}
              >
                {t("set.projects.newProject")}
              </button>
            </div>
          )
          : visible.length === 0
          ? (
            <p class="settings-filter-none">
              {t("set.projects.noMatch", { filter: filter.value })}
            </p>
          )
          : visible.map((project) => {
              const menuOpen = menuFor.value === project.id;
              return (
                <div key={project.id} class="settings-project-row">
                  <span
                    class={`project-dot${project.status === "error" ? " err" : ""}`}
                    style={{
                      backgroundColor: project.status === "error"
                        ? "var(--red)"
                        : projectDotColor(project.name),
                    }}
                    aria-hidden="true"
                  />
                  <div class="settings-project-identity">
                    <span class="settings-project-name">
                      {project.name}
                      <span class="settings-chip">{sourceChip(t, project)}</span>
                    </span>
                    <span
                      class="mono settings-project-source"
                      title={project.source.kind === "github"
                        ? t("set.projects.mirrorTitle", {
                          source: projectSourceLine(project),
                          path: project.path,
                        })
                        : project.path}
                    >
                      {projectSourceLine(project)}
                    </span>
                  </div>
                  {/* State + menu: ONE group aligned to the right. On mobile it
                      moves to its own line, right-aligned. SPEC-023:
                      three states without colour alone (glyph + word). */}
                  <div class="settings-project-side">
                    {project.status === "running" ? (
                      (() => {
                        const progress = scanProgressMap.value[project.id];
                        const step = progress
                          ? stripStepLabel(progress.step)
                          : undefined;
                        const elapsed =
                          progress?.startedAt !== undefined
                            ? durationLabel(Date.now() - progress.startedAt)
                            : null;
                        return (
                          <span class="settings-project-scan" role="status">
                            <span class="scan-ring" aria-hidden="true" />
                            <span class="settings-project-scan-text">
                              {progress && step
                                ? t("set.projects.scanningStep", { step })
                                : t("set.projects.scanning")}
                              {progress?.step === "files" &&
                                typeof progress.filesTotal === "number" &&
                                ` · ${progress.filesDone}/${progress.filesTotal}`}
                            </span>
                            {elapsed && (
                              <span class="mono settings-project-scan-time">
                                {elapsed}
                              </span>
                            )}
                          </span>
                        );
                      })()
                    ) : project.status === "error" ? (
                      <>
                        <span class="settings-chip failed">
                          {t("set.projects.chipFailed")}
                        </span>
                        <span
                          class="settings-project-when err"
                          title={project.error ?? undefined}
                        >
                          {project.error}
                        </span>
                        <span class="settings-project-warn" aria-hidden="true">
                          ⚠
                        </span>
                      </>
                    ) : (
                      <span class="settings-project-when">
                        {relativeTime(project.lastScannedAt)}
                      </span>
                    )}
                    <div class="settings-kebab-anchor">
                      <button
                        type="button"
                        class="settings-kebab"
                        aria-label={t("set.projects.ariaActions", {
                          name: project.name,
                        })}
                        aria-haspopup="menu"
                        aria-expanded={menuOpen ? "true" : "false"}
                        onClick={(e) => {
                          // The button click must not immediately close
                          // (the document listens to "click").
                          e.stopPropagation();
                          menuFor.value = menuOpen ? null : project.id;
                        }}
                      >
                        ⋯
                      </button>
                      {menuOpen && (
                        <div
                          ref={menuRef}
                          class={`settings-menu${menuUp.value ? " up" : ""}`}
                          role="menu"
                        >
                          <button
                            type="button"
                            role="menuitem"
                            class="settings-btn ghost"
                            onClick={() => {
                              menuFor.value = null;
                              onEdit(project);
                            }}
                          >
                            {t("set.projects.editProject")}
                          </button>
                          <button
                            type="button"
                            role="menuitem"
                            class="settings-btn ghost danger"
                            onClick={() => {
                              menuFor.value = null;
                              onDelete(project);
                            }}
                          >
                            {t("set.projects.deleteEllipsis")}
                          </button>
                        </div>
                      )}
                    </div>
                  </div>
                </div>
              );
            })}
      </div>

      <p class="settings-hint">
        {projects.some((p) => p.status === "running") && scanFollowHint.value
          ? t("set.projects.hintFollow")
          : t("set.projects.hintIdle")}
      </p>
    </>
  );
}
