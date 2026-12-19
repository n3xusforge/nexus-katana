import { type Signal, signal } from "@preact/signals";

/**
 * Signals persisted in `localStorage` (specs/REDESIGN-2i). The module is
 * imported by islands so evaluated server-side (SSR) AND client-side:
 * - SSR: no access to `localStorage` (guarded by `hasStorage()`), the
 *   default value is kept → deterministic initial rendering, never a server error;
 * - Client: the value is read once at signal initialisation, then
 *   every write is mirrored into `localStorage`.
 *
 * `localStorage` can also be unavailable client-side (private mode, quota,
 * sandboxed iframe): `safeStorage()` then returns `undefined` and we fall
 * back to the default value without ever throwing.
 */

/** Subset of `Storage` used here (readable in tests without a full DOM). */
export interface PersistedStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

/** `localStorage` if available, `undefined` otherwise (SSR / private mode). */
function safeStorage(): PersistedStorage | undefined {
  try {
    const ls = (globalThis as { localStorage?: PersistedStorage })
      .localStorage;
    // Access probe: a present but throwaway `localStorage` (sandbox) throws on
    // use, not on reading the property.
    ls?.setItem("__dr_probe__", "1");
    ls?.removeItem("__dr_probe__");
    return ls;
  } catch {
    return undefined;
  }
}

/**
 * Reads a persisted value and validates it with `validate` (which also serves
 * as the parser). Returns `fallback` if the value is absent, corrupted or
 * rejected by the validation — the storage is never trusted.
 * `storage` is injectable (tests); by default we read `localStorage`.
 */
export function readPersisted<T>(
  key: string,
  fallback: T,
  validate: (raw: string) => T,
  storage: PersistedStorage | undefined = safeStorage(),
): T {
  let raw: string | null;
  try {
    raw = storage?.getItem(key) ?? null;
  } catch {
    return fallback;
  }
  if (raw === null) return fallback;
  try {
    return validate(raw);
  } catch {
    return fallback;
  }
}

/** Signal (read) + persisting `set`, grouped for the islands. */
export interface Persisted<T> {
  /** Read-only signal: `.value` reflects the (persisted) value. */
  signal: Signal<T>;
  /** Normalises, applies and persists the value. */
  set(value: T): void;
}

/**
 * Creates a persisted signal + setter pair. The initial read happens at
 * the creation of the underlying signal; `set` normalises via `validate` then
 * persists. The set only touches the storage client-side: module
 * signals are never mutated in SSR. `storage` is injectable (tests); by
 * default we read/write `localStorage`.
 */
export function persistedSignal<T>(
  key: string,
  fallback: T,
  validate: (raw: string) => T,
  storage: PersistedStorage | undefined = safeStorage(),
): Persisted<T> {
  const sig = signal<T>(readPersisted(key, fallback, validate, storage));
  return {
    signal: sig,
    set(value: T) {
      const next = validate(String(value));
      sig.value = next;
      try {
        storage?.setItem(key, String(next));
      } catch {
        /* storage full / unavailable: the value stays in memory */
      }
    },
  };
}

/** Validates a persisted boolean (strict: `true` / `false`, not 1 / "true"). */
export function persistedBool(raw: string): boolean {
  const v = JSON.parse(raw);
  if (typeof v !== "boolean") throw new Error(`not a boolean: ${raw}`);
  return v;
}

/** Validates a persisted positive integer (bounded by `min`), otherwise throws. */
export function persistedMs(min: number) {
  return (raw: string): number => {
    const v = JSON.parse(raw);
    if (typeof v !== "number" || !Number.isFinite(v) || v < min) {
      throw new Error(`not a valid ms value: ${raw}`);
    }
    return v;
  };
}

/** Accepted periods (days): Today / 3 / 7 / 30 / All — see `PeriodSelector`. */
const PERIOD_DAYS = new Set(["1", "3", "7", "30"]);

/**
 * Validates a persisted period (REDESIGN-2l). Accepts `"1"`, `"3"`, `"7"`,
 * `"30"` → the matching integer, and `"Infinity"` → `Infinity` (All).
 * `Infinity` is not JSON-serialisable (`JSON.stringify(Infinity)` →
 * `null`) and `String(Infinity)` equals `"Infinity"`: we therefore map the
 * sentinel string explicitly, both ways (read and write via
 * `Persisted.set`, which normalises with `String(value)`).
 * Throws for any other value (corrupted, unknown, `"null"`, non-valid
 * number) → `persistedSignal`/`readPersisted` fall back to the `1` fallback.
 */
export function persistedPeriodDays(raw: string): number {
  if (raw === "Infinity") return Infinity;
  if (PERIOD_DAYS.has(raw)) return Number(raw);
  throw new Error(`not a valid period days value: ${raw}`);
}
