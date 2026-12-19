import { useT } from "../i18n";
import type { ApiFailure } from "../lib/api";

interface ErrorBannerProps {
  /** SPEC-005 error envelope (`code` + `message`) displayed as-is. */
  error: ApiFailure;
  /** Text of the main message (e.g. "Unable to load dashboard data"). */
  message: string;
  /** Complement after the envelope (e.g. "Showing the last known values."). */
  suffix?: string;
  onRetry: () => void;
  /** Button label (default: catalogue, "Retry"). */
  label?: string;
}

/**
 * Shared retry-able error banner (mandated states SPEC-006): same
 * legacy `.backfill-banner` + `.retry-btn` classes (the class name is an
 * inheritance from the old app, kept), `role="alert"`, and the
 * API error envelope displayed explicitly (`code: message`).
 */
export default function ErrorBanner(
  { error, message, suffix, onRetry, label }: ErrorBannerProps,
) {
  const t = useT();
  const retryLabel = label ?? t("common.retry");
  return (
    <div class="backfill-banner" role="alert" data-state="error">
      {message} — <code class="mono">{error.code}</code>: {error.message}
      {suffix ? ` ${suffix}` : ""}{" "}
      <button type="button" class="retry-btn" onClick={onRetry}>
        {retryLabel}
      </button>
    </div>
  );
}
