// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "preact";
import { LocationProvider, Route, Router } from "preact-iso";
import SearchRoute from "../routes/search";
import AppShell from "./AppShell";
import { projectsData } from "../lib/stores";
import type { GlobalCommitsData } from "../lib/generated/GlobalCommitsData";

/**
 * SPEC-047 — the dedicated Search view: the /search route in the shell
 * ("Search" crumb, tab title), form WITHOUT an author select (locked
 * mockup), results GROUPED by project (link header + page counter,
 * whole row = link to the project page), state in the URL
 * `?q=&in=` (deep-link restored cold; "All projects" carries
 * NO `in`), pagination 50 with `days=all` (no more frozen window),
 * Ctrl+K opening the route from anywhere, Escape clearing the
 * field WITHOUT relaunching or touching the URL, and the three states
 * (8-row skeletons, empty with help, retry-able error). The hash
 * semantics of `q` are covered server-side (handlers.rs +
 * http_contract.rs) — the UI merely forwards the query.
 */

// api module mock: fetchGlobalCommits is the view's ONLY network
// endpoint — each test drives its resolution (results, empty, error,
// pending). SearchRoute pulls AppShell → Rail → shell-state (desktop)
// and ScanProgressStrip → scan-progress (fetchSettings): the other
// exports exist so the imports resolve, never called here.
const fetchGlobalCommitsMock = vi.hoisted(() => vi.fn());
vi.mock("../lib/api", () => ({
  ApiError: class ApiError extends Error {
    failure: unknown;
    constructor(failure: unknown) {
      super("api");
      this.failure = failure;
    }
  },
  fetchGlobalCommits: fetchGlobalCommitsMock,
  fetchProjects: vi.fn(async () => []),
  fetchSettings: vi.fn(async () => ({})),
  fetchSummary: vi.fn(async () => ({})),
  networkFailure: vi.fn(() => ({ code: "network", message: "boom" })),
}));

// Fixtures: two projects, three commits (the stream is sorted date DESC
// by the server — the UI groups in STREAM ORDER, alpha first).
const ALPHA_LINE = {
  hash: "a3f9c12",
  author: "Ada Lovelace",
  date: "2026-12-11T14:32:00+01:00",
  message: "fix(auth): reject a redirect_uri without client",
  insertions: 42n,
  deletions: 17n,
  files_changed: 3,
  project_id: "3",
  project_name: "alpha",
};
const BRAVO_ONE = {
  hash: "e578b40",
  author: "Grace Hopper",
  date: "2026-12-10T21:36:00+01:00",
  message: "fix auth flow after middleware change",
  insertions: 17n,
  deletions: 9n,
  files_changed: 2,
  project_id: "11",
  project_name: "bravo",
};
const BRAVO_TWO = {
  hash: "2fd9c67",
  author: "Grace Hopper",
  date: "2026-12-09T08:48:00+01:00",
  message: "auth: retry once on 401 before sign-out",
  insertions: 31n,
  deletions: 12n,
  files_changed: 1,
  project_id: "11",
  project_name: "bravo",
};

function okData(
  commits: unknown[],
  { page = 1, pages = 1, total = BigInt(commits.length) } = {},
): GlobalCommitsData {
  return {
    commits,
    pagination: { page, limit: 50, total, pages },
    authors: [],
  } as unknown as GlobalCommitsData;
}

const AS_PROJECT = (id: string, name: string) =>
  ({ id, name, status: "ok" }) as never;

/** Flushes microtasks AND preact effects (effects go through rAF). */
async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
  await new Promise((resolve) => setTimeout(resolve, 0));
}

/** Mounts the route as in the app: LocationProvider + Router, the
    initial URL set by replaceState (deep-link = one replaceState before
    mounting). The two mini-router routes are enough: / (detail
    shell, to prove Ctrl+K "from anywhere") and /search. */
