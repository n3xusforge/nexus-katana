// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dismissToast, showToast, toast } from "./toast";

/**
 * The minimal toast system (SPEC-051, contract 7), decoupled from rendering:
 * - display: the signal holds the last toast, falls back to `null` once
 *   the ~6 s elapse (auto-dismiss);
 * - last one wins: a new toast replaces the old one AND restarts the
 *   timer (the queue holds a single item);
 * - immediate close on click (`dismissToast`, the whole toast is
 *   clickable);
 * - error tone carried as is (failure → `--red` at render).
 */

describe("toast minimal (SPEC-051)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    dismissToast();
    vi.useRealTimers();
  });

  it("shown, then auto-dismissed after ~6 s (back to null)", () => {
    expect(toast.value).toBeNull();
    showToast({ key: "shell.exportSaved", params: { path: "/tmp/e.csv" } });
    expect(toast.value).toEqual({
      key: "shell.exportSaved",
      params: { path: "/tmp/e.csv" },
    });

    vi.advanceTimersByTime(5_999);
    expect(toast.value).not.toBeNull();
    vi.advanceTimersByTime(1);
    expect(toast.value).toBeNull();
  });

  it("last one wins: the new toast replaces the old one and restarts the timer", () => {
    showToast({ key: "shell.exportSaved", params: { path: "/tmp/a.csv" } });
    vi.advanceTimersByTime(5_000);
    showToast({ key: "shell.exportFailed", tone: "error" });

    // Immediate replacement…
    expect(toast.value).toEqual({ key: "shell.exportFailed", tone: "error" });
    // …and timer RESTARTED: a full duration again before expiry.
    vi.advanceTimersByTime(5_999);
    expect(toast.value).not.toBeNull();
    vi.advanceTimersByTime(1);
    expect(toast.value).toBeNull();
  });

  it("click: dismissToast closes immediately and leaves no timer behind", () => {
    showToast({ key: "shell.exportSaved", params: { path: "/tmp/b.csv" } });
    dismissToast();
    expect(toast.value).toBeNull();
    // No residual timer: advancing well beyond the duration does
    // nothing (the toast is already closed, nothing wakes up).
    vi.advanceTimersByTime(60_000);
    expect(toast.value).toBeNull();
  });

  it("after auto-dismiss, a new toast displays normally", () => {
    showToast({ key: "shell.exportSaved", params: { path: "/tmp/c.csv" } });
    vi.advanceTimersByTime(6_000);
    expect(toast.value).toBeNull();
    showToast({ key: "shell.exportSaved", params: { path: "/tmp/d.csv" } });
    expect(toast.value).toEqual({
      key: "shell.exportSaved",
      params: { path: "/tmp/d.csv" },
    });
  });
});
