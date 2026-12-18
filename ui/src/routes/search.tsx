import { useEffect } from "preact/hooks";
import { useT } from "../i18n";
import AppShell from "../components/AppShell";
import SearchView from "../components/SearchView";

/**
 * "/search" route (SPEC-047) — global search becomes a page of
 * the shell: crumb "Search", reachable from anywhere (rail + Ctrl+K),
 * state in the URL (?q=&in=, carried by SearchView). The dashboard's overlaid
 * panel is removed — one place, one state.
 */
export default function SearchRoute() {
  const t = useT();
  useEffect(() => {
    // SPEC-045: the title goes through the catalogue — the effect re-runs
    // on language change (no page reload).
    document.title = t("titles.search");
  }, [t]);

  return (
    <AppShell variant="detail" crumb={t("gs.title")}>
      <SearchView />
    </AppShell>
  );
}