function mountRoute(initialUrl: string) {
  window.history.replaceState({}, "", initialUrl);
  const container = document.createElement("div");
  document.body.appendChild(container);
  render(
    <LocationProvider>
      <Router>
        {[
          <Route
            key="home"
            path="/"
            component={() => (
              <AppShell variant="detail">
                <p>home</p>
              </AppShell>
            )}
          />,
          <Route key="search" path="/search" component={SearchRoute} />,
        ]}
      </Router>
    </LocationProvider>,
    container,
  );
  return {
    container,
    q: (selector: string) => container.querySelector(selector),
    qa: (selector: string) => [...container.querySelectorAll(selector)],
    unmount: () => render(null, container),
  };
}

async function submitSearch(view: ReturnType<typeof mountRoute>) {
  const input = view.q("input.filter-input") as HTMLInputElement;
  input.value = "fix auth";
  input.dispatchEvent(new Event("input", { bubbles: true }));
  const form = view.q("form.search-form")!;
  form.dispatchEvent(
    new Event("submit", { bubbles: true, cancelable: true }),
  );
  await flush();
}

describe("SearchView — route, shell, crumb", () => {
  beforeEach(() => {
    fetchGlobalCommitsMock.mockReset();
    fetchGlobalCommitsMock.mockResolvedValue(okData([]));
  });

  afterEach(() => {
    projectsData.value = null;
    document.body.innerHTML = "";
  });

  it("the /search route renders the shell (rail, topbar), the \"Search\" crumb and the tab title", async () => {
    const view = mountRoute("/search");
    await flush();
    expect(view.q(".rail")).not.toBeNull();
    expect(view.q(".topbar")).not.toBeNull();
    expect(view.q(".search-view")).not.toBeNull();
    const crumb = view.q(".breadcrumb")?.textContent ?? "";
    expect(crumb).toContain("Nexus");
    expect(crumb).toContain("Katana");
    expect(crumb).toContain("Search");
    expect(document.title).toBe("Nexus // Katana — Search");
    view.unmount();
  });

  it("the shell rail /search shows the active search link and NO export (dashboard-only)", async () => {
    const view = mountRoute("/search");
    await flush();
    const searchLink = view.q('a[href="/search"]');
    expect(searchLink).not.toBeNull();
    expect(searchLink!.getAttribute("aria-current")).toBe("page");
    expect(view.q('button[aria-label="Export CSV"]')).toBeNull();
    view.unmount();
  });
});

describe("SearchView — form (contract 4: NO author select)", () => {
  beforeEach(() => {
    fetchGlobalCommitsMock.mockReset();
    fetchGlobalCommitsMock.mockResolvedValue(okData([]));
    projectsData.value = [
      AS_PROJECT("3", "alpha"),
      AS_PROJECT("11", "bravo"),
    ];
  });

  afterEach(() => {
    projectsData.value = null;
    document.body.innerHTML = "";
  });

  it("scope select + single input + button; a single select on the page", () => {
    const view = mountRoute("/search");
    const selects = view.qa("select");
    expect(selects).toHaveLength(1);
    const select = selects[0];
    expect(select.getAttribute("aria-label")).toBe("Search scope");
    const options = [...select.querySelectorAll("option")];
    expect(options[0].textContent).toBe("All projects");
    expect(options[0].value).toBe("all");
    expect(options.slice(1).map((o) => o.textContent)).toEqual([
      "alpha",
      "bravo",
    ]);
    expect(options.slice(1).map((o) => o.value)).toEqual(["3", "11"]);

    const input = view.q("input.filter-input") as HTMLInputElement;
    expect(input.getAttribute("placeholder")).toBe(
      "message, author or hash prefix 7+",
    );
    expect(input.getAttribute("aria-label")).toBe("Search query");
    expect(view.q("button.filter-btn")?.textContent).toBe("Search");
    view.unmount();
  });

  it("at rest, NO request goes out (explicit submit, no live filtering)", () => {
    const view = mountRoute("/search");
    expect(fetchGlobalCommitsMock).not.toHaveBeenCalled();
    view.unmount();
  });
});

