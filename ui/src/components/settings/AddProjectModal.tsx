import { useSignal } from "@preact/signals";
import { useEffect, useRef } from "preact/hooks";
import { useT } from "../../i18n";
import {
  EMPTY_PROJECT_STATE,
  GlobsFields,
  NameField,
  formErrors,
  type ProjectFormState,
} from "./project-form-fields";
import FolderExplorer from "./FolderExplorer";
import GithubLink from "./GithubLink";
import CopyCodeButton from "./CopyCodeButton";
import {
  GITHUB_APP_INSTALL_URL,
  useGithubAuth,
} from "./use-github-auth";
import {
  GITHUB_DEVICE_LOGIN_URL,
  displayUrl,
} from "../../lib/github-links";
import { useModalDialog } from "./use-modal";
import {
  createProject,
  fetchGithubRepos,
  scanProject,
  type ApiFailure,
  type CreateProjectBody,
} from "../../lib/api";
import {
  parseGlobs,
  validateGithubForm,
  type GithubFormErrors,
  type ProjectFormErrors,
} from "../../lib/project-forms";
import {
  loadProjects,
  projectsData,
  toFailure,
} from "../../lib/stores";
import { isTauriDesktop, pickDirectoryNative } from "../../lib/tauri";
import { compactAge } from "../../lib/relative-time";
import {
  lastScanEvent,
  scanFollowHint,
  scanProgressMap,
  stepLabel,
  STEP_ORDER,
} from "../../lib/scan-progress";
import type { GithubRepoSummary } from "../../lib/generated/GithubRepoSummary";

/**
 * "New project" modal (SPEC-021) — the SPEC-020 form content
 * becomes a modal: Local folder / GitHub toggle, creation in TWO fields
 * (the rest folded into "More options"), GitHub entry by repository
 * SELECTOR (connected account) or connection card (device flow in the
 * dialog), folder choice by Browse… (native dialog on Tauri
 * desktop, explorer in the browser).
 *
 * Add logic STRICTLY unchanged (SPEC-007/008/014/015): same
 * validations, same API bodies (a repository picked from the list produces
 * EXACTLY the same POST /api/projects as a typed owner/repo), same
 * error texts. `Escape` closes, clicking the background closes, the focus
 * enters the form and stays trapped, the focus restoration hands
 * control back to the opening button. Height capped at calc(100vh - 2rem):
 * the body scrolls, the header and the foot stay fixed.
 */

type SourceKind = "local" | "github";
type GithubView = "picker" | "manual";

/** A live tracking step: opened (timestamped) then closed. */
interface StepRun {
  startedAt: number;
  endedAt: number | null;
}

/** The duration of a failure, in seconds (mockup 02: "stopped after
 *  300 s" — the unit lives in the catalogue, SPEC-045). */
function stoppedAfterSeconds(ms: number): number {
  return Math.max(1, Math.round(ms / 1000));
}

/** The repository tracked by the steps view (mockups 01/02): the selected
 * repository block STAYS displayed during the steps and the failure — the scan
 * lives on, the target does not disappear. Local: no block (no remote repository). */
interface TrackedRepo {
  /** `owner/name` (manual entry or selection). */
  name: string;
  /** The pickrow meta: default branch · age (selection), ref or
   * "default branch" (entry). */
  meta: string;
}

/**
 * The STEPS view of the job (SPEC-023 §6): the five steps of a GitHub
 * scan (clone → files → log → roadmap → write; four for a local source,
 * no download), glyph per state (✓ done / running ring / ○ to
 * come), real duration per step (local page clock — durations
 * are approximate, the failure message carries the server truth). The
 * selected repository block stays displayed above the steps (mockups
 * 01/02). One sentence for the user below the steps: closing does not
 * stop the scan. On failure: faulty step ("stopped after N s"),
 * the unreached steps ("not reached"), the COMPLETE message in
 * user language in the `role="alert"` card, and the two actions
 * Retry scan / Close. No fine percentage (out of scope), no
 * mechanism on screen.
 */
