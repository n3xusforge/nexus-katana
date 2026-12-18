/**
 * Tauri bridge (SPEC-021) — detection happens WITHOUT a new dependency:
 * `window.__TAURI_INTERNALS__` is present in the desktop WebView
 * (SPEC-010) and absent in the browser. The UI calls ONLY the already
 * registered `pick_directory` command (`crates/desktop/src/commands.rs`) —
 * cancellation = `null`, the field stays unchanged.
 *
 * SPEC-028 — window commands: same principles, zero new dependencies.
 * The buttons/edge areas call the IPC commands
 * `plugin:window|*` (what `getCurrentWindow()` does in the official
 * API: `label` comes from
 * `__TAURI_INTERNALS__.metadata.currentWindow.label`) and the
 * `tauri://resize` listener goes through `plugin:event|listen` + `transformCallback`
 * (`core:event:default` already covers listen/unlisten). No
 * `is-maximized` event exists in tauri 2.13: state tracking listens to
 * `tauri://resize` then queries `plugin:window|is_maximized`.
 */

interface TauriInternals {
  invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  /** Registers an IPC-side callback and returns its numeric id. */
  transformCallback?: (callback: (response: unknown) => void, once?: boolean) => number;
  /** Removes a registered callback (`Channel.cleanupCallback`). */
  unregisterCallback?: (id: number) => void;
  metadata?: { currentWindow?: { label?: string } };
}

/**
 * Resize directions — EXACT serialized values of
 * `tauri_runtime::ResizeDirection` (passed as-is to
 * `plugin:window|start_resize_dragging`).
 */
export type ResizeDirection =
  | "East"
  | "North"
  | "NorthEast"
  | "NorthWest"
  | "South"
  | "SouthEast"
  | "SouthWest"
  | "West";

/** The Tauri invoker, or `null` outside the desktop WebView (browser). */
export function tauriInvoke():
  | ((cmd: string, args?: Record<string, unknown>) => Promise<unknown>)
  | null {
  const internals = (globalThis as { __TAURI_INTERNALS__?: TauriInternals })
    .__TAURI_INTERNALS__;
  const invoke = internals?.invoke;
  return typeof invoke === "function" ? invoke.bind(internals) : null;
}

/** `true` if the page runs in the desktop WebView. */
export function isTauriDesktop(): boolean {
  return tauriInvoke() !== null;
}

/**
 * The native folder-picker dialog. Resolves `null` when
 * the user cancels (the form field stays as-is); throws if
 * the command fails on the desktop side.
 */
export function pickDirectoryNative(title: string): Promise<string | null> {
  const invoke = tauriInvoke();
  if (!invoke) {
    return Promise.reject(new Error("not running in the Tauri WebView"));
  }
  return invoke("pick_directory", { title }).then((path) =>
    typeof path === "string" ? path : null,
  );
}

/**
 * The NATIVE CSV save (desktop only, SPEC-043). The UI only
 * crosses the IPC with the export path built by the button
 * (`/api/export/csv`, no query since SPEC-046) — NEVER an arbitrary
 * URL or a destination path: the desktop command validates the
 * path, builds the bytes (shared function of `nexus_api` —
 * identical to web, SPEC-005), opens the native save dialog
 * on the Rust side (CSV filter, timestamped default name) then writes the file.
 * Resolves the chosen path, or `null` if the user cancelled (clean no-op:
 * no file, no error). Rejects on failure (invalid
 * query, database, IO): the caller logs and displays the short
 * failure status.
 */
export function exportCsvSaveNative(query: string): Promise<string | null> {
  const invoke = tauriInvoke();
  if (!invoke) {
    return Promise.reject(new Error("not running in the Tauri WebView"));
  }
  return invoke("export_csv_save", { query }).then((path) =>
    typeof path === "string" ? path : null,
  );
}

/**
 * The label of the current Tauri window (`"main"` on the desktop side), or
 * `null` outside the WebView — this is what `getCurrentWindow().label` reads.
 */
export function windowLabel(): string | null {
  const internals = (globalThis as { __TAURI_INTERNALS__?: TauriInternals })
    .__TAURI_INTERNALS__;
  return internals?.metadata?.currentWindow?.label ?? null;
}

