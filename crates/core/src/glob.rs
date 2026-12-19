//! The single glob engine — blacklist, `tests_globs`, `roadmap_globs`
//! (SPEC-003).
//!
//! Contract semantics:
//!
//! - match on the POSIX relative path, **anchored at both ends** for any
//!   pattern containing a `/`;
//! - **a pattern without `/` matches anywhere** (SPEC-025): it is compiled
//!   as if prefixed by an implicit `**/` (gitignore semantics "matches at
//!   any level of the path") — that is what the old app did de facto
//!   (unanchored matcher), hence the restored parity for
//!   imported configs (SPEC-004); the right anchor stays total;
//! - `*` = any character except `/`, within a single component;
//! - `**` (whole component) = zero or more components, `/` included;
//!   as the **last segment**, it must cover at least one component;
//! - a pattern ending with `/` = the whole directory content (`dist/`
//!   equals `dist/**`, neither matches a file `dist`).
//!
//! `globset` is ruled out: none of its configurations reproduces these
//! three rules to the letter, and the engine fits in some sixty
//! lines tested against the spec cases.

/// Pattern compilation failure (SPEC-007: validation at project creation and
/// edition — 422 quoting the faulty pattern).
///
/// The engine interprets only `*` and `**`; everything else is literal. So
/// brackets (character classes) and braces (alternations) are
/// **refused**: a user writing `src/[a-z]/*.ts` expects a class,
/// and a literally compiled pattern would match nothing — silently.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid glob {pattern:?}: {reason}")]
pub struct GlobError {
    /// The faulty pattern (quoted as is in the message, SPEC-007).
    pub pattern: String,
    /// Why the pattern is not compilable.
    pub reason: &'static str,
}

/// A compiled pattern, split into components.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glob {
    segments: Vec<Segment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    /// Component containing at most `*`s (anything but `/`).
    Star(String),
    /// `**`: zero or more components (at least one at the end of a pattern).
    DoubleStar,
}

impl Glob {
    /// Compiles a pattern, refusing the syntax the engine does not
    /// support: `[`/`]` (character classes) and `{`/`}` (alternations) —
    /// SPEC-007 "non-compilable glob → 422 quoting the pattern". Everything
    /// else (`*`, `**`, literal `?`, plain text) passes as in [`Glob::new`].
    ///
    /// SPEC-025: the refusal applies to the **typed pattern**, BEFORE the
    /// `**/` normalization — the 422 quotes what the user typed, and
    /// normalization cannot introduce a forbidden character.
    ///
    /// # Errors
    /// [`GlobError`] with the faulty pattern and the reason, first encounter
    /// wins (left → right scan).
    pub fn compile(pattern: &str) -> Result<Self, GlobError> {
        if let Some(bad) = pattern.chars().find(|c| matches!(c, '[' | ']' | '{' | '}')) {
            return Err(GlobError {
                pattern: pattern.to_string(),
                reason: match bad {
                    '[' | ']' => "character classes are not supported (only * and **)",
                    _ => "brace alternation is not supported (only * and **)",
                },
            });
        }
        Ok(Self::new(pattern))
    }

    /// Compiles a pattern (SPEC-025, explicit evaluation order):
    ///
    /// 1. **empty** pattern → short-circuit: empty segments, matches nothing;
    /// 2. lone `**` pattern → short-circuit: a single `DoubleStar`, not
    ///    `**/**` (tests compare `Glob`s structurally);
    /// 3. pattern containing a `/` → as is (with the only existing
    ///    normalization `dir/` → `dir/**`), anchored at both ends;
    /// 4. otherwise (without `/`) → implicit `**/` prefix: matches anywhere,
    ///    the right anchor stays total (`**/src` does not match `src/x`).
    ///
    /// `Glob::compile`, `GlobSet::new` and `GlobSet::compile_all` inherit
    /// by delegation: there is NO second normalization site.
    #[must_use]
    pub fn new(pattern: &str) -> Self {
        // 1. Empty: matches nothing (the rule applies only to non-empty
        // patterns — short-circuit BEFORE any prefixing).
        if pattern.is_empty() {
            return Self {
                segments: Vec::new(),
            };
        }
        // 2. Lone `**`: a single DoubleStar (short-circuit BEFORE any
        // prefixing, else `**` would become `**/**`).
        if pattern == "**" {
            return Self {
                segments: vec![Segment::DoubleStar],
            };
        }
        let mut raw: Vec<&str> = pattern.split('/').collect();
        // `dist/` → empty last component → directory content.
        let dir_contents = raw.len() > 1 && raw.last().is_some_and(|s| s.is_empty());
        if dir_contents {
            raw.pop();
        }
        // 4. SPEC-025: without `/` → `**/` + pattern (cases 1 and 2 already
        // left; a pattern without `/` never ends with `/`, so never
        // composed with the `dir/` normalization).
        if !pattern.contains('/') {
            raw.insert(0, "**");
        }
        let mut segments: Vec<Segment> = raw
            .into_iter()
            .map(|seg| {
                if seg == "**" {
                    Segment::DoubleStar
                } else {
                    Segment::Star(seg.to_string())
                }
            })
            .collect();
        if dir_contents {
            segments.push(Segment::DoubleStar);
        }
        Self { segments }
    }

