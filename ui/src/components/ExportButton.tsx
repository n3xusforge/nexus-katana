import { useT } from "../i18n";
import { isTauriDesktop } from "../lib/tauri";
import { startNativeCsvExport } from "../lib/shell-state";

interface ExportButtonProps {
  label?: string;
}

export default function ExportButton(
  { label }: ExportButtonProps = {},
) {
  const t = useT();
  const exportLabel = label ?? t("shell.exportCsv");
  const handleClick = () => {
    // The export is THE summary (SPEC-046): one row per project, all
    // windows — the URL is BARE, no parameter anymore (the period and the
    // project no longer count; a parameter would be refused 400).
    const query = "/api/export/csv";
    if (isTauriDesktop()) {
      // Desktop: the NATIVE save (SPEC-043) — bytes built by the
      // shared function (identical to web), OS save dialog
      // on the Rust side, confirmation by bottom-right TOAST (SPEC-051: the
      // inline row is removed). Failure: console.error + error
      // toast; dialog cancellation: no notification.
      startNativeCsvExport(query);
    } else {
      // Web: browser tab — same bytes as the desktop save.
      globalThis.open(query, "_blank");
    }
  };

  return (
    <button type="button" class="export-btn" onClick={handleClick}>
      {exportLabel}
    </button>
  );
}
