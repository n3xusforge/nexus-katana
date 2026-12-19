//! `tracing` logging (SPEC-013) — the initialization shared by the
//! TWO binaries (`nexus-cli`, `nexus-desktop`); the web server stays on
//! stdout alone:
//!
//! - `EnvFilter` filter: `RUST_LOG` overrides, default `info` with scan
//!   spans at `debug` (`info,nexus_scan=debug`);
//! - stdout output; the desktop adds the file
//!   `<data_dir>/logs/nexus.log` with simple rotation (5 files of
//!   5 MB, [`rotating::RotatingLog`]);
//! - **dedicated anti-secret filter** ([`secrets::SecretFilter`] + [`SecretWriter`])
//!   applied AT WRITE TIME: no line leaves (stdout or file) without
//!   passing through redaction — GitHub token (exact keyring value + computed
//!   shapes `Authorization: Basic base64(x-access-token:…)`), GitHub token
//!   patterns, legacy `.env` paths, sensitive `KEY=value` pairs.
//!   The SPEC-009 proof (anti-leak) is replayed on the logs: the tests
//!   compare against a COMPUTED value (never a literal), zero occurrences
//!   expected in the formatted output;
//! - `FmtSpan::CLOSE`: named spans (`scan`, `http_request`,
//!   `migrate`) print at close with their duration.

pub mod rotating;
pub mod secrets;

use std::path::PathBuf;
use std::sync::Arc;

use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer as _;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use self::secrets::SecretFilter;

/// The default filter: `info` everywhere, scan spans at `debug`
/// (SPEC-013: "`RUST_LOG` overrides (default: `info`, scan spans at
/// `debug`")). `RUST_LOG` replaces this value ENTIRELY.
///
/// `zbus=warn`: the DBus driver (which arrived with the SPEC-040 tray —
/// ksni) traces its handshakes/transport spans at `info` on the desktop
/// bus session; without it, every `nexus serve` with an icon would pollute
/// the startup log with dozens of internal lines. Our own
/// tray lines stay at `info` (target `nexus_cli`/`nexus_tray`).
pub const DEFAULT_FILTER: &str = "info,nexus_scan=debug,zbus=warn";

/// Log initialization configuration.
#[derive(Debug, Clone, Default)]
pub struct LogInit {
    /// Additional file (desktop only: `<data_dir>/logs/nexus.log`,
    /// rotation 5 × 5 MB). `None` = stdout only (CLI, `nexus serve`).
    pub file: Option<PathBuf>,
    /// Dynamic secret to redact (the GitHub token from the keyring, when
    /// readable): the raw value AND its computed shapes (Authorization
    /// Basic) are banned from every written line.
    pub token: Option<String>,
}

/// Initializes the global subscriber (called ONCE, at binary startup).
/// Layers: stdout (+ desktop file), each with the
/// same filter (`RUST_LOG` or [`DEFAULT_FILTER`]) and the same
/// anti-secret filter at write time.
///
/// # Errors
/// The file is unreachable (`logs/` not creatable…): returns `Err` —
/// the caller (desktop) degrades to stdout alone with a warning,
/// never a crash.
pub fn init(opts: LogInit) -> Result<(), String> {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    let filter_file = filter.clone();
    let secret = Arc::new(SecretFilter::from_token(opts.token.as_deref()));

    let stdout_layer = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_ansi(false)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
        .with_writer(SecretWriter::new(std::io::stdout, Arc::clone(&secret)))
        .with_filter(filter);

    let registry = tracing_subscriber::registry().with(stdout_layer);
    match opts.file {
        Some(path) => {
            let log = rotating::RotatingLog::open(&path, rotating::MAX_BYTES, rotating::KEEP_FILES)
                .map_err(|error| format!("log file {}: {error}", path.display()))?;
            let file_layer = tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_ansi(false)
                .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
                .with_writer(SecretWriter::new(
                    std::sync::Mutex::new(log),
                    Arc::clone(&secret),
                ))
                .with_filter(filter_file);
            registry.with(file_layer).init();
        }
        None => {
            registry.init();
        }
    }
    Ok(())
}

