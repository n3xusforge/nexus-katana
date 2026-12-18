/**
 * Typed API client (SPEC-005). The success envelope is
 * `{ ok: true, data }` and any != 2xx response carries the single error
 * envelope `{ ok: false, error: { code, message } }` — see crates/api/src/error.rs.
 */
import type { ActivityData } from "./generated/ActivityData";
import type { CommitPageData } from "./generated/CommitPageData";
import type { DeviceFlowPoll } from "./generated/DeviceFlowPoll";
import type { DeviceFlowStart } from "./generated/DeviceFlowStart";
import type { DirListing } from "./generated/DirListing";
import type { GithubAuthStatus } from "./generated/GithubAuthStatus";
import type { GithubRepoPage } from "./generated/GithubRepoPage";
import type { GlobalCommitsData } from "./generated/GlobalCommitsData";
import type { LocData } from "./generated/LocData";
import type { ProjectDoc } from "./generated/ProjectDoc";
import type { ProjectInfo } from "./generated/ProjectInfo";
import type { ScanAccepted } from "./generated/ScanAccepted";
import type { ScanAllOutcome } from "./generated/ScanAllOutcome";
import type { Settings } from "./generated/Settings";
import type { SnapshotDetail } from "./generated/SnapshotDetail";
import type { SummaryData } from "./generated/SummaryData";

/** Business error of the SPEC-005 envelope. */
export interface ApiFailure {
  code: string;
  message: string;
}

export class ApiError extends Error {
  readonly code: string;
  readonly failure: ApiFailure;

  constructor(failure: ApiFailure) {
    super(failure.message);
    this.name = "ApiError";
    this.code = failure.code;
    this.failure = failure;
  }
}

/** Network failure (server unreachable): neutral code, raw message. */
export function networkFailure(error: unknown): ApiFailure {
  const message = error instanceof Error ? error.message : String(error);
  return { code: "network", message };
}

/**
 * GET + envelope read. Throws `ApiError` for an error response
 * (the SPEC-005 envelope is displayed as-is by the banners) and
 * for a non-JSON response (server unreachable).
 */
export async function apiGet<T>(path: string): Promise<T> {
  let res: Response;
  let json: unknown;
  try {
    res = await fetch(path);
    json = await res.json();
  } catch (error) {
    throw new ApiError(networkFailure(error));
  }
  return unwrap<T>(json, res.status);
}

/** POST empty body (scan) with the same envelope read. */
async function apiPost<T>(path: string): Promise<T> {
  let res: Response;
  let json: unknown;
  try {
    res = await fetch(path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
    });
    json = await res.json();
  } catch (error) {
    throw new ApiError(networkFailure(error));
  }
  return unwrap<T>(json, res.status);
}

/**
 * POST / PATCH with JSON body, same envelope read (project
 * management, SPEC-007). The server requires `Content-Type: application/json`
 * on every mutating request (415 guard, SPEC-005).
 */