describe("SearchView — results grouped by project (contract 6)", () => {
  beforeEach(() => {
    fetchGlobalCommitsMock.mockReset();
    fetchGlobalCommitsMock.mockResolvedValue(
      okData([ALPHA_LINE, BRAVO_ONE, BRAVO_TWO]),
    );
    projectsData.value = [
      AS_PROJECT("3", "alpha"),
      AS_PROJECT("11", "bravo"),
    ];
  });

  afterEach(() => {
    projectsData.value = null;
    document.body.innerHTML = "";
  });

  it("submitting requests days=all / page 1 / limit 50 and displays the counter", async () => {
    const view = mountRoute("/search");
    await submitSearch(view);
    expect(fetchGlobalCommitsMock).toHaveBeenCalledTimes(1);
    expect(fetchGlobalCommitsMock).toHaveBeenCalledWith({
      days: "all",
      page: 1,
      limit: 50,
      q: "fix auth",
      project: undefined,
    });
    expect(view.q(".commit-count")?.textContent).toBe(
      "3 results for “fix auth”",
    );
    view.unmount();
  });

  it("two groups in STREAM ORDER: header = link + page counter", async () => {
    const view = mountRoute("/search");
    await submitSearch(view);

    const groups = view.qa(".search-group");
    expect(groups).toHaveLength(2);
    const firstHead = groups[0].querySelector(".search-group-head");
    expect(firstHead?.querySelector("a")?.getAttribute("href")).toBe(
      "/project/3",
    );
    expect(firstHead?.querySelector("a")?.textContent).toBe("alpha");
    expect(firstHead?.querySelector(".search-group-count")?.textContent).toBe(
      "(1)",
    );
    const secondHead = groups[1].querySelector(".search-group-head");
    expect(secondHead?.querySelector("a")?.getAttribute("href")).toBe(
      "/project/11",
    );
    expect(secondHead?.querySelector("a")?.textContent).toBe("bravo");
    expect(secondHead?.querySelector(".search-group-count")?.textContent).toBe(
      "(2)",
    );
    view.unmount();
  });

  it("row: 7 mono hash | message | author | date | +ins −del — and a link to the project page", async () => {
    const view = mountRoute("/search");
    await submitSearch(view);

    const rows = view.qa("a.search-row");
    expect(rows).toHaveLength(3);
    const first = rows[0];
    expect(first.getAttribute("href")).toBe("/project/3");
    expect(first.querySelector(".search-hash")?.textContent).toBe("a3f9c12");
    expect(first.querySelector(".search-hash")?.classList.contains("mono")).toBe(true);
    expect(first.querySelector(".search-message")?.textContent).toContain(
      "redirect_uri",
    );
    expect(first.querySelector(".search-author")?.textContent).toBe(
      "Ada Lovelace",
    );
    expect(first.querySelector(".search-date")?.textContent).toBe(
      "2026-12-11 14:32",
    );
    expect(first.querySelector(".stat-added")?.textContent).toBe("+42");
    expect(first.querySelector(".stat-deleted")?.textContent).toBe("\u221217");
    // Each row links to ITS OWN project page (whole link).
    expect(
      rows.every((row) => row.getAttribute("href")?.startsWith("/project/")),
    ).toBe(true);
    // NO URL chip rendered in the app (mockup annotation): no
    // element displays the query string.
    expect(view.container.textContent).not.toContain("q=");
    view.unmount();
  });

  it("the state is in the URL ?q=&in= (bookmarkable, shareable)", async () => {
    const view = mountRoute("/search");
    const input = view.q("input.filter-input") as HTMLInputElement;
    input.value = "hash abc";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    const select = view.q("select.filter-select") as HTMLSelectElement;
    select.value = "3";
    select.dispatchEvent(new Event("change", { bubbles: true }));
    view.q("form.search-form")!.dispatchEvent(
      new Event("submit", { bubbles: true, cancelable: true }),
    );
    await flush();

    expect(window.location.pathname).toBe("/search");
    expect(window.location.search).toBe("?q=hash+abc&in=3");
    // And the request carries the scope (backend project= parameter).
    expect(fetchGlobalCommitsMock).toHaveBeenCalledWith({
      days: "all",
      page: 1,
      limit: 50,
      q: "hash abc",
      project: "3",
    });
    view.unmount();
  });

  it("All projects: no `in` in the URL", async () => {
    const view = mountRoute("/search");
    await submitSearch(view);
    expect(window.location.search).toBe("?q=fix+auth");
    expect(window.location.search).not.toContain("in=");
    view.unmount();
  });
});

