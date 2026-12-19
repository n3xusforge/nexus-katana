import { t, lang } from "../i18n";
import { useChart } from "./useChart";
import { chartTheme } from "./chart-theme";
import { ApiError, fetchProjectCommits, networkFailure } from "../lib/api";
import type { DailyCount } from "../lib/generated/DailyCount";

interface CommitChartProps {
  projectId: string;
  days?: number;
}

/** Commits/day chart (curve) — legacy options and colours identical. */
export default function CommitChart(
  { projectId, days = 30 }: CommitChartProps,
) {
  const { canvasRef, loading, error, empty, retry } = useChart({
    label: "CommitChart",
    load: async () => {
      try {
        const data = await fetchProjectCommits(projectId, days);
        // daily_counts is descending on the API side → chronological for the chart.
        const counts: DailyCount[] = [...data.daily_counts].reverse();
        return { counts };
      } catch (err) {
        if (err instanceof ApiError) {
          throw new Error(`failed to load commits (${err.code})`);
        }
        throw networkFailure(err);
      }
    },
    isEmpty: ({ counts }) => counts.length === 0,
    configure: ({ counts }) => {
      const theme = chartTheme();
      return {
        type: "line",
        data: {
          labels: counts.map((d) => {
            const p = d.date.split("-");
            return `${p[2]}/${p[1]}`;
          }),
          datasets: [
            {
              label: t("chart.commits"),
              data: counts.map((d) => Number(d.count)),
              borderColor: theme.withAlpha(theme.accent, 0.9),
              backgroundColor: theme.withAlpha(theme.accent, 0.1),
              fill: true,
              tension: 0.3,
              pointRadius: 3,
            },
          ],
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          scales: {
            x: { ticks: { color: theme.tick }, grid: { color: theme.grid } },
            y: {
              beginAtZero: true,
              ticks: { color: theme.tick, stepSize: 1 },
              grid: { color: theme.grid },
            },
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
        aria-label={t("chart.ariaCommits", { days })}
        style={loading.value ? "display:none" : ""}
      />
    </div>
  );
}
