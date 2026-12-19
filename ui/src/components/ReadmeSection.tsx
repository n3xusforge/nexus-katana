import { useT } from "../i18n";

// Discreet trigger (specs/FIX-2_readme-discreet-trigger.md): a pill button
// "README.md" that dispatches `readme:open`. The modal lives in
// READMEViewer (mounted once per page) — this component does not render a modal.
export default function ReadmeSection(
  { projectId }: { projectId: string },
) {
  const t = useT();
  function openReadme() {
    globalThis.dispatchEvent(
      new CustomEvent("readme:open", { detail: { projectId } }),
    );
  }

  return (
    <button
      type="button"
      class="readme-trigger"
      onClick={openReadme}
      title={t("dash.readmeBtnTitle")}
      aria-label={t("dash.readmeBtnTitle")}
    >
      <span class="readme-trigger-icon" aria-hidden="true">📄</span>
      README.md
    </button>
  );
}
