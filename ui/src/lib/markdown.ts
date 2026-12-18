/**
 * Markdown → HTML rendering, carried over verbatim from the old app (same pipeline,
 * same options) so the README modal produces EXACTLY the same
 * pixels (SPEC-002: "markdown rendered identical") — the only difference is
 * that it now runs client-side: the API returns the markdown source
 * (`ProjectDoc.content`), the browser does the rendering.
 */
import { marked } from "marked";
import sanitizeHtml from "sanitize-html";
import { resolveRelPath } from "./doc-path";

marked.setOptions({ gfm: true, breaks: false });

const SANITIZE_OPTIONS = {
  // Equivalent of the old DOMPurify config (FORBID_TAGS script, iframe,
  // object, embed, form, style / FORBID_ATTR style): these tags are not
  // in allowedTags, style is not in allowedAttributes, and
  // allowedSchemes neutralises javascript: URIs.
  allowedTags: sanitizeHtml.defaults.allowedTags.concat(["img"]),
  allowedAttributes: {
    a: ["href", "name", "target", "rel"],
    img: ["src", "srcset", "alt", "title", "width", "height", "loading"],
    "*": ["id"],
  },
  allowedSchemes: ["http", "https", "mailto"],
};

function slugify(text: string): string {
  return text
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/<[^>]*>/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

function addHeadingIds(html: string): string {
  const seen = new Map<string, number>();
  return html.replace(
    /<h([1-6])>([\s\S]*?)<\/h\1>/g,
    (_m, level: string, inner: string) => {
      let slug = slugify(inner);
      if (!slug) slug = "section";
      const count = seen.get(slug) ?? 0;
      seen.set(slug, count + 1);
      if (count > 0) slug = `${slug}-${count}`;
      return `<h${level} id="${slug}">${inner}</h${level}>`;
    },
  );
}

function rewriteImages(
  html: string,
  opts: { projectId: string; currentPath: string },
): string {
  return html.replace(
    /<img([^>]*?)\ssrc=(["'])([^"']+)\2/gi,
    (match, pre: string, _q: string, src: string) => {
      if (/^[a-z][a-z0-9+.-]*:/i.test(src) || src.startsWith("//")) {
        return match;
      }
      const resolved = resolveRelPath(opts.currentPath, src);
      if (!resolved) return match;
      const url = `/api/projects/${opts.projectId}/asset?path=${
        encodeURIComponent(resolved)
      }`;
      return `<img${pre} src="${url}"`;
    },
  );
}

function externalizeLinks(html: string): string {
  return html.replace(
    /<a([^>]*?)\shref=(["'])(https?:|mailto:)/gi,
    (match, pre: string, quote: string, scheme: string) => {
      if (/\starget=/i.test(pre)) return match;
      return `<a${pre} target="_blank" rel="noopener noreferrer" href=${quote}${scheme}`;
    },
  );
}

export interface RenderOptions {
  projectId: string;
  currentPath: string;
}

export function renderMarkdown(
  raw: string,
  opts: RenderOptions,
): string {
  const html = marked.parse(raw, { async: false }) as string;
  const clean = sanitizeHtml(html, SANITIZE_OPTIONS);
  return rewriteImages(addHeadingIds(externalizeLinks(clean)), opts);
}
