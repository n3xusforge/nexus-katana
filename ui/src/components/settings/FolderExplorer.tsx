import { useSignal } from "@preact/signals";
import { useEffect, useRef } from "preact/hooks";
import { useT } from "../../i18n";
import { fetchDirListing } from "../../lib/api";
import type { DirListing } from "../../lib/generated/DirListing";
import { toFailure } from "../../lib/stores";

/**
 * Folder explorer IN the modal (SPEC-021, browser only):
 * clickable breadcrumb, ".." row at the top, folders only (case-insensitive
 * alphabetical sort — the server sorts), list of about
 * 8 scrollable rows, foot "Use this folder" (primary) + "Cancel".
 * It opens on the current value of the field if it exists, else on the
 * server's home folder (the server chooses the starting point).
 * `Escape` is consumed by the modal (allowClose): the explorer
 * closes, not the modal, and the focus returns to the Browse button.
 */

interface FolderExplorerProps {
  /** Current value of the path field (may not exist). */
  initialPath: string | null;
  /** "Use this folder": the current folder is adopted. */
  onUse: (path: string) => void;
  /** "Cancel" or `Escape`: the explorer closes. */
  onCancel: () => void;
}

/** A breadcrumb segment: label + clickable accumulated path. */
function crumbs(path: string): Array<{ label: string; path: string }> {
  const parts = path.split("/").filter((part) => part !== "");
  const list: Array<{ label: string; path: string }> = [
    { label: "/", path: "/" },
  ];
  let current = "";
  for (const part of parts) {
    current += `/${part}`;
    list.push({ label: part, path: current });
  }
  return list;
}

export default function FolderExplorer(
  { initialPath, onUse, onCancel }: FolderExplorerProps,
) {
  const t = useT();
  const listing = useSignal<DirListing | null>(null);
  const loading = useSignal(true);
  const failure = useSignal<string | null>(null);
  // Last folder entered (highlight of mockup 15).
  const entered = useSignal<string | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);

  const open = async (path?: string): Promise<void> => {
    loading.value = true;
    failure.value = null;
    try {
      listing.value = await fetchDirListing(path);
      entered.value = null;
    } catch (error) {
      failure.value = toFailure(error).message;
    } finally {
      loading.value = false;
    }
  };

  useEffect(() => {
    // Opens on the current value of the field IF it exists; otherwise (or
    // if it is refused by the server) on the server's home
    // folder — the starting point belongs to the server (SPEC-021).
    const start = async (): Promise<void> => {
      if (initialPath) {
        try {
          listing.value = await fetchDirListing(initialPath);
          loading.value = false;
          return;
        } catch {
          // value not found: fall back to the server default
        }
      }
      await open(undefined);
    };
    void start();
    rootRef.current?.focus();
  }, []);

  const view = listing.value;

  return (
    <div
      class="settings-explorer"
      ref={rootRef}
      tabIndex={-1}
      data-testid="folder-explorer"
    >
      <div class="settings-crumbs" aria-label={t("modal.explorerAria")}>
        {view
          ? crumbs(view.path).map((crumb, index) => (
            <span key={crumb.path}>
              {index > 0 && <span aria-hidden="true"> / </span>}
              <button
                type="button"
                class="settings-crumb"
                onClick={() => {
                  void open(crumb.path);
                }}
              >
                {crumb.label}
              </button>
            </span>
          ))
          : "…"}
      </div>
      <div class="settings-dirs">
        {loading.value
          ? (
            <div class="settings-drow" aria-hidden="true">
              <span class="settings-drow-label">…</span>
            </div>
          )
          : failure.value
          ? (
            <p class="settings-error" role="alert">
              <em class="settings-error">{failure.value}</em>
            </p>
          )
          : view && (
            <>
              {view.parent && (
                <button
                  type="button"
                  class="settings-drow"
                  onClick={() => {
                    void open(view.parent ?? undefined);
                  }}
                >
                  <span class="settings-drow-ico" aria-hidden="true">↑</span>
                  <span class="settings-drow-label">..</span>
                </button>
              )}
              {view.dirs.map((dir) => (
                <button
                  key={dir.path}
                  type="button"
                  class={`settings-drow${entered.value === dir.path ? " sel" : ""}`}
                  onClick={() => {
                    entered.value = dir.path;
                    void open(dir.path);
                  }}
                >
                  <span class="settings-drow-ico" aria-hidden="true">▸</span>
                  <span class="settings-drow-label">{dir.name}</span>
                </button>
              ))}
              {view.dirs.length === 0 && (
                <div class="settings-drow">
                  <span class="settings-drow-label">
                    {t("modal.explorerNoSubfolder")}
                  </span>
                </div>
              )}
            </>
          )}
      </div>
      <div class="settings-efoot">
        <button type="button" class="settings-btn ghost" onClick={onCancel}>
          {t("common.cancel")}
        </button>
        <button
          type="button"
          class="settings-btn primary"
          disabled={!view || loading.value}
          onClick={() => {
            if (view) onUse(view.path);
          }}
        >
          {t("modal.useThisFolder")}
        </button>
      </div>
    </div>
  );
}
