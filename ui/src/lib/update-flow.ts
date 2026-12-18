import { signal } from "@preact/signals";
import { isTauriDesktop, tauriIpcChannel, tauriInvoke } from "./tauri";

/**
 * The "update" flow of the rail (SPEC-054) — the PURE state machine
 * (unit-tested WITHOUT network: the plugin commands are
 * injected and mocked) and its session starter.
 *
 * The states (contract 2):
 *
 * - `none` — **neutral**: the button is NOT rendered (nothing to say);
 * - `available` — **available**: accent badge, click = download;
 * - `downloading` — **downloading**: indeterminate ring, not
 *   actionable;
 * - `readyToInstall` — **restart to install**: accent icon,
 *   click = install + relaunch (`restartAfterInstall: true` — the process
 *   is replaced, the promise may never resolve);
 * - `external` — **non-self-updatable channel** (pacman and any non-empty
 *   channel): STATIC PASSIVE orange badge, permanent (no hiding),
 *   click = GitHub Releases page, NO network check (contract 4).
 *
 * Locked disciplines:
 *
 * - **web** (outside `isTauriDesktop()`): the flow never starts — nothing
 *   is rendered, the web DOM gains NO element (contract 5);
 * - **the channel is read ONCE per session** (contract 1) — desktop
 *   command `update_channel` (return of `option_env!`, empty default =
 *   self-updatable);
 * - **`check()` AT STARTUP ONLY** — no periodic, no
 *   check on click (contract 3); it is called ONLY for the
 *   self-updatable channel;
 * - **check error = SILENT**: log only, the badge stays neutral —
 *   pre-flip without feed, the plugin 404 falls into this case: "up to date",
 *   no badge, no visible error (contract 3);
 * - **download/install error = back to `none`** (button
 *   removed) + named log — never a toast, never blocking;
 *   a new attempt = next startup (contract 2);
 * - the channel classification is the SAME on the Rust side
 *   (`channel_is_self_updatable`, crates/desktop/src/commands.rs): empty
 *   only = self-updatable, any non-empty string = external — both
 *   sides lock the same table with tests.
 *
 * Zero new dependencies (contract 6): check/download/install
 * crosses the raw IPC `plugin:updater|*` (plugin REGISTERED by
 * SPEC-053, `updater:default` already granted) via `tauriInvoke()` — the
 * same bridge as the window commands (SPEC-028).
 */

/** The metadata of a found update (`plugin:updater|check`). */
export interface UpdateMeta {
  /** The plugin `Update` resource (to pass back to download/install). */
  rid: number;
  /** The found version (e.g. "0.3.0"). */
  version: string;
  /** The current version of the process (e.g. "0.2.0"). */
  currentVersion: string;
}

/** The rendering of the update button (the five states of the contract). */
export type UpdateBadgeState =
  | { kind: "none" }
  | { kind: "available"; update: UpdateMeta }
  | { kind: "downloading"; update: UpdateMeta }
  | { kind: "readyToInstall"; update: UpdateMeta; bytesRid: number }
  | { kind: "external" };

/** The shared signal of the button — `none` as long as there is nothing to say. */
export const updateBadge = signal<UpdateBadgeState>({ kind: "none" });

/**
 * The PURE classification of the channel (contracts 1 and 4): empty =
 * self-updatable, ANY non-empty channel = external. EXACT mirror of
 * `channel_is_self_updatable` on the Rust side (both tests lock the
 * same table — an explicit "self" channel is EXTERNAL: the
 * self-updatable default is the empty string alone).
 */
export function channelIsSelfUpdatable(channel: string): boolean {
  return channel === "";
}

/**
 * The events of the state machine (contract 2). Every transition is
 * GUARDED: an event outside its source state is ignored (the promises
 * in flight of an abandoned state cannot repaint a new state —
 * a late failure after "restart to install" removes nothing).
 */
export type UpdateFlowEvent =
  | { type: "channelExternal" }
  | { type: "checkFound"; update: UpdateMeta }
  | { type: "downloadStarted" }
  | { type: "downloaded"; bytesRid: number }
  | { type: "failed" };

