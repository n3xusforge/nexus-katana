//! The anti-secret filter (SPEC-013): "never a secret in the logs —
//! GitHub token, env values, legacy `.env` paths are excluded".
//!
//! Applied AT WRITE TIME ([`super::SecretWriter`]): every formatted
//! line passes through [`SecretFilter::redact`] before reaching stdout or
//! the file. Two redaction sources:
//!
//! 1. **dynamic**: the GitHub token from the keyring (raw value) and its
//!    computed shapes — `Authorization: Basic base64(x-access-token:…)`,
//!    exactly the one injected into git processes (SPEC-009
//!    [`nexus_core::auth::basic_auth_value`]). Comparison by exact VALUE:
//!    the anti-leak tests compare against a computed value,
//!    never a literal;
//! 2. **pattern-based** (independent of any recorded secret): GitHub
//!    tokens (`ghp_`/`gho_`/`ghu_`/`ghs_`/`ghr_`/`github_pat_`), sensitive
//!    `KEY=value` environment pairs (key containing
//!    TOKEN/SECRET/PASSWORD/KEY/CREDENTIAL), legacy `.env` paths
//!    (any path token containing a `.env*` segment).
//!
//! No regex dependency: patterns are swept by hand (sorted chars)
//! — small tree, tested case by case.

/// The redacting filter — clonable, shared between stdout and the file.
#[derive(Debug, Clone, Default)]
pub struct SecretFilter {
    /// Banned exact values (raw token, computed Basic shapes),
    /// sorted from longest to shortest (the most
    /// specific replacement wins).
    dynamic: Vec<String>,
}

impl SecretFilter {
    /// Builds the filter with an optional dynamic secret (the GitHub
    /// token from the keyring): its raw value AND its computed shapes
    /// (Authorization Basic) are banned.
    #[must_use]
    pub fn from_token(token: Option<&str>) -> Self {
        let mut dynamic = Vec::new();
        if let Some(token) = token.map(str::trim).filter(|value| !value.is_empty()) {
            dynamic.push(token.to_string());
            dynamic.push(nexus_core::auth::basic_auth_value(token));
            // user:password variant of the basic auth (the one git
            // may emit in some URL error messages).
            dynamic.push(format!(
                "Authorization: Basic {}",
                b64_url(token.as_bytes())
            ));
        }
        dynamic.sort_by_key(|value| std::cmp::Reverse(value.len()));
        Self { dynamic }
    }

    /// Empty filter: only the patterns apply (tests).
    #[must_use]
    pub fn patterns_only() -> Self {
        Self::from_token(None)
    }

    /// Redacts a line (already formatted by `tracing-subscriber`). Returns
    /// the modified line or the original borrow when nothing matches (zero
    /// allocation in the common case).
    #[must_use]
    pub fn redact<'a>(&self, line: &'a str) -> std::borrow::Cow<'a, str> {
        // Progressive state: `None` = nothing changed (original borrow,
        // zero allocation); `Some` = a pass already rewrote.
        let mut owned: Option<String> = None;
        // 1. Recorded dynamic secrets (raw token, Basic shapes).
        for secret in &self.dynamic {
            let text = owned.as_deref().unwrap_or(line);
            if text.contains(secret.as_str()) {
                owned = Some(replace_all(text, secret, "[redacted]").into_owned());
            }
        }
        // 2. Patterns: GitHub tokens, generic Basic, .env paths,
        //    sensitive KEY=value.
        let passes: [fn(&str) -> std::borrow::Cow<'_, str>; 4] = [
            redact_github_tokens,
            redact_basic_values,
            redact_env_path_tokens,
            redact_sensitive_kv,
        ];
        for pass in passes {
            let text = owned.as_deref().unwrap_or(line);
            if let std::borrow::Cow::Owned(rewritten) = pass(text) {
                owned = Some(rewritten);
            }
        }
        match owned {
            Some(text) => std::borrow::Cow::Owned(text),
            None => std::borrow::Cow::Borrowed(line),
        }
    }
}

/// Replaces EVERY occurrence of `needle` with `replacement`.
fn replace_all<'a>(text: &'a str, needle: &str, replacement: &str) -> std::borrow::Cow<'a, str> {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    let mut replaced = false;
    while let Some(index) = rest.find(needle) {
        result.push_str(&rest[..index]);
        result.push_str(replacement);
        rest = &rest[index + needle.len()..];
        replaced = true;
    }
    if !replaced {
        return std::borrow::Cow::Borrowed(text);
    }
    result.push_str(rest);
    std::borrow::Cow::Owned(result)
}

