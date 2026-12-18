import { useSignal } from "@preact/signals";
import { useEffect, useRef } from "preact/hooks";
import type { Chart, ChartConfiguration } from "chart.js";

let registered = false;

interface UseChartOptions<T> {
  label: string;
  load: () => Promise<T>;
  isEmpty: (data: T) => boolean;
  configure: (data: T) => ChartConfiguration<"bar" | "line">;
  deps: readonly unknown[];
}

export function useChart<T>(
  { label, load, isEmpty, configure, deps }: UseChartOptions<T>,
) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const chartRef = useRef<Chart<"bar" | "line"> | null>(null);
  const loading = useSignal(true);
  const error = useSignal(false);
  const empty = useSignal(false);
  const reload = useSignal(0);

  useEffect(() => {
    let destroyed = false;
    loading.value = true;
    error.value = false;
    empty.value = false;

    (async () => {
      try {
        const { Chart, registerables } = await import("chart.js");
        if (!registered) {
          Chart.register(...registerables);
          registered = true;
        }

        const data = await load();
        if (destroyed) return;
        if (!canvasRef.current) {
          error.value = true;
          return;
        }
        if (isEmpty(data)) {
          empty.value = true;
          loading.value = false;
          return;
        }

        if (chartRef.current) chartRef.current.destroy();

        chartRef.current = new Chart(canvasRef.current, configure(data));
        loading.value = false;
      } catch (e) {
        console.error(`${label} error:`, e);
        if (!destroyed) error.value = true;
      }
    })();

    return () => {
      destroyed = true;
      if (chartRef.current) chartRef.current.destroy();
    };
  }, [...deps, reload.value]);

  return {
    canvasRef,
    loading,
    error,
    empty,
    retry: () => reload.value++,
  };
}
