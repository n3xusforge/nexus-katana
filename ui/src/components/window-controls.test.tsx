// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "preact";
import type { VNode } from "preact";
import AppShell from "./AppShell";
import WindowControls from "./WindowControls";
import WindowEdges from "./WindowEdges";

// Rail consumes `useRoute` (preact-iso): outside a Router, the location is
// indifferent here — the shell is tested for ITS elements, not for
// routing (guarded by the route suites, untouched).
// AppShell (SPEC-047) also consumes useLocation for its global Ctrl+K:
// a bare context is enough — no navigation expected under this guard.
vi.mock("preact-iso", () => ({
  useRoute: () => ({ path: "/" }),
  useLocation: () => ({ path: "/", query: {}, route: () => {} }),
}));

/**
 * SPEC-028 — guards of the title bar's non-CSS contract
 * (the CSS itself is the visual contract of the spec-28 mockups, set
 * verbatim in layout.css). happy-dom + mocked `__TAURI_INTERNALS__`:
 * the IPC COMMANDS are frozen (`plugin:window|*` with `{label:"main"}`),
 * the accessibility labels (SPEC-045: rendered EN by default), the
 * state tracking (simulated `tauri://resize` → `is_maximized` query) and
 * the 8 edge directions. This is a source guard, NOT a GTK
 * proof: dragging, double-click, cursors and real resize stay the
 * manual desktop pass (SPEC-027 posture).
 */

/** Client-side callbacks registered via `transformCallback` (event listening). */
type TauriCallback = (event: { event?: string; payload?: unknown }) => void;

interface Harness {
  invoke: ReturnType<typeof vi.fn>;
  /** Simulates a `tauri://resize` emitted by the runtime (callback #0). */
  fireResize: () => void;
  /** Changes the `is_maximized` answer. */
  setMaximized: (value: boolean) => void;
  calls: () => Array<{ cmd: string; args: Record<string, unknown> }>;
}

/** Sets a mocked `__TAURI_INTERNALS__` (metadata + invoke + transformCallback). */
function stubTauri({ maximized = false, label = "main" } = {}): Harness {
  const callbacks: TauriCallback[] = [];
  let maximizedNow = maximized;
  const invoke = vi.fn(async (cmd: string, _args?: Record<string, unknown>) => {
    switch (cmd) {
      case "plugin:window|is_maximized":
        return maximizedNow;
      case "plugin:event|listen":
        return 42;
      default:
        return null;
    }
  });
  vi.stubGlobal("__TAURI_INTERNALS__", {
    metadata: { currentWindow: { label } },
    transformCallback: (callback: TauriCallback) => {
      callbacks.push(callback);
      return callbacks.length - 1;
    },
    invoke,
  });
  return {
    invoke,
    fireResize: () => callbacks[0]({ event: "tauri://resize", payload: {} }),
    setMaximized: (value) => {
      maximizedNow = value;
    },
    calls: () =>
      invoke.mock.calls.map(([cmd, args]) => ({
        cmd,
        args: (args ?? {}) as Record<string, unknown>,
      })),
  };
}

/** Frozen Linux UA: macOS must NEVER falsely trigger in these tests. */
function stubLinuxUA() {
  vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue(
    "Mozilla/5.0 (X11; Linux x86_64) Gecko/20100101 Firefox/128.0",
  );
}

function mount(ui: () => VNode) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  render(ui(), container);
  return {
    q: (selector: string) => container.querySelector(selector),
    qa: (selector: string) => [...container.querySelectorAll(selector)],
    unmount: () => render(null, container),
  };
}

/** Flushes microtasks AND preact effects (useEffect goes through
 * requestAnimationFrame under happy-dom — a single setTimeout(0) leaves
 * a timing race). */
async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
  await new Promise((resolve) => setTimeout(resolve, 0));
}