/// Standard b64 without padding, unneeded for pattern ends: the exact shape
/// uses [`nexus_core::auth::base64_encode`]; here a compact variant
/// suffices (the `Basic <…>` pattern is independent).
fn b64_url(data: &[u8]) -> String {
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(char::from(table[(n >> 18) as usize & 63]));
        out.push(char::from(table[(n >> 12) as usize & 63]));
        if chunk.len() > 1 {
            out.push(char::from(table[(n >> 6) as usize & 63]));
        }
        if chunk.len() > 2 {
            out.push(char::from(table[n as usize & 63]));
        }
    }
    out
}

/// Redacts GitHub tokens (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_` —
/// 36+ base62 characters — and `github_pat_`) everywhere in the line.
fn redact_github_tokens<'a>(line: &'a str) -> std::borrow::Cow<'a, str> {
    const PREFIXES: [&str; 6] = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"];
    let mut result = String::new();
    let mut rest = line;
    let mut matched = false;
    'outer: while !rest.is_empty() {
        let mut hit: Option<(&str, usize)> = None;
        for prefix in PREFIXES {
            if let Some(index) = rest.find(prefix) {
                hit = Some(match hit {
                    Some((_, at)) if at <= index => continue,
                    _ => (prefix, index),
                });
            }
        }
        let Some((prefix, index)) = hit else {
            result.push_str(rest);
            break;
        };
        let after = &rest[index + prefix.len()..];
        let token_len = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .map(char::len_utf8)
            .sum::<usize>();
        // A too-short suffix is not a token (e.g. "ghp_" inside a
        // variable name): it stays in the line.
        let minimum = 8_usize;
        if token_len < minimum {
            result.push_str(&rest[..index + prefix.len()]);
            rest = after;
            continue 'outer;
        }
        result.push_str(&rest[..index]);
        result.push_str(&format!("{prefix}[redacted]"));
        rest = &after[token_len..];
        matched = true;
    }
    if matched {
        std::borrow::Cow::Owned(result)
    } else {
        std::borrow::Cow::Borrowed(line)
    }
}

/// Redacts `Basic <base64>` values (the Authorization header, wherever it
/// appears in a message — git, ureq, HTTP diagnostic).
fn redact_basic_values<'a>(line: &'a str) -> std::borrow::Cow<'a, str> {
    let mut result = String::new();
    let mut rest = line;
    let mut matched = false;
    while let Some(index) = rest.find("Basic ") {
        result.push_str(&rest[..index + "Basic ".len()]);
        let after = &rest[index + "Basic ".len()..];
        let value_len = after
            .bytes()
            .take_while(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b'_' | b'-')
            })
            .count();
        if value_len >= 8 {
            // Long enough to be a credential: redacted.
            result.push_str("[redacted-basic]");
        } else if value_len > 0 {
            // Too short: an ordinary word, left as-is.
            result.push_str(&after[..value_len]);
        }
        rest = &after[value_len..];
        matched = true;
    }
    if matched {
        result.push_str(rest);
        std::borrow::Cow::Owned(result)
    } else {
        std::borrow::Cow::Borrowed(line)
    }
}

/// `true` if the token looks like a path (contains a separator) and
/// contains a `.env` component (SPEC-004 legacy file).
fn is_env_path_token(token: &str) -> bool {
    if !token.contains('/') && !token.contains('\\') {
        return false;
    }
    token
        .split(['/', '\\'])
        .any(|component| component.starts_with(".env"))
}

/// Strips a word of its surrounding punctuation (quotes, comma).
fn strip_word_punct(word: &str) -> &str {
    word.trim_matches(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',')
}

/// Redacts path tokens pointing to a legacy `.env` file —
/// SPEC-013: `.env` paths are excluded from logs, never copied
/// into a message.
fn redact_env_path_tokens<'a>(line: &'a str) -> std::borrow::Cow<'a, str> {
    let mut result = String::new();
    let mut matched = false;
    for word in line.split_inclusive(char::is_whitespace) {
        if is_env_path_token(strip_word_punct(word)) {
            result.push_str("[redacted-env-path]");
            // The spaces following the word stay (separation).
            result.extend(word.chars().skip_while(|c| !c.is_whitespace()));
            matched = true;
        } else {
            result.push_str(word);
        }
    }
    if matched {
        std::borrow::Cow::Owned(result)
    } else {
        std::borrow::Cow::Borrowed(line)
    }
}

