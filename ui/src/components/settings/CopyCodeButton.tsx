import { useEffect, useRef, useState } from "preact/hooks";
import { useT } from "../../i18n";

/** How long the "Copied" / "Copy failed" feedback stays (contract 6). */
const FEEDBACK_MS = 1_500;

type CopyState = "idle" | "copied" | "failed";

/**
 * SPEC-064 (D1a) — the "Copy" button next to the device flow's
 * `user_code`, shared by the GitHub pane and the creation modal.
 *
 * - **desktop AND web**: `navigator.clipboard.writeText(code)` — the
 *   desktop webview is served from `http://127.0.0.1` (a secure context)
 *   and `enable_clipboard_access()` arms the clipboard in the builder
 *   (`crates/desktop/src/lib.rs::open_window`); no invoke, no plugin;
 * - **feedback**: "Copied" (check, green) + a `role="status"` line for
 *   1.5 s, then back to "Copy"; a rejection shows "Copy failed" IN the
 *   card — no modal, and the code stays readable and selectable
 *   (`user-select: all` on the `<code>`).
 *
 * The official `tauri-plugin-clipboard-manager`
 * (`clipboard-manager:allow-write-text`) is the documented fallback if a
 * manual OS proof fails; the rest of the contract would be identical.
 */
export default function CopyCodeButton({
  code,
  url,
}: {
  /** The code to write (`user_code`). */
  code: string;
  /** The page to paste it on, DISPLAYED (already `displayUrl`ed). */
  url: string;
}) {
  const t = useT();
  const [state, setState] = useState<CopyState>("idle");
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (timer.current !== null) clearTimeout(timer.current);
    },
    [],
  );

  const copy = async (): Promise<void> => {
    let next: CopyState;
    try {
      if (navigator.clipboard === undefined) {
        throw new Error("clipboard unavailable");
      }
      await navigator.clipboard.writeText(code);
      next = "copied";
    } catch {
      next = "failed";
    }
    setState(next);
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = setTimeout(() => setState("idle"), FEEDBACK_MS);
  };

  const label =
    state === "copied"
      ? t("gh.copied")
      : state === "failed"
        ? t("gh.copyFailed")
        : t("gh.copy");

  return (
    <>
      <button
        type="button"
        class={`settings-btn copy-btn${state === "copied" ? " copied" : ""}${
          state === "failed" ? " failed" : ""
        }`}
        onClick={() => {
          void copy();
        }}
      >
        {state === "copied" ? (
          <svg
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path d="M5 12.5l4.5 4.5L19 7.5" />
          </svg>
        ) : (
          <svg
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <rect x="9" y="9" width="11" height="11" rx="2" />
            <path d="M5 15V5a2 2 0 0 1 2-2h8" />
          </svg>
        )}
        {label}
      </button>
      {state === "copied" && (
        <p class="copy-status" role="status">
          {t("gh.copiedStatus", { url })}
        </p>
      )}
      {state === "failed" && (
        <p class="copy-status copy-status-error" role="status">
          {t("gh.copyFailed")}
        </p>
      )}
    </>
  );
}