function ScanStepsView(
  {
    projectId,
    kind,
    repo,
    onClose,
  }: {
    projectId: string;
    kind: SourceKind;
    repo: TrackedRepo | null;
    onClose: () => void;
  },
) {
  const t = useT();
  // Local step journal: opened/closed along the SSE events.
  const stepRuns = useSignal<Record<string, StepRun>>({});
  // The failure: ENTIRE message + duration (from scan.failed; the project state is
  // the fallback if the page arrives afterwards).
  const failure = useSignal<{ error: string; durationMs: number | null } | null>(
    null,
  );
  const sawStarted = useRef(false);

  // Progress subscription: the last event drives the journal
  // (the event's step, not the map — the map serves the rendering). The
  // scan.done closes the modal (the tracking continues in the list, here there
  // is nothing left to see); the scan.failed opens the failure view with the
  // ENTIRE message.
  useEffect(() => {
    const openStep = (key: string): void => {
      sawStarted.current = true;
      const runs = { ...stepRuns.value };
      // Closes the open steps different from the current step.
      for (const [open, run] of Object.entries(runs)) {
        if (open !== key && run.endedAt === null) {
          runs[open] = { ...run, endedAt: Date.now() };
        }
      }
      if (!runs[key]) {
        runs[key] = { startedAt: Date.now(), endedAt: null };
      }
      stepRuns.value = runs;
    };
    // Resumption: if the progress was already running before the mount (the
    // modal opens during a scan), catches up the current step from the map.
    const progress = scanProgressMap.value[projectId];
    if (progress && progress.step !== "started") {
      openStep(progress.step);
    }
    const unsubscribe = lastScanEvent.subscribe((event) => {
      if (!event || event.project_id !== projectId) return;
      if (event.event === "scan.progress") {
        openStep(event.step);
      } else if (event.event === "scan.done") {
        // Successful end: the modal closes, the row lives in the list.
        onClose();
      } else if (event.event === "scan.failed") {
        failure.value = { error: event.error, durationMs: event.duration_ms };
      }
    });
    return unsubscribe;
  }, [projectId]);

  // Fallback: the modal opened DURING a scan that ends before the first
  // event (very short local scan) — the project state decides (the list
  // is reloaded by the SSE at scan.done/failed).
  useEffect(() => {
    const unsubscribe = projectsData.subscribe((projects) => {
      if (failure.value) return;
      const project = projects?.find((p) => p.id === projectId);
      if (project?.status === "error" && project.error) {
        failure.value = { error: project.error, durationMs: null };
      }
    });
    return unsubscribe;
  }, [projectId]);

  const retry = async (): Promise<void> => {
    // Re-runs POST /api/projects/:id/scan: the job goes through the steps again.
    failure.value = null;
    stepRuns.value = {};
    sawStarted.current = false;
    try {
      await scanProject(projectId);
      await loadProjects();
    } catch (error) {
      // 409 scan_in_progress (a job is already running) or network: the
      // failure view stays, the message comes from the list at the next scan.
      failure.value = {
        error: error instanceof Error ? error.message : t("err.retryFailed"),
        durationMs: null,
      };
    }
  };

  const steps = kind === "github" ? STEP_ORDER : STEP_ORDER.slice(1);
  // The running step: the last opened not yet closed (the local
  // journal, fed by the SSE — not the map, so the view stays
  // accurate even if another scan writes the map in the meantime).
  const currentStep = Object.entries(stepRuns.value).find(
    ([, run]) => run.endedAt === null,
  )?.[0];
  const runs = stepRuns.value;
  const failureInfo = failure.value;
  const failedStep = failureInfo
    ? // The faulty step: the last opened without an end (the scan
      // stopped halfway), else the one running at the moment of the failure.
      (Object.entries(runs)
        .filter(([, run]) => run.endedAt === null)
        .map(([key]) => key)
        .at(-1) ?? null)
    : null;

  return (
    <>
      <div class="settings-source-toggle"
        role="tablist"
        aria-label={t("modal.ariaSource")}
      >
        <button type="button" aria-pressed={kind === "local"} disabled>
          {t("modal.localFolder")}
        </button>
        <button type="button" aria-pressed={kind === "github"} disabled>
          {t("modal.github")}
        </button>
      </div>
      {repo && (
        // The selected repository block (mockups 01/02): the scan target
        // stays displayed during the steps as during the failure.
        <div class="settings-picklist settings-scan-repo">
          <div class="settings-pickrow sel" aria-selected="true">
            <span class="settings-radio" aria-hidden="true" />
            <span class="settings-pickname">{repo.name}</span>
            <span class="settings-pickmeta">{repo.meta}</span>
          </div>
        </div>
      )}
      <div class="settings-scan-head">
        {failureInfo ? t("err.firstScanFailed") : t("err.firstScanLive")}
      </div>
      <div class="settings-scan-steps" role="list">
        {steps.map((key) => {
          const run = runs[key];
          const isFailed = failureInfo !== null && key === failedStep;
          const isDone = run !== undefined && run.endedAt !== null;
          const isRunning = !failureInfo && currentStep === key;
          return (
            <div
              key={key}
              role="listitem"
              class={`settings-scan-step${
                isFailed ? " failed" : isRunning ? " running" : isDone ? " done" : ""
              }`}
              data-step={key}
            >
              <span class="settings-scan-glyph" aria-hidden="true">
                {isFailed ? "✗" : isDone ? "✓" : isRunning ? "" : "○"}
              </span>
              <span class="settings-scan-label">{stepLabel(key)}</span>
              <span class="mono settings-scan-meta">
                {isFailed
                  ? failureInfo?.durationMs !== null && failureInfo?.durationMs !== undefined
                    ? t("err.stoppedAfter", {
                      n: stoppedAfterSeconds(failureInfo.durationMs),
                    })
                    : t("err.stopped")
                  : isDone && run
                  ? formatStepDuration(run)
                  : isRunning && run
                  ? formatStepDuration(run)
                  : failureInfo
                  ? t("err.notReached")
                  : "—"}
              </span>
            </div>
          );
        })}
      </div>
      {failureInfo ? (
        <>
          <div class="settings-scan-alert" role="alert">
            {failureInfo.error}
          </div>
          <p class="settings-hint">{t("err.scanCreatedHint")}</p>
        </>
      ) : (
        <p class="settings-hint">{t("err.scanCloseAnytime")}</p>
      )}
      <div class="settings-modal-foot">
        {failureInfo ? (
          <>
            <button
              type="button"
              class="settings-btn ghost"
              onClick={onClose}
            >
              {t("common.close")}
            </button>
            <button
              type="button"
              class="settings-btn primary"
              data-testid="retry-scan"
              onClick={() => {
                void retry();
              }}
            >
              {t("proj.retryScan")}
            </button>
          </>
        ) : (
          <button
            type="button"
            class="settings-btn primary"
            onClick={onClose}
          >
            {t("err.closeKeepWatching")}
          </button>
        )}
      </div>
    </>
  );
}