describe("SearchView — deep-link (contract 8: cold restoration)", () => {
  beforeEach(() => {
    fetchGlobalCommitsMock.mockReset();
    fetchGlobalCommitsMock.mockResolvedValue(okData([ALPHA_LINE]));
    // The project list is hydrated: the select can restore `in=3`.
    projectsData.value = [
      AS_PROJECT("3", "alpha"),
      AS_PROJECT("11", "bravo"),
    ];
  });

  afterEach(() => {
    projectsData.value = null;
    document.body.innerHTML = "";
  });

  it("/search?q=fix+auth&in=3 opened cold relaunches the search and restores the form", async () => {
    const view = mountRoute("/search?q=fix+auth&in=3");
    await flush();
    expect(fetchGlobalCommitsMock).toHaveBeenCalledTimes(1);
    expect(fetchGlobalCommitsMock).toHaveBeenCalledWith({
      days: "all",
      page: 1,
      limit: 50,
      q: "fix auth",
      project: "3",
    });
    // The form is restored from the URL.
    expect(
      (view.q("input.filter-input") as HTMLInputElement).value,
    ).toBe("fix auth");
    expect(
      (view.q("select.filter-select") as HTMLSelectElement).value,
    ).toBe("3");
    // The result renders.
    expect(view.qa("a.search-row")).toHaveLength(1);
    // The URL did not move on load.
    expect(window.location.search).toBe("?q=fix+auth&in=3");
    view.unmount();
  });

  it("without a query string: the view stays at rest (form only, no request)", async () => {
    const view = mountRoute("/search");
    await flush();
    expect(fetchGlobalCommitsMock).not.toHaveBeenCalled();
    expect(view.q(".commit-count")).toBeNull();
    expect(view.q(".search-groups")).toBeNull();
    view.unmount();
  });
});

describe("SearchView — pagination 50 (contract 6, mockup shape)", () => {
  beforeEach(() => {
    fetchGlobalCommitsMock.mockReset();
    fetchGlobalCommitsMock.mockResolvedValue(
      okData([ALPHA_LINE, BRAVO_ONE], { page: 1, pages: 2, total: 51n }),
    );
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("‹ disabled on page 1, mono info, › advances WITHOUT touching the URL", async () => {
    const view = mountRoute("/search");
    await submitSearch(view);

    const pagination = view.q(".pagination");
    expect(pagination).not.toBeNull();
    const prev = view.q('button[aria-label="Previous page"]') as HTMLButtonElement;
    const next = view.q('button[aria-label="Next page"]') as HTMLButtonElement;
    expect(prev.disabled).toBe(true);
    expect(next.disabled).toBe(false);
    expect(view.q(".page-info")?.textContent).toBe("Page 1 / 2");
    expect(view.q(".page-info")?.classList.contains("mono")).toBe(true);

    next.click();
    await flush();
    expect(fetchGlobalCommitsMock).toHaveBeenLastCalledWith({
      days: "all",
      page: 2,
      limit: 50,
      q: "fix auth",
      project: undefined,
    });
    // Pagination lives outside the URL: only ?q=&in= figures there (contract 8).
    expect(window.location.search).toBe("?q=fix+auth");
    view.unmount();
  });

  it("a single page: no pagination rendered (real mockup dataset)", async () => {
    fetchGlobalCommitsMock.mockResolvedValue(okData([ALPHA_LINE]));
    const view = mountRoute("/search");
    await submitSearch(view);
    expect(view.q(".pagination")).toBeNull();
    view.unmount();
  });
});

describe("SearchView — keyboard shortcuts (contract 9)", () => {
  beforeEach(() => {
    fetchGlobalCommitsMock.mockReset();
    fetchGlobalCommitsMock.mockResolvedValue(okData([]));
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("Ctrl+K opens /search from anywhere (mounted on /)", async () => {
    const view = mountRoute("/");
    await flush();
    expect(window.location.pathname).toBe("/");

    document.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "k",
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      }),
    );
    await flush();
    expect(window.location.pathname).toBe("/search");
    expect(view.q(".search-view")).not.toBeNull();
    expect(document.title).toBe("Nexus // Katana — Search");
    view.unmount();
  });

  it("Ctrl alone, Alt or Shift trigger nothing; Escape outside the field neither", async () => {
    const view = mountRoute("/");
    await flush();
    for (const init of [
      { key: "k" },
      { key: "k", altKey: true, ctrlKey: true },
      { key: "k", shiftKey: true, ctrlKey: true },
      { key: "Escape" },
    ]) {
      document.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, ...init }));
    }
    await flush();
    expect(window.location.pathname).toBe("/");
    view.unmount();
  });

  it("Escape clears the field WITHOUT relaunching the search or touching the URL", async () => {
    const view = mountRoute("/search");
    await submitSearch(view);
    expect(fetchGlobalCommitsMock).toHaveBeenCalledTimes(1);
    const urlBefore = window.location.search;

    const input = view.q("input.filter-input") as HTMLInputElement;
    input.value = "wgpu shader";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    await flush();

    expect(input.value).toBe("");
    expect(fetchGlobalCommitsMock).toHaveBeenCalledTimes(1);
    expect(window.location.search).toBe(urlBefore);
    view.unmount();
  });
});

