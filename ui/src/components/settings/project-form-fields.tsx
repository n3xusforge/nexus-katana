import { useT } from "../../i18n";
import {
  suggestedName,
  validateProjectForm,
  type ProjectFormErrors,
} from "../../lib/project-forms";

/**
 * Shared fields of the project form (creation + edition modals,
 * SPEC-021) — same controls, same errors as SPEC-020, layout
 * adapted to the mockups: the PATH field belongs to the modal composing it
 * (Browse… in creation, read-only displayed in edition), the
 * short labels come from mockups 04/06.
 */

export interface ProjectFormState {
  path: string;
  name: string;
  color: string;
  testsGlobs: string;
  blacklist: string;
  roadmapGlobs: string;
}

/** The blank state of the form (creation). */
export const EMPTY_PROJECT_STATE: ProjectFormState = {
  path: "",
  name: "",
  color: "",
  testsGlobs: "",
  blacklist: "",
  roadmapGlobs: "",
};

/**
 * The three globs fields (tests, roadmap, blacklist) — the content of
 * "More options" (mockup 04) and of the bottom grid in edition
 * (mockup 06). Errors under each concerned field.
 */
export function GlobsFields(
  { state, errors, disabled }: {
    state: ProjectFormState;
    errors: ProjectFormErrors;
    disabled: boolean;
  },
) {
  const t = useT();
  return (
    <>
      <label class="settings-field">
        <span>{t("form.testsGlobs")}</span>
        <input
          class="filter-input"
          type="text"
          spellcheck={false}
          placeholder="tests/**, **/*.test.ts"
          value={state.testsGlobs}
          disabled={disabled}
          onInput={(e) => {
            state.testsGlobs = e.currentTarget.value;
          }}
        />
        {errors.testsGlobs && <em class="settings-error">{errors.testsGlobs}</em>}
      </label>
      <label class="settings-field">
        <span>{t("form.roadmapGlobs")}</span>
        <input
          class="filter-input"
          type="text"
          spellcheck={false}
          placeholder="docs/ROADMAP.md"
          value={state.roadmapGlobs}
          disabled={disabled}
          onInput={(e) => {
            state.roadmapGlobs = e.currentTarget.value;
          }}
        />
        {errors.roadmapGlobs && <em class="settings-error">{errors.roadmapGlobs}</em>}
      </label>
      <label class="settings-field">
        <span>{t("form.blacklist")}</span>
        <input
          class="filter-input"
          type="text"
          spellcheck={false}
          placeholder="dist/**, vendor/**"
          value={state.blacklist}
          disabled={disabled}
          onInput={(e) => {
            state.blacklist = e.currentTarget.value;
          }}
        />
        {errors.blacklist && <em class="settings-error">{errors.blacklist}</em>}
      </label>
    </>
  );
}

/**
 * The colour field — edition only ("Dot colour — optional",
 * mockup 06; the colour is only editable on an existing project,
 * legacy import included).
 */
export function ColorField(
  { state, disabled }: { state: ProjectFormState; disabled: boolean },
) {
  const t = useT();
  return (
    <label class="settings-field">
      <span>{t("modal.colorOptional")}</span>
      <input
        class="filter-input"
        type="text"
        placeholder="#a78bfa"
        value={state.color}
        disabled={disabled}
        onInput={(e) => {
          state.color = e.currentTarget.value;
        }}
      />
    </label>
  );
}

/**
 * The name field — suggestion of the basename as long as the user has not
 * typed their own name (placeholder = suggestion, SPEC-021).
 */
export function NameField(
  { state, label, placeholder, disabled, onInput }: {
    state: ProjectFormState;
    label: string;
    placeholder?: string;
    disabled: boolean;
    onInput: (value: string) => void;
  },
) {
  return (
    <label class="settings-field">
      <span>{label}</span>
      <input
        class="filter-input"
        type="text"
        placeholder={placeholder ?? (suggestedName(state.path) || "my-repo")}
        value={state.name}
        disabled={disabled}
        onInput={(e) => onInput(e.currentTarget.value)}
      />
    </label>
  );
}

export function formErrors(
  state: ProjectFormState,
): ProjectFormErrors {
  return validateProjectForm(
    state.path,
    state.name,
    state.testsGlobs,
    state.blacklist,
    state.roadmapGlobs,
  );
}
