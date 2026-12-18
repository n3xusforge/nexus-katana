import type { ComponentChildren } from "preact";
import { useEffect } from "preact/hooks";
import { useLocation } from "preact-iso";
import { useT } from "../i18n";
import DetailPeriodSelector from "./DetailPeriodSelector";
import Rail from "./Rail";
import ScanProgressStrip from "./ScanProgressStrip";
import ToastHost from "./ToastHost";
import TopbarActions from "./TopbarActions";
import WindowControls from "./WindowControls";
import WindowEdges from "./WindowEdges";
import { isMacOSDesktop, isTauriDesktop } from "../lib/tauri";

// Breadcrumb separator, stored in a constant: a bare `//` in a
// JSX child is interpreted as a comment (jsx-no-comment-text-nodes),
// and curly braces around the literal are refused (jsx-curly-braces).
const CRUMB_SEP = "//";

interface AppShellProps {
  children: ComponentChildren;
  /** "dashboard" enables the contextual controls (period + refresh) and
      the CSV export of the rail; "detail" shows the stripped shell. The rail
      magnifier is a /search LINK rendered on ALL variants (SPEC-047). */
  variant?: "dashboard" | "detail";
  /** Extra breadcrumb segment (e.g. project name in detail). */
  crumb?: string;
  /** SPEC-050 — period selector (1D/3D/7D/30D/All) in the `.topbar-controls`
      slot. Only the detail page of ONE project: the `detail` variant is
      shared (Search, Settings…), only the project rendering asks for the
      selector — no other page gains one. */
  periodSelector?: boolean;
}

/**
 * Shared "future night" shell: icon rail + title bar + content area. Applied
 * to the dashboard AND the detail page (same shell). SPA scope:
 * it is a client component composing Rail / TopbarActions and rendering
 * `{children}` in `<main>`.
 */
export default function AppShell(
  { children, variant = "detail", crumb, periodSelector = false }: AppShellProps,
) {
  const t = useT();
  const isDashboard = variant === "dashboard";
  // SPEC-028 — platform: the entire window dressing (classes on
  // <body>, drag attribute, buttons, edge areas) is gated
  // on `isTauriDesktop()`; the rendered web DOM remains EXACTLY today's
  // (no class, no attribute, no element). Under
  // macOS: the native lights stay — neither buttons nor areas (the drag
  // attribute stays active and harmless there, the native bar is
  // transparent).
  const isDesktop = isTauriDesktop();
  const isMac = isMacOSDesktop();
  // SPEC-047 — Ctrl+K opens /search from ANY page (web +
  // desktop, UI wiring — no native menu). The shell is mounted once
  // per route: a single document listener at a time, existing keydown
  // pattern (use-modal, READMEViewer), cleanup on unmount.
  const { route } = useLocation();
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        route("/search");
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [route]);
  useEffect(() => {
    if (!isDesktop) return;
    document.body.classList.add("desktop-app");
    if (isMac) document.body.classList.add("desktop-macos");
    return () => {
      document.body.classList.remove("desktop-app");
      document.body.classList.remove("desktop-macos");
    };
  }, [isDesktop, isMac]);
  return (
    <div class="app">
      <Rail showExport={isDashboard} />
      <div class="app-body">
        <header
          class="topbar"
          data-tauri-drag-region={isDesktop ? "deep" : undefined}
        >
          <nav class="breadcrumb" aria-label={t("shell.ariaBreadcrumb")}>
            <span>Nexus</span>
            <span class="crumb-sep" aria-hidden="true">{CRUMB_SEP}</span>
            <span class="crumb-current">Katana</span>
            {crumb && (
              <>
                <span class="crumb-sep" aria-hidden="true">{CRUMB_SEP}</span>
                <span class="crumb-current">{crumb}</span>
              </>
            )}
          </nav>
          {/* The controls slot is rendered ALWAYS, even empty: it is the one
              that carries `margin-left: auto` (layout.css, .topbar-controls) and
              pushes the right group (separator + window buttons,
              below) to the right edge of the window. Without it on the
              "detail" pages, nothing pushes anymore and the buttons fall
              against the breadcrumb. Dashboard: TopbarActions renders the
              same children, in this same container, at the same place
              (period + refresh + auto). SPEC-050 — the detail page of ONE
              project renders the unified period selector here (prop
              `periodSelector`, asked by ProjectRoute alone: Search,
              Settings and the other `detail` pages keep the slot empty);
              NO refresh nor auto-refresh outside the dashboard. */}
          <div class="topbar-controls">
            {isDashboard
              ? <TopbarActions />
              : periodSelector && <DetailPeriodSelector />}
          </div>
          {/* DOM order = tab order: the three window
              buttons come AFTER the dashboard controls (contract
              3); the drag area is not keyboard-reachable
              (accepted gap — contract 8, the window-manager
              shortcuts stay functional). */}
          {isDesktop && !isMac && <WindowControls />}
        </header>
        {isDesktop && !isMac && <WindowEdges />}
        {/* SPEC-024: aggregated strip with CONSTANT slot — the slot always
            exists (transparent outside a scan), the page never moves. */}
        <ScanProgressStrip />
        <main class="app-content">
          {children}
        </main>
        {/* SPEC-044 — no footer anymore: the identity line and the
            version live in Settings › About (AboutPane). A single
            shell: the web DOM and the desktop DOM lose the SAME element. */}
      </div>
      {/* SPEC-051 — the SINGLE toast slot (desktop CSV export
          confirmation among others): outside any row, bottom-right of the
          window (CSS `.toast` fixed). Renders `null` as long as there is no
          toast: the DOM only gains an element DURING its ~6 s lifetime,
          and the only producer is the desktop flow — the web, itself, never
          receives anything. */}
      <ToastHost />
    </div>
  );
}
