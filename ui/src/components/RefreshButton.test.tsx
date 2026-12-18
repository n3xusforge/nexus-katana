// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "preact";
import type { VNode } from "preact";
import RefreshButton from "./RefreshButton";
import type { RefreshAttempt } from "./refresh-outcome";

/**
 * Component tests of the silent post-refresh status (REDESIGN-2n port):
 * the segmented spinner exists only in `loading`; at the end the button
 * pulses for 1 s (`data-pulse`), with no text message for success —
 * `warn` / `error` keep theirs. Simulated timers: the pulse dies after
 * `PULSE_MS` (1 s).
 */

interface PendingRefresh {
  refresh: () => Promise<RefreshAttempt>;
  /** Resolves refresh #`n` (1-based) with the given status. */
  complete: (n: number, attempt: RefreshAttempt) => void;
  calls: number;
}

/** Creates a `refresh` with manual resolutions (one deferred per call). */
function queuedRefresh(): PendingRefresh {
  const resolvers: Array<(attempt: RefreshAttempt) => void> = [];
  const state: PendingRefresh = {
    calls: 0,
    refresh: () =>
      new Promise<RefreshAttempt>((resolve) => {
        resolvers.push(resolve);
        state.calls++;
      }),
    complete: (n, attempt) => resolvers[n - 1](attempt),
  };
  return state;
}

/** Mounts the island and drains the queues (microtasks) before the assertions. */
async function mount(ui: () => VNode) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  render(ui(), container);
  await vi.advanceTimersByTimeAsync(0);
  return {
    button: () => container.querySelector("button.refresh-btn"),
    html: () => container.innerHTML,
    /** Simulates a click on the Refresh button. */
    click: async () => {
      container
        .querySelector("button.refresh-btn")
        ?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      await vi.advanceTimersByTimeAsync(0);
    },
    unmount: () => render(null, container),
  };
}

const ok = { result: "ok", message: "Done!", retryable: false } as const;
const warn = {
  result: "warn",
  message: "1 ok, 1 failed",
  retryable: false,
} as const;
const error = {
  result: "error",
  message: "Refresh failed: boom",
  retryable: false,
} as const;

describe("RefreshButton — silent post-refresh status (2n)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    document.body.innerHTML = "";
  });

  it("success: no spinner or \"Done!\" in the DOM, data-pulse=ok button, then neutral after 1 s", async () => {
    const pending = queuedRefresh();
    const view = await mount(() => <RefreshButton refresh={pending.refresh} />);
    expect(view.button()).not.toBeNull();

    // During the scan: spinner present, "Refreshing..." label.
    await view.click();
    expect(view.html()).toContain("seg-spinner");
    expect(view.button()!.textContent).toContain("Refreshing...");

    // End of scan: spinner ABSENT (explicit negative assertion), message
    // "Done!" absent, button pulsing green (data-pulse="ok"), normal
    // label back.
    pending.complete(1, ok);
    await vi.advanceTimersByTimeAsync(0);
    expect(view.html()).not.toContain("seg-spinner");
    expect(view.html()).not.toContain("Done!");
    expect(view.button()!.getAttribute("data-pulse")).toBe("ok");
    expect(view.button()!.textContent).toContain("Refresh");

    // After 1 s: pulse off → neutral button.
    await vi.advanceTimersByTimeAsync(1000);
    expect(view.button()!.hasAttribute("data-pulse")).toBe(false);
    expect(view.html()).not.toContain("seg-spinner");
    view.unmount();
  });

  it("warn: the text message stays displayed, the pulse dies after 1 s", async () => {
    const pending = queuedRefresh();
    const view = await mount(() => <RefreshButton refresh={pending.refresh} />);
    await view.click();
    pending.complete(1, warn);
    await vi.advanceTimersByTimeAsync(0);
    // Message kept (unlike silent success) + orange pulse; no
    // residual spinner.
    expect(view.html()).toContain("1 ok, 1 failed");
    expect(view.html()).not.toContain("seg-spinner");
    expect(view.button()!.getAttribute("data-pulse")).toBe("warn");

    await vi.advanceTimersByTimeAsync(1000);
    expect(view.button()!.hasAttribute("data-pulse")).toBe(false);
    view.unmount();
  });

  it("error: the text message stays displayed, the pulse dies after 1 s", async () => {
    const pending = queuedRefresh();
    const view = await mount(() => <RefreshButton refresh={pending.refresh} />);
    await view.click();
    pending.complete(1, error);
    await vi.advanceTimersByTimeAsync(0);
    expect(view.html()).toContain("Refresh failed: boom");
    expect(view.html()).not.toContain("seg-spinner");
    expect(view.button()!.getAttribute("data-pulse")).toBe("error");

    await vi.advanceTimersByTimeAsync(1000);
    expect(view.button()!.hasAttribute("data-pulse")).toBe(false);
    view.unmount();
  });

  it("a new refresh cancels the previous pulse's timer", async () => {
    const pending = queuedRefresh();
    const view = await mount(() => <RefreshButton refresh={pending.refresh} />);
    await view.click();
    pending.complete(1, ok);
    await vi.advanceTimersByTimeAsync(0);
    expect(view.button()!.getAttribute("data-pulse")).toBe("ok");

    // Next refresh mid-pulse (t = 500): the 1st pulse's timer (due
    // t = 1000) must be cancelled, otherwise it would clear the 2nd
    // pulse too early.
    await view.click();
    pending.complete(2, ok);
    await vi.advanceTimersByTimeAsync(0);
    // t = 1000 since the 1st pulse: still "ok" (old timer cancelled).
    await vi.advanceTimersByTimeAsync(500);
    expect(view.button()!.getAttribute("data-pulse")).toBe("ok");
    // t = 1000 since the 2nd pulse: turned off by the NEW timer.
    await vi.advanceTimersByTimeAsync(500);
    expect(view.button()!.hasAttribute("data-pulse")).toBe(false);
    view.unmount();
  });

  it("unmounted mid-pulse: the timer is cleaned up without error", async () => {
    const pending = queuedRefresh();
    const view = await mount(() => <RefreshButton refresh={pending.refresh} />);
    await view.click();
    pending.complete(1, ok);
    await vi.advanceTimersByTimeAsync(0);
    expect(view.button()!.getAttribute("data-pulse")).toBe("ok");

    // Unmount in the middle of the pulse, then the delay elapses: no
    // post-unmount access may throw (timer cleaned up on unmount).
    view.unmount();
    await vi.advanceTimersByTimeAsync(1000);
    expect(document.querySelector(".refresh-btn")).toBeNull();
  });
});
