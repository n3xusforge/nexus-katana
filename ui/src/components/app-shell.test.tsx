// @vitest-environment happy-dom
import { afterEach, describe, expect, it } from "vitest";
import { render } from "preact";
import { LocationProvider, Route, Router } from "preact-iso";
import AppShell from "./AppShell";

/**
 * SPEC-044 — the shell without a footer: the global footer is REMOVED,
 * and since web and desktop share the SAME shell, both DOMs lose
 * the SAME element. Guard: no `<footer>` or `.footer` class in the
 * DOM rendered by AppShell, in BOTH variants (dashboard and detail) —
 * and the "Nexus // Katana" breadcrumb stays INTACT: the identity at
 * the top of the window does not move (SPEC-017), only the bottom
 * mention leaves the screen (it now lives in Settings › About).
 *
 * SPEC-050 — the `.topbar-controls` slot: the detail page of ONE
 * project renders the FIVE-option period selector there (prop
 * `periodSelector`, requested by ProjectRoute alone) WITHOUT
 * TopbarActions — no refresh or auto-refresh outside the dashboard
 * (contract 1). The dashboard keeps its three controls; the OTHER
 * `detail` pages (Search, Settings) keep the slot EMPTY: no new
 * selector, nothing moved.
 *
 * happy-dom does not compute layout: the geometry of the content
 * without a footer (short page full, no empty band, desktop port
 * SPEC-030) stays proven by the spec's manual pass — here, the
 * DOM: the element no longer exists, the shell (rail, topbar, port)
 * is whole.
 */

describe("AppShell — shell without a footer (SPEC-044)", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  for (const variant of ["dashboard", "detail"] as const) {
    it(`no footer or .footer in the rendered DOM (${variant} variant)`, () => {
      const container = document.createElement("div");
      document.body.appendChild(container);
      render(
        // As in the app (App): LocationProvider + Router — the Rail reads
        // useRoute() for its aria-current, a ROUTER context (a
        // LocationProvider alone renders path undefined, Rail.tsx:172).
        <LocationProvider>
          <Router>
            {[
              // A single child → explicit array: the Router type
              // expects NestedArray<VNode> (an isolated VNode does not type).
              <Route
                key="shell"
                default
                component={() => (
                  <AppShell variant={variant}>{"content"}</AppShell>
                )}
              />,
            ]}
          </Router>
        </LocationProvider>,
        container,
      );
      expect(container.querySelector("footer")).toBeNull();
      expect(container.querySelector(".footer")).toBeNull();
      // The shell stays complete: rail, topbar, content port.
      expect(container.querySelector(".rail")).not.toBeNull();
      expect(container.querySelector(".topbar")).not.toBeNull();
      expect(container.querySelector(".app-content")).not.toBeNull();
      // The top identity does not move: breadcrumb intact.
      const crumb = container.querySelector(".breadcrumb")?.textContent ?? "";
      expect(crumb).toContain("Nexus");
      expect(crumb).toContain("Katana");
    });
  }
});

/** Mounts the shell as in the app (Rail reads useRoute: ROUTER
    context, cf. the SPEC-044 test above). */
function mountShell(variant: "dashboard" | "detail", periodSelector?: boolean) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  render(
    <LocationProvider>
      <Router>
        {[
          // A single child → explicit array: the Router type
          // expects NestedArray<VNode> (an isolated VNode does not type).
          <Route
            key="shell"
            default
            component={() => (
              <AppShell variant={variant} periodSelector={periodSelector}>
                {"content"}
              </AppShell>
            )}
          />,
        ]}
      </Router>
    </LocationProvider>,
    container,
  );
  return container;
}

describe("AppShell — slot .topbar-controls (SPEC-050)", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("detail page with periodSelector: ONE 5-option selector in the slot, WITHOUT refresh or auto-refresh", () => {
    const container = mountShell("detail", true);
    const slot = container.querySelector(".topbar-controls");
    expect(slot).not.toBeNull();
    // The unified selector lives INSIDE the slot (mockup 01: topbar).
    expect(slot?.querySelector(".period-selector")).not.toBeNull();
    // FIVE options, the same set as the dashboard.
    expect(container.querySelectorAll(".period-btn").length).toBe(5);
    // 1-day default: "Today" active on open (frozen decision).
    const active = container.querySelector(".period-btn.period-active");
    expect(active?.textContent).toBe("Today");
    // TopbarActions ABSENT in detail: no refresh, no auto-refresh.
    expect(container.querySelector(".refresh-btn")).toBeNull();
    expect(container.querySelector(".auto-refresh")).toBeNull();
    // A SINGLE selector in the whole shell.
    expect(container.querySelectorAll(".period-selector").length).toBe(1);
  });

  it("the OTHER detail pages (slot without periodSelector) stay EMPTY: no new selector", () => {
    const container = mountShell("detail");
    const slot = container.querySelector(".topbar-controls");
    expect(slot).not.toBeNull(); // the slot still pushes the window group
    expect(slot?.children.length ?? 0).toBe(0);
    expect(container.querySelector(".period-selector")).toBeNull();
    expect(container.querySelector(".refresh-btn")).toBeNull();
  });

  it("dashboard: unchanged DOM — period + refresh + auto-refresh, no duplicated detail selector", () => {
    const container = mountShell("dashboard");
    const slot = container.querySelector(".topbar-controls");
    expect(slot?.querySelector(".period-selector")).not.toBeNull();
    expect(container.querySelectorAll(".period-btn").length).toBe(5);
    expect(container.querySelector(".refresh-btn")).not.toBeNull();
    expect(container.querySelector(".auto-refresh")).not.toBeNull();
    expect(container.querySelectorAll(".period-selector").length).toBe(1);
  });
});