    /// True when the POSIX relative path matches (both-end anchoring).
    #[must_use]
    pub fn is_match(&self, path: &str) -> bool {
        let segments: Vec<&str> = path.split('/').collect();
        match_from(&self.segments, &segments)
    }
}

/// A set of patterns: matches when at least one pattern matches.
#[derive(Debug, Clone, Default)]
pub struct GlobSet {
    globs: Vec<Glob>,
}

impl GlobSet {
    /// Compiles a list of patterns (order irrelevant: `any`).
    #[must_use]
    pub fn new(patterns: &[String]) -> Self {
        Self {
            globs: patterns.iter().map(String::as_str).map(Glob::new).collect(),
        }
    }

    /// True when at least one pattern matches the path. Empty set: never
    /// matches (legacy inheritance: no patterns → nothing is classified).
    #[must_use]
    pub fn is_match(&self, path: &str) -> bool {
        self.globs.iter().any(|g| g.is_match(path))
    }

    /// Number of compiled patterns.
    #[must_use]
    pub fn len(&self) -> usize {
        self.globs.len()
    }

    /// Compiles a list of patterns, refusing any unsupported syntax
    /// (SPEC-007) — first error wins, in list order.
    ///
    /// # Errors
    /// [`GlobError`] of the first faulty pattern.
    pub fn compile_all(patterns: &[String]) -> Result<Self, GlobError> {
        let globs = patterns
            .iter()
            .map(|pattern| Glob::compile(pattern))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { globs })
    }

    /// Empty set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.globs.is_empty()
    }
}

/// Recursive matching of pattern components / path components.
fn match_from(segments: &[Segment], path: &[&str]) -> bool {
    let Some((head, rest)) = segments.split_first() else {
        return path.is_empty();
    };
    match head {
        Segment::Star(pattern) => {
            let Some((first, tail)) = path.split_first() else {
                return false;
            };
            star_match(pattern.as_bytes(), first.as_bytes()) && match_from(rest, tail)
        }
        Segment::DoubleStar => {
            if rest.is_empty() {
                // Trailing `**`: at least one component (`dist/**` does not
                // match the file `dist` itself).
                return !path.is_empty();
            }
            (0..=path.len()).any(|skip| match_from(rest, &path[skip..]))
        }
    }
}