/** Command `plugin:window|<cmd>` with the current label prepended. */
function windowCommand(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<unknown> {
  const invoke = tauriInvoke();
  if (!invoke) {
    return Promise.reject(new Error("not running in the Tauri WebView"));
  }
  return invoke(`plugin:window|${cmd}`, { label: windowLabel(), ...args });
}

/** Minimises the window (`plugin:window|minimize`). */
export function windowMinimize(): Promise<void> {
  return windowCommand("minimize").then(() => undefined);
}

/** Toggles maximize/restore (`plugin:window|toggle_maximize`). */
export function windowToggleMaximize(): Promise<void> {
  return windowCommand("toggle_maximize").then(() => undefined);
}

/** Closes the window (`plugin:window|close`). */
export function windowClose(): Promise<void> {
  return windowCommand("close").then(() => undefined);
}

/** Is the window maximised? (`plugin:window|is_maximized`). */
export function windowIsMaximized(): Promise<boolean> {
  return windowCommand("is_maximized").then((value) => value === true);
}

/**
 * Starts a native resize from the given direction
 * (`plugin:window|start_resize_dragging` → `gtk_window_begin_resize_drag`)
 * — THE app fix for resize under Linux, where the undecorated
 * window no longer has any edge handle (tauri#16266).
 */
export function windowStartResizeDragging(
  direction: ResizeDirection,
): Promise<void> {
  return windowCommand("start_resize_dragging", { direction }).then(
    () => undefined,
  );
}

/**
 * Listens to `tauri://resize` (emitted for EVERY size/state change:
 * button, double-click, window-manager shortcut) and
 * returns the unsubscribe function. Targeted at THIS window
 * (`{kind: "Window", label}`) — the subscription goes through
 * `plugin:event|listen` + `transformCallback`, covered by
 * `core:event:default` (nothing to ask in a capability).
 */
export function windowListenResized(
  handler: () => void,
): Promise<() => void> {
  const internals = (globalThis as { __TAURI_INTERNALS__?: TauriInternals })
    .__TAURI_INTERNALS__;
  const invoke = tauriInvoke();
  const transform = internals?.transformCallback;
  if (!invoke || typeof transform !== "function") {
    return Promise.reject(new Error("not running in the Tauri WebView"));
  }
  const handlerId = transform(handler);
  return invoke("plugin:event|listen", {
    event: "tauri://resize",
    target: { kind: "Window", label: windowLabel() },
    handler: handlerId,
  }).then((eventId) => () => {
    void invoke("plugin:event|unlisten", {
      event: "tauri://resize",
      eventId,
    });
  });
}

/**
 * `true` if the WebView runs on macOS (UA) — used ONLY to set
 * `.desktop-macos` (content removals + no custom buttons: the
 * native lights stay there). A failed sniff degrades visibly but
 * without blocking (spec risks); visual check on a real Mac
 * mandatory before any macOS distribution.
 */
export function isMacOSDesktop(): boolean {
  return isTauriDesktop() && globalThis.navigator.userAgent.includes("Mac");
}

/**
 * A raw Tauri IPC channel (SPEC-054) — the exact equivalent of
 * `new Channel()` from the official API, serialized `"__CHANNEL__:<id>"`:
 * some plugin commands require it to broadcast their progress
 * (`plugin:updater|download`). The update button flow is of
 * INDETERMINATE progress (ring, contract 2): the channel
 * messages are received then ignored; `dispose` removes the callback (the same
 * `unregisterCallback` as the official `Channel` cleanup).
 */
export function tauriIpcChannel(): { payload: string; dispose(): void } {
  const internals = (globalThis as { __TAURI_INTERNALS__?: TauriInternals })
    .__TAURI_INTERNALS__;
  const transform = internals?.transformCallback;
  if (typeof transform !== "function") {
    throw new Error("not running in the Tauri WebView");
  }
  const id = transform(() => {});
  const unregister = internals?.unregisterCallback;
  return {
    payload: `__CHANNEL__:${id}`,
    dispose: () => {
      if (typeof unregister === "function") {
        unregister(id);
      }
    },
  };
}
