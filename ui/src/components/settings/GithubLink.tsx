import type { ComponentChildren } from "preact";
import { useState } from "preact/hooks";
import { isTauriDesktop, tauriInvoke } from "../../lib/tauri";

/**
 * SPEC-064 — a GitHub anchor of the pane / the creation modal, the SAME
 * component on both screens.
 *
 * - **web**: a bare anchor (`target="_blank"`, `rel="noreferrer"`) that
 *   navigates normally — no invoke, no `window.open`;
 * - **desktop**: the branch is chosen AT CLICK (`isTauriDesktop()`), never
 *   at render. The click is prevented and the URL crosses the IPC to the
 *   scoped bridge `open_github_page`, which validates it with
 *   `nexus_core::links::is_allowed_github_page` BEFORE any spawn. A
 *   refusal (rejected promise) is displayed NEXT TO the link
 *   (`role="alert"`) and the URL stays on screen — the bridge never lies.
 *
 * The link text is NOT this component's business: every caller passes
 * `displayUrl(href)` or a translated label without `github.com/`
 * (contract 2, locked by a test over the whole subtree).
 */
export default function GithubLink({
  href,
  class: className,
  children,
}: {
  href: string;
  class?: string;
  children: ComponentChildren;
}) {
  const [refusal, setRefusal] = useState<string | null>(null);

  const onClick = (event: MouseEvent): void => {
    if (!isTauriDesktop()) return;
    const invoke = tauriInvoke();
    if (!invoke) return;
    event.preventDefault();
    // A new click supersedes the previous refusal (never a stale alert
    // next to a link that now opens fine).
    setRefusal(null);
    invoke("open_github_page", { url: href }).catch((reason: unknown) => {
      setRefusal(reason instanceof Error ? reason.message : String(reason));
    });
  };

  return (
    <>
      <a
        href={href}
        target="_blank"
        rel="noreferrer"
        class={className}
        onClick={onClick}
      >
        {children}
      </a>
      {refusal !== null && (
        <span class="settings-link-error" role="alert">
          {refusal}
        </span>
      )}
    </>
  );
}
