import { useT } from "../i18n";
import { dismissToast, toast } from "../lib/toast";

/**
 * The SINGLE host of the minimal toast (SPEC-051), mounted once in the
 * shell (AppShell) — bottom-right slot of the window (CSS `.toast`).
 * Renders `null` as long as there is no toast: the DOM only gains an element
 * DURING the ~6 s lifetime of a toast, and the only producer is the
 * desktop CSV export flow (already gated `isTauriDesktop()`) — the web
 * NEVER receives anything (contract 8).
 *
 * `role="status"` + `aria-live="polite"`: announced without stealing the
 * focus. The ENTIRE toast is clickable (close, contract 7) — a
 * simple `div`: neither link, nor button, no focus navigation. The
 * text is translated AT RENDER (`useT`): immediate re-render if the language
 * changes during the toast's life. Tokens (`--bg-elevated`, `--border`,
 * `--radius-md`, `--shadow`) — no invented hex; failure → text
 * `--red` (class `toast-error`).
 */
export default function ToastHost() {
  const t = useT();
  const current = toast.value;
  if (!current) {
    return null;
  }
  return (
    <div
      class={current.tone === "error" ? "toast toast-error" : "toast"}
      role="status"
      aria-live="polite"
      onClick={dismissToast}
    >
      {t(current.key, current.params)}
    </div>
  );
}
