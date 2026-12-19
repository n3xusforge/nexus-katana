//! Tolerant-but-strict parsing of `git log --numstat` (SPEC-003).
//!
//! Each record = one header line
//! `0x1f <hash> 0x1f <subject> 0x1f <author> 0x1f <author-date>` followed by its
//! numstat lines `<add>\t<del>\t<path>` (a structural empty line follows
//! each header). A malformed line never produces a wrong number:
//! it is ignored with a warning (oracle behavior: silent skip),
//! except the author date whose decoding is strict (scan failure).

/// A decoded numstat line: `None` = binary column (`-`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumstatEntry {
    /// Additions columns (`None` if binary).
    pub added: Option<u64>,
    /// Deletions columns (`None` if binary).
    pub deleted: Option<u64>,
    /// File path AFTER rename resolution and unescaping.
    pub path: String,
}

/// A complete log record (header + numstat).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogCommit {
    /// Full hash (`%H`, 40 hex — the DTO keeps the whole sha).
    pub hash: String,
    /// Subject (`%s`).
    pub subject: String,
    /// Author (`%an`).
    pub author: String,
    /// Raw author date (`%aI`, RFC 3339 with original offset kept).
    pub author_date: String,
    /// Numstat lines of the record.
    pub changes: Vec<NumstatEntry>,
}

/// Parsing result: records + warnings (ignored lines).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParseOutcome {
    pub commits: Vec<LogCommit>,
    pub warnings: Vec<String>,
}

/// Legacy header separator.
const US: u8 = 0x1f;

/// Parses the raw log output. Tolerant: an empty (structural)
/// line is skipped; a malformed numstat line or header is ignored with a
/// warning, without desynchronizing the attribution of the following lines (the
/// numstats always belong to the header preceding them).
#[must_use]
pub fn parse_log(bytes: &[u8]) -> ParseOutcome {
    let mut outcome = ParseOutcome::default();
    let mut current: Option<LogCommit> = None;
    // Malformed header: the whole record is dropped (warning already
    // emitted) — its numstats must be attributed to no one.
    let mut dropping = false;

    for line in bytes.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue; // structural separator after each header
        }
        if line[0] == US {
            match parse_header(line) {
                Some(commit) => {
                    if let Some(previous) = current.take() {
                        outcome.commits.push(previous);
                    }
                    current = Some(commit);
                    dropping = false;
                }
                None => {
                    if let Some(previous) = current.take() {
                        outcome.commits.push(previous);
                    }
                    dropping = true;
                    outcome.warnings.push(format!(
                        "log: malformed commit header, record dropped: {:?}",
                        String::from_utf8_lossy(line)
                    ));
                }
            }
            continue;
        }
        match current.as_mut() {
            // Current record being dropped: lines discarded.
            _ if dropping => {}
            None => outcome.warnings.push(format!(
                "log: numstat line before any header, ignored: {:?}",
                String::from_utf8_lossy(line)
            )),
            Some(commit) => match parse_numstat_line(line) {
                Ok(Some(entry)) => commit.changes.push(entry),
                Ok(None) => {}
                Err(warning) => outcome.warnings.push(warning),
            },
        }
    }
    if let Some(last) = current {
        outcome.commits.push(last);
    }
    outcome
}

/// Decodes `0x1f<hash>0x1f<subject>0x1f<author>0x1f<date>`: exactly 4
/// fields after the initial separator, non-empty hash and date.
fn parse_header(line: &[u8]) -> Option<LogCommit> {
    let fields: Vec<&[u8]> = line.split(|&b| b == US).collect();
    if fields.len() != 5 || !fields[0].is_empty() {
        return None;
    }
    let hash = std::str::from_utf8(fields[1]).ok()?;
    let date = std::str::from_utf8(fields[4]).ok()?;
    if hash.is_empty() || date.is_empty() {
        return None;
    }
    // Subject/author: acceptable loss for display only (lossy).
    Some(LogCommit {
        hash: hash.to_string(),
        subject: String::from_utf8_lossy(fields[2]).into_owned(),
        author: String::from_utf8_lossy(fields[3]).into_owned(),
        author_date: date.to_string(),
        changes: Vec::new(),
    })
}

