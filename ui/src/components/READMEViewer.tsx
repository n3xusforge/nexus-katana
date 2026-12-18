import { useSignal } from "@preact/signals";
import { useEffect, useRef } from "preact/hooks";
import { useT } from "../i18n";
import { ApiError, fetchDoc, networkFailure, type ApiFailure } from "../lib/api";
import { resolveDocPath } from "../lib/doc-path";
import { renderMarkdown } from "../lib/markdown";

/**
 * Document reading modal (README.md and navigation between files).
 * SPA scope: the API returns the markdown SOURCE (`ProjectDoc.content`),
 * HTML rendering is done client-side by the same pipeline as the old app
 * (lib/markdown.ts) — identical rendering. The modal carries all the logic
 * (fetch, ←/→ navigation, breadcrumb, focus trap, Escape) and opens on a
 * DOM event `readme:open` (detail.projectId). Mounted ONCE per page;
 * the triggers (pill button of the detail page, 📝 of the table) just
 * dispatch the event.
 */
export default function READMEViewer() {
  const t = useT();
  const open = useSignal(false);
  const projectId = useSignal<string | null>(null);
  const currentPath = useSignal("README.md");
  const html = useSignal("");
  const loading = useSignal(false);
  const error = useSignal<ApiFailure | null>(null);
  const backStack = useSignal<string[]>([]);
  const forwardStack = useSignal<string[]>([]);
  const bodyRef = useRef<HTMLDivElement>(null);
  const modalRef = useRef<HTMLDivElement>(null);
  const closeBtnRef = useRef<HTMLButtonElement>(null);
  // Element that triggered the opening — to give the focus back on close.
  const lastFocusRef = useRef<HTMLElement | null>(null);

  async function fetchAndRender(id: string, path: string) {
    loading.value = true;
    error.value = null;
    try {
      const doc = await fetchDoc(id, path);
      currentPath.value = doc.path;
      html.value = renderMarkdown(doc.content, {
        projectId: doc.project_id,
        currentPath: doc.path,
      });
    } catch (err) {
      error.value = err instanceof ApiError ? err.failure : networkFailure(err);
    } finally {
      loading.value = false;
      requestAnimationFrame(() => {
        if (bodyRef.current) bodyRef.current.scrollTop = 0;
      });
    }
  }

  function navigate(path: string) {
    backStack.value = [...backStack.value, currentPath.value];
    forwardStack.value = [];
    if (projectId.value) fetchAndRender(projectId.value, path);
  }

  function goBack() {
    if (backStack.value.length === 0) return;
    const prev = backStack.value[backStack.value.length - 1];
    backStack.value = backStack.value.slice(0, -1);
    forwardStack.value = [...forwardStack.value, currentPath.value];
    fetchAndRender(projectId.value!, prev);
  }

  function goForward() {
    if (forwardStack.value.length === 0) return;
    const next = forwardStack.value[forwardStack.value.length - 1];
    forwardStack.value = forwardStack.value.slice(0, -1);
    backStack.value = [...backStack.value, currentPath.value];
    fetchAndRender(projectId.value!, next);
  }

  function closeModal() {
    open.value = false;
    projectId.value = null;
    lastFocusRef.current?.focus?.();
  }

  useEffect(() => {
    function onOpen(e: Event) {
      const detail = (e as CustomEvent).detail as { projectId?: string };
      const id = detail?.projectId;
      if (!id) return;
      lastFocusRef.current = document.activeElement as HTMLElement | null;
      projectId.value = id;
      open.value = true;
      backStack.value = [];
      forwardStack.value = [];
      fetchAndRender(id, "README.md");
      requestAnimationFrame(() => closeBtnRef.current?.focus());
    }
    globalThis.addEventListener("readme:open", onOpen);
    return () => globalThis.removeEventListener("readme:open", onOpen);
  }, []);

  useEffect(() => {
    if (!open.value) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        closeModal();
        return;
      }
      if (e.key === "Tab") {
        const modal = modalRef.current;
        if (!modal) return;
        const focusables = modal.querySelectorAll<HTMLElement>(
          'a[href], button:not([disabled]), [tabindex]:not([tabindex="-1"])',
        );
        if (focusables.length === 0) return;
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        if (e.shiftKey && document.activeElement === first) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && document.activeElement === last) {
          e.preventDefault();
          first.focus();
        }
        return;
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [open.value]);

  if (!open.value || !projectId.value) return null;

  function onContentClick(e: MouseEvent) {
    const target = e.target as HTMLElement;
    const a = target.closest("a");
    if (!a) return;
    const href = a.getAttribute("href") ?? "";

    if (href.startsWith("#")) {
      e.preventDefault();
      const id = href.slice(1);
      const el = bodyRef.current?.querySelector(`[id="${cssEscape(id)}"]`);
      const prefersReduced = matchMedia(
        "(prefers-reduced-motion: reduce)",
      ).matches;
      el?.scrollIntoView({
        behavior: prefersReduced ? "auto" : "smooth",
        block: "start",
      });
      return;
    }

    if (/^(https?:|mailto:)/i.test(href)) return;

    const resolved = resolveDocPath(currentPath.value, href);
    if (!resolved) return;

    e.preventDefault();
    navigate(resolved);
  }

  return (
    <div
      class="readme-modal-overlay"
      onClick={(e) => {
        if (e.target === e.currentTarget) closeModal();
      }}
    >
      <div
        class="readme-modal"
        role="dialog"
        aria-modal="true"
        aria-label={t("readme.aria")}
        ref={modalRef}
      >
        <div class="readme-modal-header">
          <div class="readme-nav">
            <button
              type="button"
              class="readme-nav-btn"
              onClick={goBack}
              disabled={backStack.value.length === 0}
              title={t("readme.prev")}
              aria-label={t("readme.prev")}
            >
              ←
            </button>
            <button
              type="button"
              class="readme-nav-btn"
              onClick={goForward}
              disabled={forwardStack.value.length === 0}
              title={t("readme.next")}
              aria-label={t("readme.next")}
            >
              →
            </button>
            <code class="readme-breadcrumb">{currentPath.value}</code>
          </div>
          <button
            type="button"
            class="readme-close-btn"
            onClick={closeModal}
            aria-label={t("common.close")}
            ref={closeBtnRef}
          >
            ✕
          </button>
        </div>
        <div class="readme-modal-body" ref={bodyRef}>
          {loading.value && (
            <p class="readme-modal-loading">{t("common.loading")}</p>
          )}
          {!loading.value && error.value && (
            <p class="readme-modal-error">
              {error.value.code}: {error.value.message}
            </p>
          )}
          {!loading.value && !error.value && (
            <div
              class="markdown-body"
              // markdown rendered from the repository content, sanitised by the
              // same pipeline as the old app (see lib/markdown.ts)
              // deno-lint-ignore react-no-danger
              dangerouslySetInnerHTML={{ __html: html.value }}
              onClick={onContentClick}
            />
          )}
        </div>
      </div>
    </div>
  );
}

function cssEscape(s: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(s);
  }
  return s.replace(/["\\]/g, "\\$&");
}
