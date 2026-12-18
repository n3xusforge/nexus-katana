import { useT, type TKey } from "../../i18n";
import type { ProjectInfo } from "../../lib/generated/ProjectInfo";

/**
 * Navigation column of the Settings page (SPEC-021): "Settings" caption
 * in small capitals (no heading level — the single `h1`
 * belongs to the active pane) and the entries, each a real
 * `<a href="/settings/<slug>">` intercepted by `preact-iso` — middle click,
 * new tab and copy link work without code. The active entry carries
 * `aria-current="page"`.
 *
 * Project counter: dot on the right of the Projects entry, red if
 * at least one project is in error. While loading, NO counter (there
 * is nothing to count — mockup 03).
 *
 * SPEC-044 — the `about` entry (last, after Advanced) opens the About
 * pane: that is where the identity line and the version live since
 * the footer removal.
 * SPEC-045 — the `language` entry is inserted BETWEEN `advanced` and `about`
 * (validated board).
 * SPEC-049 — the `import` entry (legacy import pane) is REMOVED:
 * final order projects, github, storage, advanced, language, about —
 * six entries (validated board 01: no trace of "Import").
 * SPEC-061 — each label lives in a `span.settings-nav-label`
 * (`settings.css`: nowrap + ellipsis + `min-width: 0`): a language
 * switch can never push an entry onto two lines — at worst the label
 * truncates INSIDE its row, whose height does not move. The Projects
 * counter stays OUTSIDE the span (separate slot, same row); the
 * caption is covered by `white-space: nowrap` on
 * `.settings-nav-caption`.
 */

export const SETTINGS_SECTIONS = [
  "projects",
  "github",
  "storage",
  "advanced",
  "language",
  "about",
] as const;

export type SettingsSection = (typeof SETTINGS_SECTIONS)[number];

const ENTRIES: Array<{ slug: SettingsSection; labelKey: TKey }> = [
  { slug: "projects", labelKey: "set.nav.projects" },
  { slug: "github", labelKey: "set.nav.github" },
  { slug: "storage", labelKey: "set.nav.storage" },
  { slug: "advanced", labelKey: "set.nav.advanced" },
  { slug: "language", labelKey: "set.nav.language" },
  { slug: "about", labelKey: "set.nav.about" },
];

interface SettingsNavProps {
  /** Slug of the rendered section (the URL's, already normalised). */
  active: SettingsSection;
  /** Projects (counter) — `null` while loading: no dot. */
  projects: ProjectInfo[] | null;
}

export default function SettingsNav({ active, projects }: SettingsNavProps) {
  const t = useT();
  const errorCount =
    projects?.filter((project) => project.status === "error").length ?? 0;
  return (
    <nav class="settings-nav" aria-label={t("set.title")}>
      <span class="settings-nav-caption">{t("set.title")}</span>
      {ENTRIES.map((entry) => {
        const href =
          entry.slug === "projects" ? "/settings" : `/settings/${entry.slug}`;
        return (
          <a
            key={entry.slug}
            href={href}
            aria-current={active === entry.slug ? "page" : undefined}
          >
            <span class="settings-nav-label">{t(entry.labelKey)}</span>
            {entry.slug === "projects" && projects !== null && (
              <span
                class={`settings-nav-count${errorCount > 0 ? " err" : ""}`}
              >
                {projects.length}
              </span>
            )}
          </a>
        );
      })}
    </nav>
  );
}
