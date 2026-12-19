import { useT, LANGUAGES, lang, setLanguage, type Lang } from "../../i18n";
import PaneHeader from "./PaneHeader";

/**
 * Language pane (SPEC-045, validated board) — the interface language
 * setting: a native dark select (SPEC-027 pattern, shared
 * rule in components.css) offering the FIVE languages with
 * ENDOGENOUS labels (English, Français, Deutsch, Español, Italiano —
 * each language names itself in its own writing, never translated),
 * **applied immediately** (the select writes to the persisted signal
 * `dr.lang`; the Preact context re-renders the UI without an Apply button, without
 * a reload, without URL movement), **persisted locally**
 * (localStorage, `persistedSignal` pattern, `dr.*` family).
 *
 * Default on first launch: the browser language if supported,
 * English otherwise (`detectLanguage`, tested). Desktop: the setting lives
 * in the webview's localStorage — no IPC, no server setting.
 * The Advanced pane (read only) is not touched.
 *
 * The help text states the available languages and the DE/ES/IT mention
 * "initial translations to be reviewed": corrections are
 * catalogue data, never code. No network call. DOM per the
 * board: PaneHeader, field (span + select), help text — no
 * card around it (validated board).
 *
 * SPEC-062 — the language switch screen does not move: this pane is
 * the ONLY one displayed at the moment of a language switch, so its
 * geometry is locked across locales BY CONSTRUCTION — the sub and the
 * help live in a 2-line slot sized in em (`settings.css`: the
 * `.settings-language` scope wraps the whole pane so no shared rule is
 * touched), at worst the text truncates IN its slot and the full text
 * stays in `title` (sub via PaneHeader's `subTitle`, help below); the
 * field's label is a guaranteed single line; the select is already
 * stable by construction (width 100%, max-width 30rem). The other
 * panes keep their content-driven height (static rendering per
 * locale — out of this contract).
 */
export default function LanguagePane() {
  const t = useT();
  const current = lang.value;
  return (
    <div class="settings-language">
      <PaneHeader
        title={t("set.language.title")}
        sub={t("set.language.sub")}
        subTitle={t("set.language.sub")}
      />
      <div class="settings-field">
        <span>{t("set.language.field")}</span>
        <select
          class="settings-lang-select"
          aria-label={t("set.language.fieldAria")}
          value={current}
          onChange={(e) => setLanguage(e.currentTarget.value as Lang)}
        >
          {LANGUAGES.map((language) => (
            <option key={language.code} value={language.code}>
              {language.label}
            </option>
          ))}
        </select>
      </div>
      <p class="settings-hint" title={t("set.language.help")}>
        {t("set.language.help")}
      </p>
    </div>
  );
}
