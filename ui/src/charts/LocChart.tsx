import { t, lang } from "../i18n";
import { useChart } from "./useChart";
import { chartTheme } from "./chart-theme";
import { ApiError, fetchProjectLoc, networkFailure } from "../lib/api";
import type { LocPoint } from "../lib/generated/LocPoint";

interface LocChartProps {
  projectId: string;
  days?: number;
}

/** LOC +/− chart (add/delete bars per day) — legacy options and colours
 *  identical, read from the CSS variables. */
export default function LocChart({ projectId, days = 30 }: LocChartProps) {
  const { canvasRef, loading, error, empty, retry } = useChart({
    label: "LocChart",
    load: async () => {
      try {
        return await fetchProjectLoc(projectId, days);
      } catch (err) {
        // historic error message kept; the envelope is logged
        if (err instanceof ApiError) {
          throw new Error(`failed to load loc history (${err.code})`);
        }
        throw networkFailure(err);
      }
    },
    isEmpty: (data) => data.history.length === 0,
    configure: (data) => {
      const theme = chartTheme();
      const history: LocPoint[] = data.history;
      return {
        type: "bar",
        data: {
          labels: history.map((d) => {
            const p = d.date.split("-");
            return `${p[2]}/${p[1]}`;
          }),
          datasets: [
            {
              label: t("chart.added"),
              data: history.map((d) => Number(d.added)),
              backgroundColor: theme.withAlpha(theme.green, 0.7),
            },
            {
              label: t("chart.deleted"),
              data: history.map((d) => -Number(d.deleted)),
              backgroundColor: theme.withAlpha(theme.red, 0.7),
            },
          ],
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          scales: {
            x: { ticks: { color: theme.tick }, grid: { color: theme.grid } },
            y: { ticks: { color: theme.tick }, grid: { color: theme.grid } },
          },
          plugins: {
            legend: { labels: { color: theme.text } },
          },
        },
      };
    },
    // SPEC-045: the language is part of the deps — the chart is
    // reconfigured (legend, aria) on change, without reloading the
    // data.
    deps: [projectId, days, lang.value],
  });

  if (error.value) {
    return (
      <p class="chart-error" role="alert">
        {t("chart.failedToLoad")}{" "}
        <button type="button" class="retry-btn" onClick={retry}>
          {t("common.retry")}
        </button>
      </p>
    );
  }
  if (empty.value) return <p class="chart-loading">{t("chart.noDataForPeriod")}</p>;

  return (
    <div class="chart-container">
      {loading.value && (
        <p class="chart-loading" aria-hidden="true"><span class="sk sk-chart" /></p>
      )}
      <canvas
        ref={canvasRef}
        role="img"
        aria-label={t("chart.ariaLoc", { days })}
        style={loading.value ? "display:none" : ""}
      />
    </div>
  );
}
