import { useSignal } from "@preact/signals";
import { useEffect } from "preact/hooks";
import { useT } from "../i18n";
import type { JSX } from "preact";

interface CommitFiltersProps {
  projectId: string;
  onSearch: (author: string, query: string) => void;
}

export default function CommitFilters(
  { projectId, onSearch }: CommitFiltersProps,
) {
  const t = useT();
  const authors = useSignal<string[]>([]);
  const selectedAuthor = useSignal("");
  const searchQuery = useSignal("");
  const error = useSignal(false);

  const fetchAuthors = () => {
    fetch(`/api/projects/${projectId}/commits?days=30&limit=1`)
      .then((r) => r.json())
      .then((json) => {
        if (json.ok) {
          authors.value = json.data.authors ?? [];
          error.value = false;
        } else {
          error.value = true;
        }
      })
      .catch(() => {
        error.value = true;
      });
  };

  useEffect(() => {
    fetchAuthors();
  }, [projectId]);

  const handleSubmit = (e: Event) => {
    e.preventDefault();
    onSearch(selectedAuthor.value, searchQuery.value);
  };

  const handleReset = () => {
    selectedAuthor.value = "";
    searchQuery.value = "";
    onSearch("", "");
  };

  return (
    <>
      <form class="commit-filters" onSubmit={handleSubmit}>
        <select
          class="filter-select"
          value={selectedAuthor.value}
          onChange={(e: JSX.TargetedEvent<HTMLSelectElement>) => {
            const el = e.currentTarget;
            if (el) selectedAuthor.value = el.value;
          }}
        >
          <option value="">{t("common.allAuthors")}</option>
          {authors.value.map((a: string) => (
            <option key={a} value={a}>{a}</option>
          ))}
        </select>
        <input
          type="text"
          class="filter-input"
          placeholder={t("cf.placeholder")}
          value={searchQuery.value}
          onInput={(e: JSX.TargetedEvent<HTMLInputElement>) => {
            const el = e.currentTarget;
            if (el) searchQuery.value = el.value;
          }}
        />
        <button type="submit" class="filter-btn">{t("common.search")}</button>
        {(selectedAuthor.value || searchQuery.value) && (
          <button
            type="button"
            class="filter-btn filter-btn-reset"
            onClick={handleReset}
          >
            {t("common.reset")}
          </button>
        )}
      </form>
      {error.value && (
        <div class="backfill-banner" role="alert" data-state="error">
          {t("err.unableAuthors")}{" "}
          {t("err.checkConnectionHint")}{" "}
          <button type="button" class="retry-btn" onClick={fetchAuthors}>
            {t("common.retry")}
          </button>
        </div>
      )}
    </>
  );
}
