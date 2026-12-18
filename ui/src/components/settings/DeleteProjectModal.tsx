import { useSignal } from "@preact/signals";
import { useT } from "../../i18n";
import { useModalDialog } from "./use-modal";
import { deleteProject, type ApiFailure } from "../../lib/api";
import { loadProjects, toFailure } from "../../lib/stores";
import type { ProjectInfo } from "../../lib/generated/ProjectInfo";

/**
 * Deletion of a project (DELETE /api/projects/:id) — confirmation quoting
 * the name (mockup 07: two buttons, the destructive one labelled with the name;
 * NO name typing required). Behaviour unchanged since SPEC-007;
 * only the modal dressing (Escape, background click, focus
 * restoration) is added by SPEC-021.
 */
export default function DeleteProjectModal(
  { project, onClose }: { project: ProjectInfo; onClose: () => void },
) {
  const failure = useSignal<ApiFailure | null>(null);
  const busy = useSignal(false);

  const t = useT();
  const { overlayRef } = useModalDialog(onClose);

  const confirm = async (): Promise<void> => {
    busy.value = true;
    failure.value = null;
    try {
      await deleteProject(project.id);
      await loadProjects();
      onClose();
    } catch (error) {
      failure.value = toFailure(error);
      busy.value = false;
    }
  };

  return (
    <div
      class="settings-modal-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={t("modal.deleteTitle")}
      ref={overlayRef}
      onClick={onClose}
    >
      <div
        class="settings-modal settings-modal-narrow"
        onClick={(e) => {
          e.stopPropagation();
        }}
      >
        <div class="settings-modal-header">
          <strong>{t("modal.deleteTitle")}</strong>
          <button type="button" class="settings-close" onClick={onClose}>
            ✕
          </button>
        </div>
        <div class="settings-modal-body">
          <p>
            {t("modal.deleteBody1")}
            <strong>{project.name}</strong>
            {t("modal.deleteBody2")}
          </p>
          {failure.value && (
            <p class="settings-error-banner" role="alert">
              <code class="mono">{failure.value.code}</code>: {failure.value.message}
            </p>
          )}
        </div>
        <div class="settings-modal-foot">
          <button
            type="button"
            class="settings-btn ghost"
            data-autofocus
            onClick={onClose}
          >
            {t("common.cancel")}
          </button>
          <button
            type="button"
            class="settings-btn danger"
            disabled={busy.value}
            onClick={() => {
              void confirm();
            }}
          >
            {busy.value
              ? t("common.deleting")
              : t("modal.deleteNamed", { name: project.name })}
          </button>
        </div>
      </div>
    </div>
  );
}
