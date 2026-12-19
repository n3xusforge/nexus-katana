import { useT } from "../../i18n";
import PaneHeader from "./PaneHeader";
import { displayUrl } from "../../lib/github-links";

/**
 * About pane (SPEC-044) — the static identity block that replaces
 * the removed footer's usefulness: app name, version, short
 * description, licence and links. It is where a user LOOKS FOR a
 * version (Settings › About, last entry of the nav).
 *
 * NO network call, no control: a consultation visit, same
 * posture as Advanced (read only). The version arrives as a PROP — the
 * pane never reads `__APP_VERSION__` itself: the build-injected one is
 * resolved by the route (fallback "0.0.0" if the `define` is missing,
 * SPEC-017) and the test locks the rendering with a hand-passed version
 * (pure function). The links are rendered STATICALLY (same URLs as
 * the README) and open in a tab. Texts in English like the rest of the
 * UI — translation followed with SPEC-045.
 */

// The `//` of the typographic signature: a bare `//` in a JSX child
// is interpreted as a comment (jsx-no-comment-text-nodes) — same
// gesture as the breadcrumb (AppShell, CRUMB_SEP).
const SLASH = "//";

/** App name — identical to the breadcrumb (SPEC-017). */
const APP_NAME = `Nexus ${SLASH} Katana`;

/** workspace repository — rendered statically (identical to the README). */
const REPO_URL = "https://github.com/n3xusforge/nexus-katana";

/** Link of a row: clickable label + discreet note (SPEC-045:
 *  the link label is the URL — excluded from the catalogue; the note arrives
 *  already translated). SPEC-064 contract 1: the label is DERIVED from
 *  the href (`displayUrl`), never recopied by hand. */
function AboutLink({ href, note }: { href: string; note: string }) {
  return (
    <>
      <a href={href} target="_blank" rel="noreferrer">
        {displayUrl(href)}
      </a>
      <span class="settings-about-note">{` — ${note}`}</span>
    </>
  );
}

export default function AboutPane({ version }: { version: string }) {
  const t = useT();
  return (
    <>
      <PaneHeader
        title={t("set.about.title")}
        sub={t("set.about.sub")}
      />
      <div class="settings-card settings-about">
        <p class="settings-about-name">
          <span class="settings-about-slash" aria-hidden="true">{SLASH}</span>
          <span class="settings-about-name-text"> {APP_NAME}</span>
        </p>
        <div class="settings-about-version">
          <span class="settings-about-version-badge">v{version}</span>
        </div>
        <p class="settings-about-desc">{t("set.about.desc")}</p>
        <dl class="settings-about-rows">
          <div class="settings-about-row">
            <dt>{t("set.about.licence")}</dt>
            <dd>{t("set.about.licenseValue")}</dd>
          </div>
          <div class="settings-about-row">
            <dt>{t("set.about.repository")}</dt>
            <dd>
              <AboutLink href={REPO_URL} note={t("set.about.noteNewTab")} />
            </dd>
          </div>
        </dl>
      </div>
    </>
  );
}