/// Redacting writer: EVERYTHING `tracing-subscriber` prints (events,
/// span closes) passes through [`SecretFilter::redact`] before reaching
/// the sink (stdout or file). A single `write_all` per event in
/// the default `fmt` format — redaction can never split a line
/// in two.
#[derive(Debug, Clone)]
pub struct SecretWriter<W> {
    inner: W,
    filter: Arc<SecretFilter>,
}

impl<W> SecretWriter<W> {
    #[must_use]
    pub fn new(inner: W, filter: Arc<SecretFilter>) -> Self {
        Self { inner, filter }
    }
}

impl<'a, W> tracing_subscriber::fmt::MakeWriter<'a> for SecretWriter<W>
where
    W: tracing_subscriber::fmt::MakeWriter<'a> + 'static,
    W::Writer: std::io::Write,
{
    type Writer = SecretWriterGuard<W::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        SecretWriterGuard {
            inner: self.inner.make_writer(),
            filter: Arc::clone(&self.filter),
        }
    }
}

/// The per-event writer: each `write` is redacted in
/// full (the formatted line arrives in one block).
pub struct SecretWriterGuard<W> {
    inner: W,
    filter: Arc<SecretFilter>,
}

impl<W: std::io::Write> std::io::Write for SecretWriterGuard<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        let redacted = self.filter.redact(&text);
        self.inner.write_all(redacted.as_bytes())?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    /// A memory sink to capture the formatted output (like a stdout).
    #[derive(Clone, Default)]
    struct Buffer(Arc<StdMutex<Vec<u8>>>);

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buffer {
        type Writer = BufferGuard;

        fn make_writer(&'a self) -> Self::Writer {
            BufferGuard(self.0.clone())
        }
    }

    struct BufferGuard(Arc<StdMutex<Vec<u8>>>);

    impl std::io::Write for BufferGuard {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("buffer").extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The tests' token is COMPUTED (never a literal): a plausible
    /// value + its exact `Authorization: Basic base64(...)` shape.
    fn computed_token() -> String {
        format!("ghp_{}", "Nxs4k9".repeat(7))
    }

    fn format_into(filter: &Arc<SecretFilter>, record: impl FnOnce()) -> String {
        let buffer = Buffer::default();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_ansi(false)
                .with_writer(SecretWriter::new(buffer.clone(), Arc::clone(filter))),
        );
        tracing::subscriber::with_default(subscriber, record);
        let out = buffer.0.lock().expect("buffer").clone();
        String::from_utf8(out).expect("utf8 log")
    }

    #[test]
    fn raw_token_value_never_reaches_the_output() {
        let token = computed_token();
        let filter = Arc::new(SecretFilter::from_token(Some(&token)));
        let out = format_into(&filter, || {
            tracing::info!(token = %token, "auth ok");
            tracing::info!("copied value: {token}");
        });
        assert!(
            !out.contains(token.as_str()),
            "the token value must be redacted — output: {out}"
        );
        assert!(out.contains("[redacted]"), "marker present: {out}");
        assert!(
            out.contains("auth ok"),
            "the rest of the message passes: {out}"
        );
    }

    #[test]
    fn computed_basic_auth_value_is_banned_too() {
        // The EXACT shape injected into git processes (SPEC-009
        // `basic_auth_value`): computed, never written in clear.
        let token = computed_token();
        let basic = nexus_core::auth::basic_auth_value(&token);
        let filter = Arc::new(SecretFilter::from_token(Some(&token)));
        let out = format_into(&filter, || {
            tracing::debug!(header = %basic, "credential prepared");
            // The BASIC shape without a registered dynamic secret is also
            // redacted by the `Basic <base64>` pattern.
            let filter2 = Arc::new(SecretFilter::from_token(None));
            let out2 = format_into(&filter2, || {
                tracing::debug!("header: {basic}");
            });
            assert!(
                !out2.contains(basic.as_str()),
                "`Basic base64(...)` redacted even without a dynamic token: {out2}"
            );
        });
        assert!(
            !out.contains(basic.as_str()),
            "the computed Basic shape must NEVER reach the output: {out}"
        );
    }

    #[test]
    fn github_token_shapes_are_redacted_without_dynamic_secret() {
        let token = computed_token();
        let filter = Arc::new(SecretFilter::from_token(None));
        let out = format_into(&filter, || {
            tracing::info!("received {token} in a message");
        });
        assert!(
            !out.contains(token.as_str()),
            "ghp_* pattern redacted without dynamic registration: {out}"
        );
    }

    #[test]
    fn legacy_env_paths_are_excluded_from_logs() {
        let filter = Arc::new(SecretFilter::from_token(None));
        let out = format_into(&filter, || {
            tracing::info!("read legacy /home/dev/proj/.env and ./configs/.env.local");
            tracing::info!("plain .env mention alone stays");
        });
        assert!(
            !out.contains("/home/dev/proj/.env"),
            "legacy .env path redacted: {out}"
        );
        assert!(
            !out.contains("./configs/.env.local"),
            "relative .env path redacted: {out}"
        );
        assert!(out.contains("[redacted-env-path]"), "marker present: {out}");
        assert!(
            out.contains("plain .env mention alone stays"),
            "a mention without a path is not a secret: {out}"
        );
    }

    #[test]
    fn sensitive_key_value_pairs_are_redacted() {
        let filter = Arc::new(SecretFilter::from_token(None));
        let out = format_into(&filter, || {
            tracing::info!("GITHUB_TOKEN=abcdef123456 in env dump");
        });
        assert!(
            !out.contains("abcdef123456"),
            "sensitive env value redacted: {out}"
        );
        assert!(
            out.contains("GITHUB_TOKEN=[redacted]"),
            "key kept, value redacted: {out}"
        );
    }

    #[test]
    fn span_close_lines_pass_through_the_filter() {
        // The span close (FmtSpan::CLOSE) goes through the same
        // redacting writer: a sensitive span field never reaches the output.
        let token = computed_token();
        let filter = Arc::new(SecretFilter::from_token(Some(&token)));
        let buffer = Buffer::default();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_ansi(false)
                .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
                .with_writer(SecretWriter::new(buffer.clone(), Arc::clone(&filter))),
        );
        tracing::subscriber::with_default(subscriber, || {
            let span = tracing::info_span!("job", token = %token);
            let _guard = span.enter();
        });
        let out = String::from_utf8(buffer.0.lock().expect("buffer").clone()).expect("utf8");
        assert!(
            !out.contains(token.as_str()),
            "span field redacted, close included: {out}"
        );
    }

    #[test]
    fn default_filter_puts_scan_spans_at_debug() {
        // REAL polarity, measured on the output: under the default filter,
        // a debug event on `nexus_scan` passes, a general debug is
        // filtered, a general info passes.
        let buffer = Buffer::default();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_ansi(false)
                .with_writer(SecretWriter::new(
                    buffer.clone(),
                    Arc::new(SecretFilter::from_token(None)),
                ))
                .with_filter(EnvFilter::new(DEFAULT_FILTER)),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!(target: "nexus_scan", "scan span line");
            tracing::debug!(target: "nexus_other", "general debug line");
            tracing::info!(target: "nexus_other", "general info line");
        });
        let out = String::from_utf8(buffer.0.lock().expect("buffer").clone()).expect("utf8");
        assert!(
            out.contains("scan span line"),
            "nexus_scan debug active at the default: {out}"
        );
        assert!(
            !out.contains("general debug line"),
            "general debug filtered at the default: {out}"
        );
        assert!(
            out.contains("general info line"),
            "general info active at the default: {out}"
        );
    }
}
