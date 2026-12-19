import { useSignal } from "@preact/signals";
import { useEffect } from "preact/hooks";
import { useT } from "../../i18n";
import PaneHeader from "./PaneHeader";
import { SkLine } from "../Skeleton";
import {
  deleteStorageMirror,
  fetchStorage,
  purgeStorageOrphans,
  type ApiFailure,
  type StorageView,
} from "../../lib/api";
import { settingsData, toFailure } from "../../lib/stores";

/**
 * Storage pane (SPEC-021) — totals and quota gauge at the top (quota
 * `mirror_quota_mb` read via `GET /api/settings`, gauge = totalBytes /
 * quota), "Purge orphans" secondary aligned to the right of the header, mirror
 * table (columns unchanged) with per-row deletion. Empty state:
 * ONE row in the table, never a separate pane.
 */

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1_048_576) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / 1_048_576).toFixed(1)} MiB`;
}

/** The quota in MB set in the database (server default 2048), else 0 (no gauge). */
function quotaMb(): number {
  const value = settingsData.value?.values["mirror_quota_mb"];
  return typeof value === "number" && value > 0 ? value : 0;
}

export default function StoragePane() {
  const t = useT();
  const storage = useSignal<StorageView | null>(null);
  const failure = useSignal<ApiFailure | null>(null);
  const busy = useSignal(false);
  const purging = useSignal(false);
  const lastPurge = useSignal<{ tmp: number; mirrors: number; freed: number } | null>(
    null,
  );

  const reload = async (): Promise<void> => {
    try {
      storage.value = await fetchStorage();
    } catch (error) {
      failure.value = toFailure(error);
    }
  };

  useEffect(() => {
    void reload();
  }, []);

  const removeMirror = async (owner: string, repo: string): Promise<void> => {
    busy.value = true;
    failure.value = null;
    try {
      await deleteStorageMirror(owner, repo);
      await reload();
    } catch (error) {
      failure.value = toFailure(error);
    } finally {
      busy.value = false;
    }
  };

  const purge = async (): Promise<void> => {
    purging.value = true;
    failure.value = null;
    try {
      const report = await purgeStorageOrphans();
      lastPurge.value = {
        tmp: report.removedTmp,
        mirrors: report.removedMirrors,
        freed: report.freedBytes,
      };
      await reload();
    } catch (error) {
      failure.value = toFailure(error);
    } finally {
      purging.value = false;
    }
  };

  const view = storage.value;
  const quota = quotaMb();
  const quotaBytes = quota * 1_048_576;
  const usedRatio = view && quotaBytes > 0
    ? Math.min(100, Math.round((view.totalBytes / quotaBytes) * 100))
    : 0;

  return (
    <>
      <PaneHeader
        title={t("set.storage.title")}
        sub={t("set.storage.sub")}
        actions={
          <button
            type="button"
            class="settings-btn"
            disabled={purging.value || !view}
            onClick={() => {
              void purge();
            }}
          >
            {purging.value ? t("set.storage.purging") : t("set.storage.purge")}
          </button>
        }
      />

      <div class="settings-tot">
        <span class="settings-tot-big">
          {view
            ? t("set.storage.usedTotal", { size: formatBytes(view.totalBytes) })
            : "…"}
        </span>
        <span class="settings-hint settings-tot-meta">
          {view
            ? (view.mirrors.length === 1
              ? t("set.storage.mirrorsMetaOne", {
                n: view.mirrors.length,
                quota: quota > 0
                  ? quota.toLocaleString("en-US").replace(",", " ")
                  : "?",
              })
              : t("set.storage.mirrorsMetaMany", {
                n: view.mirrors.length,
                quota: quota > 0
                  ? quota.toLocaleString("en-US").replace(",", " ")
                  : "?",
              }))
            : "…"}
        </span>      </div>
      <div
        class="settings-gauge"
        role="img"
        aria-label={t("set.storage.gaugeAria", {
          used: view ? formatBytes(view.totalBytes) : "…",
          quota,
        })}
      >
        <span style={{ width: `${usedRatio}%` }} />
      </div>
      {/* SPEC-023 (mockup 07): the meta row under the gauge renders
          activeScans / tmpBytes / tmpEntries — the DTO already carried them,
          nothing displayed them. The screen that proves there is no more ghost
          run: full glyph during a scan, empty ring after. */}
      <p class="settings-hint settings-storage-scan-meta" role="status">
        {view && (view.activeScans > 0 || view.tmpEntries > 0) ? (
          <>
            <span class="scan-meta-dot active" aria-hidden="true" />
            <strong>
              {view.activeScans === 1
                ? t("set.storage.scansRunningOne", { n: view.activeScans })
                : t("set.storage.scansRunningMany", { n: view.activeScans })}
            </strong>
            {t("set.storage.tmpPrefix")}
            <strong>{formatBytes(view.tmpBytes)}</strong> (
            {view.tmpEntries === 1
              ? t("set.storage.tmpDirsOne", { n: view.tmpEntries })
              : t("set.storage.tmpDirsMany", { n: view.tmpEntries })}
            )
          </>
        ) : (
          <>
            <span class="scan-meta-dot idle" aria-hidden="true" />
            <strong>
              {t("set.storage.scansRunningMany", { n: 0 })}
            </strong>
            {t("set.storage.tmpPrefix")}
            <strong>{t("set.storage.tmpEmptyWord")}</strong>
            {t("set.storage.tmpEmptyTail")}
          </>
        )}
      </p>
      <p class="settings-hint">
        {t("set.storage.quotaHint1")}
        <code class="mono">mirror_quota_mb</code>
        {t("set.storage.quotaHint2")}
      </p>

      {failure.value && (
        <p class="settings-error-banner" role="alert">
          <code class="mono">{failure.value.code}</code>: {failure.value.message}
        </p>
      )}
      {lastPurge.value && (
        <p class="settings-hint">
          {t("set.storage.purgeReport", {
            tmp: lastPurge.value.tmp,
            mirrors: lastPurge.value.mirrors,
            freed: formatBytes(lastPurge.value.freed),
          })}
        </p>
      )}
      <p class="settings-hint">
        {t("set.storage.ephemeral1")}
        <code class="mono">tmp/</code>
        {t("set.storage.ephemeral2")}
      </p>

      <div class="table-wrapper">
        <table>
          <thead>
            <tr>
              <th>{t("set.storage.headMirror")}</th>
              <th>{t("set.storage.headPath")}</th>
              <th>{t("set.storage.headSize")}</th>
              <th>{t("set.storage.headLastFetch")}</th>
              <th>{t("set.storage.headUsedBy")}</th>
              <th>{t("set.storage.headActions")}</th>
            </tr>
          </thead>
          <tbody>
            {!view
              ? (
                <tr aria-hidden="true">
                  <td colSpan={6}>
                    <SkLine />
                  </td>
                </tr>
              )
              : view.mirrors.length === 0
              ? (
                <tr>
                  <td colSpan={6}>
                    <span class="no-data">{t("set.storage.noMirrors")}</span>
                  </td>
                </tr>
              )
              : view.mirrors.map((mirror) => (
                <tr key={`${mirror.owner}/${mirror.repo}`}>
                  <td class="mono">{mirror.owner}/{mirror.repo}</td>
                  <td class="mono">{mirror.path}</td>
                  <td class="mono">{formatBytes(mirror.bytes)}</td>
                  <td class="mono">
                    {mirror.lastFetchAt > 0
                      ? new Date(mirror.lastFetchAt * 1000).toISOString()
                      : "—"}
                  </td>
                  <td class="mono">
                    {mirror.projectIds.length > 0
                      ? mirror.projectIds.join(", ")
                      : "— (orphan)"}
                  </td>
                  <td>
                    <button
                      type="button"
                      class="settings-btn danger"
                      disabled={busy.value}
                      onClick={() => {
                        void removeMirror(mirror.owner, mirror.repo);
                      }}
                    >
                      {t("common.delete")}
                    </button>
                  </td>
                </tr>
              ))}
          </tbody>
        </table>
      </div>
    </>
  );
}