/// Decodes a numstat line `<add>\t<del>\t<path>`.
///
/// - `Ok(None)`: empty or structural binary line (never an error);
/// - `Err(warning)`: malformed line, ignored by the caller;
/// - a path containing tabs is preserved (`splitn` on 3).
fn parse_numstat_line(line: &[u8]) -> Result<Option<NumstatEntry>, String> {
    let Ok(line_str) = std::str::from_utf8(line) else {
        return Err(format!(
            "numstat: non-UTF-8 line ignored: {:?}",
            String::from_utf8_lossy(line)
        ));
    };
    let mut columns = line_str.splitn(3, '\t');
    let added_txt = columns.next().unwrap_or("");
    let deleted_txt = columns.next().unwrap_or("");
    let Some(path_txt) = columns.next() else {
        return Err(format!("numstat: malformed line ignored: {line_str:?}"));
    };
    let added = parse_column(added_txt, line_str)?;
    let deleted = parse_column(deleted_txt, line_str)?;
    Ok(Some(NumstatEntry {
        added,
        deleted,
        path: parse_numstat_path(path_txt),
    }))
}

/// `12` → `Some(12)`, `-` → binary (`None`), anything else → malformed.
fn parse_column(txt: &str, line: &str) -> Result<Option<u64>, String> {
    if txt == "-" {
        return Ok(None);
    }
    if !txt.is_empty()
        && txt.bytes().all(|b| b.is_ascii_digit())
        && let Ok(value) = txt.parse::<u64>()
    {
        return Ok(Some(value));
    }
    Err(format!("numstat: malformed count in line: {line:?}"))
}

/// Resolves the "new path" of a numstat line (renames):
///
/// | Raw shape | Result |
/// |---|---|
/// | `a/b.ts` | `a/b.ts` |
/// | `old => new` | `new` |
/// | `pre{old => new}post` | `pre` + `new` + `post` |
/// | `sub/{x => }/f` | `sub/f` (`//` normalization, SPEC-003 table) |
/// | `"{quoted}" => "{quoted}"` | right side unescaped |
///
/// Quoted paths (C-style octal, when `core.quotePath` applies)
/// are unescaped BEFORE rename resolution — the reverse order of
/// the legacy oracle produced a truncated path on quoted renames.
#[must_use]
pub fn parse_numstat_path(token: &str) -> String {
    let Some(arrow) = token.find(" => ") else {
        return unquote_path(token);
    };
    let left = &token[..arrow];
    let right = &token[arrow + 4..];
    // Brace shape: emitted by git only when neither side is
    // quoted; each piece is unescaped anyway (no-op when unquoted).
    if let (Some(open), Some(close)) = (left.rfind('{'), right.find('}')) {
        let mut path = String::with_capacity(token.len());
        path.push_str(&unquote_path(&left[..open]));
        path.push_str(&unquote_path(&right[..close]));
        path.push_str(&unquote_path(&right[close + 1..]));
        return normalize_slashes(path);
    }
    normalize_slashes(unquote_path(right))
}

/// `sub//f` → `sub/f`: an empty rename side must not leave a
/// double slash (SPEC-003 table: `sub/{x => }/f` → path `sub/f`).
fn normalize_slashes(path: String) -> String {
    let mut out = String::with_capacity(path.len());
    let mut prev_slash = false;
    for c in path.chars() {
        if c == '/' {
            if !prev_slash {
                out.push(c);
            }
            prev_slash = true;
        } else {
            out.push(c);
            prev_slash = false;
        }
    }
    out
}

