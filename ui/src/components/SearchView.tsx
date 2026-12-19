import { useSignal } from "@preact/signals";
import { useEffect, useRef } from "preact/hooks";
import { useLocation } from "preact-iso";
import { useT } from "../i18n";
import {
  fetchGlobalCommits,
  type ApiFailure,
} from "../lib/api";
import { loadProjects, projectsData, toFailure } from "../lib/stores";
import type { GlobalCommitLine } from "../lib/generated/GlobalCommitLine";
import ErrorBanner from "./ErrorBanner";
import { SkLine } from "./Skeleton";

/** Loading state: 8 skeletal rows (SPEC-006 pattern). */
const SKELETON_ROWS = 8;

/** Pagination: 50 rows per page (contract 6, inheritance from the panel). */
const PAGE_LIMIT = 50;

/** A group of results: all the rows of ONE project in the current
    page (pagination applies to the filtered total — groups do not
    cross pages). */
interface SearchGroup {
  projectId: string;
  projectName: string;
  rows: GlobalCommitLine[];
}

/** Groups the flat flow (date DESC then project insertion — the golden
    order) by `project_id`, preserving the FLOW ORDER: the first
    project seen opens the first group (no alphabetical re-sort). */
export function groupByProject(rows: GlobalCommitLine[]): SearchGroup[] {
  const groups: SearchGroup[] = [];
  const byId = new Map<string, SearchGroup>();
  for (const row of rows) {
    let group = byId.get(row.project_id);
    if (!group) {
      group = {
        projectId: row.project_id,
        projectName: row.project_name || row.project_id,
        rows: [],
      };
      byId.set(row.project_id, group);
      groups.push(group);
    }
    group.rows.push(row);
  }
  return groups;
}

/** `2026-12-11T14:32:00+01:00` → `2026-12-11 14:32`: the board's ISO date
    (author date verbatim, without seconds or offset). */
export function searchRowDate(iso: string): string {
  return `${iso.slice(0, 10)} ${iso.slice(11, 16)}`;
}

/**
 * Dedicated Search view (SPEC-047) — global search is a PAGE of the
 * shell (`/search`, crumb "Search"), no longer an overlaid panel.
 *
 * - Form: scope select (All projects | one project →
 *   backend parameter `project=`), a SINGLE input (message, author or
 *   7+ hash prefix — NO author select, locked board),
 *   Search button. Explicit submission: no live filtering.
 * - Query on `GET /api/commits` with `days=all` (whole history —
 *   no more window fixed at 7 d) and `limit=50`, sort date DESC then
 *   project insertion (golden order).
 * - Results GROUPED by project: header = name (link `/project/:id`) +
 *   counter = the group's rows IN THE CURRENT PAGE; whole row
 *   = link to the project page.
 * - State in the URL `?q=&in=` (deep-link restored on cold load;
 *   "All projects" does NOT carry an `in`) — nothing is rendered in
 *   the app to show this state (the board URL chip was a
 *   mockup annotation).
 * - Shortcuts (wired here and in the shell): Ctrl+K opens the route
 *   from anywhere (AppShell); Escape clears the field WITHOUT re-running
 *   the search or touching the URL.
 * - States: loading = 8 `SkLine` rows; empty = "No results
 *   for "…"" + help; error = retry-able banner (`err.*`).
 */
