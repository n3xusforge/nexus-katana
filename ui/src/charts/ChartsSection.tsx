import { useT } from "../i18n";
import LocChart from "./LocChart";
import CommitChart from "./CommitChart";
import CodeTestChart from "./CodeTestChart";
import { detailPeriodDays } from "../lib/shell-state";

interface ChartsSectionProps {
  projectId: string;
}

/**
 * "Activity" section of the detail page: the 3 Chart.js charts
 * (LOC, code/tests, commits). SPEC-050 — no more local selector: the
 * three charts follow the DEDICATED `detailPeriodDays` signal (topbar,
 * `dr.detail.period.days`), the SAME as the activity numbers and the
 * Commits table — a single window for the whole page. The title and its
 * section row stay, WITHOUT a selector; "Whole history"
 * passes `days=all` (already supported by the endpoints).
 */
export default function ChartsSection({ projectId }: ChartsSectionProps) {
  const t = useT();
  const days = detailPeriodDays.value;

  return (
    <>
      <div class="section-header-row">
        <h2 class="section-title">{t("chart.activity")}</h2>
      </div>
      <div class="charts-grid">
        <section class="section">
          <h3 class="chart-label">{t("chart.locTitle")}</h3>
          <LocChart projectId={projectId} days={days} />
        </section>
        <section class="section">
          <h3 class="chart-label">{t("chart.codeVsTests")}</h3>
          <CodeTestChart projectId={projectId} days={days} />
        </section>
        <section class="section">
          <h3 class="chart-label">{t("chart.commitsPerDay")}</h3>
          <CommitChart projectId={projectId} days={days} />
        </section>
      </div>
    </>
  );
}
