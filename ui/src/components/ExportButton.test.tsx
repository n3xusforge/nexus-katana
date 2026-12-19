// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from "vitest";
import { render } from "preact";
import type { VNode } from "preact";
import ExportButton from "./ExportButton";
import ToastHost from "./ToastHost";
import { dismissToast, toast } from "../lib/toast";

/**
 * The desktop/web bifurcation of the Export CSV click (SPEC-043) on
 * SPEC-046's BARE query, with SPEC-051's TOAST acknowledgment (the
 * D1-A inline line is removed):
 * - desktop (mocked `__TAURI_INTERNALS__`): the IPC command
 *   `export_csv_save` receives THE exact PATH `/api/export/csv` and
 *   `globalThis.open` is NEVER called; written → bottom-right toast
 *   ("✓ Saved — <path>", status role); failure → error toast on the
 *   same channel (--red text) + console.error; dialog cancellation →
 *   NO notification (SPEC-043's discretion survives: the contract
 *   only enumerates success and failure);
 * - browser (no mock): `globalThis.open` receives the same path
 *   (frozen bytes, `"_blank"`), the command is never called and the
 *   DOM gains NO element — no toast (contract 8).
 *
 * Source guard: the real pass (OS dialog, file written identical
 * byte for byte to the web tab) stays manual, desktop Linux first —
 * the harness has neither a WebView nor an OS dialog.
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

/** Flushes microtasks AND preact effects (same discipline as window-controls). */
async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
  await new Promise((resolve) => setTimeout(resolve, 0));
}

function click(view: ReturnType<typeof mount>) {
  view.qa("button")[0].dispatchEvent(
    new MouseEvent("click", { bubbles: true }),
  );
}

/** The shell as it carries the button + the toast host (the project
 *  page view renders the button, AppShell renders ToastHost). */
function ExportArea() {
  return (
    <>
      <ExportButton />
      <ToastHost />
    </>
  );
}

describe("ExportButton — desktop/web bifurcation, toast acknowledgment", () => {
  afterEach(() => {
    dismissToast();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  it("browser: globalThis.open receives the BARE query `/api/export/csv`, _blank", async () => {
    const open = vi.spyOn(globalThis, "open").mockImplementation(() => null);
    const view = mount(() => <ExportArea />);
    click(view);
    await flush();

    expect(open).toHaveBeenCalledTimes(1);
    expect(open).toHaveBeenCalledWith("/api/export/csv", "_blank");
    view.unmount();
  });

  it("browser: NO toast, the command never called", async () => {
    const invoke = vi.fn(async () => null);
    const view = mount(() => <ExportArea />);
    click(view);
    await flush();

    expect(invoke).not.toHaveBeenCalled();
    expect(view.q('[role="status"]')).toBeNull();
    expect(toast.value).toBeNull();
    view.unmount();
  });

  it("desktop: the command receives the BARE query, globalThis.open never called", async () => {
    const invoke = vi.fn(async (_cmd: string, _args?: Record<string, unknown>) => null);
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    const open = vi.spyOn(globalThis, "open").mockImplementation(() => null);
    const view = mount(() => <ExportArea />);
    click(view);
    await flush();

    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("export_csv_save", {
      query: "/api/export/csv",
    });
    expect(open).not.toHaveBeenCalled();
    // Dialog cancellation → no notification: the DOM stays without a
    // toast (SPEC-051 contract 8, SPEC-043 discretion).
    expect(view.q('[role="status"]')).toBeNull();
    view.unmount();
  });

  it("desktop: written → \"✓ Saved — <path>\" in a role=status toast", async () => {
    const invoke = vi.fn(async () => "/home/user/nexus-katana-projects-2026-12-13.csv");
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    const view = mount(() => <ExportArea />);
    click(view);
    await flush();

    const status = view.q('.toast[role="status"]');
    expect(status).not.toBeNull();
    expect(status!.getAttribute("aria-live")).toBe("polite");
    expect(status!.textContent).toBe(
      "✓ Saved — /home/user/nexus-katana-projects-2026-12-13.csv",
    );
    expect(status!.className).toBe("toast");
    view.unmount();
  });

  it("desktop: cancellation (null) → NO notification, no error", async () => {
    const invoke = vi.fn(async () => null);
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const view = mount(() => <ExportArea />);
    click(view);
    await flush();

    expect(toast.value).toBeNull();
    expect(view.q('[role="status"]')).toBeNull();
    expect(errorSpy).not.toHaveBeenCalled();
    view.unmount();
  });

  it("desktop: failure → error toast on the same channel + console.error", async () => {
    const invoke = vi.fn(async () => {
      throw new Error(
        'cannot save "/api/export/csv": cannot open the database at …',
      );
    });
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const open = vi.spyOn(globalThis, "open").mockImplementation(() => null);
    const view = mount(() => <ExportArea />);
    click(view);
    await flush();
    await vi.waitFor(() => {
      expect(errorSpy).toHaveBeenCalledTimes(1);
    });

    const status = view.q('.toast[role="status"]');
    expect(status).not.toBeNull();
    expect(status!.textContent).toBe("Export failed");
    expect(status!.className).toBe("toast toast-error");
    expect(String(errorSpy.mock.calls[0])).toContain("cannot save");
    expect(open).not.toHaveBeenCalled();
    view.unmount();
  });

  it("last one wins: a following export replaces the current toast", async () => {
    const invoke = vi.fn()
      .mockResolvedValueOnce("/tmp/first.csv")
      .mockResolvedValueOnce("/tmp/second.csv");
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    const view = mount(() => <ExportArea />);
    click(view);
    await flush();
    expect(view.q(".toast")!.textContent).toBe("✓ Saved — /tmp/first.csv");

    click(view);
    await flush();
    expect(view.q(".toast")!.textContent).toBe("✓ Saved — /tmp/second.csv");
    view.unmount();
  });
});
