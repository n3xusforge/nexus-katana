export interface ChartTheme {
  tick: string;
  grid: string;
  text: string;
  primary: string;
  surface: string;
  border: string;
  green: string;
  red: string;
  accent: string;
  orange: string;
  purple: string;
  withAlpha: (hex: string, alpha: number) => string;
}

export function chartTheme(): ChartTheme {
  const css = getComputedStyle(document.documentElement);
  const v = (name: string, fallbackHex: string): string =>
    css.getPropertyValue(name).trim() || fallbackHex;
  return {
    tick: v("--text-muted", "#565f89"),
    grid: v("--chart-grid", "#1e1f2e"),
    text: v("--text-secondary", "#a9b1d6"),
    primary: v("--text-primary", "#c0caf5"),
    surface: v("--bg-surface", "#1a1b26"),
    border: v("--border", "#2a2b3d"),
    green: v("--green", "#73daca"),
    red: v("--red", "#f7768e"),
    accent: v("--accent", "#7aa2f7"),
    orange: v("--orange", "#ff9e64"),
    purple: v("--purple", "#bb9af7"),
    withAlpha: (hex, alpha) => {
      const n = parseInt(hex.slice(1), 16);
      return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${
        n & 255
      }, ${alpha})`;
    },
  };
}
