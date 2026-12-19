import type { VNode } from "preact";

/**
 * Header of the active pane (SPEC-021): the page's single `h1` — the section
 * name —, the discreet description and, on the right, the pane's action
 * (at most one primary: New project, Connect GitHub; the purge
 * stays secondary). Replaces the SPEC-020 page header, removed.
 *
 * `subTitle` (SPEC-062, optional): the full text put in `title` when
 * the sub lives in a clamped 2-line slot (the Language pane). Only
 * LanguagePane passes it — the other panes render exactly as before.
 */
export default function PaneHeader(
  { title, sub, subTitle, actions }: {
    title: string;
    sub: string;
    /** Full sub text put in `title` when the sub is clamped (SPEC-062). */
    subTitle?: string;
    /** Action(s) aligned to the right of the header. */
    actions?: VNode;
  },
) {
  return (
    <div class="settings-pane-head">
      <div class="settings-pane-head-text">
        <h1 class="settings-pane-title">{title}</h1>
        <p class="settings-pane-sub" title={subTitle}>{sub}</p>
      </div>
      {actions && <div class="settings-pane-head-actions">{actions}</div>}
    </div>
  );
}