async function apiSend<T>(
  method: "POST" | "PATCH" | "DELETE",
  path: string,
  body: unknown,
): Promise<T> {
  let res: Response;
  let json: unknown;
  try {
    res = await fetch(path, {
      method,
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    json = await res.json();
  } catch (error) {
    throw new ApiError(networkFailure(error));
  }
  return unwrap<T>(json, res.status);
}

/** DELETE: 204 without body (deleting a project, SPEC-007). */
async function apiDelete(path: string): Promise<void> {
  let res: Response;
  try {
    res = await fetch(path, {
      method: "DELETE",
      headers: { "Content-Type": "application/json" },
    });
  } catch (error) {
    throw new ApiError(networkFailure(error));
  }
  if (res.status === 204) return;
  // Any other response carries the error envelope (404, 415…).
  let json: unknown = null;
  try {
    json = await res.json();
  } catch {
    /* missing body: the shape below produces "HTTP <status>" */
  }
  unwrap<void>(json, res.status);
}

function unwrap<T>(json: unknown, status: number): T {
  const envelope = json as
    | { ok?: unknown; data?: T; error?: { code?: unknown; message?: unknown } }
    | null;
  if (envelope && envelope.ok === true && envelope.data !== undefined) {
    return envelope.data;
  }
  const raw = envelope && typeof envelope.error === "object" && envelope.error !== null
    ? (envelope.error as { code?: unknown; message?: unknown })
    : undefined;
  const failure: ApiFailure = {
    code: typeof raw?.code === "string" ? raw.code : "internal",
    message: typeof raw?.message === "string" ? raw.message : `HTTP ${status}`,
  };
  throw new ApiError(failure);
}

/**
 * `days` parameter: the API accepts `Infinity` as-is ("All" window,
 * same convention as the SPEC-002 harness) and the integers 1..=365.
 */
export function daysParam(days: number): string {
  return String(days);
}

// ---------------------------------------------------------------------------
// Endpoints consumed by the UI
// ---------------------------------------------------------------------------

export function fetchSummary(days: number): Promise<SummaryData> {
  return apiGet<SummaryData>(`/api/summary?days=${daysParam(days)}`);
}

export function fetchDashboardActivity(days: number): Promise<ActivityData> {
  return apiGet<ActivityData>(`/api/dashboard/activity?days=${daysParam(days)}`);
}

export function fetchProjects(): Promise<ProjectInfo[]> {
  return apiGet<ProjectInfo[]>("/api/projects");
}

export function fetchProject(id: string): Promise<ProjectInfo> {
  return apiGet<ProjectInfo>(`/api/projects/${encodeURIComponent(id)}`);
}

export function fetchProjectLoc(id: string, days: number): Promise<LocData> {
  return apiGet<LocData>(
    `/api/projects/${encodeURIComponent(id)}/loc?days=${daysParam(days)}`,
  );
}

export function fetchProjectCommits(id: string, days: number): Promise<CommitPageData> {
  return apiGet<CommitPageData>(
    `/api/projects/${encodeURIComponent(id)}/commits?days=${daysParam(days)}&limit=50`,
  );
}

export function fetchGlobalCommits(
  params: {
    days: number | "all";
    page: number;
    limit: number;
    q?: string;
    author?: string;
    project?: string;
  },
): Promise<GlobalCommitsData> {
  const search = new URLSearchParams({
    days: params.days === "all" ? "all" : daysParam(params.days),
    page: String(params.page),
    limit: String(params.limit),
  });
  if (params.q) search.set("q", params.q);
  if (params.author) search.set("author", params.author);
  // SPEC-047: scope of the Search view — internal id (or legacy
  // `project_N`); absent/empty = all projects (no server-side filtering).
  if (params.project) search.set("project", params.project);
  return apiGet<GlobalCommitsData>(`/api/commits?${search}`);
}

/** Latest snapshot of a project (metric bar of the detail page). */
export function fetchLatestSnapshot(id: string): Promise<SnapshotDetail> {
  return apiGet<SnapshotDetail>(`/api/snapshot/${encodeURIComponent(id)}`);
}

export function fetchDoc(id: string, path: string): Promise<ProjectDoc> {
  return apiGet<ProjectDoc>(
    `/api/projects/${encodeURIComponent(id)}/doc?path=${encodeURIComponent(path)}`,
  );
}

export function fetchSettings(): Promise<Settings> {
  return apiGet<Settings>("/api/settings");
}

/**
 * Rescan of a project (SPEC-023): **202** `ScanAccepted` — the job lives
 * detached from the server, the scan outcome arrives via the SSE
 * (`scan.done`/`scan.failed` carrying the same `projectId`).
 */
export function scanProject(id: string): Promise<ScanAccepted> {
  return apiPost<ScanAccepted>(`/api/projects/${encodeURIComponent(id)}/scan`);
}

/**
 * Global scan (dashboard Refresh, SPEC-023): **202** `{triggered}` —
 * one job per project, outcomes via SSE. The `failed` field of the
 * synchronous shape is gone (no longer knowable at response time).
 */
export function scanAll(): Promise<ScanAllOutcome> {
  return apiPost<ScanAllOutcome>("/api/scan");
}

// ---------------------------------------------------------------------------
// Project management (SPEC-007) — POST / PATCH / DELETE + legacy import
// ---------------------------------------------------------------------------

/** A GitHub source (SPEC-008) — missing `ref` = default_branch (API). */
export interface GithubSourceBody {
  kind: "github";
  owner: string;
  repo: string;
  /** Absent or empty: the server resolves the default_branch. */
  ref?: string;
}

/** Common fields of both shapes of `POST /api/projects` (SPEC-007). */
interface ProjectOptions {
  name?: string;
  testsGlobs?: string[];
  blacklist?: string[];
  roadmapGlobs?: string[];
  /** SPEC-014: opt-in persistent mirror (GitHub). Default: false. */
  keepOffline?: boolean;
}

/**
 * Body of `POST /api/projects` — the local shape (`path`, harness
 * SPEC-002/SPEC-007) or the GitHub shape (`source`, SPEC-008).
 */
export type CreateProjectBody =
  | ({ path: string } & ProjectOptions)
  | ({ source: GithubSourceBody } & ProjectOptions);

/** Body of `PATCH /api/projects/:id` — optional fields. */
export interface PatchProjectBody {
  name?: string;
  color?: string | null;
  testsGlobs?: string[];
  blacklist?: string[];
  roadmapGlobs?: string[];
  /** Absent = unchanged; null = auto-detection disabled. */
  roadmapPath?: string | null;
  /** SPEC-014: persistence of the mirror (GitHub) — false removes it. */
  keepOffline?: boolean;
}

/**
 * Creation (local or GitHub): the server validates the shape (422 non-git /
 * glob / GitHub source, 409 path already taken) then answers **201
 * immediately** — the scan lives in a detached job (SPEC-023), the
 * progress arrives via the SSE and the project status is `running`
 * until closing. SPEC-014: `keepOffline` (default false) keeps a
 * mirror for offline scans; without it, NOTHING remains on disk.
 */
export function createProject(body: CreateProjectBody): Promise<{ id: string }> {
  return apiSend<{ id: string }>("POST", "/api/projects", body);
}

/** A mirror row of the Storage view (SPEC-014). */
export interface StorageMirror {
  owner: string;
  repo: string;
  path: string;
  bytes: number;
  lastFetchAt: number;
  projectIds: string[];
}

/** `data` of `GET /api/storage` — I8: what is stored is visible. */
export interface StorageView {
  mirrors: StorageMirror[];
  totalBytes: number;
  tmpBytes: number;
  tmpEntries: number;
  activeScans: number;
}

/** `data` of `DELETE /api/storage/orphans` — purge counters. */
export interface StoragePurge {
  removedTmp: number;
  removedMirrors: number;
  freedBytes: number;
}

/** Estimate before the first clone (SPEC-014): `size` (KIO) + branch. */
export interface GithubRepoInfo {
  sizeKb: number | null;
  defaultBranch: string | null;
}

/** The full Storage view. */
export function fetchStorage(): Promise<StorageView> {
  return apiGet<StorageView>("/api/storage");
}

/** Deletes ONE mirror (409 if a project uses it, ids quoted). */
export function deleteStorageMirror(owner: string, repo: string): Promise<void> {
  return apiDelete(
    `/api/storage/mirrors/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`,
  );
}

/** Purges the orphans (residual tmp + mirrors without a project). */
export function purgeStorageOrphans(): Promise<StoragePurge> {
  return apiSend<StoragePurge>("DELETE", "/api/storage/orphans", {});
}

/** The GitHub estimate of an owner/repo (before any clone). */
export function fetchGithubRepoInfo(owner: string, repo: string): Promise<GithubRepoInfo> {
  return apiGet<GithubRepoInfo>(
    `/api/github/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`,
  );
}

/** Edit (name, colour, globs): 200 with the up-to-date ProjectInfo. */
export function updateProject(
  id: string,
  patch: PatchProjectBody,
): Promise<ProjectInfo> {
  return apiSend<ProjectInfo>(
    "PATCH",
    `/api/projects/${encodeURIComponent(id)}`,
    patch,
  );
}

/**
 * One page of the repository selector (SPEC-022, extends SPEC-021) — the
 * repositories VISIBLE TO THE INSTALLATION, `total` = sum of the total_count of the
 * installations. 401 `not_authorized` (renamed, was `not_connected`)
 * without bundle: the caller surfaces the connect card / "Session
 * ended"; 409 `github_not_installed`: the Install card.
 */
export function fetchGithubRepos(page: number): Promise<GithubRepoPage> {
  return apiGet<GithubRepoPage>(`/api/github/repos?page=${page}`);
}

/**
 * One level of directories for the local folder choice (SPEC-021).
 * `path` absent: the server starts from ITS home folder — never
 * the other way around (the browser does not choose the starting point).
 */
export function fetchDirListing(path?: string): Promise<DirListing> {
  const search = path ? `?path=${encodeURIComponent(path)}` : "";
  return apiGet<DirListing>(`/api/fs/list${search}`);
}

/** Deletion: 204, SQL cascade on the server side. */
export function deleteProject(id: string): Promise<void> {
  return apiDelete(`/api/projects/${encodeURIComponent(id)}`);
}

// ---------------------------------------------------------------------------
// GitHub auth (SPEC-009) — device flow + keyring; NO function here
// manipulates the token value: the state is a boolean, the token never leaves
// the server (it goes to the keyring then to the git process).
// ---------------------------------------------------------------------------

/** Presence of the token in the OS keyring (boolean, never the value). */
export function fetchGithubAuthStatus(): Promise<GithubAuthStatus> {
  return apiGet<GithubAuthStatus>("/api/auth/github");
}

/**
 * Step [1] of the device flow: the server asks for a device/user code and
 * returns the display (link + code). The UI displays the link and the code —
 * it NEVER opens the browser itself.
 */
export function startGithubAuth(): Promise<DeviceFlowStart> {
  return apiPost<DeviceFlowStart>("/api/auth/github/start");
}

/**
 * Step [3]: ONE poll. The server itself waits for the current interval
 * (slow_down → +5 s cumulative) before its request to GitHub: the UI can
 * call without a guard, never a burst. On `pending`, call again after
 * `intervalSeconds`; on `authorized`, the token is already in the keyring.
 */
export function pollGithubAuth(): Promise<DeviceFlowPoll> {
  return apiPost<DeviceFlowPoll>("/api/auth/github/poll");
}

/** Logout: removal of the keyring entry (204, idempotent). */
export function logoutGithub(): Promise<void> {
  return apiDelete("/api/auth/github");
}
