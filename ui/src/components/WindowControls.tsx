import { useEffect, useState } from "preact/hooks";
import { useT, type TFunc } from "../i18n";
import {
  isTauriDesktop,
  windowClose,
  windowIsMaximized,
  windowListenResized,
  windowMinimize,
  windowToggleMaximize,
} from "../lib/tauri";

/**
 * Inline SVG icons — COPIED FROM THE VALIDATED SPEC-28 BOARDS (01/03:
 * same viewBox, same `stroke="currentColor"` 1.3 paths): one line
 * (minimise), a square (maximize), two squares (restore), a cross
 * (close). All decorative: the accessible label is carried by
 * the button's `aria-label`.
 */
function IconMinimize() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true">
      <path d="M3 11.5h10" fill="none" stroke="currentColor" stroke-width="1.3" />
    </svg>
  );
}

function IconMaximize() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true">
      <rect x="4.2" y="4.2" width="7.6" height="7.6" fill="none" stroke="currentColor" stroke-width="1.3" />
    </svg>
  );
}

function IconRestore() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true">
      <rect x="7" y="3" width="6" height="6" fill="none" stroke="currentColor" stroke-width="1.3" />
      <rect x="3" y="7" width="6" height="6" fill="none" stroke="currentColor" stroke-width="1.3" />
    </svg>
  );
}

function IconClose() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true">
      <path d="M3.6 3.6l8.8 8.8M12.4 3.6l-8.8 8.8" fill="none" stroke="currentColor" stroke-width="1.3" />
    </svg>
  );
}

/**
 * "Maximised" state of the desktop window, tracked HONESTLY: there
 * is NO `is-maximized` event in tauri 2.13 — we listen to
 * `tauri://resize` (emitted whatever the origin of the change:
 * button, double-click on the drag area, window-manager
 * shortcut) then we QUERY `is_maximized`. The icon and
 * `aria-pressed` therefore always follow the real state. Shared with
 * `WindowEdges` (inert areas when maximised, like the native).
 */
export function useWindowMaximized(): boolean {
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    if (!isTauriDesktop()) return;
    let mounted = true;
    const refresh = () => {
      windowIsMaximized()
        .then((value) => {
          if (mounted) setMaximized(value);
        })
        .catch(() => {
          // The command can fail at the very beginning of the window's life:
          // the state stays at the last known one, the next resize will retry.
        });
    };
    refresh();
    const unlisten = windowListenResized(refresh);
    return () => {
      mounted = false;
      void unlisten.then((fn) => fn()).catch(() => {
        // Outside the WebView (or WebView already closed): nothing to unsubscribe.
      });
    };
  }, []);
  return maximized;
}

/** The label of the toggle button, following the real state (SPEC-045: from
 *  the catalogue — the historic French labels become keys,
 *  EN source). */
function maximizeLabel(t: TFunc, maximized: boolean): string {
  return maximized ? t("shell.winRestore") : t("shell.winMaximize");
}

/**
 * The three window buttons (SPEC-028, contract 3): Minimise →
 * Maximise/Restore → Close (Windows convention — Close at the edge),
 * installed AFTER `.topbar-controls` (DOM order is tab
 * order: after the dashboard controls). Mounted ONLY under
 * Tauri, NEVER under macOS (native lights there) — the guard is in
 * `AppShell` AND here (defence in depth). 0 px of height added:
 * 1.9rem, the height of the existing controls. The focus has NOTHING to
 * add: the global `:focus-visible` of `base.css` applies.
 */
export default function WindowControls() {
  const t = useT();
  const maximized = useWindowMaximized();
  if (!isTauriDesktop()) return null;
  return (
    <>
      <span class="win-sep" aria-hidden="true" />
      <div class="win-buttons">
        <button
          type="button"
          class="win-btn"
          aria-label={t("shell.winMinimize")}
          title={t("shell.winMinimize")}
          onClick={() => void windowMinimize()}
        >
          <IconMinimize />
        </button>
        <button
          type="button"
          class="win-btn"
          data-icon={maximized ? "restore" : "maximize"}
          aria-pressed={maximized ? "true" : "false"}
          aria-label={maximizeLabel(t, maximized)}
          title={maximizeLabel(t, maximized)}
          onClick={() => void windowToggleMaximize()}
        >
          {maximized ? <IconRestore /> : <IconMaximize />}
        </button>
        <button
          type="button"
          class="win-btn win-btn-close"
          aria-label={t("shell.winClose")}
          title={t("shell.winClose")}
          onClick={() => void windowClose()}
        >
          <IconClose />
        </button>
      </div>
    </>
  );
}
