// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from "vitest";
import { render } from "preact";
import type { VNode } from "preact";
import Rail from "./Rail";
import { periodDays, setPeriodDays } from "../lib/shell-state";
import { dismissToast, toast } from "../lib/toast";
import { resetUpdateFlowForTests } from "../lib/update-flow";

// Rail consumes `useRoute` (preact-iso): the current route is driven
// by the test (SPEC-047 — the rail's behavior changes with the route,
// without remounting the whole Router).
const location = vi.hoisted(() => ({ path: "/" }));
vi.mock("preact-iso", () => ({
  useRoute: () => ({ path: location.path }),
}));

/**
 * SPEC-047 — the rail under the routed search:
 * - the MAGNIFIER is a LINK to /search, rendered on ALL routes (no more
 *   dashboard gate) — a real link (`<a href>`, middle click / new
 *   tab possible), never again a panel button (no
 *   `aria-expanded`, no `aria-controls`, no `#global-search-panel`);
 * - `aria-current="page"` follows the route: magnifier active on /search,
 *   dashboard active on /;
 * - the CSV EXPORT stays dashboard-only (`showExport`): SPEC-043/046
 *   intact, the desktop/web bifurcation is re-locked below
 *   on SPEC-046's BARE query (the period no longer leaks into the URL;
 *   a parameter would be rejected 400):
 *   - desktop (mocked `__TAURI_INTERNALS__`): the IPC command
 *     `export_csv_save` receives THE exact PATH `/api/export/csv`,
 *     `globalThis.open` is NEVER called; the issue feeds the TOAST
 *     (SPEC-051 — the ToastHost lives in the shell, bottom-right, not
 *     INSIDE the rail);
 *   - browser (no mock): `globalThis.open` receives the same path
 *     (frozen bytes, `"_blank"`), the command is never called, the
 *     toast stays empty.
 *
 * Source guard: the real pass (OS dialog + file identical to the
 * web one) stays manual, desktop Linux first.
 */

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

async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
  await new Promise((resolve) => setTimeout(resolve, 0));
}

function clickExport(view: ReturnType<typeof mount>) {
  const button = view.qa("button").find(
    (b) => b.getAttribute("aria-label") === "Export CSV",
  );
  expect(button).toBeDefined();
  button!.dispatchEvent(new MouseEvent("click", { bubbles: true }));
}

describe("Rail — the magnifier is a /search link on every route (SPEC-047)", () => {
  afterEach(() => {
    // The period is persisted: reset to its default value (1).
    setPeriodDays(1);
    globalThis.localStorage?.clear();
    dismissToast();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    location.path = "/";
    document.body.innerHTML = "";
  });

  it("the magnifier is a /search LINK, present on the dashboard AND outside it", () => {
    for (const path of ["/", "/project/3", "/settings", "/search"]) {
      location.path = path;
      const view = mount(() => <Rail />);
      const link = view.q('a[href="/search"]');
      expect(link, `route ${path}: the magnifier link exists`).not.toBeNull();
      expect(link!.getAttribute("aria-label")).toBe("Search commits");
      // Never again a panel button: search is a page.
      expect(
        view.qa("button").some((b) => b.getAttribute("aria-label") === "Search commits"),
        `route ${path}: the magnifier is no longer a button`,
      ).toBe(false);
      view.unmount();
    }
  });

  it("no trace of the removed panel (aria-expanded, aria-controls, panel id)", () => {
    const view = mount(() => <Rail showExport />);
    expect(view.q('[aria-expanded]')).toBeNull();
    expect(view.q('[aria-controls="global-search-panel"]')).toBeNull();
    view.unmount();
  });

  it("aria-current follows the route: magnifier active on /search, dashboard on /", () => {
    location.path = "/search";
    let view = mount(() => <Rail />);
    expect(view.q('a[href="/search"]')!.getAttribute("aria-current")).toBe("page");
    // The logo AND the dashboard point to /: target the button only.
    expect(view.q("a.rail-btn[href=\"/\"]")!.getAttribute("aria-current")).toBeNull();
    view.unmount();

    location.path = "/";
    view = mount(() => <Rail />);
    expect(view.q("a.rail-btn[href=\"/\"]")!.getAttribute("aria-current")).toBe("page");
    expect(view.q('a[href="/search"]')!.getAttribute("aria-current")).toBeNull();
    view.unmount();
  });

  it("the CSV export stays dashboard-only: absent without showExport (search, detail)", () => {
    for (const path of ["/search", "/project/3", "/settings"]) {
      location.path = path;
      const view = mount(() => <Rail />);
      expect(
        view.qa("button").some((b) => b.getAttribute("aria-label") === "Export CSV"),
        `route ${path}: no export outside the dashboard`,
      ).toBe(false);
      view.unmount();
    }
    // And the dashboard still has it.
    location.path = "/";
    const view = mount(() => <Rail showExport />);
    expect(view.q('button[aria-label="Export CSV"]')).not.toBeNull();
    view.unmount();
  });
});

