import { useEffect } from "preact/hooks";
import AppShell from "../components/AppShell";
import DashboardView from "../components/DashboardView";
import { t } from "../i18n";

/** "/" route — dashboard (tab title identical to the old app). */
export default function DashboardRoute() {
  useEffect(() => {
    // SPEC-045: the title goes through the catalogue — the effect re-runs
    // on language change (no page reload).
    document.title = t("titles.dashboard");
  }, [t]);

  return (
    <AppShell variant="dashboard">
      <DashboardView />
    </AppShell>
  );
}
