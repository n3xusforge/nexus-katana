// @vitest-environment happy-dom
import { afterEach, describe, expect, it } from "vitest";
import { render } from "preact";
import type { VNode } from "preact";
import ToastHost from "./ToastHost";
import { setLanguage } from "../i18n";
import { dismissToast, showToast, toast } from "../lib/toast";

/**
 * The toast's SINGLE host (SPEC-051), rendering side:
 * - no toast: no element in the DOM (the DOM gains an element
 *   ONLY during a toast's life — the web, which produces no
 *   toast, therefore NEVER sees one);
 * - success: "✓ Saved — <path>" (existing key reused) in
 *   `role="status"` + `aria-live="polite"`;
 * - failure: same channel, `toast-error` class (--red text in the CSS);
 * - the whole toast is clickable: clicking closes it;
 * - translated at render: changing the language during a toast's life
 *   changes the text (`useT` reactivity).
 */

function mount(ui: () => VNode) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  render(ui(), container);
  return {
    q: (selector: string) => container.querySelector(selector),
    click: () =>
      container
        .querySelector(".toast")!
        .dispatchEvent(new MouseEvent("click", { bubbles: true })),
    rerender: (ui2: () => VNode) => render(ui2(), container),
    unmount: () => render(null, container),
  };
}

/** Flushes microtasks AND preact effects (same discipline as window-controls). */
async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
  await new Promise((resolve) => setTimeout(resolve, 0));
}

describe("ToastHost", () => {
  afterEach(() => {
    dismissToast();
    document.body.innerHTML = "";
  });

  it("no toast: no element in the DOM", () => {
    const view = mount(() => <ToastHost />);
    expect(view.q(".toast")).toBeNull();
    expect(view.q('[role="status"]')).toBeNull();
    view.unmount();
  });

  it("success: \"✓ Saved — <path>\" in role=status aria-live=polite", () => {
    showToast({ key: "shell.exportSaved", params: { path: "/tmp/e.csv" } });
    const view = mount(() => <ToastHost />);
    const node = view.q('[role="status"]');
    expect(node).not.toBeNull();
    expect(node!.getAttribute("aria-live")).toBe("polite");
    expect(node!.textContent).toBe("✓ Saved — /tmp/e.csv");
    expect(node!.className).toBe("toast");
    view.unmount();
  });

  it("failure: same channel, toast-error class (--red text in the CSS)", () => {
    showToast({ key: "shell.exportFailed", tone: "error" });
    const view = mount(() => <ToastHost />);
    const node = view.q('[role="status"]')!;
    expect(node.textContent).toBe("Export failed");
    expect(node.className).toBe("toast toast-error");
    view.unmount();
  });

  it("the whole toast is clickable: clicking closes it (signal to null, DOM cleared)", async () => {
    showToast({ key: "shell.exportSaved", params: { path: "/tmp/f.csv" } });
    const view = mount(() => <ToastHost />);
    expect(view.q(".toast")).not.toBeNull();
    view.click();
    await flush();
    expect(toast.value).toBeNull();
    view.rerender(() => <ToastHost />);
    expect(view.q(".toast")).toBeNull();
    view.unmount();
  });

  it("translated at render: the text follows the current language", async () => {
    showToast({ key: "shell.exportFailed", tone: "error" });
    const view = mount(() => <ToastHost />);
    expect(view.q(".toast")!.textContent).toBe("Export failed");
    // `useT` subscribes the component to the language signal: the change
    // is IMMEDIATE (re-render without remount).
    setLanguage("fr");
    await flush();
    expect(view.q(".toast")!.textContent).toBe("Échec de l'export");
    setLanguage("en");
    await flush();
    expect(view.q(".toast")!.textContent).toBe("Export failed");
    view.unmount();
  });
});