/** The readable duration of a closed step (local clock, approximate). */
function formatStepDuration(run: StepRun): string {
  const end = run.endedAt ?? Date.now();
  const seconds = Math.max(0, Math.round((end - run.startedAt) / 1000));
  if (seconds < 60) return `${seconds} s`;
  return `${Math.floor(seconds / 60)} min`;
}

/**
 * The single fallback of the three GitHub branches (SPEC-021 default rendering):
 * Name, offline copy and tests/roadmap/blacklist globs live in ONE
 * closed-by-default `details.settings-more-options` — same mechanics as
 * local mode (mockup 04), the visible part returns to the mockups
 * 05/13/14. The Name field label states the default value (`owner/
 * repo`): no placeholder duplicated with the owner/repo fields.
 */
function GithubMoreOptions(
  { state, errors, keepOffline, disabled, onName, onKeepOffline }: {
    state: ProjectFormState;
    errors: ProjectFormErrors;
    keepOffline: boolean;
    disabled: boolean;
    onName: (value: string) => void;
    onKeepOffline: (checked: boolean) => void;
  },
) {
  const t = useT();
  return (
    <details class="settings-more-options">
      <summary>{t("modal.moreOptionsGithub")}</summary>
      <NameField
        state={state}
        label={t("modal.nameOptionalOwner")}
        placeholder=""
        disabled={disabled}
        onInput={onName}
      />
      <label class="settings-field settings-field-inline">
        <input
          type="checkbox"
          checked={keepOffline}
          disabled={disabled}
          onChange={(e) => {
            onKeepOffline(e.currentTarget.checked);
          }}
        />
        <span>{t("modal.keepMirror")}</span>
      </label>
      <div class="settings-grid-3">
        <GlobsFields state={state} errors={errors} disabled={disabled} />
      </div>
    </details>
  );
}