/** The PURE transition: current state + event → next state. */
export function nextUpdateBadge(
  state: UpdateBadgeState,
  event: UpdateFlowEvent,
): UpdateBadgeState {
  switch (event.type) {
    case "channelExternal":
      // The passive badge is set at startup only (no flow state can exist
      // before) — idempotent.
      return state.kind === "none" || state.kind === "external"
        ? { kind: "external" }
        : state;
    case "checkFound":
      // neutral → available: the only entry path of the self-updatable flow.
      return state.kind === "none"
        ? { kind: "available", update: event.update }
        : state;
    case "downloadStarted":
      // available → downloading: the user click only (contract 3).
      return state.kind === "available"
        ? { kind: "downloading", update: state.update }
        : state;
    case "downloaded":
      // downloading → restart to install.
      return state.kind === "downloading"
        ? {
            kind: "readyToInstall",
            update: state.update,
            bytesRid: event.bytesRid,
          }
        : state;
    case "failed":
      // error = back to NEUTRAL (contract 2): the button is removed —
      // from any flow state, never from `external`
      // (the passive badge is permanent, contract 4).
      return state.kind === "available" ||
        state.kind === "downloading" ||
        state.kind === "readyToInstall"
        ? { kind: "none" }
        : state;
  }
}

/** Commits an event into the signal (the only write path). */
function commit(event: UpdateFlowEvent): void {
  updateBadge.value = nextUpdateBadge(updateBadge.value, event);
}

/**
 * The flow commands — INJECTABLE: the tests drive the machine
 * without a network (contract 2) by passing a mocked object to
 * [`startUpdateFlow`]/[`requestUpdateDownload`]/[`requestUpdateInstall`].
 */
export interface UpdateFlowCommands {
  /** The channel of THIS build (`update_channel`, read once per session). */
  channel(): Promise<string>;
  /** The plugin check — `null` = "up to date" (or absent feed, pre-flip). */
  check(): Promise<UpdateMeta | null>;
  /** Downloads and returns the bytes resource (`bytesRid`). */
  download(update: UpdateMeta): Promise<number>;
  /** Installs THEN relaunches (`restartAfterInstall: true`). */
  install(update: UpdateMeta, bytesRid: number): Promise<void>;
  /** Opens the GitHub Releases page (system browser, scoped bridge). */
  openReleasesPage(): Promise<void>;
}

/**
 * The real adapter — the raw IPC of the updater plugin (the official
 * `check()` / `download()` / `install({ restartAfterInstall })` API does
 * EXACTLY these invocations: see api-iife.js of plugin 2.14.1). The
 * argument names are camelCase on the IPC side (conversion of the Tauri
 * macro-command); the progress channel has ignored messages (indeterminate
 * ring, contract 2).
 */
export const desktopUpdateCommands: UpdateFlowCommands = {
  channel: () => {
    const invoke = tauriInvoke();
    if (!invoke) {
      return Promise.reject(new Error("not running in the Tauri WebView"));
    }
    return invoke("update_channel").then((value) =>
      typeof value === "string" ? value : "",
    );
  },
  check: () => {
    const invoke = tauriInvoke();
    if (!invoke) {
      return Promise.reject(new Error("not running in the Tauri WebView"));
    }
    return invoke("plugin:updater|check").then((value) => {
      // Plugin metadata: `{ rid, currentVersion, version, date, body,
      // rawJson }` — we only keep what the flow consumes. `null` =
      // "up to date" (contract 3).
      const meta = value as Partial<UpdateMeta> | null | undefined;
      if (
        meta &&
        typeof meta === "object" &&
        typeof meta.rid === "number" &&
        typeof meta.version === "string"
      ) {
        return {
          rid: meta.rid,
          version: meta.version,
          currentVersion:
            typeof meta.currentVersion === "string" ? meta.currentVersion : "",
        };
      }
      return null;
    });
  },
  download: (update) => {
    const invoke = tauriInvoke();
    if (!invoke) {
      return Promise.reject(new Error("not running in the Tauri WebView"));
    }
    // The progress channel exists for the SIGNATURE of the command;
    // the events (started/progress/finished) are ignored: the ring
    // is indeterminate (contract 2). The callback is removed on return.
    let channel: ReturnType<typeof tauriIpcChannel>;
    try {
      channel = tauriIpcChannel();
    } catch (error) {
      return Promise.reject(error);
    }
    return invoke("plugin:updater|download", {
      onEvent: channel.payload,
      rid: update.rid,
    }).finally(channel.dispose).then(Number);
  },
  install: (update, bytesRid) => {
    const invoke = tauriInvoke();
    if (!invoke) {
      return Promise.reject(new Error("not running in the Tauri WebView"));
    }
    // install + RELAUNCH in a single call (contract 2: "click = install()
    // + relaunch"): `restartAfterInstall: true` — the plugin replaces the
    // process after installation, the promise may never resolve;
    // a rejection = installation failure (error → neutral + log).
    return invoke("plugin:updater|install", {
      updateRid: update.rid,
      bytesRid,
      restartAfterInstall: true,
    }).then(() => undefined);
  },
  openReleasesPage: () => {
    const invoke = tauriInvoke();
    if (!invoke) {
      return Promise.reject(new Error("not running in the Tauri WebView"));
    }
    return invoke("open_releases_page").then(() => undefined);
  },
};