describe("Rail — Export click, desktop/web bifurcation", () => {
  afterEach(() => {
    // The period is persisted: reset to its default value (1).
    setPeriodDays(1);
    globalThis.localStorage?.clear();
    dismissToast();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    location.path = "/";
    document.body.innerHTML = "";
  });

  it("browser: globalThis.open receives the BARE query, the period no longer leaks", async () => {
    setPeriodDays(30);
    expect(periodDays.value).toBe(30);
    const open = vi.spyOn(globalThis, "open").mockImplementation(() => null);
    const view = mount(() => <Rail showExport />);
    clickExport(view);
    await flush();

    expect(open).toHaveBeenCalledTimes(1);
    expect(open).toHaveBeenCalledWith("/api/export/csv", "_blank");
    view.unmount();
  });

  it("desktop: the command receives the BARE query, globalThis.open never called", async () => {
    setPeriodDays(30);
    // SPEC-054: at mount, the "update" flow also goes through IPC
    // (update_channel, then plugin:updater|check — inert here: null →
    // empty channel → neutral "up to date" check). The assertion therefore
    // targets the export command, not the total call count.
    const invoke = vi.fn(async (_cmd: string, _args?: Record<string, unknown>) => null);
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    const open = vi.spyOn(globalThis, "open").mockImplementation(() => null);
    const view = mount(() => <Rail showExport />);
    clickExport(view);
    await flush();

    const exportCalls = invoke.mock.calls.filter(
      ([cmd]) => cmd === "export_csv_save",
    );
    expect(exportCalls).toHaveLength(1);
    expect(exportCalls[0]).toEqual(["export_csv_save", {
      query: "/api/export/csv",
    }]);
    expect(open).not.toHaveBeenCalled();
    view.unmount();
  });

  it("desktop: the issue feeds the TOAST (rendered OUTSIDE the rail — the ToastHost is in the shell)", async () => {
    const invoke = vi.fn(async () => "/home/user/nexus-katana-projects-2026-12-13.csv");
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    const view = mount(() => <Rail showExport />);
    clickExport(view);
    await flush();

    expect(invoke).toHaveBeenCalledWith("export_csv_save", {
      query: "/api/export/csv",
    });
    expect(toast.value).toEqual({
      key: "shell.exportSaved",
      params: { path: "/home/user/nexus-katana-projects-2026-12-13.csv" },
    });
    // The Rail itself renders NO status (the toast lives bottom-right,
    // in the shell — never INSIDE the rail).
    expect(view.q('[role="status"]')).toBeNull();
    view.unmount();
  });
});

// ---------------------------------------------------------------------------
// SPEC-054 — the rail's "update" button. The flow lives in
// lib/update-flow (a pure state machine tested WITHOUT network there);
// these tests prove the RENDERING and the GATING through the real IPC
// adapter (mocked `__TAURI_INTERNALS__` = the plugin commands are mocked
// at the IPC boundary, no byte leaves):
// - web: NOTHING is rendered (contract 5);
// - no feed: check at startup only, "up to date" or 404 → no badge
//   (contract 3);
// - self-updatable: available (accent badge, click = download) →
//   downloading (segmented spinner INSIDE the button, not actionable —
//   LAST visible state; the install + relaunch chain AUTOMATICALLY at
//   the end of the download, amended contract 2) (contracts 2/3);
// - pacman (and any non-empty channel): PERMANENT PASSIVE orange badge,
//   NO network check, click = Releases page (contract 4).
// ---------------------------------------------------------------------------