export default function AddProjectModal(
  { onClose }: { onClose: () => void },
) {
  const t = useT();
  const kind = useSignal<SourceKind>("local");
  const state = useSignal<ProjectFormState>({ ...EMPTY_PROJECT_STATE });
  const github = useSignal({ owner: "", repo: "", ref: "" });
  const errors = useSignal<ProjectFormErrors>({});
  const githubErrors = useSignal<GithubFormErrors>({});
  const failure = useSignal<ApiFailure | null>(null);
  const busy = useSignal(false);
  // SPEC-014: opt-in persistence of the mirror (GitHub).
  const keepOffline = useSignal(false);
  // Repository selector (connected): picker view or "public repository" fallback.
  const githubView = useSignal<GithubView>("picker");
  const repos = useSignal<GithubRepoSummary[]>([]);
  const reposPage = useSignal(0);
  const reposHasMore = useSignal(false);
  const reposTotal = useSignal<number | null>(null);
  const reposLoading = useSignal(false);
  const reposError = useSignal<ApiFailure | null>(null);
  // SPEC-022: the account is authorised but the App is not installed anywhere
  // (409 github_not_installed from the listing) — the Install
  // card replaces the selector (Connect → code → install progression).
  const installPending = useSignal(false);
  // SPEC-023: the job started by the creation (immediate 201) — the modal
  // switches to the live steps until its closing. `repo` carries the
  // selected repository block (mockups 01/02: it stays visible during
  // the steps and the failure).
  const tracking = useSignal<{
    projectId: string;
    kind: SourceKind;
    repo: TrackedRepo | null;
  } | null>(null);
  const repoFilter = useSignal("");
  const selected = useSignal<string | null>(null);
  // Folder explorer (browser only) + focus of the Browse button.
  const explorerOpen = useSignal(false);
  const browseRef = useRef<HTMLButtonElement | null>(null);
  const auth = useGithubAuth();

  // SPEC-023 (mockup 04): closing DURING a scan keeps the tracking in
  // the list — the sentence under the list toggles until the jobs end.
  const closeKeepingWatch = (): void => {
    if (tracking.value !== null) {
      scanFollowHint.value = true;
    }
    onClose();
  };

  const { overlayRef } = useModalDialog(closeKeepingWatch, () => !explorerOpen.value, () => {
    // Escape in the explorer: the explorer closes, NOT the modal,
    // and the focus returns to the Browse button (SPEC-021 contract).
    explorerOpen.value = false;
    browseRef.current?.focus();
  });

  // The selector loads when the GitHub section opens on a connected
  // AND installed account (SPEC-022: connected ≠ installed — without
  // installation, the list is a 409 and the Install card takes
  // over). First page; "Load more" adds the next one.
  useEffect(() => {
    if (
      kind.value === "github" &&
      auth.status?.present === true &&
      auth.status.installed === true &&
      repos.value.length === 0 &&
      !reposLoading.value &&
      reposPage.value === 0
    ) {
      void loadRepos(1);
    }
  }, [kind.value, auth.status?.present, auth.status?.installed]);

  const loadRepos = async (page: number): Promise<void> => {
    reposLoading.value = page === 1;
    reposError.value = null;
    try {
      const result = await fetchGithubRepos(page);
      repos.value = page === 1
        ? result.repos
        : [...repos.value, ...result.repos];
      reposPage.value = result.page;
      reposHasMore.value = result.hasMore;
      reposTotal.value = Number(result.total);
    } catch (error) {
      const caught = toFailure(error);
      if (caught.code === "github_not_installed") {
        // Connected but no installation: the Install card replaces
        // the selector (dedicated state, never a silent empty list).
        installPending.value = true;
      } else if (caught.code === "not_authorized") {
        // Session purged on the server side (revocation, bad_refresh_token):
        // re-read of the status — the card switches to "Session ended"
        // via the hook, without a loop.
        installPending.value = false;
        void auth.reload();
      } else {
        reposError.value = caught;
      }
    } finally {
      reposLoading.value = false;
    }
  };

  const submit = async (): Promise<void> => {
    failure.value = null;
    const testsGlobs = parseGlobs(state.value.testsGlobs);
    const blacklist = parseGlobs(state.value.blacklist);
    const roadmapGlobs = parseGlobs(state.value.roadmapGlobs);
    const name = state.value.name.trim();
    let body: CreateProjectBody;
    // The selected repository block of the steps/failure views (mockups 01/02):
    // captured BEFORE the form reset.
    let repoInfo: TrackedRepo | null = null;
    if (kind.value === "github") {
      // A repository picked from the list produces EXACTLY the same body
      // as a hand-typed owner/repo (SPEC-021 contract): the selection
      // fills github.owner/repo, the validation is the same.
      const found = validateGithubForm(
        github.value.owner,
        github.value.repo,
        github.value.ref,
      );
      githubErrors.value = found;
      errors.value = {};
      if (Object.keys(found).length > 0) return;
      const picked = repos.value.find(
        (repo) => `${repo.owner}/${repo.name}` === selected.value,
      );
      repoInfo = picked
        ? {
            name: `${picked.owner}/${picked.name}`,
            meta: `${picked.defaultBranch || "—"} · ${compactAge(picked.updatedAt)}`,
          }
        : {
            name: `${github.value.owner.trim()}/${github.value.repo.trim()}`,
            meta: github.value.ref.trim() || t("modal.defaultBranch"),
          };
      body = {
        source: {
          kind: "github",
          owner: github.value.owner.trim(),
          repo: github.value.repo.trim(),
          ...(github.value.ref.trim() ? { ref: github.value.ref.trim() } : {}),
        },
        blacklist,
        testsGlobs,
        roadmapGlobs,
        keepOffline: keepOffline.value,
      };
      if (name) body.name = name;
    } else {
      const found = formErrors(state.value);
      errors.value = found;
      githubErrors.value = {};
      if (Object.keys(found).length > 0) return;
      body = {
        path: state.value.path.trim(),
        blacklist,
        testsGlobs,
        roadmapGlobs,
      };
      if (name) body.name = name;
    }
    busy.value = true;
    try {
      // SPEC-023: the server validates the shape (409/422) then answers 201
      // BEFORE the end of the scan — the modal switches to the live steps;
      // closing does not stop the job (the list keeps the running row).
      const created = await createProject(body);
      state.value = { ...EMPTY_PROJECT_STATE };
      github.value = { owner: "", repo: "", ref: "" };
      errors.value = {};
      githubErrors.value = {};
      keepOffline.value = false;
      selected.value = null;
      await loadProjects();
      tracking.value = { projectId: created.id, kind: kind.value, repo: repoInfo };
    } catch (error) {
      failure.value = toFailure(error);
    } finally {
      busy.value = false;
    }
  };

  const chooseBrowse = async (): Promise<void> => {
    if (isTauriDesktop()) {
      // Desktop: NATIVE system dialog. Cancellation = field unchanged.
      try {
        const path = await pickDirectoryNative("Choose a local repository");
        if (path) state.value = { ...state.value, path };
      } catch (error) {
        failure.value = toFailure(error);
      }
      return;
    }
    // Browser: explorer IN the modal, under the field.
    explorerOpen.value = true;
  };

  const toggleKind = (next: SourceKind): void => {
    kind.value = next;
    failure.value = null;
    errors.value = {};
    githubErrors.value = {};
  };

  // The foot label follows the selection (mockup 05: "Add
  // owner/name") or the manual entry (mockup 14); locally it stays
  // "Add project" (mockup 04). The wait tells the story of the scan.
  const picked = repos.value.find((repo) => `${repo.owner}/${repo.name}` === selected.value);
  const manualPair = github.value.owner.trim() !== "" &&
    github.value.repo.trim() !== "";
  // SPEC-023: the 201 response arrives BEFORE the end of the scan — the button no
  // longer tells the story of the scan ("Adding…" alone).
  const primaryLabel = busy.value
    ? t("modal.adding")
    : kind.value === "github" && picked
    ? t("modal.addNamed", { repo: `${picked.owner}/${picked.name}` })
    : kind.value === "github" && manualPair
    ? t("modal.addNamed", {
      repo: `${github.value.owner.trim()}/${github.value.repo.trim()}`,
    })
    : t("modal.addProject");
  const primaryDisabled = busy.value ||
    (kind.value === "github" && !picked && !manualPair);

  // The job tracking (SPEC-023): after the 201, the modal switches to the
  // live steps; closing keeps the tracking in the list.
  if (tracking.value) {
    return (
      <div
        class="settings-modal-overlay"
        role="dialog"
        aria-modal="true"
        aria-label={t("modal.scanInProgressAria")}
        ref={overlayRef}
        onClick={closeKeepingWatch}
      >
        <div
          class="settings-modal"
          onClick={(e) => {
            e.stopPropagation();
          }}
        >
          <div class="settings-modal-header">
            <strong>{t("modal.newProject")}</strong>
            <button type="button" class="settings-close" onClick={closeKeepingWatch}>
              ✕
            </button>
          </div>
          <div class="settings-modal-body">
            <ScanStepsView
              projectId={tracking.value.projectId}
              kind={tracking.value.kind}
              repo={tracking.value.repo}
              onClose={closeKeepingWatch}
            />
          </div>
        </div>
      </div>
    );
  }

  const filterNeedle = repoFilter.value.trim().toLowerCase();
  const visibleRepos = filterNeedle
    ? repos.value.filter((repo) =>
        `${repo.owner}/${repo.name}`.toLowerCase().includes(filterNeedle),
      )
    : repos.value;
  const connected = auth.status?.present === true;
  const installed = auth.status?.installed === true;
  const active = auth.flow;

  return (
    <div
      class="settings-modal-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={t("modal.newProjectAria")}
      ref={overlayRef}
      onClick={onClose}
    >
      <div
        class="settings-modal"
        onClick={(e) => {
          // The click INSIDE the card does not close (only the background closes).
          e.stopPropagation();
        }}
      >
        <div class="settings-modal-header">
          <strong>{t("modal.newProject")}</strong>
          <button type="button" class="settings-close" onClick={onClose}>
            ✕
          </button>
        </div>
        <div class="settings-modal-body">
          <div
            class="settings-source-toggle"
            role="tablist"
            aria-label={t("modal.ariaSource")}
          >
            <button
              type="button"
              aria-pressed={kind.value === "local"}
              disabled={busy.value}
              onClick={() => toggleKind("local")}
            >
              {t("modal.localFolder")}
            </button>
            <button
              type="button"
              aria-pressed={kind.value === "github"}
              disabled={busy.value}
              onClick={() => toggleKind("github")}
            >
              {t("modal.github")}
            </button>
          </div>

          {failure.value && (
            <p class="settings-error-banner" role="alert">
              <code class="mono">{failure.value.code}</code>: {failure.value.message}
            </p>
          )}

          {kind.value === "local" ? (
            <>
              <label class="settings-field">
                <span>{t("modal.localPath")}</span>
                <span class="settings-path-row">
                  <input
                    class="filter-input"
                    type="text"
                    spellcheck={false}
                    placeholder="/home/you/my-repo"
                    data-autofocus
                    value={state.value.path}
                    disabled={busy.value}
                    onInput={(e) => {
                      state.value = { ...state.value, path: e.currentTarget.value };
                    }}
                  />
                  <button
                    type="button"
                    class="settings-btn"
                    data-testid="browse-button"
                    disabled={busy.value}
                    ref={browseRef}
                    onClick={() => {
                      void chooseBrowse();
                    }}
                  >
                    {t("modal.browse")}
                  </button>
                </span>
                {errors.value.path && (
                  <em class="settings-error">{errors.value.path}</em>
                )}
              </label>
              {explorerOpen.value && (
                <FolderExplorer
                  initialPath={state.value.path.trim() || null}
                  onUse={(path) => {
                    state.value = { ...state.value, path };
                    explorerOpen.value = false;
                    browseRef.current?.focus();
                  }}
                  onCancel={() => {
                    explorerOpen.value = false;
                    browseRef.current?.focus();
                  }}
                />
              )}
              <NameField
                state={state.value}
                label={t("modal.nameOptionalFolder")}
                disabled={busy.value}
                onInput={(value) => {
                  state.value = { ...state.value, name: value };
                }}
              />
              {state.value.path.trim().length > 0 &&
                (projectsData.value ?? []).some(
                  (p) =>
                    p.path === state.value.path.trim() &&
                    p.source.kind === "local",
                ) && (
                  <p class="settings-hint settings-hint-warn">
                    {t("modal.dupPath")}
                  </p>
                )}
              <details class="settings-more-options">
                <summary>{t("modal.moreOptionsLocal")}</summary>
                <div class="settings-grid-3">
                  <GlobsFields
                    state={state.value}
                    errors={errors.value}
                    disabled={busy.value}
                  />
                </div>
              </details>
              <p class="settings-hint">{t("modal.serverChecks")}</p>
            </>
          ) : connected && installed && !installPending.value ? (
            githubView.value === "picker" ? (
              <>
                <div class="settings-picker-head">
                  <label class="settings-field settings-picker-search">
                    <span>{t("modal.yourRepos")}</span>
                    <input
                      class="filter-input"
                      type="text"
                      placeholder={t("modal.searchReposPlaceholder")}
                      data-autofocus
                      value={repoFilter.value}
                      disabled={busy.value}
                      onInput={(e) => {
                        repoFilter.value = e.currentTarget.value;
                      }}
                    />
                  </label>
                  <span class="settings-picker-connected">{t("gh.chipConnected")}</span>
                </div>
                {reposError.value && (
                  <p class="settings-error-banner" role="alert">
                    <code class="mono">{reposError.value.code}</code>:{" "}
                    {reposError.value.message}
                  </p>
                )}
                <div class="settings-picker-legend">
                  {reposLoading.value
                    ? t("modal.loadingRepos")
                    : reposTotal.value !== null
                    ? (reposTotal.value > 1
                      ? t("modal.reposOfMany", {
                        n: repos.value.length,
                        total: reposTotal.value,
                      })
                      : t("modal.reposOfOne", {
                        n: repos.value.length,
                        total: reposTotal.value,
                      }))
                    : (repos.value.length > 1
                      ? t("modal.reposLoadedMany", { n: repos.value.length })
                      : t("modal.reposLoadedOne", { n: repos.value.length }))}
                </div>
                <div
                  class="settings-picklist"
                  role="radiogroup"
                  aria-label={t("modal.yourRepos")}
                >
                  {visibleRepos.map((repo) => {
                    const id = `${repo.owner}/${repo.name}`;
                    const isSelected = selected.value === id;
                    return (
                      <button
                        key={id}
                        type="button"
                        role="radio"
                        aria-checked={isSelected ? "true" : "false"}
                        class={`settings-pickrow${isSelected ? " sel" : ""}`}
                        disabled={busy.value}
                        onClick={() => {
                          // ONE single selection: the repo fills the
                          // fields (same API body as an entry), the
                          // ref restarts empty (= default branch).
                          selected.value = isSelected ? null : id;
                          github.value = {
                            owner: repo.owner,
                            repo: repo.name,
                            ref: "",
                          };
                          githubErrors.value = {};
                        }}
                      >
                        <span class="settings-radio" aria-hidden="true" />
                        <span class="settings-pickname">{id}</span>
                        <span class="settings-chip">
                          {repo.private
                            ? t("modal.chipPrivate")
                            : t("modal.chipPublic")}
                        </span>
                        <span class="settings-pickmeta">
                          {repo.defaultBranch || "—"} · {compactAge(repo.updatedAt)}
                        </span>
                      </button>
                    );
                  })}
                  {visibleRepos.length === 0 && !reposLoading.value && (
                    <div class="settings-pickrow">
                      <span class="settings-pickname">
                        {repos.value.length === 0
                          ? t("modal.noRepos")
                          : t("modal.noRepoMatch")}
                      </span>
                    </div>
                  )}
                </div>
                <p class="settings-hint">
                  {t("modal.filterHint1")}{" "}
                  {reposHasMore.value && (
                    <button
                      type="button"
                      class="settings-linklike"
                      disabled={reposLoading.value || busy.value}
                      onClick={() => {
                        void loadRepos(reposPage.value + 1);
                      }}
                    >
                      {t("modal.loadMore")}
                    </button>
                  )}
                  {reposHasMore.value && " "}
                  {t("modal.filterHint2")}
                </p>
                <div class="settings-grid-2 settings-picker-foot">
                  <label class="settings-field">
                    <span>{t("modal.refOptional")}</span>
                    <input
                      class="filter-input"
                      type="text"
                      spellcheck={false}
                      placeholder={t("modal.defaultBranch")}
                      value={github.value.ref}
                      disabled={busy.value}
                      onInput={(e) => {
                        github.value = { ...github.value, ref: e.currentTarget.value };
                      }}
                    />
                    {githubErrors.value.ref && (
                      <em class="settings-error">{githubErrors.value.ref}</em>
                    )}
                  </label>
                </div>
                <button
                  type="button"
                  class="settings-linklike"
                  onClick={() => {
                    githubView.value = "manual";
                    selected.value = null;
                  }}
                >
                  {t("modal.addPublicByName")}
                </button>
                <GithubMoreOptions
                  state={state.value}
                  errors={errors.value}
                  keepOffline={keepOffline.value}
                  disabled={busy.value}
                  onName={(value) => {
                    state.value = { ...state.value, name: value };
                  }}
                  onKeepOffline={(checked) => {
                    keepOffline.value = checked;
                  }}
                />
              </>
            ) : (
              <>
                {/* Mockup 14: the back button on its own line, under the
                    toggle — an inline button would otherwise follow the
                    inline-flex toggle. */}
                <div>
                  <button
                    type="button"
                    class="settings-linklike"
                    onClick={() => {
                      githubView.value = "picker";
                      githubErrors.value = {};
                    }}
                  >
                    {t("modal.backToRepos")}
                  </button>
                </div>
                <div class="settings-grid-3">
                  <label class="settings-field">
                    <span>{t("modal.owner")}</span>
                    <input
                      class="filter-input"
                      type="text"
                      spellcheck={false}
                      placeholder="octocat"
                      data-autofocus
                      value={github.value.owner}
                      disabled={busy.value}
                      onInput={(e) => {
                        github.value = { ...github.value, owner: e.currentTarget.value };
                      }}
                    />
                    {githubErrors.value.owner && (
                      <em class="settings-error">{githubErrors.value.owner}</em>
                    )}
                  </label>
                  <label class="settings-field">
                    <span>{t("modal.repository")}</span>
                    <input
                      class="filter-input"
                      type="text"
                      spellcheck={false}
                      placeholder="hello-world"
                      value={github.value.repo}
                      disabled={busy.value}
                      onInput={(e) => {
                        github.value = { ...github.value, repo: e.currentTarget.value };
                      }}
                    />
                    {githubErrors.value.repo && (
                      <em class="settings-error">{githubErrors.value.repo}</em>
                    )}
                  </label>
                  <label class="settings-field">
                    <span>{t("modal.refOptional")}</span>
                    <input
                      class="filter-input"
                      type="text"
                      spellcheck={false}
                      placeholder={t("modal.defaultBranch")}
                      value={github.value.ref}
                      disabled={busy.value}
                      onInput={(e) => {
                        github.value = { ...github.value, ref: e.currentTarget.value };
                      }}
                    />
                    {githubErrors.value.ref && (
                      <em class="settings-error">{githubErrors.value.ref}</em>
                    )}
                  </label>
                </div>
                <p class="settings-hint">
                  {t("modal.publicByHintPicker")}
                </p>
                <GithubMoreOptions
                  state={state.value}
                  errors={errors.value}
                  keepOffline={keepOffline.value}
                  disabled={busy.value}
                  onName={(value) => {
                    state.value = { ...state.value, name: value };
                  }}
                  onKeepOffline={(checked) => {
                    keepOffline.value = checked;
                  }}
                />
              </>
            )
          ) : connected ? (
            <>
              {/* SPEC-022 — authorised but not installed: the Install
                  card replaces the selector (Connect → code →
                  install → selector progression). */}
              <div class="settings-card settings-connect-card">
                <div class="settings-state">
                  <div class="settings-state-text">
                    <div class="settings-state-title">
                      <span class="settings-state-dot waiting" aria-hidden="true" />
                      {t("gh.connectedAs", { login: auth.status?.login ?? "" })}
                      <span class="settings-chip pending">
                        {t("gh.installPending")}
                      </span>
                    </div>
                    <p class="settings-state-sub">
                      {t("gh.notInstalledBody")} <strong>Contents</strong> +{" "}
                      <strong>Metadata</strong>.
                    </p>
                  </div>
                  <div class="settings-side-actions">
                    <GithubLink
                      class="settings-btn primary"
                      href={GITHUB_APP_INSTALL_URL}
                    >
                      {t("gh.install")}
                    </GithubLink>
                    <button
                      type="button"
                      class="settings-btn"
                      disabled={auth.busy}
                      onClick={() => {
                        void auth.reload();
                      }}
                    >
                      {t("gh.checkAgain")}
                    </button>
                  </div>
                </div>
              </div>
              <p class="settings-hint">{t("modal.afterInstall")}</p>
              <div class="settings-picker-legend">
                {t("modal.publicLegend")}
              </div>
              <div class="settings-grid-3">
                <label class="settings-field">
                  <span>{t("modal.owner")}</span>
                  <input
                    class="filter-input"
                    type="text"
                    spellcheck={false}
                    placeholder="octocat"
                    data-autofocus
                    value={github.value.owner}
                    disabled={busy.value}
                    onInput={(e) => {
                      github.value = { ...github.value, owner: e.currentTarget.value };
                    }}
                  />
                  {githubErrors.value.owner && (
                    <em class="settings-error">{githubErrors.value.owner}</em>
                  )}
                </label>
                <label class="settings-field">
                  <span>{t("modal.repository")}</span>
                  <input
                    class="filter-input"
                    type="text"
                    spellcheck={false}
                    placeholder="hello-world"
                    value={github.value.repo}
                    disabled={busy.value}
                    onInput={(e) => {
                      github.value = { ...github.value, repo: e.currentTarget.value };
                    }}
                  />
                  {githubErrors.value.repo && (
                    <em class="settings-error">{githubErrors.value.repo}</em>
                  )}
                </label>
                <label class="settings-field">
                  <span>{t("modal.refOptional")}</span>
                  <input
                    class="filter-input"
                    type="text"
                    spellcheck={false}
                    placeholder={t("modal.defaultBranch")}
                    value={github.value.ref}
                    disabled={busy.value}
                    onInput={(e) => {
                      github.value = { ...github.value, ref: e.currentTarget.value };
                    }}
                  />
                  {githubErrors.value.ref && (
                    <em class="settings-error">{githubErrors.value.ref}</em>
                  )}
                </label>
              </div>
              <p class="settings-hint">
                {t("modal.publicByHintInstall")}
              </p>
              <GithubMoreOptions
                state={state.value}
                errors={errors.value}
                keepOffline={keepOffline.value}
                disabled={busy.value}
                onName={(value) => {
                  state.value = { ...state.value, name: value };
                }}
                onKeepOffline={(checked) => {
                  keepOffline.value = checked;
                }}
              />
            </>
          ) : (
            <>
              {/* SPEC-022 (mockup 06) — not connected: the card replaces
                  the selector; the device flow code displays IN the
                  dialog; the progression is Connect → code → install if
                  asked → selector. NO token field. */}
              <div class="settings-card settings-connect-card">
                <div class="settings-state">
                  <div class="settings-state-text">
                    {auth.sessionEnded ? (
                      <>
                        <div class="settings-state-title">
                          <span
                            class="settings-state-dot"
                            style="background: var(--red)"
                            aria-hidden="true"
                          />
                          {t("gh.sessionEnded")}
                        </div>
                        <p class="settings-state-sub">
                          {t("gh.sessionEndedBody")}
                        </p>
                      </>
                    ) : (
                      <>
                        <div class="settings-state-title">
                          <span class="settings-state-dot" aria-hidden="true" />
                          {t("modal.notConnectedTitle")}
                        </div>
                        <p class="settings-state-sub">
                          {t("modal.notConnectedBody")}
                        </p>
                      </>
                    )}
                  </div>
                  <button
                    type="button"
                    class="settings-btn primary"
                    disabled={auth.busy}
                    onClick={() => {
                      void auth.connect();
                    }}
                  >
                    {auth.busy ? t("gh.connecting") : t("gh.connect")}
                  </button>
                </div>
                {auth.failure && (
                  <em class="settings-card-error" role="alert">
                    {auth.failure.message}
                  </em>
                )}
              </div>
              <p class="settings-hint">
                {t("modal.flowCodeHint", {
                  url: displayUrl(GITHUB_DEVICE_LOGIN_URL),
                })}
              </p>
              {active && (
                <div class="settings-flow">
                  <p class="settings-hint">
                    {t("modal.flowStep1")}
                    <GithubLink href={active.verificationUri}>
                      {displayUrl(active.verificationUri)}
                    </GithubLink>
                    {t("modal.flowStep2")}
                  </p>
                  <div class="code-row">
                    <code class="mono settings-flow-code">
                      <strong>{active.userCode}</strong>
                    </code>
                    <CopyCodeButton
                      code={active.userCode}
                      url={displayUrl(active.verificationUri)}
                    />
                  </div>
                  {auth.waiting && (
                    <p class="settings-hint" role="status">
                      {t("gh.waitingAuth")}
                    </p>
                  )}
                  <div class="settings-flow-actions">
                    <button
                      type="button"
                      class="settings-btn"
                      onClick={auth.cancelFlow}
                    >
                      {t("common.cancel")}
                    </button>
                  </div>
                </div>
              )}
              <div class="settings-picker-legend">
                {t("modal.publicLegend")}
              </div>
              <div class="settings-grid-3">
                <label class="settings-field">
                  <span>{t("modal.owner")}</span>
                  <input
                    class="filter-input"
                    type="text"
                    spellcheck={false}
                    placeholder="octocat"
                    data-autofocus
                    value={github.value.owner}
                    disabled={busy.value}
                    onInput={(e) => {
                      github.value = { ...github.value, owner: e.currentTarget.value };
                    }}
                  />
                  {githubErrors.value.owner && (
                    <em class="settings-error">{githubErrors.value.owner}</em>
                  )}
                </label>
                <label class="settings-field">
                  <span>{t("modal.repository")}</span>
                  <input
                    class="filter-input"
                    type="text"
                    spellcheck={false}
                    placeholder="hello-world"
                    value={github.value.repo}
                    disabled={busy.value}
                    onInput={(e) => {
                      github.value = { ...github.value, repo: e.currentTarget.value };
                    }}
                  />
                  {githubErrors.value.repo && (
                    <em class="settings-error">{githubErrors.value.repo}</em>
                  )}
                </label>
                <label class="settings-field">
                  <span>{t("modal.refOptional")}</span>
                  <input
                    class="filter-input"
                    type="text"
                    spellcheck={false}
                    placeholder={t("modal.defaultBranch")}
                    value={github.value.ref}
                    disabled={busy.value}
                    onInput={(e) => {
                      github.value = { ...github.value, ref: e.currentTarget.value };
                    }}
                  />
                  {githubErrors.value.ref && (
                    <em class="settings-error">{githubErrors.value.ref}</em>
                  )}
                </label>
              </div>
              <p class="settings-hint">
                {t("modal.publicByHintConnect")}
              </p>
              <GithubMoreOptions
                state={state.value}
                errors={errors.value}
                keepOffline={keepOffline.value}
                disabled={busy.value}
                onName={(value) => {
                  state.value = { ...state.value, name: value };
                }}
                onKeepOffline={(checked) => {
                  keepOffline.value = checked;
                }}
              />
            </>
          )}
        </div>
        <div class="settings-modal-foot">
          <button
            type="button"
            class="settings-btn ghost"
            disabled={busy.value}
            onClick={onClose}
          >
            {t("common.cancel")}
          </button>
          <button
            type="button"
            class="settings-btn primary"
            disabled={primaryDisabled}
            onClick={() => {
              void submit();
            }}
          >
            {primaryLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
