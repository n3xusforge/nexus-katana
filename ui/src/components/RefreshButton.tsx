import { useSignal } from "@preact/signals";
import { useEffect, useRef } from "preact/hooks";
import { t, useT } from "../i18n";
import { autoRefreshEnabled, autoRefreshIntervalMs } from "../lib/shell-state";
import {
  ensureScanCeiling,
  scanJobsInFlight,
  waitForJobsToSettle,
} from "../lib/scan-progress";
import { type RefreshAttempt, type RefreshStatus } from "./refresh-outcome";

interface RefreshButtonProps {
  /** Resting label (default: catalogue, "Refresh"). */
  label?: string;
  /**
   * Full refresh action (data reload, possible scan). It
   * throws for a network failure (classified by `outcomeFromError`, a single
   * retry possible) and returns a `RefreshAttempt` for outcomes without
   * throwing (success, HTTP failure, warning).
   */
  refresh: () => Promise<RefreshAttempt>;
  /** Called after a successful refresh (manual OR auto): increments the tick. */
  onRefreshComplete?: () => void;
  /** Enables the auto-refresh engine on this button (dashboard only). */
  autoRefresh?: boolean;
  /**
   * SPEC-023: the accepted refresh (202) does not end at the response — the
   * job lives detached on the server side. When `trackJobs` is set, the button
   * stays at "Refreshing…" until the RETURN TO ZERO of the jobs-in-flight
   * counter (counted on the SSE: `scan.started` +1, `done`/`failed` −1).
   */
  trackJobs?: boolean;
}

/** Delay before the single retry on a transient network failure. */
const RETRY_DELAY_MS = 1000;

/** Duration of the colour pulse on the button after a refresh (2n). */
const PULSE_MS = 1000;

const sleep = (ms: number): Promise<void> =>
  new Promise((resolve) => setTimeout(resolve, ms));

/**
 * Distinguishes an **aborted fetch** (page reloaded / tab closed) from a **real
 * network failure**. Chrome reports `TypeError: Failed to fetch` both for
 * a navigation and for a network outage — abort messages are
 * classified separately, the others being treated as a real network failure.
 */
const isAbortError = (err: unknown): boolean => {
  if (err instanceof DOMException && err.name === "AbortError") return true;
  const msg = err instanceof Error ? err.message : String(err);
  return (
    msg === "Failed to fetch" ||
    msg.includes("page unloaded") ||
    msg.includes("The user aborted a request")
  );
};

/** Classifies a fetch error into an honest message + status (+ retryable?).
 *  SPEC-045: short messages COMPOSED by the frontend — from the catalogue;
 *  the `msg` detail stays raw (technical error text). */
const outcomeFromError = (err: unknown): RefreshAttempt => {
  if (isAbortError(err)) {
    console.error("[refresh] aborted (page reloaded / tab closed?)", err);
    return {
      result: "warn",
      message: t("err.refreshCancelled"),
      retryable: false,
    };
  }
  const msg = err instanceof Error ? err.message : String(err);
  console.error("[refresh] network error", err);
  return {
    result: "error",
    message: t("err.refreshFailed", { message: msg }),
    retryable: true,
  };
};

/**
 * "future night" Refresh button (status 2n): during loading, a
 * **segmented spinner** spins in the button; on return, the spinner disappears
 * and the button **briefly pulses** (green / orange / red) per the status,
 * then returns to neutral. Success is **mute** (no "Done!" message) —
 * only the pulse signals the end; failures (`warn` / `error`) keep their
 * precise **text message** next to the button. Honours
 * `prefers-reduced-motion` (global CSS: no pulse).
 *
 * The same button can host the **auto-refresh engine** (`autoRefresh`):
 * a timer that triggers the same `refresh` action as the click, **only
 * when the tab is visible** (pause on hidden tab), recreated at every
 * interval/toggle change and cleaned up on unmount.
 */
