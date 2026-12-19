import { useSignal } from "@preact/signals";
import { useT } from "../../i18n";
import {
  ColorField,
  GlobsFields,
  NameField,
  formErrors,
  type ProjectFormState,
} from "./project-form-fields";
import { useModalDialog } from "./use-modal";
import {
  updateProject,
  type ApiFailure,
  type PatchProjectBody,
} from "../../lib/api";
import {
  parseGlobs,
  type ProjectFormErrors,
} from "../../lib/project-forms";
import { loadProjects, toFailure } from "../../lib/stores";
import type { ProjectInfo } from "../../lib/generated/ProjectInfo";

/**
 * Edition of a project (PATCH /api/projects/:id) — the shared form in a
 * modal (SPEC-021, mockup 06): path in read-only (displayed in
 * the body header — the server does not accept it on PATCH), name,
 * "Dot colour — optional" (colour extended to imported projects), globs,
 * offline copy ONLY for a GitHub source (SPEC-014). Same
 * fields, same validations, same texts. The timezone is not editable
 * (the server does not expose it on PATCH) — it has never been in
 * this modal.
 */
export default function EditProjectModal(
  { project, onClose }: { project: ProjectInfo; onClose: () => void },
) {
  const state = useSignal<ProjectFormState>({
    path: project.path,
    name: project.name,
    color: project.color ?? "",
    testsGlobs: project.testsGlobs.join(", "),
    blacklist: project.blacklist.join(", "),
    roadmapGlobs: project.roadmapGlobs.join(", "),
  });
  const errors = useSignal<ProjectFormErrors>({});
  const failure = useSignal<ApiFailure | null>(null);
  const busy = useSignal(false);
  // SPEC-014: opt-in persistence (GitHub sources only). false → the
  // local copy is deleted immediately (server).
  const keepOffline = useSignal(project.source.kind === "github" && project.keepOffline);

  const t = useT();
  const { overlayRef } = useModalDialog(onClose);

  const submit = async (): Promise<void> => {
    failure.value = null;
    const found = formErrors(state.value);
    // Edition: the path does not move — path errors are ignored.
    const { path: _path, ...fieldErrors } = found;
    errors.value = fieldErrors;
    if (Object.keys(fieldErrors).length > 0) return;
    busy.value = true;
    try {
      const patch: PatchProjectBody = {
        name: state.value.name.trim(),
        blacklist: parseGlobs(state.value.blacklist),
        testsGlobs: parseGlobs(state.value.testsGlobs),
        roadmapGlobs: parseGlobs(state.value.roadmapGlobs),
      };
      const color = state.value.color.trim();
      patch.color = color.length > 0 ? color : null;
      if (project.source.kind === "github") {
        patch.keepOffline = keepOffline.value;
      }
      await updateProject(project.id, patch);
      await loadProjects();
      onClose();
    } catch (error) {
      failure.value = toFailure(error);
    } finally {
      busy.value = false;
    }
  };

  return (
    <div
      class="settings-modal-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={t("modal.editTitle")}
      ref={overlayRef}
      onClick={onClose}
    >
      <div
        class="settings-modal"
        onClick={(e) => {
          e.stopPropagation();
        }}
      >
        <div class="settings-modal-header">
          <strong>{t("modal.editTitle")}</strong>
          <button type="button" class="settings-close" onClick={onClose}>
            ✕
          </button>
        </div>
        <div class="settings-modal-body">
          <p class="settings-hint">
            <code class="mono">{project.path}</code>
            {t("modal.editPathFixed")}
          </p>
          <p class="settings-hint">{t("modal.editSameForm")}</p>
          {failure.value && (
            <p class="settings-error-banner" role="alert">
              <code class="mono">{failure.value.code}</code>: {failure.value.message}
            </p>
          )}
          <div class="settings-grid-2">
            <NameField
              state={state.value}
              label={t("modal.fieldName")}
              disabled={busy.value}
              onInput={(value) => {
                state.value = { ...state.value, name: value };
              }}
            />
            <ColorField
              state={state.value}
              disabled={busy.value}
            />
          </div>
          <div class="settings-grid-3">
            <GlobsFields
              state={state.value}
              errors={errors.value}
              disabled={busy.value}
            />
          </div>
          {project.source.kind === "github" && (
            <label class="settings-field settings-field-inline">
              <input
                type="checkbox"
                checked={keepOffline.value}
                disabled={busy.value}
                onChange={(e) => {
                  keepOffline.value = e.currentTarget.checked;
                }}
              />
              <span>{t("modal.keepOfflineEdit")}</span>
            </label>
          )}
        </div>
        <div class="settings-modal-foot">
          <button type="button" class="settings-btn ghost" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button
            type="button"
            class="settings-btn primary"
            disabled={busy.value}
            onClick={() => {
              void submit();
            }}
          >
            {busy.value ? t("common.saving") : t("common.save")}
          </button>
        </div>
      </div>
    </div>
  );
}