describe("SearchView — the three states (contract 10)", () => {
  beforeEach(() => {
    fetchGlobalCommitsMock.mockReset();
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("loading: 8 skeleton rows, no spinner", async () => {
    fetchGlobalCommitsMock.mockReturnValue(new Promise(() => {}));
    const view = mountRoute("/search");
    await submitSearch(view);
    expect(view.qa(".search-row-skeleton")).toHaveLength(8);
    expect(view.q(".spinner")).toBeNull();
    view.unmount();
  });

  it("empty: \"No results for “…”\" + help (another word, hash 7+, scope)", async () => {
    fetchGlobalCommitsMock.mockResolvedValue(okData([]));
    const view = mountRoute("/search?q=wgpu+shader");
    await flush();
    expect(view.q(".no-data")?.textContent).toBe(
      "No results for “wgpu shader”",
    );
    const help = view.q(".search-empty-help")?.textContent ?? "";
    expect(help).toContain("hash prefix");
    expect(help).toContain("All projects");
    // No counter, no groups, no pagination (mockup 02).
    expect(view.q(".commit-count")).toBeNull();
    expect(view.q(".search-groups")).toBeNull();
    expect(view.q(".pagination")).toBeNull();
    view.unmount();
  });

  it("error: retry-able banner (code + message), Retry replays the active search", async () => {
    const { ApiError } = (await import("../lib/api")) as unknown as {
      ApiError: new (failure: unknown) => Error;
    };
    fetchGlobalCommitsMock.mockRejectedValue(
      new ApiError({ code: "network", message: "boom" }),
    );
    const view = mountRoute("/search");
    await submitSearch(view);

    const banner = view.q(".backfill-banner");
    expect(banner).not.toBeNull();
    expect(banner!.getAttribute("role")).toBe("alert");
    expect(banner?.textContent).toContain("Unable to load commits");
    expect(banner?.textContent).toContain("network");
    expect(banner?.textContent).toContain("boom");

    fetchGlobalCommitsMock.mockResolvedValue(okData([ALPHA_LINE]));
    (view.q("button.retry-btn") as HTMLButtonElement).click();
    await flush();
    expect(fetchGlobalCommitsMock).toHaveBeenCalledTimes(2);
    expect(fetchGlobalCommitsMock).toHaveBeenLastCalledWith({
      days: "all",
      page: 1,
      limit: 50,
      q: "fix auth",
      project: undefined,
    });
    expect(view.qa("a.search-row")).toHaveLength(1);
    view.unmount();
  });
});