export default function SearchView() {
  const t = useT();
  const { query, route } = useLocation();

  // FORM state (what is typed, not yet submitted).
  const scope = useSignal("all");
  const input = useSignal("");
  // ACTIVE SEARCH state (what has been submitted — pagination
  // replays these parameters) + results.
  const activeQuery = useSignal("");
  const activeScope = useSignal("");
  const results = useSignal<GlobalCommitLine[]>([]);
  const loading = useSignal(false);
  const searched = useSignal(false);
  const error = useSignal<ApiFailure | null>(null);
  const page = useSignal(1);
  const totalPages = useSignal(1);
  const total = useSignal(0);

  // Race guard: only the LAST request writes the state.
  const searchSeq = useRef(0);

  const runSearch = async (q: string, projectScope: string, target: number) => {
    const seq = ++searchSeq.current;
    // The ACTIVE search becomes what was just asked: pagination
    // and Retry replay these exact parameters.
    activeQuery.value = q;
    activeScope.value = projectScope;
    loading.value = true;
    try {
      const data = await fetchGlobalCommits({
        days: "all",
        page: target,
        limit: PAGE_LIMIT,
        q: q || undefined,
        project: projectScope || undefined,
      });
      if (seq !== searchSeq.current) return;
      results.value = data.commits;
      page.value = data.pagination.page;
      totalPages.value = data.pagination.pages;
      total.value = Number(data.pagination.total);
      error.value = null;
    } catch (err: unknown) {
      if (seq !== searchSeq.current) return;
      error.value = toFailure(err);
    } finally {
      if (seq === searchSeq.current) loading.value = false;
      searched.value = true;
    }
  };

  // Deep-link: `/search?q=…&in=…` opened cold RE-RUNS the search
  // (contract 8) — the URL is the source, the form is restored.
  // Once only: re-renders (internal navigation, language) run
  // nothing.
  const bootstrapped = useRef(false);
  useEffect(() => {
    if (bootstrapped.current) return;
    bootstrapped.current = true;
    const urlQuery = query.q ?? "";
    const urlScope = query.in ?? "";
    input.value = urlQuery;
    scope.value = urlScope || "all";
    if (urlQuery || urlScope) void runSearch(urlQuery, urlScope, 1);
    // Scope: quiet hydration of the project list (the select
    // needs it; the "All projects" state stays the default).
    if (projectsData.value === null) void loadProjects({ quiet: true });
  }, []);

  const handleSubmit = (e: Event) => {
    e.preventDefault();
    const q = input.value.trim();
    const projectScope = scope.value === "all" ? "" : scope.value;
    // State in the URL: `?q=&in=` — "All projects" does NOT carry
    // an `in` (contract 8). `route()` pushes a history entry: the
    // search is bookmarkable, Back returns to the previous search.
    const params = new URLSearchParams();
    if (q) params.set("q", q);
    if (projectScope) params.set("in", projectScope);
    const search = params.toString();
    route(`/search${search ? `?${search}` : ""}`);
    void runSearch(q, projectScope, 1);
  };

  const goToPage = (target: number) => {
    void runSearch(activeQuery.value, activeScope.value, target);
  };

  const groups = groupByProject(results.value);

  return (
    <div class="search-view">
      <form class="commit-filters search-form" onSubmit={handleSubmit}>
        <select
          class="filter-select"
          value={scope.value}
          aria-label={t("gs.scopeAria")}
          onChange={(e) => {
            const el = e.currentTarget;
            if (el) scope.value = el.value;
          }}
        >
          <option value="all">{t("gs.scopeAll")}</option>
          {(projectsData.value ?? []).map((project) => (
            <option key={project.id} value={project.id}>
              {project.name}
            </option>
          ))}
        </select>
        <input
          type="text"
          class="filter-input"
          placeholder={t("gs.placeholder")}
          aria-label={t("gs.queryAria")}
          value={input.value}
          onInput={(e) => {
            const el = e.currentTarget;
            if (el) input.value = el.value;
          }}
          onKeyDown={(e) => {
            // Escape: the field clears, WITHOUT re-running the search or
            // touching the URL (contract 9 — as long as the user has not
            // resubmitted, the active search stays displayed).
            if (e.key === "Escape") input.value = "";
          }}
        />
        <button type="submit" class="filter-btn">{t("common.search")}</button>
      </form>

      {error.value && !loading.value && (
        <ErrorBanner
          error={error.value}
          message={t("err.unableCommits")}
          onRetry={() => goToPage(page.value)}
        />
      )}

      {loading.value && (
        <div class="search-groups" aria-hidden="true">
          <div class="search-group">
            <div class="search-group-head">
              <SkLine w="9rem" />
            </div>
            {Array.from({ length: SKELETON_ROWS }, (_, i) => (
              <div class="search-row search-row-skeleton" key={i}>
                <SkLine w="3.5rem" />
                <SkLine w={`${26 + ((i * 17) % 44)}%`} />
                <SkLine w="5rem" />
                <SkLine w="8rem" />
                <SkLine w="2.25rem" />
                <SkLine w="2.25rem" />
              </div>
            ))}
          </div>
        </div>
      )}

      {searched.value && !loading.value && !error.value && total.value > 0 && (
        <>
          <p class="commit-count">
            {total.value > 1
              ? t("gs.resultsMany", { n: total.value, q: activeQuery.value })
              : t("gs.resultsOne", { n: total.value, q: activeQuery.value })}
          </p>
          <div class="search-groups">
            {groups.map((group) => (
              <section class="search-group" key={group.projectId}>
                <div class="search-group-head">
                  <a href={`/project/${group.projectId}`}>{group.projectName}</a>
                  <span class="search-group-count">
                    ({group.rows.length})
                  </span>
                </div>
                {group.rows.map((row) => (
                  <a
                    class="search-row"
                    key={`${row.project_id}:${row.hash}`}
                    href={`/project/${row.project_id}`}
                  >
                    <span class="search-hash mono">{row.hash.slice(0, 7)}</span>
                    <span class="search-message">{row.message}</span>
                    <span class="search-meta">
                      <span class="search-author">{row.author}</span>
                      <span class="search-meta-sep" aria-hidden="true">
                        ·
                      </span>
                      <span class="search-date mono">
                        {searchRowDate(row.date)}
                      </span>
                    </span>
                    <span class="num stat-added">+{Number(row.insertions)}</span>
                    <span class="num stat-deleted">
                      {"\u2212"}
                      {Number(row.deletions)}
                    </span>
                  </a>
                ))}
              </section>
            ))}
          </div>
          {totalPages.value > 1 && (
            <div class="pagination">
              <button
                type="button"
                class="page-btn"
                aria-label={t("gs.prevPageAria")}
                disabled={page.value <= 1}
                onClick={() => goToPage(page.value - 1)}
              >
                ‹
              </button>
              <span class="page-info mono">
                {t("shell.pageOf", {
                  page: page.value,
                  pages: totalPages.value,
                })}
              </span>
              <button
                type="button"
                class="page-btn"
                aria-label={t("gs.nextPageAria")}
                disabled={page.value >= totalPages.value}
                onClick={() => goToPage(page.value + 1)}
              >
                ›
              </button>
            </div>
          )}
        </>
      )}

      {searched.value && !loading.value && !error.value &&
        total.value === 0 && (
          <>
            <p class="no-data">
              {t("gs.noResults", { q: activeQuery.value })}
            </p>
            <p class="search-empty-help">{t("gs.noResultsHelp")}</p>
          </>
        )}

      <p class="search-help">
        <kbd>Ctrl</kbd> + <kbd>K</kbd> {t("gs.helpOpen")}
        <span class="search-help-sep" aria-hidden="true"> · </span>
        <kbd>{t("gs.keyEsc")}</kbd> {t("gs.helpClear")}
      </p>
    </div>
  );
}
