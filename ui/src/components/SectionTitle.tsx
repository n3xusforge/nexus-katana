interface SectionTitleProps {
  children: string;
  /** Optional counter displayed after the text in `(N)` format (e.g. Projects). */
  count?: number;
}

// The "//" prefix lives in a constant: a bare `//` in a JSX child is
// interpreted as a comment (jsx-no-comment-text-nodes), and curly braces
// around the literal are refused (jsx-curly-braces).
const SLASH_PREFIX = "//";

/**
 * Section title "// Title" — typographic signature of the theme. The `//`
 * prefix is decorative (aria-hidden) and in --text-muted; the text is in
 * --font-mono. When `count` is given, a discreet `(N)` counter is rendered
 * after the text (it is part of the <h2>, read "Title (N)" by screen
 * readers). Pure presentational, usable server-side as in the
 * islands.
 */
export default function SectionTitle(
  { children, count }: SectionTitleProps,
) {
  return (
    <h2 class="section-slash">
      <span class="section-slash-prefix" aria-hidden="true">
        {SLASH_PREFIX}
      </span>
      <span class="section-slash-text">{children}</span>
      {count !== undefined && <span class="section-slash-count">({count})
      </span>}
    </h2>
  );
}