/// Redacts the VALUE of a `KEY=value` pair whose env key is
/// sensitive (contains TOKEN, SECRET, PASSWORD, KEY or CREDENTIAL —
/// uppercase, like env names). The key stays: the diagnostic keeps
/// its meaning, only the value disappears.
fn redact_sensitive_kv<'a>(line: &'a str) -> std::borrow::Cow<'a, str> {
    const NEEDLES: [&str; 5] = ["TOKEN", "SECRET", "PASSWORD", "KEY", "CREDENTIAL"];
    let mut result = String::new();
    let mut matched = false;
    for word in line.split_inclusive(char::is_whitespace) {
        let trimmed = strip_word_punct(word);
        if let Some((key, _value)) = trimmed.split_once('=') {
            let is_sensitive = !key.is_empty()
                && key.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
                && NEEDLES.iter().any(|needle| key.contains(needle));
            if is_sensitive {
                result.push_str(key);
                result.push_str("=[redacted]");
                // The spaces following the word stay.
                result.extend(word.chars().skip_while(|c| !c.is_whitespace()));
                matched = true;
                continue;
            }
        }
        result.push_str(word);
    }
    if matched {
        std::borrow::Cow::Owned(result)
    } else {
        std::borrow::Cow::Borrowed(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token_of(shape: &str) -> String {
        format!("{shape}{}", "Ab1_de2Xy3".repeat(4))
    }

    #[test]
    fn every_github_token_shape_is_redacted() {
        let filter = SecretFilter::patterns_only();
        for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
            let token = token_of(prefix);
            let line = format!("leaked {token} end");
            let out = filter.redact(&line);
            assert!(
                !out.contains(token.as_str()),
                "{prefix} must be redacted: {out}"
            );
            assert!(out.contains("[redacted]"), "{out}");
        }
        let pat = format!("github_pat_{}", "aB3xY9_1z".repeat(5));
        let line = format!("pat {pat} end");
        let out = filter.redact(&line);
        assert!(!out.contains(pat.as_str()), "fine-grained token: {out}");
    }

    #[test]
    fn short_lookalikes_are_not_redacted() {
        let filter = SecretFilter::patterns_only();
        let line = "the GHP_ prefix in prose stays";
        assert_eq!(filter.redact(line), line);
        // Suffix too short: not a token.
        let line = "value ghp_short stays";
        assert_eq!(filter.redact(line), line);
    }

    #[test]
    fn basic_values_are_redacted() {
        let filter = SecretFilter::patterns_only();
        let out = filter.redact("header: Basic aGVsbG8td29ybGQtd29ybGQ=");
        assert!(!out.contains("aGVsbG8td29ybGQtd29ybGQ="), "{out}");
        assert!(out.contains("Basic [redacted-basic]"), "{out}");
        // Without a plausible tail: unchanged.
        let line = "a Basic gesture";
        assert_eq!(filter.redact(line), line);
    }

    #[test]
    fn env_paths_are_redacted_but_not_plain_mentions() {
        let filter = SecretFilter::patterns_only();
        let out = filter.redact("legacy /home/dev/.env imported");
        assert!(!out.contains("/home/dev/.env"), "{out}");
        let out = filter.redact("file at ./cfg/.env.production ignored");
        assert!(!out.contains(".env.production"), "{out}");
        let line = "the .env legacy format is supported";
        assert_eq!(filter.redact(line), line, "mention without a path");
    }

    #[test]
    fn sensitive_env_kv_keeps_the_key_only() {
        let filter = SecretFilter::patterns_only();
        let out = filter.redact("NEXUS_GITHUB_TOKEN=super-secret-value loaded");
        assert!(out.contains("NEXUS_GITHUB_TOKEN=[redacted]"), "{out}");
        assert!(!out.contains("super-secret-value"), "{out}");
        // Non-sensitive key: nothing changes.
        let line = "MODE=local runs fine";
        assert_eq!(filter.redact(line), line);
    }

    #[test]
    fn dynamic_token_redaction_uses_the_computed_basic_value() {
        // The SPEC-009 proof replayed: the shape injected into git processes
        // (Authorization: Basic base64(x-access-token:TOKEN)) is looked up
        // by its COMPUTED value — never by a test literal.
        let token = format!("gho_{}", "s3CrEt_00".repeat(4));
        let basic = nexus_core::auth::basic_auth_value(&token);
        let filter = SecretFilter::from_token(Some(&token));
        for line in [
            format!("cred {token}"),
            format!("header {basic}"),
            format!("url https://x-access-token:{token}@github.com/o/r"),
        ] {
            let out = filter.redact(&line);
            assert!(!out.contains(&token), "token brut : {out}");
            assert!(!out.contains(&basic), "forme Basic : {out}");
        }
    }
}
