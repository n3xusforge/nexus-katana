import { useT } from "../../i18n";
import PaneHeader from "./PaneHeader";
import { SkLine } from "../Skeleton";
import type { Settings } from "../../lib/generated/Settings";

/**
 * Advanced pane (SPEC-021) — the `Key`/`Value` table of the effective
 * settings (GET /api/settings, SPEC-005), ALONE in its pane: the
 * `<details>` of SPEC-020 disappears, the section is an occasional
 * navigation visit. No control (read only): the values are
 * changed in the config, not by clicking. Content unchanged (sorted keys,
 * JSON values in monospace), loading skeleton kept.
 */
export default function AdvancedPane(
  { settings }: { settings: Settings | null },
) {
  const t = useT();
  return (
    <>
      <PaneHeader
        title={t("set.advanced.title")}
        sub={t("set.advanced.sub")}
      />
      <div class="table-wrapper">
        <table>
          <thead>
            <tr>
              <th>{t("set.advanced.headKey")}</th>
              <th>{t("set.advanced.headValue")}</th>
            </tr>
          </thead>
          <tbody>
            {settings
              ? Object.keys(settings.values).map((key) => (
                <tr key={key}>
                  <td class="mono">{key}</td>
                  <td class="mono">{JSON.stringify(settings.values[key])}</td>
                </tr>
              ))
              : Array.from({ length: 3 }, (_, i) => (
                <tr key={i} aria-hidden="true">
                  <td colSpan={2}>
                    <SkLine />
                  </td>
                </tr>
              ))}
          </tbody>
        </table>
      </div>
      <p class="settings-hint">{t("set.advanced.hint")}</p>
    </>
  );
}
