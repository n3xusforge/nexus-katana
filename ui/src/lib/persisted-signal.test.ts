import { expect, test } from "vitest";
import {
  persistedBool,
  persistedMs,
  persistedPeriodDays,
  persistedSignal,
  type PersistedStorage,
  readPersisted,
} from "./persisted-signal";

/** In-memory stub of `localStorage` (neither SSR nor a full DOM required). */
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

/** Unique key per test: never write to the production keys. */
const uid = () => `test.${crypto.randomUUID()}`;

test("readPersisted — returns the fallback without storage", () => {
  expect(readPersisted(uid(), true, persistedBool, undefined)).toBe(true);
  expect(
    readPersisted(uid(), 60_000, persistedMs(1000), undefined),
  ).toBe(60_000);
});

test("readPersisted — reads and validates a stored value", () => {
  const storage = memoryStorage({ "dr.on": "false", "dr.ms": "600000" });
  expect(readPersisted("dr.on", true, persistedBool, storage)).toBe(false);
  expect(
    readPersisted("dr.ms", 60_000, persistedMs(1000), storage),
  ).toBe(600_000);
});

test("readPersisted — falls back when the value is corrupted", () => {
  const storage = memoryStorage({ "dr.on": "not-json", "dr.ms": "-5" });
  expect(readPersisted("dr.on", true, persistedBool, storage)).toBe(true);
  expect(
    readPersisted("dr.ms", 60_000, persistedMs(1000), storage),
  ).toBe(60_000);
});

test("readPersisted — falls back when the key is missing", () => {
  expect(
    readPersisted("absente", 42, () => 7, memoryStorage()),
  ).toBe(42);
});

test("persistedBool — accepts only a boolean", () => {
  expect(persistedBool("true")).toBe(true);
  expect(persistedBool("false")).toBe(false);
  // Strict: a number (even "1") or a string is not a boolean.
  for (const bad of ["1", "0", '"true"', "null", "yes"]) {
    expect(() => persistedBool(bad), `persistedBool(${bad}) must throw`)
      .toThrow();
  }
});

test("persistedMs — accepts only an integer >= min", () => {
  expect(persistedMs(1000)("60000")).toBe(60_000);
  for (const bad of ["-1", "0", "999", '"60000"', "abc"]) {
    expect(() => persistedMs(1000)(bad), `persistedMs(${bad}) must throw`)
      .toThrow();
  }
});

test("persistedPeriodDays — accepts 1/3/7/30/Infinity", () => {
  expect(persistedPeriodDays("1")).toBe(1);
  expect(persistedPeriodDays("3")).toBe(3);
  expect(persistedPeriodDays("7")).toBe(7);
  expect(persistedPeriodDays("30")).toBe(30);
  // "All" sentinel: `Infinity` is not JSON-serializable, so it is mapped
  // from the string `"Infinity"` (what `String(Infinity)` produces).
  expect(persistedPeriodDays("Infinity")).toBe(Infinity);
});

test("persistedPeriodDays — throws on an unknown/corrupted value", () => {
  for (
    const bad of [
      "0",
      "2",
      "-1",
      "14",
      "null",
      '"7"',
      "all",
      "Infinity ",
      "not-a-number",
      "",
    ]
  ) {
    expect(
      () => persistedPeriodDays(bad),
      `persistedPeriodDays(${bad}) must throw`,
    ).toThrow();
  }
});

test("persistedSignal — period read at init and persisted on set (including Infinity)", () => {
  const key = uid();
  const storage = memoryStorage({ [key]: "7" });
  const persisted = persistedSignal(key, 1, persistedPeriodDays, storage);
  // Initial value read from storage.
  expect(persisted.signal.value).toBe(7);

  persisted.set(30);
  expect(persisted.signal.value).toBe(30);
  expect(storage.store.get(key)).toBe("30");

  // `Infinity` (All): serialized as `"Infinity"`, never as `null` (JSON).
  persisted.set(Infinity);
  expect(persisted.signal.value).toBe(Infinity);
  expect(storage.store.get(key)).toBe("Infinity");
});

test("persistedSignal — corrupted period falls back (1 = Today)", () => {
  const key = uid();
  const storage = memoryStorage({ [key]: "junk" });
  const persisted = persistedSignal(key, 1, persistedPeriodDays, storage);
  expect(persisted.signal.value).toBe(1);
});

test("persistedSignal — reads storage at init and persists on set", () => {
  const key = uid();
  const storage = memoryStorage({ [key]: "false" });
  const persisted = persistedSignal(key, true, persistedBool, storage);
  // Initial value read from storage (not the default).
  expect(persisted.signal.value).toBe(false);

  persisted.set(true);
  expect(persisted.signal.value).toBe(true);
  expect(storage.store.get(key)).toBe("true");
});

test("persistedSignal — safe default and no write without storage", () => {
  const key = uid();
  const persisted = persistedSignal(
    key,
    60_000,
    persistedMs(1000),
    undefined,
  );
  expect(persisted.signal.value).toBe(60_000);
  // The set updates the in-memory value without throwing (no storage).
  persisted.set(600_000);
  expect(persisted.signal.value).toBe(600_000);
});
