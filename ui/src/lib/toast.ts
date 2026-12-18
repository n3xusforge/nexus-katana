import { signal } from "@preact/signals";
import type { TParams, TKey } from "../i18n";

/**
 * Minimal toast (SPEC-051) — the smallest notification system that
 * works, NOT a library: a module signal with a ONE
 * element queue (**the last one wins** — a new toast replaces the old one and
 * restarts the timer), a ~6 s auto-dismiss duration and closing on
 * click (the whole toast is clickable). Rendered by the SINGLE `ToastHost`
 * of the shell (AppShell), bottom-right of the window; rendered
 * from the app's tokens — no invented hex. Zero dependencies,
 * zero animation: immediate appearance, disappearance at term or on
 * click.
 *
 * The DOM only gains an element DURING the life of a toast: the signal
 * falls back to `null` at term, and the only producer is the desktop CSV
 * export flow (`startNativeCsvExport`, already gated `isTauriDesktop()`)
 * — the web never receives anything, contract 8.
 */

/** Tone of a toast: the default (absent) is the neutral channel
 *  (success); `error` colours the text `--red` (failure). */
export type ToastTone = "error";

/** A toast: catalogue key + parameters — translated at RENDER time by the
 *  ToastHost (`useT`, reactive to the language), not at emission. */
export interface ToastData {
  key: TKey;
  params?: TParams;
  tone?: ToastTone;
}

/** The current toast, `null` when none (ONE element queue). */
export const toast = signal<ToastData | null>(null);

/** Display duration before auto-dismiss (~6 s, contract 7). */
const TOAST_DURATION_MS = 6000;

/** Timer of the current toast — a single one at a time, armed by `showToast`,
 *  dismantled by the term or by `dismissToast`. */
let timer: ReturnType<typeof setTimeout> | undefined;

/**
 * Shows a toast: the last one wins (the old one is replaced) and the
 * ~6 s timer restarts from zero.
 */
export function showToast(next: ToastData): void {
  if (timer !== undefined) clearTimeout(timer);
  toast.value = next;
  timer = setTimeout(() => {
    timer = undefined;
    toast.value = null;
  }, TOAST_DURATION_MS);
}

/** Closes the current toast immediately (toast click, cleanup). */
export function dismissToast(): void {
  if (timer !== undefined) {
    clearTimeout(timer);
    timer = undefined;
  }
  toast.value = null;
}