/// Matching of one component: `*` = anything but `/` (naive backtracking,
/// components are short).
fn star_match(pattern: &[u8], s: &[u8]) -> bool {
    let Some((&c, rest)) = pattern.split_first() else {
        return s.is_empty();
    };
    if c == b'*' {
        (0..=s.len()).any(|skip| star_match(rest, &s[skip..]))
    } else {
        !s.is_empty() && s[0] == c && star_match(rest, &s[1..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(pattern: &str, path: &str) -> bool {
        Glob::new(pattern).is_match(path)
    }

    #[test]
    fn star_does_not_cross_slashes() {
        // `*` stays confined to ONE component: the implicit `**/`
        // prefix (SPEC-025) opens the left anchor, it does not change
        // the `*`.
        assert!(m("a/*.rs", "a/x.rs"));
        assert!(!m("a/*.rs", "a/x/y.rs"));
        assert!(m("**/*.ts", "b.ts"));
        assert!(m("**/*.ts", "a/b.ts"));
        assert!(!m("**/*.ts", "b.tsx"));
        assert!(!m("**/*.ts", "a/b/c.tsx"));
    }

    #[test]
    fn double_star_crosses_slashes() {
        assert!(m("**/*.ts", "x.ts")); // leading `**/` = zero components
        assert!(m("**/*.ts", "a/b/c.ts"));
        assert!(m("**/tests/**", "tests/a.ts")); // leading `**` = zero
        assert!(m("**/tests/**", "a/tests/a.ts"));
        assert!(m("a/**/b", "a/b")); // middle `**` = zero components
        assert!(m("a/**/b", "a/x/y/b"));
    }

    #[test]
    fn trailing_double_star_requires_content() {
        // `dist/**` matches the content, not the `dist` file itself.
        assert!(m("dist/**", "dist/a.js"));
        assert!(m("dist/**", "dist/a/b.js"));
        assert!(!m("dist/**", "dist"));
        assert!(m("**", "anything"));
        assert!(m("**", "a/deep/thing"));
    }

    #[test]
    fn trailing_slash_equals_double_star_content() {
        // Spec case: `dist/` vs `dist/**` — same effects.
        for pattern in ["dist/", "dist/**"] {
            assert!(m(pattern, "dist/x.js"), "{pattern}");
            assert!(m(pattern, "dist/sub/x.js"), "{pattern}");
            assert!(!m(pattern, "dist"), "{pattern}");
            assert!(!m(pattern, "src/dist/x.js"), "{pattern}"); // anchored
        }
    }

    #[test]
    fn patterns_are_anchored_on_both_ends() {
        // SPEC-025: the both-ends anchoring concerns patterns CONTAINING
        // a `/`; a pattern without `/` is prefixed `**/` (dedicated
        // tests).
        assert!(m("src/lib.ts", "src/lib.ts"));
        assert!(!m("src/lib.ts", "x/src/lib.ts"));
        assert!(!m("src/*.ts", "src/a/lib.ts"));
        assert!(!m("docs/**", "x/docs/a.md")); // parity gap #1: anchored
        assert!(m("**/*.md", "docs/a.md"));
    }

    #[test]
    fn default_test_globs_shapes() {
        let set = GlobSet::new(&[
            "**/tests/**".to_string(),
            "**/test/**".to_string(),
            "**/*.test.*".to_string(),
            "**/*.spec.*".to_string(),
            "**/*_test.*".to_string(),
        ]);
        assert!(set.is_match("src/foo.test.ts"));
        assert!(set.is_match("foo.test.ts"));
        assert!(set.is_match("tests/foo.rs"));
        assert!(set.is_match("a/tests/nested/foo.rs"));
        assert!(set.is_match("src/foo_test.rs"));
        assert!(set.is_match("src/bar.spec.js"));
        assert!(!set.is_match("src/foo.ts"));
        assert!(!set.is_match("testing/helper.rs"));
    }

    #[test]
    fn empty_set_never_matches_and_empty_pattern_matches_nothing() {
        assert!(!GlobSet::new(&[]).is_match("anything"));
        assert!(!m("", "anything"));
    }

    #[test]
    fn question_mark_is_literal() {
        // The spec only defines `*` and `**`: `?` is a literal character.
        assert!(m("a?b.ts", "a?b.ts"));
        assert!(!m("a?b.ts", "axb.ts"));
    }

    #[test]
    fn compile_rejects_character_classes_and_braces() {
        // SPEC-007: a non-compilable pattern is refused with the pattern
        // quoted.
        for pattern in ["[", "src/[", "a]", "**/{a,b}/*.ts"] {
            let error = Glob::compile(pattern).expect_err(pattern);
            assert_eq!(error.pattern, pattern);
            assert!(
                error.to_string().contains(pattern),
                "the faulty pattern must be quoted: {error}"
            );
        }
        let brace = Glob::compile("**/{a,b}").expect_err("brace");
        assert!(brace.reason.contains("brace alternation"));
        let class = Glob::compile("src/[a-z]").expect_err("class");
        assert!(class.reason.contains("character classes"));
    }

    #[test]
    fn compile_accepts_the_supported_syntax() {
        for pattern in ["**/*.ts", "dist/", "a?b.ts", "ROADMAP.md", "**"] {
            Glob::compile(pattern).unwrap_or_else(|e| panic!("{pattern} must compile: {e}"));
        }
        // A list compiles entirely or fails (first error wins).
        assert!(GlobSet::compile_all(&["tests/**".into(), "**/*.test.ts".into()]).is_ok());
        let error = GlobSet::compile_all(&["ok/**".into(), "[".into()]).expect_err("bad list");
        assert_eq!(error.pattern, "[");
    }

    // -----------------------------------------------------------------------
    // SPEC-025 — a pattern without `/` matches anywhere (parity of the
    // configs imported from the old app). Playable counter-proofs: each
    // test is red on the old behavior (both-ends anchoring), on an
    // overly broad normalization (prefixing even the patterns with `/`),
    // on a `**`/empty prefixing, or on a rule limited to tests only.
    // -----------------------------------------------------------------------

    /// Catches the regression of the observed default (pattern without
    /// `/` anchored at the root): `*_test.*` matches
    /// `apps/x/src/app_test.ts` AND `app_test.ts`. Red on the old code
    /// (the nested file did not match).
    #[test]
    fn unanchored_pattern_matches_at_any_depth() {
        assert!(m("*_test.*", "app_test.ts"), "root");
        assert!(
            m("*_test.*", "apps/x/src/app_test.ts"),
            "nested: the real case in miniature"
        );
    }

    /// Catches the omission of one of the imported list's patterns: every
    /// unanchored form matches its nested file AND its equivalent root
    /// form.
    #[test]
    fn unanchored_test_and_spec_patterns_match_nested_files() {
        assert!(m("*.test.*", "src/a/b/c.test.tsx"), "nested");
        assert!(m("*.test.*", "c.test.tsx"), "root");
        assert!(m("*.spec.*", "packages/x/y.spec.ts"), "nested");
        assert!(m("*.spec.*", "y.spec.ts"), "root");
        assert!(m("*_test.*", "a/b/app_test.ts"), "nested");
        assert!(m("*_test.*", "app_test.ts"), "root");
    }

    /// Catches an overly broad normalization (prefixing patterns with
    /// `/`): `tests/` unchanged, `src/*.ts` does not catch
    /// `src/a/b.ts`, `docs/**` does not match `x/docs/a.md`.
    #[test]
    fn anchored_pattern_with_slash_is_still_anchored() {
        assert!(m("tests/", "tests/x.ts"));
        assert!(!m("tests/", "src/tests/x.ts"), "tests/ stays left-anchored");
        assert!(m("src/*.ts", "src/b.ts"));
        assert!(!m("src/*.ts", "src/a/b.ts"), "* does not cross the /");
        assert!(m("docs/**", "docs/a.md"));
        assert!(!m("docs/**", "x/docs/a.md"), "docs/** stays anchored");
    }

    /// Catches the prefixing of `**` (→ `**/**`) or of the empty string
    /// (→ `**/`): `**` keeps ONE `DoubleStar` and matches everything,
    /// `""` matches nothing.
    #[test]
    fn double_star_alone_and_empty_pattern_are_unchanged() {
        assert_eq!(
            Glob::new("**"),
            Glob {
                segments: vec![Segment::DoubleStar],
            },
            "`**` alone: one DoubleStar, not **/**"
        );
        assert!(m("**", "anything"));
        assert!(m("**", "a/deep/thing"));
        assert!(!m("", "anything"));
        assert!(!m("", ""), "the empty string matches strictly nothing");
    }

    /// Catches a double prefix (`**/**/tests/**`): `Glob::new("**/tests/**")`
    /// is identical before/after the rule (structural equality, idempotent
    /// rule — an already-prefixed pattern is not touched).
    #[test]
    fn already_prefixed_pattern_is_unchanged() {
        let expected = Glob {
            segments: vec![
                Segment::DoubleStar,
                Segment::Star("tests".to_string()),
                Segment::DoubleStar,
            ],
        };
        assert_eq!(Glob::new("**/tests/**"), expected);
        assert_eq!(Glob::new("**/tests/**"), Glob::new("**/tests/**"));
        assert_eq!(Glob::new("**/*.test.*"), Glob::new("**/*.test.*"));
    }

    /// Catches the regression of `dir/`: still equivalent to `dir/**`,
    /// does not match the `dir` file — and a pattern without `/` (which
    /// therefore never ends with `/`) takes the prefix without composing
    /// with it.
    #[test]
    fn trailing_slash_normalization_unchanged() {
        assert!(m("dist/", "dist/x.js"));
        assert!(m("dist/", "dist/a/b.js"));
        assert!(!m("dist/", "dist"));
        assert_eq!(
            Glob::new("dist/"),
            Glob {
                segments: vec![Segment::Star("dist".to_string()), Segment::DoubleStar],
            },
            "dir/ → dir/** (existing normalization unchanged)"
        );
        assert_eq!(
            Glob::new("dist"),
            Glob {
                segments: vec![Segment::DoubleStar, Segment::Star("dist".to_string())],
            },
            "without / → **/dist (SPEC-025 prefix)"
        );
    }

    /// Catches a rule that would relax the right end: the `**/` prefix
    /// only touches the left anchor — `src` matches `a/b/src` but not
    /// `src/x`; `*.ts` matches neither `b.tsx` nor `app_test.ts.old` (the
    /// component must end exactly — the second `*` of a pattern does not
    /// catch what follows its last literal position).
    #[test]
    fn unanchored_pattern_keeps_right_anchor() {
        assert!(m("src", "src"));
        assert!(m("src", "a/b/src"), "**/src matches at any depth");
        assert!(!m("src", "src/x"), "full right anchor");
        assert!(!m("src", "src/a/b"));
        assert!(!m("*.ts", "b.tsx"));
        assert!(!m("*.ts", "app_test.ts.old"), "the component ends at .ts");
        assert!(
            !m("node_modules", "node_modules/z.ts"),
            "**/node_modules does not match the CONTENT: it is `node_modules/` (pattern with /) that does"
        );
    }

    /// Catches a rule that would apply to tests only — the scope is ALL
    /// THREE sets (single `GlobSet` engine): a blacklist pattern
    /// without `/` excludes at any depth — `*.min.js` (the real
    /// without-`/` case of the parity fixtures, blacklist-edge) excludes
    /// `lib/vendor.min.js` AND `app.min.js`; `node_modules` (without
    /// `/`) excludes the `apps/x/node_modules` file, at any depth. Red
    /// on the old code (root-only exclusion). The right anchor stays
    /// full: it is `node_modules/` or `**/node_modules/**` (patterns
    /// with `/`, unchanged) that excludes a directory's CONTENT.
    #[test]
    fn blacklist_unanchored_glob_excludes_at_any_depth() {
        let min_js = GlobSet::new(&["*.min.js".to_string()]);
        assert!(min_js.is_match("app.min.js"), "root");
        assert!(min_js.is_match("lib/vendor.min.js"), "nested");
        assert!(
            min_js.is_match("apps/x/dist/bundle.min.js"),
            "deep: the exclusion follows the depth"
        );
        assert!(
            !min_js.is_match("apps/x/lib.min.js.map"),
            "the component must end exactly"
        );
        let node_modules = GlobSet::new(&["node_modules".to_string()]);
        assert!(node_modules.is_match("node_modules"), "root");
        assert!(node_modules.is_match("apps/x/node_modules"), "nested");
        assert!(
            !node_modules.is_match("apps/x/node_modules/y.ts"),
            "full right anchor: the content goes through a pattern with /"
        );
    }

    /// Catches the change of an existing blacklist verdict: the patterns
    /// containing a `/` keep their verdicts, and the only pattern without
    /// `/` of the parity fixtures (`*.min.js`, `blacklist-edge`) changes no
    /// verdict end to end — `app.min.js` (root) already matched, and
    /// `lib/vendor.min.js` is already filtered by the builtin
    /// `**/*.min.js`.
    #[test]
    fn blacklist_anchored_globs_unchanged() {
        assert!(m("docs/**", "docs/a.md"));
        assert!(!m("docs/**", "x/docs/a.md"), "docs/** stays anchored");
        assert!(m("node_modules/", "node_modules/pkg/index.js"));
        assert!(
            !m("node_modules/", "deps/node_modules/pkg/index.js"),
            "node_modules/ stays anchored"
        );
        // Parity fixture blacklist-edge
        // (["*.min.js","node_modules/","docs/**"])
        // merged with the builtin `**/*.min.js`: the same set of files
        // is excluded as before the rule.
        let builtin = GlobSet::new(&["**/*.min.js".to_string()]);
        let project = GlobSet::new(&[
            "*.min.js".to_string(),
            "node_modules/".to_string(),
            "docs/**".to_string(),
        ]);
        let excluded = |path: &str| builtin.is_match(path) || project.is_match(path);
        for path in ["app.min.js", "lib/vendor.min.js"] {
            assert!(
                excluded(path),
                "{path}: excluded before and after (builtin)"
            );
        }
        for path in ["node_modules/pkg/index.js", "docs/guide/intro.ts"] {
            assert!(
                excluded(path),
                "{path}: excluded before and after (pattern with /)"
            );
        }
        for path in ["src/main.ts", "other/docs/extra.ts"] {
            assert!(!excluded(path), "{path}: kept before and after");
        }
    }
}