/** The "once per session" guard (contract 1). */
let started = false;

/**
 * The flow starter — called on Rail mount (effect, ONCE per
 * session): web → NOTHING (the flow never starts, contract 5); non-self-updatable
 * channel → PERMANENT passive badge, no network check
 * (contract 4); self-updatable channel → `check()` of the startup alone:
 * update found → available badge, otherwise ("up to date", 404
 * pre-flip included) or error → silent neutral (contract 3).
 */
export function startUpdateFlow(
  commands: UpdateFlowCommands = desktopUpdateCommands,
): void {
  if (started || !isTauriDesktop()) return;
  started = true;
  void (async () => {
    let channel = "";
    try {
      channel = await commands.channel();
    } catch (error) {
      // Mute IPC (should never happen on desktop): fall back to the
      // compile-time default (empty = self-updatable); the following check
      // is in any case silent on failure (contract 3).
      console.error("Update channel:", error);
    }
    if (!channelIsSelfUpdatable(channel)) {
      commit({ type: "channelExternal" });
      return; // NO network check for this channel (contract 4).
    }
    try {
      const update = await commands.check();
      if (update !== null) {
        commit({ type: "checkFound", update });
      }
      // `null` = "up to date" (the pre-flip 404 lands here via the silent
      // rejection of the next block): neutral, no badge (contract 3).
    } catch (error) {
      // Check error = SILENT (contract 3): named log only,
      // the badge stays neutral — never a toast, never blocking.
      console.error("Update check:", error);
    }
  })();
}

/**
 * The click on the "available" badge: download ONLY (contract 3 —
 * installation fires at the next click). Outside the `available` state: strict
 * no-op. Failure: back to neutral + log (contract 2).
 */
export function requestUpdateDownload(
  commands: UpdateFlowCommands = desktopUpdateCommands,
): void {
  const state = updateBadge.value;
  if (state.kind !== "available") return;
  commit({ type: "downloadStarted" });
  void commands.download(state.update).then(
    (bytesRid) => commit({ type: "downloaded", bytesRid }),
    (error: unknown) => {
      console.error("Update download:", error);
      commit({ type: "failed" });
    },
  );
}

/**
 * The click on "restart to install": install + relaunch
 * (contract 2). Outside the `readyToInstall` state: strict no-op. On success the
 * process is replaced (no state to paint); failure: back to neutral +
 * log, new attempt at next startup (contract 2).
 */
export function requestUpdateInstall(
  commands: UpdateFlowCommands = desktopUpdateCommands,
): void {
  const state = updateBadge.value;
  if (state.kind !== "readyToInstall") return;
  void commands.install(state.update, state.bytesRid).then(
    () => undefined,
    (error: unknown) => {
      console.error("Update install:", error);
      commit({ type: "failed" });
    },
  );
}

/**
 * The click on the passive badge: GitHub Releases page (contract 4). Failure:
 * log only, non-blocking — the badge stays rendered (no hiding).
 */
export function requestOpenReleasesPage(
  commands: UpdateFlowCommands = desktopUpdateCommands,
): void {
  void commands.openReleasesPage().then(undefined, (error: unknown) => {
    console.error("Open releases page:", error);
  });
}

/**
 * Resets the session (TESTS only): the "once" guard and
 * the badge return to their initial state — each test starts from zero.
 */
export function resetUpdateFlowForTests(): void {
  started = false;
  updateBadge.value = { kind: "none" };
}
