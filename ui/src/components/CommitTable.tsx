import { useSignal } from "@preact/signals";
import { useEffect } from "preact/hooks";
import { useT } from "../i18n";
import CommitFilters from "./CommitFilters";
import { periodWindowLabel } from "./PeriodSelector";
import { networkFailure, type ApiFailure } from "../lib/api";
import type { CommitLine } from "../lib/generated/CommitLine";
import { SkLine } from "./Skeleton";

const SKELETON_ROWS = 8;

interface CommitTableProps {
  projectId: string;
  days: number;
}

/**
 * Commit table of a project (pagination + filters). Carried into the SPA:
 * same columns and same classes as the old app. Loading shows
 * skeletons at real dimensions (mandated states SPEC-006) and failure
 * shows the API error envelope in the retry-able banner.
 */
export default function CommitTable({ projectId, days }: CommitTableProps) {
  const t = useT();
  const commits = useSignal<CommitLine[]>([]);
  const loading = useSignal(false);
  const page = useSignal(1);
  const totalPages = useSignal(1);
  const total = useSignal(0);
  const author = useSignal("");
  const search = useSignal("");
  const error = useSignal<ApiFailure | null>(null);

  const loadPage = async (p: number, a: string, q: string) => {
    loading.value = true;
    try {
      const params = new URLSearchParams({
        days: String(days),
        page: String(p),
        limit: "50",
      });
      if (a) params.set("author", a);
      if (q) params.set("q", q);

      const res = await fetch(`/api/projects/${projectId}/commits?${params}`);
      const json = await res.json();
      const envelope = json as {
        ok?: boolean;
        data?: {
          commits: CommitLine[];
          pagination: { page: number; pages: number; total: bigint };
        };
        error?: ApiFailure;
      };
      if (envelope?.ok === true && envelope.data) {
        commits.value = envelope.data.commits;
        page.value = envelope.data.pagination.page;
        totalPages.value = envelope.data.pagination.pages;
        total.value = Number(envelope.data.pagination.total);
        error.value = null;
      } else {
        error.value = envelope?.error
          ? envelope.error
          : { code: "internal", message: `HTTP ${res.status}` };
      }
    } catch (err) {
      error.value = networkFailure(err);
    } finally {
      loading.value = false;
    }
  };

  const handleSearch = (a: string, q: string) => {
    author.value = a;
    search.value = q;
    loadPage(1, a, q);
  };

  useEffect(() => {
    // SPEC-050: the window follows the unified selector of the topbar —
    // change = reload on page 1 with skeletons, author/search filters
    // KEPT (orthogonal to the window, contract 2b).
    loadPage(1, author.value, search.value);
  }, [days]);

  return (
    <div>
      <CommitFilters
        projectId={projectId}
        onSearch={handleSearch}
      />

      {total.value > 0 && (
        <p class="commit-count">
          {/* SPEC-050 (boards 01/02): the count row carries the
              window and the page — "88 commits · window 30 days · page
              1/2". */}
          {total.value > 1
            ? t("proj.commitsWindowMany", {
              n: total.value,
              window: periodWindowLabel(days, t),
              page: page.value,
              pages: totalPages.value,
            })
            : t("proj.commitsWindowOne", {
              n: total.value,
              window: periodWindowLabel(days, t),
              page: page.value,
              pages: totalPages.value,
            })}
        </p>
      )}

      {error.value && !loading.value && (
        <div class="backfill-banner" role="alert" data-state="error">
          {t("err.unableCommits")} —{" "}
          <code class="mono">{error.value.code}</code>:{" "}
          {error.value.message}
          {t("err.checkConnectionTail")}{" "}
          <button
            type="button"
            class="retry-btn"
            onClick={() =>
              loadPage(1, author.value, search.value)}
          >
            {t("common.retry")}
          </button>
        </div>
      )}

      {loading.value && (
        <div class="table-wrapper" aria-hidden="true">
          <table class="commits-table">
            <tbody>
              {Array.from({ length: SKELETON_ROWS }, (_, i) => (
                <tr key={i}>
                  <td colSpan={7}><SkLine /></td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {!loading.value && commits.value.length > 0 && (
        <div class="table-wrapper">
          <table class="commits-table">
            <thead>
              <tr>
                <th>{t("common.hash")}</th>
                <th>{t("common.message")}</th>
                <th>{t("common.author")}</th>
                <th>{t("common.date")}</th>
                <th>+</th>
                <th>−</th>
                <th>{t("proj.headFiles")}</th>
              </tr>
            </thead>
            <tbody>
              {commits.value.map((c) => (
                <tr key={c.hash}>
                  <td class="mono">{c.hash.slice(0, 7)}</td>
                  <td>{c.message}</td>
                  <td>{c.author}</td>
                  <td class="mono">{c.date.slice(0, 10)}</td>
                  <td class="num stat-added">+{c.insertions}</td>
                  <td class="num stat-deleted">−{c.deletions}</td>
                  <td class="num">{c.files_changed}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {!loading.value && !error.value && commits.value.length === 0 &&
        total.value === 0 && (
        <p class="no-data">{t("proj.noCommits")}</p>
      )}

      {totalPages.value > 1 && (
        <div class="pagination">
          <button
            type="button"
            class="page-btn"
            disabled={page.value <= 1}
            onClick={() =>
              loadPage(page.value - 1, author.value, search.value)}
          >
            {t("shell.prevPage")}
          </button>
          <span class="page-info">
            {t("shell.pageOf", { page: page.value, pages: totalPages.value })}
          </span>
          <button
            type="button"
            class="page-btn"
            disabled={page.value >= totalPages.value}
            onClick={() =>
              loadPage(page.value + 1, author.value, search.value)}
          >
            {t("shell.nextPage")}
          </button>
        </div>
      )}
    </div>
  );
}