/// Unescapes a path quoted by git (C-style octal, e.g.
/// `"spec\303\251.md"`). Not starting (and not ending) with `"`, the
/// string is returned as is.
#[must_use]
pub fn unquote_path(p: &str) -> String {
    if !(p.starts_with('"') && p.ends_with('"') && p.len() >= 2) {
        return p.to_string();
    }
    let body = &p[1..p.len() - 1];
    let bytes = body.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            match next {
                b'\\' | b'"' => {
                    out.push(next);
                    i += 2;
                }
                b'0'..=b'7' => {
                    // 1 to 3 octal digits (git emits 3).
                    let mut value: u32 = 0;
                    let mut n = 0;
                    while n < 3
                        && i + 1 + n < bytes.len()
                        && (b'0'..=b'7').contains(&bytes[i + 1 + n])
                    {
                        value = value * 8 + u32::from(bytes[i + 1 + n] - b'0');
                        n += 1;
                    }
                    out.push(u8::try_from(value).unwrap_or(b'?'));
                    i += 1 + n;
                }
                b'a' => {
                    out.push(0x07);
                    i += 2;
                }
                b'b' => {
                    out.push(0x08);
                    i += 2;
                }
                b'f' => {
                    out.push(0x0C);
                    i += 2;
                }
                b'v' => {
                    out.push(0x0B);
                    i += 2;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                }
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                }
                b'r' => {
                    out.push(b'\r');
                    i += 2;
                }
                _ => {
                    // Unknown escape: the raw character is kept.
                    out.push(b'\\');
                    out.push(next);
                    i += 2;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| p.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Full SPEC-003 table, form by form.
    #[test]
    fn numstat_path_table_rows() {
        // | `12\t4\ta/b.ts` | +12/−4 on a/b.ts |
        let e = parse_numstat_line(b"12\t4\ta/b.ts").unwrap().unwrap();
        assert_eq!(e.added, Some(12));
        assert_eq!(e.deleted, Some(4));
        assert_eq!(e.path, "a/b.ts");

        // | `-\t-\t<path>` | binary → 0/0, marked binary |
        let e = parse_numstat_line(b"-\t-\timg.png").unwrap().unwrap();
        assert_eq!(e.added, None);
        assert_eq!(e.deleted, None);
        assert_eq!(e.path, "img.png");

        // | `old => new` | rename, attributed to the new path |
        let e = parse_numstat_line(b"12\t4\told.ts => new.ts")
            .unwrap()
            .unwrap();
        assert_eq!(e.path, "new.ts");

        // | `dir/{old => new}/rest` | dir/new/rest |
        let e = parse_numstat_line(b"3\t1\tdir/{old => new}/rest.ts")
            .unwrap()
            .unwrap();
        assert_eq!(e.path, "dir/new/rest.ts");

        // | bare `{old => new}` | new |
        let e = parse_numstat_line(b"1\t1\t{old => new}").unwrap().unwrap();
        assert_eq!(e.path, "new");

        // | `sub/{x => }/f` | deletion: sub/f |
        let e = parse_numstat_line(b"0\t5\tsub/{x => }/f").unwrap().unwrap();
        assert_eq!(e.path, "sub/f");
        assert_eq!(e.deleted, Some(5));

        // addition on the empty left side: `pre{ => new}post`
        let e = parse_numstat_line(b"5\t0\tsub/{ => y}/f").unwrap().unwrap();
        assert_eq!(e.path, "sub/y/f");
    }

    #[test]
    fn quoted_paths_are_unescaped() {
        let e = parse_numstat_line(b"1\t0\t\"sp \\303\\251\\303\\251.md\"")
            .unwrap()
            .unwrap();
        assert_eq!(e.path, "sp éé.md");

        // quoted rename: sides quoted separately, no braces (the form
        // actually emitted by git, cf. fixtures);
        let e = parse_numstat_line(
            b"0\t0\t\"\\303\\251\\303\\251/\\303\\274.txt\" => \"\\303\\251\\303\\251/\\303\\274\\303\\2742.txt\"",
        )
        .unwrap()
        .unwrap();
        assert_eq!(e.path, "éé/üü2.txt");
    }

    #[test]
    fn binary_rename_resolves_new_path() {
        let e = parse_numstat_line(b"-\t-\told.bin => new.bin")
            .unwrap()
            .unwrap();
        assert_eq!(e.added, None);
        assert_eq!(e.path, "new.bin");
    }

    #[test]
    fn tabs_and_spaces_in_paths_are_preserved() {
        let e = parse_numstat_line(b"1\t1\ta b\tc.ts").unwrap().unwrap();
        assert_eq!(e.path, "a b\tc.ts");
        let e = parse_numstat_line(b"1\t1\tsp ace.ts").unwrap().unwrap();
        assert_eq!(e.path, "sp ace.ts");
    }

    #[test]
    fn malformed_lines_are_flagged_not_counted() {
        assert!(parse_numstat_line(b"x\ty\tpath").is_err());
        assert!(parse_numstat_line(b"12\t4").is_err()); // no path
        assert!(parse_numstat_line(b"1\t\t\tf").is_err()); // empty column
        assert!(parse_numstat_line(b"12a\t4\tf").is_err());
    }

    #[test]
    fn two_record_log_with_blank_separators() {
        // Real git output: header, blank line, numstat…
        // (\x1f = legacy separator; \303\251 is the literal text emitted
        // by git for a path quoted in C-style octal.)
        let raw = b"\x1f503b81041aed17e691168d1550e9f204ac8a6e12\x1fmoves and quote\x1fT\
                   \x1f2026-01-06T11:00:00+01:00\n\
                   \n\
                   0\t0\ta.ts => b b.ts\n\
                   1\t0\tdir/sub/g.txt\n\
                   0\t1\t\"sp \\303\\251\\303\\251.md\"\n\
                   \x1fc5c3cb5fbe6922a0bb98463ea591cd53ded769b1\x1finit\x1fT\
                   \x1f2026-01-05T10:00:00+01:00\n\
                   \n\
                   2\t0\ta.ts\n\
                   1\t0\tdir/sub/f.txt\n\
                   1\t0\t\"sp \\303\\251\\303\\251.md\"\n";
        let outcome = parse_log(raw);
        assert!(outcome.warnings.is_empty());
        assert_eq!(outcome.commits.len(), 2);
        let first = &outcome.commits[0];
        assert_eq!(first.hash, "503b81041aed17e691168d1550e9f204ac8a6e12");
        assert_eq!(first.subject, "moves and quote");
        assert_eq!(first.author, "T");
        assert_eq!(first.author_date, "2026-01-06T11:00:00+01:00");
        assert_eq!(first.changes.len(), 3);
        assert_eq!(first.changes[0].path, "b b.ts"); // rename
        assert_eq!(first.changes[2].path, "sp éé.md"); // unescaped
        let last = &outcome.commits[1];
        assert_eq!(last.changes.len(), 3);
    }

    #[test]
    fn malformed_header_drops_whole_record() {
        // Header with 5+ fields (subject containing \x1f): record dropped,
        // its numstat must not be attributed to anyone.
        let raw = "\x1fhash1\x1fok\x1fT\x1f2026-01-05T10:00:00+01:00\n\n1\t1\ta.ts\n\
                   \x1fhashX\x1fbad\x1fsubject\x1fwith\x1fsep\x1f2026-01-05T10:00:00+01:00\n\n\
                   2\t2\tlost.ts\n\
                   \x1fhash2\x1fnext\x1fT\x1f2026-01-06T10:00:00+01:00\n\n3\t3\tb.ts\n";
        let outcome = parse_log(raw.as_bytes());
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(outcome.commits.len(), 2);
        assert_eq!(outcome.commits[0].hash, "hash1");
        assert_eq!(outcome.commits[0].changes.len(), 1); // lost.ts dropped with its header
        assert_eq!(outcome.commits[1].hash, "hash2");
        assert_eq!(outcome.commits[1].changes[0].path, "b.ts");
    }

    #[test]
    fn numstat_before_any_header_is_ignored_with_warning() {
        let outcome = parse_log(b"1\t1\torphan.ts\n");
        assert!(outcome.commits.is_empty());
        assert_eq!(outcome.warnings.len(), 1);
    }

    #[test]
    fn subject_with_pipe_or_newline_does_not_shift_fields() {
        // Legacy regression: the subject containing "|" no longer shifts
        // anything.
        let raw = "\u{1f}abc123\u{1f}fix: a | b | c\u{1f}Author\u{1f}2026-01-05T10:00:00+01:00\n\n1\t1\tf\n";
        let outcome = parse_log(raw.as_bytes());
        assert_eq!(outcome.commits.len(), 1);
        assert_eq!(outcome.commits[0].subject, "fix: a | b | c");
    }

    #[test]
    fn empty_and_trailing_newline_inputs() {
        assert!(parse_log(b"").commits.is_empty());
        assert!(parse_log(b"\n\n").commits.is_empty());
        let outcome = parse_log(b"\x1fh\x1fs\x1fa\x1f2026-01-05T10:00:00+01:00\n");
        assert_eq!(outcome.commits.len(), 1);
        assert!(outcome.commits[0].changes.is_empty()); // empty commit (no numstat)
    }
}
