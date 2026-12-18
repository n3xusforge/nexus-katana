import { isTauriDesktop, windowStartResizeDragging } from "../lib/tauri";
import type { ResizeDirection } from "../lib/tauri";
import { useWindowMaximized } from "./WindowControls";

/** The 8 directions, exact values of `tauri_runtime::ResizeDirection`. */
const DIRECTIONS: ResizeDirection[] = [
  "North",
  "NorthEast",
  "East",
  "SouthEast",
  "South",
  "SouthWest",
  "West",
  "NorthWest",
];

/**
 * The 8 invisible resize areas (SPEC-028, contract 5):
 * with `decorations(false)`, a GTK/WebKitGTK window has NO
 * edge handle left (tauri#16266 open) — without these areas the window can
 * no longer be resized at all under Linux. Edges 5px, corners 14px (a
 * 5px corner is nearly unreachable with the mouse — enforceable
 * amendment from the board review); the geometry and the `*-resize`
 * cursors live in `layout.css`, the area → direction mapping is 1:1 via
 * `data-dir`. Mounted ONLY under Tauri, NEVER under macOS nor on web;
 * inert when the window is maximised (like the native).
 */
export default function WindowEdges() {
  const maximized = useWindowMaximized();
  if (!isTauriDesktop()) return null;
  return (
    <div
      class="window-edges"
      aria-hidden="true"
      data-inert={maximized ? "true" : "false"}
    >
      {DIRECTIONS.map((direction) => (
        <div
          key={direction}
          class="window-edge"
          data-dir={direction}
          onMouseDown={(event) => {
            if (maximized) return;
            event.preventDefault();
            void windowStartResizeDragging(direction);
          }}
        />
      ))}
    </div>
  );
}