export default function RefreshButton(
  { label, refresh, onRefreshComplete, autoRefresh = false, trackJobs = false }:
    RefreshButtonProps,
) {
  const t = useT();
  const restingLabel = label ?? t("shell.refresh");
  const loading = useSignal(false);
  const message = useSignal("");
  const status = useSignal<RefreshStatus>("");
  // SPEC-024 (mockup 07): the message of a warn/error PERSISTS with the
  // button at rest — the pulse (1 s) only extinguishes the button animation,
  // not the message. Reset at the start of the next refresh.
  const lastOutcome = useSignal<RefreshStatus>("");

  const inFlight = useRef(false);
  const completeRef = useRef(onRefreshComplete);
  completeRef.current = onRefreshComplete;
  const refreshRef = useRef(refresh);
  refreshRef.current = refresh;
  /**
   * Timer that removes the button pulse after `PULSE_MS` (2n). Typed
   * `ReturnType<typeof setTimeout>` (the vitest test pulls the Node types:
   * `setTimeout` no longer returns a literal `number` there).
   */
  const pulseTimer = useRef<ReturnType<typeof setTimeout> | undefined>(
    undefined,
  );

  // Cleans up the pulse timer on unmount (no leak if unmounted mid-pulse).
  useEffect(() => () => clearTimeout(pulseTimer.current), []);

  /**
   * "Full refresh" shared by the click AND the timer: executes the
   * `refresh` action, infers the status (ok / warn / error) then signals the end via
   * `onRefreshComplete`. Ignores a call if a refresh is already in progress.
   *
   * Post-refresh status (2n): the spinner does not stay in the button (it
   * only appears in `loading`); the button briefly pulses (`data-pulse`)
   * per the status, then becomes neutral again. Success sets no message
   * (mute); `warn` / `error` keep their text message.
   */
  const runRefresh = async (): Promise<void> => {
    if (inFlight.current) return;
    inFlight.current = true;
    loading.value = true;
    message.value = "";
    status.value = "";
    lastOutcome.value = "";
    clearTimeout(pulseTimer.current);
    let result: RefreshStatus = "error";
    try {
      let attempt: RefreshAttempt;
      try {
        attempt = await refreshRef.current();
      } catch (err) {
        attempt = outcomeFromError(err);
        // Single retry on transient network failure — never on an abort
        // nor on an HTTP response (definitive cases, not transient).
        if (attempt.retryable) {
          await sleep(RETRY_DELAY_MS);
          try {
            attempt = await refreshRef.current();
          } catch (err2) {
            attempt = outcomeFromError(err2);
          }
        }
      }
      result = attempt.result;
      message.value = attempt.message;
      if (trackJobs && result === "ok") {
        // SPEC-023: the scan lives detached (202) — the button stays at
        // "Refreshing…" until the jobs in flight return to zero. A
        // failure/warn (409, error envelope) waits for nothing.
        // SPEC-024: the wait is BOUNDED (scan ceiling + margin, read from
        // the setting) — at the ceiling control is handed back with an honest
        // warning (orange pulse + message), never a perpetual
        // wait; the wave ends via the SSE and its
        // wave reload, which does NOT depend on the button.
        const ceilingMs = await ensureScanCeiling();
        const verdict = await waitForJobsToSettle(() => scanJobsInFlight.value, {
          ceilingMs,
        });
        if (verdict === "timed-out") {
          result = "warn";
          message.value = t("err.refreshTimedOut");
        }
      }
    } finally {
      inFlight.current = false;
      loading.value = false;
      status.value = result;
      lastOutcome.value = result;
      // Brief pulse on the button (2n): `data-pulse` restarts the animation via
      // `key`, then a timer removes the status → neutral button.
      pulseTimer.current = setTimeout(() => {
        status.value = "";
      }, PULSE_MS);
      // Signals the end even in error: the views reload and display the
      // retry-able banner (behaviour of the original button kept).
      completeRef.current?.();
    }
  };

  // Auto-refresh engine: installs the timer, tick only on a visible tab.
  useEffect(() => {
    if (!autoRefresh) return;
    // Typed `ReturnType<typeof setTimeout>`: the vitest test pulls the Node
    // types (global `Timeout`) into the compilation, `setTimeout` therefore
    // no longer returns a literal `number` there.
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = () => {
      if (document.visibilityState !== "visible") return; // pause on hidden tab
      void runRefresh();
    };
    const start = () => {
      clearInterval(timer);
      if (autoRefreshEnabled.value) {
        timer = setInterval(tick, autoRefreshIntervalMs.value);
      }
    };
    start();
    // Recreates the timer when the toggle or the interval changes. `subscribe`
    // is invoked immediately → we ignore the current value (the timer was
    // just installed by `start`) and only react to changes.
    let prevEnabled = autoRefreshEnabled.value;
    let prevInterval = autoRefreshIntervalMs.value;
    const unsubs = [
      autoRefreshEnabled.subscribe((enabled) => {
        if (enabled !== prevEnabled) {
          prevEnabled = enabled;
          start();
        }
      }),
      autoRefreshIntervalMs.subscribe((ms) => {
        if (ms !== prevInterval) {
          prevInterval = ms;
          start();
        }
      }),
    ];
    // Pause / resume when the tab is hidden / shown again.
    const onVisibility = () => {
      if (document.visibilityState === "visible") start();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      clearInterval(timer);
      for (const unsub of unsubs) unsub();
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [autoRefresh]);

  // Segmented spinner: only during loading (2n — it no longer stays
  // in the button once the refresh is done).
  const spinner = loading.value
    ? (
      <span class="seg-spinner" aria-hidden="true">
        {Array.from(
          { length: 10 },
          (_, i) => (
            <span key={i} class="seg-spinner-seg" style={`--seg-i:${i}`} />
          ),
        )}
      </span>
    )
    : null;

  // Success (`ok`) is mute: no text message, only the button pulse
  // signals the end. `warn` / `error` keep their precise message
  // (SPEC-024, mockup 07: visible with the button at rest — as long as a
  // new refresh does not clear it).
  const showMessage = lastOutcome.value !== "" && message.value !== "" &&
    lastOutcome.value !== "ok";
  const msgClass = `refresh-msg${
    lastOutcome.value === "warn"
      ? " refresh-msg-warn"
      : lastOutcome.value === "error"
      ? " refresh-msg-error"
      : ""
  }`;

  return (
    <span class="refresh-wrap">
      {/* `key={status}` restarts the `refresh-pulse` animation at every status. */}
      <button
        type="button"
        key={status.value}
        class="refresh-btn"
        onClick={() => void runRefresh()}
        disabled={loading.value}
        data-pulse={status.value || undefined}
      >
        {spinner}
        {loading.value ? t("shell.refreshing") : restingLabel}
      </button>
      {showMessage && (
        <span class={msgClass} role="status" data-refresh-status={status.value}>
          {message.value}
        </span>
      )}
    </span>
  );
}
