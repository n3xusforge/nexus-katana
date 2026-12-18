import { afterEach, describe, expect, it, vi } from "vitest";
import {
  channelIsSelfUpdatable,
  desktopUpdateCommands,
  nextUpdateBadge,
  requestOpenReleasesPage,
  requestUpdateDownload,
  requestUpdateInstall,
  resetUpdateFlowForTests,
  startUpdateFlow,
  updateBadge,
  type UpdateBadgeState,
  type UpdateFlowCommands,
  type UpdateMeta,
} from "./update-flow";

/**
 * SPEC-054 — the update button's PURE state machine, tested
 * WITHOUT network (contract 2): the plugin commands (check/download/
 * install) are MOCKED, no byte leaves the process. The pre-flip
 * 404 is reproduced by a check that rejects (the plugin's error) or
 * returns null ("up to date") — in both cases the badge stays neutral
 * and the error is silent (log only, never a toast, contract 3).
 */

const UPDATE: UpdateMeta = {
  rid: 7,
  version: "0.3.0",
  currentVersion: "0.2.0",
};

/** The fake commands: each command is a resolvable spy. */
function fakeCommands(overrides: Partial<UpdateFlowCommands> = {}): UpdateFlowCommands {
  return {
    channel: vi.fn(async () => ""),
    check: vi.fn(async () => null),
    download: vi.fn(async () => 42),
    install: vi.fn(async () => undefined),
    openReleasesPage: vi.fn(async () => undefined),
    ...overrides,
  };
}

