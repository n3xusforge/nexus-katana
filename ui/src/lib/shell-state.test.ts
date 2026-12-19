// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PersistedStorage } from "./persisted-signal";

/**
 * SPEC-050 — the DEDICATED period of the detail page (`dr.detail.period.days`,
 * `persistedSignal` pattern): default **1 day** (decision frozen on
 * mockup 01, dashboard alignment — it is both the code constant AND the
 * fallback for a corrupted value, contract 4), restoration of the persisted
 * value, the "Infinity" sentinel for "All history", and TOTAL independence
 * from the dashboard period (`dr.period.days`) — two signals, two keys,
 * one choice each. The validator is `persistedPeriodDays` AS IS (already
 * proven on the dashboard side, and covered by `persisted-signal.test.ts`:
 * this file carries the SPEC-050 wiring).
 */

/** In-memory stub of `localStorage` (same machinery as the neighboring tests). */
function memoryStorage(
  initial: Record<string, string> = {},
): PersistedStorage & { store: Map<string, string> } {
  const store = new Map(Object.entries(initial));
  return {
    store,
    getItem: (k) => store.get(k) ?? null,
    setItem: (k, v) => void store.set(k, v),
    removeItem: (k) => void store.delete(k),
  };
}

/** FRESH shell-state instance on a given storage: the signal reads at
 *  module init, so each test starts from a fresh import. */
async function freshShellState(storage: PersistedStorage & {
  store: Map<string, string>;
}) {
  vi.resetModules();
  vi.stubGlobal("localStorage", storage);
  return await import("./shell-state");
}

describe("SPEC-050 — dr.detail.period.days (detail page period)", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.resetModules();
  });

  it("the default is 1 day (decision frozen on mockup 01) and the dashboard key stays empty", async () => {
    const shell = await freshShellState(memoryStorage());
    expect(shell.detailPeriodDays.value).toBe(1);
    // Independence: the ABSENCE of a detail choice does not touch the dashboard.
    expect(shell.periodDays.value).toBe(1);
    expect(shell.setDetailPeriodDays).toBeTypeOf("function");
  });

  it("a persisted value is restored (7 → 7), independently of the dashboard", async () => {
    const storage = memoryStorage({
      "dr.detail.period.days": "7",
      "dr.period.days": "30",
    });
    const shell = await freshShellState(storage);
    expect(shell.detailPeriodDays.value).toBe(7);
    expect(shell.periodDays.value).toBe(30);
  });

  it("a corrupted value falls back to 1 day (contract 4)", async () => {
    for (const bad of ["banana", "12", "null", "0", "-3", ""]) {
      const shell = await freshShellState(
        memoryStorage({ "dr.detail.period.days": bad }),
      );
      expect(shell.detailPeriodDays.value, `value "${bad}"`).toBe(1);
    }
  });

  it("the \"Infinity\" sentinel (All history) persists in both directions", async () => {
    const storage = memoryStorage();
    let shell = await freshShellState(storage);
    shell.setDetailPeriodDays(Infinity);
    expect(storage.store.get("dr.detail.period.days")).toBe("Infinity");

    shell = await freshShellState(storage);
    expect(shell.detailPeriodDays.value).toBe(Infinity);
  });

  it("writing the detail period NEVER writes the dashboard key — and vice versa", async () => {
    const storage = memoryStorage();
    const shell = await freshShellState(storage);

    shell.setDetailPeriodDays(30);
    expect(storage.store.get("dr.detail.period.days")).toBe("30");
    expect(storage.store.has("dr.period.days")).toBe(false);

    shell.setPeriodDays(7);
    expect(storage.store.get("dr.period.days")).toBe("7");
    expect(storage.store.get("dr.detail.period.days")).toBe("30");

    // The two signals stay out of sync (independent choices).
    expect(shell.detailPeriodDays.value).toBe(30);
    expect(shell.periodDays.value).toBe(7);
  });
});
