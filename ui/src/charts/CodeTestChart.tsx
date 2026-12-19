import { lang, useT } from "../i18n";
import { useChart } from "./useChart";
import { chartTheme } from "./chart-theme";
import { ApiError, fetchProjectLoc, networkFailure } from "../lib/api";

interface CodeTestChartProps {
  projectId: string;
  days?: number;
}

/** Dedicated code vs tests chart (stacked) — traces the FLOW (code added vs
 *  tests added per day), not the stock. Legacy options and colours
 *  identical. No measured tests on the window → no chart. */
export default function CodeTestChart(
  { projectId, days = 30 }: CodeTestChartProps,
) {
  const t = useT();
  const { canvasRef, loading, error, empty, retry } = useChart({
    label: "CodeTestChart",
    load: async () => {
      try {
        const data = await fetchProjectLoc(projectId, days);
        return {
          history: data.history,
          hasTests: data.history.some((p) => p.test_added > 0),
        };
      } catch (err) {
        if (err instanceof ApiError) {
          throw new Error(`failed to load loc history (${err.code})`);
        }
        throw networkFailure(err);
      }
    },
    // No measured tests on the window → no chart (the total LoC is enough).
    isEmpty: ({ hasTests }) => !hasTests,
    configure: ({ history }) => {
      const theme = chartTheme();
      return {
        type: "bar",
        data: {
          labels: history.map((p) => {
            const parts = p.date.split("-");
            return `${parts[2]}/${parts[1]}`;
          }),
          datasets: [
            {
              label: t("chart.codeAdded"),
              data: history.map((p) => Number(p.added) - Number(p.test_added)),
              backgroundColor: theme.withAlpha(theme.accent, 0.75),
            },
            {
              label: t("chart.testsAdded"),
              data: history.map((p) => Number(p.test_added)),
              backgroundColor: theme.withAlpha(theme.purple, 0.75),
            },
          ],
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          scales: {
            x: {
              stacked: true,
              ticks: { color: theme.tick },
              grid: { color: theme.grid },
            },
            y: {
              stacked: true,
              ticks: { color: theme.tick },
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
  if (empty.value) return <p class="chart-loading">{t("chart.noTestData")}</p>;

  return (
    <div class="chart-container">
      {loading.value && (
        <p class="chart-loading" aria-hidden="true"><span class="sk sk-chart" /></p>
      )}
      <canvas
        ref={canvasRef}
        role="img"
        aria-label={t("chart.ariaCodeTests", { days })}
        style={loading.value ? "display:none" : ""}
      />
    </div>
  );
}