/** The test's desktop internals: invoke with a command table + channel. */
function stubDesktopInvoke(
  handlers: Record<string, (args?: Record<string, unknown>) => unknown>,
): ReturnType<typeof vi.fn> {
  const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    const handler = handlers[cmd];
    if (!handler) throw new Error(`unexpected IPC command in test: ${cmd}`);
    return handler(args);
  });
  vi.stubGlobal("__TAURI_INTERNALS__", {
    invoke,
    transformCallback: vi.fn(() => 5),
    unregisterCallback: vi.fn(),
  });
  return invoke;
}

/** The commandable promise (the test decides when it resolves/rejects). */
function deferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (error: unknown) => void;
} {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function clickAria(view: ReturnType<typeof mount>, aria: string): void {
  const button = view
    .qa("button")
    .find((b) => b.getAttribute("aria-label") === aria);
  expect(button, `the "${aria}" button must exist`).toBeDefined();
  button!.dispatchEvent(new MouseEvent("click", { bubbles: true }));
}

describe("Rail — update button: web gating (SPEC-054, contract 5)", () => {
  afterEach(() => {
    resetUpdateFlowForTests();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  it("web: NOTHING is rendered — the DOM gains NO update element", async () => {
    // Without __TAURI_INTERNALS__: the flow never starts (lib/update-flow).
    const view = mount(() => <Rail />);
    await flush();
    expect(view.qa(".rail-update")).toHaveLength(0);
    expect(
      view.qa("[aria-label='Update — open releases']"),
    ).toHaveLength(0);
    expect(
      view.qa("[aria-label='Update available — click to download']"),
    ).toHaveLength(0);
    view.unmount();
  });
});

describe("Rail — update button: self-updatable channel (SPEC-054, contracts 2/3)", () => {
  afterEach(() => {
    resetUpdateFlowForTests();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    dismissToast();
    document.body.innerHTML = "";
  });

  it("no feed: check at STARTUP only, \"up to date\" (null) answer → no badge", async () => {
    const invoke = stubDesktopInvoke({
      update_channel: () => "",
      "plugin:updater|check": () => null,
    });
    const view = mount(() => <Rail />);
    await flush();

    // The check went out ONCE, at startup — and the button stays absent.
    expect(invoke).toHaveBeenCalledWith("update_channel");
    expect(invoke).toHaveBeenCalledWith("plugin:updater|check");
    expect(invoke).toHaveBeenCalledTimes(2);
    expect(view.qa(".rail-update")).toHaveLength(0);
    // Never a toast (the button is the only channel, mockup 1 chip ④).
    expect(toast.value).toBeNull();
    view.unmount();
  });

  it("no feed 404: failing check → neutral badge, SILENT error (log only)", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    stubDesktopInvoke({
      update_channel: () => "",
      "plugin:updater|check": () => {
        throw new Error("404: No releases found");
      },
    });
    const view = mount(() => <Rail />);
    await flush();

    expect(view.qa(".rail-update")).toHaveLength(0);
    expect(errorSpy).toHaveBeenCalledTimes(1);
    expect(toast.value).toBeNull();
    view.unmount();
  });

  it("available → downloading: the two renderings, the click, and the AUTOMATIC install + relaunch (amended contract 2)", async () => {
    const download = deferred<number>();
    const invoke = stubDesktopInvoke({
      update_channel: () => "",
      "plugin:updater|check": () => ({
        rid: 7,
        version: "0.3.0",
        currentVersion: "0.2.0",
      }),
      "plugin:updater|download": () => download.promise,
      "plugin:updater|install": () => new Promise(() => {}),
    });
    const view = mount(() => <Rail />);
    await flush();

    // "Available" state: accent badge (corner dot), mockup 01.
    const available = view.q("button.rail-update");
    expect(available).not.toBeNull();
    expect(available!.getAttribute("aria-label")).toBe(
      "Update available — click to download",
    );
    expect(available!.querySelector(".rail-update-dot")).not.toBeNull();
    expect(available!.querySelector(".rail-update-dot--external")).toBeNull();

    // CLICK = download — the install follows AUTOMATICALLY (the click
    // that started the update is the ONLY click).
    clickAria(view, "Update available — click to download");
    await flush();
    expect(invoke).toHaveBeenCalledWith("plugin:updater|download", {
      onEvent: "__CHANNEL__:5",
      rid: 7,
    });

    // "Downloading" state: segmented spinner INSIDE the button (mockup
    // 02, amended 2026-12-20 — no ring overlay overflowing the button),
    // NOT actionable.
    const downloading = view.q("button.rail-update");
    expect(downloading!.getAttribute("aria-label")).toBe(
      "Updating — automatic restart…",
    );
    expect(downloading!.getAttribute("aria-busy")).toBe("true");
    expect((downloading as HTMLButtonElement).disabled).toBe(true);
    expect(downloading!.querySelector(".seg-spinner")).not.toBeNull();
    expect(downloading!.querySelectorAll(".seg-spinner-seg")).toHaveLength(10);
    expect(downloading!.querySelector(".rail-update-ring")).toBeNull();

    // Download finished → NO "restart to install" state (the ⏻ button
    // is REMOVED from the flow): the install + relaunch
    // (restartAfterInstall: true) went out AT ONCE, the spinner stays
    // until the process is replaced.
    download.resolve(42);
    await flush();
    expect(invoke).toHaveBeenCalledWith("plugin:updater|install", {
      updateRid: 7,
      bytesRid: 42,
      restartAfterInstall: true,
    });
    expect(view.q("button.rail-update")).not.toBeNull();
    expect(view.q("button.rail-update .seg-spinner")).not.toBeNull();
    view.unmount();
  });

  it("download failure: button REMOVED (back to neutral), log only, the app stays usable", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const download = deferred<number>();
    stubDesktopInvoke({
      update_channel: () => "",
      "plugin:updater|check": () => ({
        rid: 7,
        version: "0.3.0",
        currentVersion: "0.2.0",
      }),
      "plugin:updater|download": () => download.promise,
    });
    const view = mount(() => <Rail />);
    await flush();
    clickAria(view, "Update available — click to download");
    await flush();
    expect(view.q("button.rail-update")).not.toBeNull();

    download.reject(new Error("server down"));
    await flush();

    // Back to NEUTRAL: the button is removed (contract 2) — named
    // log only, never a toast.
    expect(view.qa(".rail-update")).toHaveLength(0);
    expect(errorSpy).toHaveBeenCalledTimes(1);
    expect(toast.value).toBeNull();
    view.unmount();
  });
});

describe("Rail — update button: pacman / non self-updatable channel (SPEC-054, contract 4)", () => {
  afterEach(() => {
    resetUpdateFlowForTests();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  it("PERMANENT PASSIVE orange badge: NO network check, click = Releases page", async () => {
    const open = vi.spyOn(globalThis, "open").mockImplementation(() => null);
    const invoke = stubDesktopInvoke({
      update_channel: () => "pacman",
      open_releases_page: () => null,
    });
    const view = mount(() => <Rail />);
    await flush();

    // PASSIVE rendering: the badge is there (no hiding), orange tone.
    const badge = view.q("button.rail-update");
    expect(badge).not.toBeNull();
    expect(badge!.getAttribute("aria-label")).toBe("Update — open releases");
    expect(badge!.querySelector(".rail-update-dot--external")).not.toBeNull();
    // NO network check (the contract formally forbids it on this channel).
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("update_channel");
    // Opening never goes through window.open (SYSTEM browser).
    expect(open).not.toHaveBeenCalled();

    // CLICK = GitHub Releases page — and the badge STAYS rendered (permanent).
    clickAria(view, "Update — open releases");
    await flush();
    expect(invoke).toHaveBeenCalledWith("open_releases_page");
    expect(view.q("button.rail-update")).not.toBeNull();
    view.unmount();
  });

  it("any non-empty channel (deb) follows the same passive path — no check", async () => {
    const invoke = stubDesktopInvoke({
      update_channel: () => "deb",
    });
    const view = mount(() => <Rail />);
    await flush();
    expect(view.q("button.rail-update")).not.toBeNull();
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("update_channel");
    view.unmount();
  });
});