describe("window-controls — integrated title bar (SPEC-028)", () => {
  beforeEach(() => {
    stubLinuxUA();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    document.body.innerHTML = "";
  });

  it("the bar does not mount outside Tauri (no sep., no buttons, no zones, no classes)", () => {
    // WITHOUT mock → `isTauriDesktop()` false: the DOM must stay the web's
    // current one (contract 2), and the components also guard themselves alone.
    const shell = mount(() => <AppShell variant="dashboard">x</AppShell>);
    expect(shell.q(".win-sep")).toBeNull();
    expect(shell.q(".win-buttons")).toBeNull();
    expect(shell.q(".win-btn")).toBeNull();
    expect(shell.q(".window-edges")).toBeNull();
    expect(shell.q("header.topbar")!.hasAttribute("data-tauri-drag-region")).toBe(
      false,
    );
    expect(document.body.classList.contains("desktop-app")).toBe(false);
    expect(document.body.classList.contains("desktop-macos")).toBe(false);
    shell.unmount();

    const alone = mount(() => (
      <>
        <WindowControls />
        <WindowEdges />
      </>
    ));
    expect(alone.q(".win-sep")).toBeNull();
    expect(alone.q(".window-edges")).toBeNull();
    alone.unmount();
  });

  it("the three buttons call the right command and carry their accessibility labels (EN default, SPEC-045)", async () => {
    const h = stubTauri();
    const view = mount(() => <WindowControls />);
    const buttons = view.qa("button.win-btn");
    expect(buttons.map((b) => b.getAttribute("aria-label"))).toEqual([
      "Minimize window",
      "Maximize window",
      "Close window",
    ]);
    // title = aria-label (native tooltip, accessibility non-regression).
    expect(buttons.map((b) => b.getAttribute("title"))).toEqual(
      buttons.map((b) => b.getAttribute("aria-label")),
    );

    for (const button of buttons) {
      button.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    }
    await flush();

    const threeCommands = h
      .calls()
      .filter((c) =>
        ["plugin:window|minimize", "plugin:window|toggle_maximize", "plugin:window|close"].includes(
          c.cmd,
        ),
      );
    expect(threeCommands).toEqual([
      { cmd: "plugin:window|minimize", args: { label: "main" } },
      { cmd: "plugin:window|toggle_maximize", args: { label: "main" } },
      { cmd: "plugin:window|close", args: { label: "main" } },
    ]);
    view.unmount();
  });

  it("the icon and aria-pressed follow is_maximized after a simulated tauri://resize", async () => {
    const h = stubTauri({ maximized: false });
    const view = mount(() => <WindowControls />);
    await flush();

    const maximize = () =>
      view.qa("button.win-btn").find((b) => b.getAttribute("aria-pressed"));
    // At rest: square icon (1 rect), aria-pressed=false, "Maximize…".
    expect(maximize()!.getAttribute("data-icon")).toBe("maximize");
    expect(maximize()!.getAttribute("aria-pressed")).toBe("false");
    expect(maximize()!.getAttribute("aria-label")).toBe("Maximize window");
    expect(maximize()!.querySelectorAll("svg rect").length).toBe(1);

    // The runtime emits tauri://resize (double-click, WM shortcut, button…)
    // → is_maximized query → the icon follows the REAL state.
    h.setMaximized(true);
    h.fireResize();
    await vi.waitFor(() => {
      expect(maximize()!.getAttribute("aria-pressed")).toBe("true");
    });
    expect(maximize()!.getAttribute("data-icon")).toBe("restore");
    expect(maximize()!.getAttribute("aria-label")).toBe("Restore window");
    expect(maximize()!.querySelectorAll("svg rect").length).toBe(2);

    // And the reverse (restore).
    h.setMaximized(false);
    h.fireResize();
    await vi.waitFor(() => {
      expect(maximize()!.getAttribute("aria-pressed")).toBe("false");
    });
    expect(maximize()!.getAttribute("aria-label")).toBe("Maximize window");
    view.unmount();
  });

  it("the 8 edge zones exist with the right direction and go inert when maximized", async () => {
    const h = stubTauri();
    const view = mount(() => <WindowEdges />);
    const edges = view.qa(".window-edge");
    expect(edges.map((edge) => edge.getAttribute("data-dir"))).toEqual([
      "North",
      "NorthEast",
      "East",
      "SouthEast",
      "South",
      "SouthWest",
      "West",
      "NorthWest",
    ]);

    // zone mousedown → start_resize_dragging with THE zone's direction.
    for (const edge of edges) {
      edge.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    }
    await flush();
    const directions = h
      .calls()
      .filter((c) => c.cmd === "plugin:window|start_resize_dragging")
      .map((c) => c.args.direction);
    expect(directions).toEqual([
      "North",
      "NorthEast",
      "East",
      "SouthEast",
      "South",
      "SouthWest",
      "West",
      "NorthWest",
    ]);

    // Inert: maximized window (tauri://resize) → NO call anymore.
    h.setMaximized(true);
    h.fireResize();
    await vi.waitFor(() => {
      expect(view.q(".window-edges")!.getAttribute("data-inert")).toBe("true");
    });
    const afterMaximized = h.calls().length;
    for (const edge of edges) {
      edge.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    }
    await flush();
    expect(
      h
        .calls()
        .filter((c) => c.cmd === "plugin:window|start_resize_dragging").length,
    ).toBe(directions.length);
    expect(h.calls().length).toBe(afterMaximized);
    view.unmount();
  });

  it("desktop: header carrying data-tauri-drag-region=deep, classes on <body>, DOM order", async () => {
    stubTauri();
    const view = mount(() => <AppShell variant="dashboard">x</AppShell>);
    await flush();

    const header = view.q("header.topbar")!;
    expect(header.getAttribute("data-tauri-drag-region")).toBe("deep");
    expect(document.body.classList.contains("desktop-app")).toBe(true);
    expect(document.body.classList.contains("desktop-macos")).toBe(false);

    // The DOM order is the tab order: the buttons AFTER the
    // dashboard controls (contract 3).
    const controls = view.q(".topbar-controls")!;
    const sep = view.q(".win-sep")!;
    expect(
      controls.compareDocumentPosition(sep) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    const close = view.qa("button.win-btn").at(-1)!;
    expect(close.getAttribute("aria-label")).toBe("Close window");

    // The 8 zones are mounted with the shell (not just alone).
    expect(view.qa(".window-edge").length).toBe(8);
    view.unmount();
  });

  it("outside the dashboard: the .topbar-controls slot stays in the DOM (it carries the buttons' right push)", async () => {
    stubTauri();

    // Dashboard: the three controls stay in the slot, in the same
    // place (unchanged DOM).
    const dash = mount(() => <AppShell variant="dashboard">x</AppShell>);
    await flush();
    const dashSlot = dash.q(".topbar-controls")!;
    expect(dashSlot.querySelector(".period-selector")).not.toBeNull();
    expect(dashSlot.querySelector(".refresh-btn")).not.toBeNull();
    expect(dashSlot.querySelector(".auto-refresh")).not.toBeNull();
    dash.unmount();

    // Outside the dashboard ("detail" pages: Settings, Project): the
    // EMPTY slot stays rendered — it is the one carrying `margin-left: auto`
    // (layout.css) and pushing separator + window buttons to the right
    // edge. Absent, the buttons would fall against the breadcrumb.
    // Dashboard controls absent from the slot: they only mount on
    // the dashboard.
    const detail = mount(() => (
      <AppShell variant="detail" crumb="Settings">x</AppShell>
    ));
    await flush();
    const slot = detail.q(".topbar-controls")!;
    expect(slot).not.toBeNull();
    expect(slot.children.length).toBe(0);
    expect(slot.querySelector(".period-selector")).toBeNull();
    expect(slot.querySelector(".refresh-btn")).toBeNull();
    // Always BEFORE the window group (DOM order = tab order,
    // contract 3), same empty slot.
    const sep = detail.q(".win-sep")!;
    expect(
      slot.compareDocumentPosition(sep) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    detail.unmount();
  });

  it("macOS: no buttons or zones (native controls), inset classes set", async () => {
    vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue(
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Gecko/20100101 Firefox/128.0",
    );
    stubTauri();
    const view = mount(() => <AppShell variant="dashboard">x</AppShell>);
    await flush();

    expect(view.q(".win-sep")).toBeNull();
    expect(view.q(".win-btn")).toBeNull();
    expect(view.q(".window-edges")).toBeNull();
    expect(document.body.classList.contains("desktop-app")).toBe(true);
    expect(document.body.classList.contains("desktop-macos")).toBe(true);
    view.unmount();
  });
});
