import { useSignal } from "@preact/signals";
import { useEffect } from "preact/hooks";
import { useLocation } from "preact-iso";
import { useT } from "../i18n";
import AppShell from "../components/AppShell";
import ErrorBanner from "../components/ErrorBanner";
import SettingsNav, {
  SETTINGS_SECTIONS,
  type SettingsSection,
} from "../components/settings/SettingsNav";
import ProjectsPane from "../components/settings/ProjectsPane";
import GithubPane from "../components/settings/GithubPane";
import StoragePane from "../components/settings/StoragePane";
import AdvancedPane from "../components/settings/AdvancedPane";
import LanguagePane from "../components/settings/LanguagePane";
import AboutPane from "../components/settings/AboutPane";
import AddProjectModal from "../components/settings/AddProjectModal";
import EditProjectModal from "../components/settings/EditProjectModal";
import DeleteProjectModal from "../components/settings/DeleteProjectModal";
import {
  loadProjects,
  loadSettings,
  projectsData,
  projectsError,
  projectsLoading,
  settingsData,
  settingsError,
  settingsLoading,
} from "../lib/stores";
import type { ProjectInfo } from "../lib/generated/ProjectInfo";

// Version displayed by the About pane: injected at build time by Vite (`define`
// `__APP_VERSION__` in vite.config.ts — since SPEC-044, single source:
// [workspace.package].version of the root Cargo.toml). The fallback keeps a
// clean text if the constant is missing (build without the define, SPEC-017).
// Resolved HERE and passed as a PROP: the pane stays a testable pure function.
const APP_VERSION =
  typeof __APP_VERSION__ === "undefined" ? "0.0.0" : __APP_VERSION__;

/**
 * "/settings" and "/settings/:section" routes (SPEC-021) — the Settings
 * page in side navigation: two columns, a SINGLE section
 * rendered at a time, the state in the URL.
 *
 * - `/settings` = `projects` (the default view: Settings is opened to
 *   see one's projects);
 * - an unknown slug (`/settings/foo`) displays Projects AND normalises the URL
 *   to `/settings` via `history.replaceState` (preact-iso's
 *   `route(url, true)`) — no extra history entry, no 404 screen;
 * - navigation is real links (`<a href>` intercepted by
 *   preact-iso): middle click, new tab and copy link work
 *   without code, without a reload nor `location.href`;
 * - the modals (creation, edition, deletion) live at the route
 *   level: the current section stays rendered behind.
 *
 * NB: SPEC-020 (stacked panes, page header) is REPLACED — same
 * validations, same endpoints, same validation texts; the hierarchy
 * changes, not the server contract. Three additive API additions
 * (`lastScannedAt`, `GET /api/github/repos`, `GET /api/fs/list`),
 * described in the spec.
 */
export default function SettingsRoute(
  { section }: { section?: string },
) {
  const t = useT();
  const adding = useSignal(false);
  const editing = useSignal<ProjectInfo | null>(null);
  const deleting = useSignal<ProjectInfo | null>(null);
  // preact-iso programmatic navigation: `route(url, true)` does a
  // history.replaceState — the section switch reloads nothing and
  // the unknown slug is normalised WITHOUT an extra history entry.
  const { route } = useLocation();

  // Effective section: the URL parameter, fallen back to `projects`. An
  // unknown slug renders Projects THEN normalises the URL (effect, replaceState —
  // no extra history entry: Back returns to the previous page).
  const requested = section ?? "projects";
  const active: SettingsSection = (
    SETTINGS_SECTIONS as readonly string[]
  ).includes(requested)
    ? (requested as SettingsSection)
    : "projects";
  useEffect(() => {
    if (requested !== active) route("/settings", true);
  }, [requested, active]);

  useEffect(() => {
    // SPEC-045: the title goes through the catalogue — the effect re-runs
    // on language change.
    document.title = t("titles.settings");
    void loadProjects();
    void loadSettings();
  }, [t]);

  const projects = projectsData.value ?? [];
  const loading =
    (projectsLoading.value && projectsData.value === null) ||
    (settingsLoading.value && settingsData.value === null);
  const error = projectsError.value ?? settingsError.value;
  const settings = settingsData.value;

  return (
    <AppShell variant="detail" crumb={t("set.title")}>
      <div class="settings-layout">
        <SettingsNav active={active} projects={projectsLoading.value ? null : projectsData.value} />
        <section
          class="settings-pane"
          aria-label={t("set.ariaPane", { section: active })}
        >
          <div class="settings-pane-inner">
            {error && (
              <ErrorBanner
                error={error}
                message={t("err.unableSettings")}
                suffix={projects.length > 0
                  ? t("common.lastKnown")
                  : undefined}
                onRetry={() => {
                  void loadProjects();
                  void loadSettings();
                }}
              />
            )}

            {active === "projects" && (
              <ProjectsPane
                projects={projects}
                loading={loading}
                onAdd={() => {
                  adding.value = true;
                }}
                onEdit={(project) => {
                  editing.value = project;
                }}
                onDelete={(project) => {
                  deleting.value = project;
                }}
              />
            )}
            {active === "github" && <GithubPane />}
            {active === "storage" && <StoragePane />}
            {active === "advanced" && <AdvancedPane settings={settings} />}
            {active === "language" && <LanguagePane />}
            {active === "about" && <AboutPane version={APP_VERSION} />}
          </div>
        </section>
      </div>

      {adding.value && (
        <AddProjectModal
          onClose={() => {
            adding.value = false;
          }}
        />
      )}
      {editing.value && (
        <EditProjectModal
          project={editing.value}
          onClose={() => {
            editing.value = null;
          }}
        />
      )}
      {deleting.value && (
        <DeleteProjectModal
          project={deleting.value}
          onClose={() => {
            deleting.value = null;
          }}
        />
      )}
    </AppShell>
  );
}