/** The commandable promise: the test decides when it resolves/rejects. */
function deferred<T>(): { promise: Promise<T>; resolve: (v: T) => void; reject: (e: unknown) => void } {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function flush(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

function setState(state: UpdateBadgeState): void {
  updateBadge.value = state;
}

describe("channelIsSelfUpdatable — the channel table (contracts 1/4, Rust mirror)", () => {
  it("only the EMPTY string is self-updatable", () => {
    expect(channelIsSelfUpdatable("")).toBe(true);
  });

  it("ANY non-empty channel is external — pacman, another channel, a typo, an explicit \"self\" channel", () => {
    for (const channel of ["pacman", "deb", "rpm", "self", " pacman "]) {
      expect(channelIsSelfUpdatable(channel)).toBe(false);
    }
  });
});

describe("nextUpdateBadge — the pure transitions (contract 2)", () => {
  it("neutral → available: the flow's only entry path (checkFound)", () => {
    const next = nextUpdateBadge({ kind: "none" }, { type: "checkFound", update: UPDATE });
    expect(next).toEqual({ kind: "available", update: UPDATE });
  });

  it("available → downloading (downloadStarted): the update is carried", () => {
    const next = nextUpdateBadge(
      { kind: "available", update: UPDATE },
      { type: "downloadStarted" },
    );
    expect(next).toEqual({ kind: "downloading", update: UPDATE });
  });

  it("downloading → restart to install (downloaded): update + bytesRid", () => {
    const next = nextUpdateBadge(
      { kind: "downloading", update: UPDATE },
      { type: "downloaded", bytesRid: 42 },
    );
    expect(next).toEqual({ kind: "readyToInstall", update: UPDATE, bytesRid: 42 });
  });

  it("error = back to NEUTRAL from available, downloading and restart — never from external", () => {
    expect(nextUpdateBadge({ kind: "available", update: UPDATE }, { type: "failed" })).toEqual({
      kind: "none",
    });
    expect(nextUpdateBadge({ kind: "downloading", update: UPDATE }, { type: "failed" })).toEqual({
      kind: "none",
    });
    expect(
      nextUpdateBadge(
        { kind: "readyToInstall", update: UPDATE, bytesRid: 42 },
        { type: "failed" },
      ),
    ).toEqual({ kind: "none" });
    // The passive badge is PERMANENT (contract 4): no flow error can
    // unseat it (no flow runs on this channel anyway).
    expect(nextUpdateBadge({ kind: "external" }, { type: "failed" })).toEqual({
      kind: "external",
    });
    expect(nextUpdateBadge({ kind: "none" }, { type: "failed" })).toEqual({ kind: "none" });
  });

  it("the passive badge is set at startup (channelExternal) and is idempotent", () => {
    expect(nextUpdateBadge({ kind: "none" }, { type: "channelExternal" })).toEqual({
      kind: "external",
    });
    expect(nextUpdateBadge({ kind: "external" }, { type: "channelExternal" })).toEqual({
      kind: "external",
    });
  });

  it("events from a foreign source state are IGNORED (in-flight promises of an abandoned state)", () => {
    // downloaded outside downloading: nothing moves.
    expect(
      nextUpdateBadge({ kind: "available", update: UPDATE }, { type: "downloaded", bytesRid: 42 }),
    ).toEqual({ kind: "available", update: UPDATE });
    // downloadStarted outside available.
    expect(nextUpdateBadge({ kind: "none" }, { type: "downloadStarted" })).toEqual({ kind: "none" });
    expect(nextUpdateBadge({ kind: "downloading", update: UPDATE }, { type: "downloadStarted" })).toEqual({
      kind: "downloading",
      update: UPDATE,
    });
    // checkFound outside neutral: the available badge is not re-set in flight.
    expect(
      nextUpdateBadge({ kind: "downloading", update: UPDATE }, { type: "checkFound", update: UPDATE }),
    ).toEqual({ kind: "downloading", update: UPDATE });
    // channelExternal never during a flow.
    expect(
      nextUpdateBadge({ kind: "available", update: UPDATE }, { type: "channelExternal" }),
    ).toEqual({ kind: "available", update: UPDATE });
  });
});

describe("startUpdateFlow — the session start (mocked commands, no network)", () => {
  afterEach(() => {
    resetUpdateFlowForTests();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  function stubDesktop(): void {
    // isTauriDesktop() must answer true: the minimum of internals.
    vi.stubGlobal("__TAURI_INTERNALS__", {
      invoke: vi.fn(async () => null),
      transformCallback: vi.fn(() => 1),
    });
  }

  it("web: the flow NEVER starts — no command, neutral badge (contract 5)", async () => {
    const commands = fakeCommands();
    startUpdateFlow(commands); // no __TAURI_INTERNALS__: outside desktop
    await flush();
    expect(commands.channel).not.toHaveBeenCalled();
    expect(commands.check).not.toHaveBeenCalled();
    expect(updateBadge.value).toEqual({ kind: "none" });
  });

  it("self-updatable (empty channel): startup check(), update found → available badge", async () => {
    stubDesktop();
    const commands = fakeCommands({ check: vi.fn(async () => UPDATE) });
    startUpdateFlow(commands);
    await flush();
    expect(commands.channel).toHaveBeenCalledTimes(1);
    expect(commands.check).toHaveBeenCalledTimes(1);
    expect(updateBadge.value).toEqual({ kind: "available", update: UPDATE });
  });

  it("pre-flip: check → null (\"up to date\", no feed) → NEUTRAL, no badge", async () => {
    stubDesktop();
    const commands = fakeCommands({ check: vi.fn(async () => null) });
    startUpdateFlow(commands);
    await flush();
    expect(commands.check).toHaveBeenCalledTimes(1);
    expect(updateBadge.value).toEqual({ kind: "none" });
  });

  it("pre-flip 404: check → ERROR (plugin rejection) → NEUTRAL badge + log ONLY, never a toast", async () => {
    stubDesktop();
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const commands = fakeCommands({
      check: vi.fn(async () => {
        throw new Error("404: No releases found");
      }),
    });
    startUpdateFlow(commands);
    await flush();
    expect(updateBadge.value).toEqual({ kind: "none" });
    expect(errorSpy).toHaveBeenCalledTimes(1);
    expect(errorSpy.mock.calls[0]?.[0]).toBe("Update check:");
  });

  it("pacman: PERMANENT passive badge set, NO network check (contract 4)", async () => {
    stubDesktop();
    const commands = fakeCommands({ channel: vi.fn(async () => "pacman") });
    startUpdateFlow(commands);
    await flush();
    expect(commands.channel).toHaveBeenCalledTimes(1);
    expect(commands.check).not.toHaveBeenCalled();
    expect(updateBadge.value).toEqual({ kind: "external" });
  });

  it("any non-empty channel (deb) follows the same passive path — never a single check", async () => {
    stubDesktop();
    const commands = fakeCommands({ channel: vi.fn(async () => "deb") });
    startUpdateFlow(commands);
    await flush();
    expect(commands.check).not.toHaveBeenCalled();
    expect(updateBadge.value).toEqual({ kind: "external" });
  });

  it("the channel is read only ONCE per session: a second starter is a no-op", async () => {
    stubDesktop();
    const commands = fakeCommands({ channel: vi.fn(async () => "pacman") });
    startUpdateFlow(commands);
    await flush();
    startUpdateFlow(commands);
    await flush();
    expect(commands.channel).toHaveBeenCalledTimes(1);
    expect(updateBadge.value).toEqual({ kind: "external" });
  });
});

describe("requestUpdateDownload / requestUpdateInstall — the clicks (mocked commands)", () => {
  afterEach(() => {
    resetUpdateFlowForTests();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("available click → download: download() goes out, then restart-to-install badge", async () => {
    const download = deferred<number>();
    const commands = fakeCommands({ download: vi.fn(() => download.promise) });
    setState({ kind: "available", update: UPDATE });
    requestUpdateDownload(commands);
    // The download is IMMEDIATELY visible (ring, not actionable).
    expect(updateBadge.value).toEqual({ kind: "downloading", update: UPDATE });
    expect(commands.download).toHaveBeenCalledWith(UPDATE);
    download.resolve(42);
    await flush();
    expect(updateBadge.value).toEqual({
      kind: "readyToInstall",
      update: UPDATE,
      bytesRid: 42,
    });
    expect(commands.install).not.toHaveBeenCalled();
  });

  it("download failure: back to NEUTRAL (button removed) + named log, never blocking", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const download = deferred<number>();
    const commands = fakeCommands({ download: vi.fn(() => download.promise) });
    setState({ kind: "available", update: UPDATE });
    requestUpdateDownload(commands);
    expect(updateBadge.value).toEqual({ kind: "downloading", update: UPDATE });
    download.reject(new Error("server down"));
    await flush();
    expect(updateBadge.value).toEqual({ kind: "none" });
    expect(errorSpy).toHaveBeenCalledTimes(1);
    expect(errorSpy.mock.calls[0]?.[0]).toBe("Update download:");
  });

  it("restart click → install() with the update and the downloaded bytes; on success the process is replaced", async () => {
    const commands = fakeCommands();
    setState({ kind: "readyToInstall", update: UPDATE, bytesRid: 42 });
    requestUpdateInstall(commands);
    await flush();
    expect(commands.install).toHaveBeenCalledTimes(1);
    expect(commands.install).toHaveBeenCalledWith(UPDATE, 42);
    // On success, the machine has NO after-the-fact state to paint: the
    // process restarts — the local state stays as is until replacement.
    expect(updateBadge.value).toEqual({ kind: "readyToInstall", update: UPDATE, bytesRid: 42 });
  });

  it("install failure: back to NEUTRAL + log — new attempt at next startup", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const commands = fakeCommands({
      install: vi.fn(async () => {
        throw new Error("installer failed");
      }),
    });
    setState({ kind: "readyToInstall", update: UPDATE, bytesRid: 42 });
    requestUpdateInstall(commands);
    await flush();
    expect(updateBadge.value).toEqual({ kind: "none" });
    expect(errorSpy).toHaveBeenCalledTimes(1);
    expect(errorSpy.mock.calls[0]?.[0]).toBe("Update install:");
  });

  it("clicks from a foreign source state are strict NO-OPs (no command)", async () => {
    const commands = fakeCommands();
    requestUpdateDownload(commands); // neutral
    requestUpdateInstall(commands); // neutral
    setState({ kind: "downloading", update: UPDATE });
    requestUpdateDownload(commands); // already downloading
    setState({ kind: "external" });
    requestUpdateDownload(commands);
    requestUpdateInstall(commands);
    await flush();
    expect(commands.download).not.toHaveBeenCalled();
    expect(commands.install).not.toHaveBeenCalled();
    expect(updateBadge.value).toEqual({ kind: "external" });
  });

  // Note — a late "failed" on an already-left state has NO dedicated
  // guard and that is intended: a promise settles only once, so the
  // driver never emits `downloaded` then `failed` (nor the other way
  // around); and contract 2 wants the error → NEUTRAL from EVERY flow
  // state (the install failure from `readyToInstall` above). The
  // only events gated by source state are downloadStarted/checkFound/
  // downloaded — locked by the reducer tests and the no-op above.
});

describe("requestOpenReleasesPage — the passive badge click (contract 4)", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("opens the Releases page through the scoped bridge; failure is non-blocking", async () => {
    const commands = fakeCommands();
    requestOpenReleasesPage(commands);
    await flush();
    expect(commands.openReleasesPage).toHaveBeenCalledTimes(1);

    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    requestOpenReleasesPage(
      fakeCommands({
        openReleasesPage: vi.fn(async () => {
          throw new Error("xdg-open missing");
        }),
      }),
    );
    await flush();
    expect(errorSpy).toHaveBeenCalledTimes(1);
  });
});

describe("desktopUpdateCommands — the real IPC names (mocked internals)", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    resetUpdateFlowForTests();
  });

  it("channel/check/install/openReleasesPage take the expected commands", async () => {
    const invoke = vi.fn(async (cmd: string) => {
      if (cmd === "update_channel") return "pacman";
      if (cmd === "plugin:updater|check") return { rid: 7, version: "0.3.0", currentVersion: "0.2.0" };
      return null;
    });
    vi.stubGlobal("__TAURI_INTERNALS__", {
      invoke,
      transformCallback: vi.fn(() => 5),
      unregisterCallback: vi.fn(),
    });
    expect(await desktopUpdateCommands.channel()).toBe("pacman");
    expect(invoke).toHaveBeenNthCalledWith(1, "update_channel");
    expect(await desktopUpdateCommands.check()).toEqual({
      rid: 7,
      version: "0.3.0",
      currentVersion: "0.2.0",
    });
    expect(invoke).toHaveBeenNthCalledWith(2, "plugin:updater|check");
    await desktopUpdateCommands.install(UPDATE, 42);
    expect(invoke).toHaveBeenNthCalledWith(3, "plugin:updater|install", {
      updateRid: 7,
      bytesRid: 42,
      restartAfterInstall: true,
    });
    await desktopUpdateCommands.openReleasesPage();
    expect(invoke).toHaveBeenNthCalledWith(4, "open_releases_page");
  });

  it("download passes a serialized __CHANNEL__:<id> IPC channel and unregisters it on return", async () => {
    const unregisterCallback = vi.fn();
    const invoke = vi.fn(async () => 42);
    const transformCallback = vi.fn(() => 5);
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke, transformCallback, unregisterCallback });
    const bytesRid = await desktopUpdateCommands.download(UPDATE);
    expect(bytesRid).toBe(42);
    expect(invoke).toHaveBeenCalledWith("plugin:updater|download", {
      onEvent: "__CHANNEL__:5",
      rid: 7,
    });
    expect(unregisterCallback).toHaveBeenCalledWith(5);
  });

  it("check normalizes an unexpected payload to \"up to date\" (null), never crashing", async () => {
    const invoke = vi.fn(async () => ({ unexpected: true }));
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    expect(await desktopUpdateCommands.check()).toBeNull();
  });
});
