//! The tray icon of `nexus serve` (SPEC-040, decision D2-A: pure-Rust
//! ksni, StatusNotifierItem/DBus, no GTK loop).
//!
//! Contractual structure:
//!
//! - the menu is ONE entry enum frozen by tests
//!   ([`menu_entries`]): exactly two entries — "Open
//!   dashboard" ([`MenuAction::OpenDashboard`]) and "Quit"
//!   ([`MenuAction::Quit`]) — separated by a separator, exact
//!   labels (mockup `assets/spec-40/`);
//! - the effects live in [`TrayActions::run`], the function the
//!   menu callback calls: it does only TWO thread-safe things
//!   (open an OS process; trigger THE shared shutdown signal
//!   [`nexus_api::server::Shutdown`]) — no access to the server state,
//!   which is what keeps the single shutdown path (SPEC-019);
//! - "Quit" = icon unregistration THEN
//!   [`Shutdown::trigger`] — the icon leaves at the click, BEFORE the
//!   drain (contract 3), and the shutdown follows the existing path (SSE
//!   streams finished, drain bounded 3 s, scans `cancelled`, lock
//!   released, exit 0);
//! - the ksni glue (DBus service, ARGB32 pixmap, tooltip, menu) is a
//!   thin shell NOT tested in CI — no SNI host exists in the
//!   harness, tests NEVER require one (contract 5); the real proof
//!   is the manual pass and the shutdown test through the internal API;
//! - the icon is derived from the single artwork source `packaging/icons/`
//!   (bare glyph, 24/32 exports documented in its README) and
//!   decoded to ARGB32 at startup ([`decode_tray_png`], tested without
//!   DBus in CI);
//! - missing SNI host (SSH session, WM without a tray, missing DBus bus):
//!   ONE log line, NON-fatal — the server starts and runs without an
//!   icon, never the reverse (contract 1); off Linux: documented no-op,
//!   the same log line.

use std::net::{IpAddr, SocketAddr};
#[cfg(target_os = "linux")]
use std::sync::Arc;

use nexus_api::server::Shutdown;

/// The embedded artwork source: bare "//" glyph without a tile, 24/32
/// exports of `packaging/icons/nexus-katana-tray.svg` (same drawing as
/// `nexus-katana.svg` — the export chain lives in its README).
#[cfg(target_os = "linux")]
const TRAY_PNG_24: &[u8] = include_bytes!("../../../packaging/icons/tray/nexus-katana-tray-24.png");
#[cfg(target_os = "linux")]
const TRAY_PNG_32: &[u8] = include_bytes!("../../../packaging/icons/tray/nexus-katana-tray-32.png");

/// The dashboard URL, built from the REAL `addr` observed after the
/// bind (contract 2: "::1 supported") — bracketed in IPv6.
#[must_use]
pub(crate) fn dashboard_url(addr: &SocketAddr) -> String {
    match addr.ip() {
        IpAddr::V4(ip) => format!("http://{ip}:{}", addr.port()),
        IpAddr::V6(_) => {
            // The bracketed host is composed outside the format literal:
            // the egress guard (http_contract) extracts the authority of
            // `http://…` literals and a bare "[" is not allowed there.
            let host = format!("[{}]", addr.ip());
            format!("http://{host}:{}", addr.port())
        }
    }
}

/// The action of a menu entry (contract 5: the enum is the
/// testable surface — the ksni glue only builds the shell from it).
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuAction {
    /// "Open dashboard" — opens the real bind URL through the
    /// standard OS binary; failure logged, non-fatal.
    OpenDashboard,
    /// "Quit" — THE SPEC-019 shutdown path (no new path).
    Quit,
}

/// A menu entry: a labeled item + its action, or the separator.
#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MenuEntry {
    Item(&'static str, MenuAction),
    Separator,
}

/// Contract labels (mockup `assets/spec-40/`, frozen by tests).
#[cfg(target_os = "linux")]
const OPEN_DASHBOARD_LABEL: &str = "Open dashboard";
#[cfg(target_os = "linux")]
const QUIT_LABEL: &str = "Quit";

/// THE menu, exactly: two entries + separator, in this order
/// (contract 2 — any entry beyond is out of scope, contract 7).
#[cfg(target_os = "linux")]
#[must_use]
pub(crate) fn menu_entries() -> Vec<MenuEntry> {
    vec![
        MenuEntry::Item(OPEN_DASHBOARD_LABEL, MenuAction::OpenDashboard),
        MenuEntry::Separator,
        MenuEntry::Item(QUIT_LABEL, MenuAction::Quit),
    ]
}

/// The OS URL-opener binary — the SAME table as
/// `crates/desktop/src/commands.rs::file_manager_binary` (contract 2):
/// `xdg-open` on Linux/BSD, `open` on macOS, `explorer` on Windows.
#[cfg(target_os = "linux")]
#[must_use]
fn open_url_binary() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        // Linux and the other Unixes (XDG).
        "xdg-open"
    }
}

/// Opens `url` with `binary` (a parameter, never a bare PATH: the test
/// injects a fake binary, pattern `commands.rs::open_with_binary`).
/// Only spawns: the browser lives its life — a light thread
/// reaps the Child (otherwise a zombie until the server exits).
#[cfg(target_os = "linux")]
fn open_url_with(binary: &str, url: &str) -> std::io::Result<()> {
    let mut child = std::process::Command::new(binary).arg(url).spawn()?;
    let _ = std::thread::Builder::new()
        .name("nexus-tray-reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

/// The menu effects, shared between the ksni glue (DBus service thread)
/// and the shutdown test (internal API, no DBus). `Send + Sync` by
/// construction: `Shutdown` is (SPEC-019), opening spawns a
/// process, unregistration is guarded by [`std::sync::OnceLock`] +
/// an atomic flag (idempotent — double click on "Quit" = clean
/// no-op, SPEC-040 risks).
#[cfg(target_os = "linux")]
pub(crate) struct TrayActions {
    /// The REAL bind URL — target of "Open dashboard".
    url: String,
    /// THE server's shared shutdown signal (`Shutdown::trigger`,
    /// idempotent) — the same handle as the ctrl-c handled inside the
    /// server task and the SIGTERM intercepted by the CLI (SPEC-019).
    shutdown: Shutdown,
    /// The opener binary (function, injectable in the harness:
    /// the failure test must never launch a real browser).
    open_with: fn(&str, &str) -> std::io::Result<()>,
    /// The icon unregistration (stops the ksni service: the icon
    /// leaves the notification area). Set after the service spawn, called
    /// by "Quit" BEFORE the trigger, then by the final cleanup of
    /// `cmd_serve` in every clean path (idempotent).
    unregister: Unregister,
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct Unregister {
    once: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
    done: std::sync::atomic::AtomicBool,
}

#[cfg(target_os = "linux")]
impl TrayActions {
    #[must_use]
    pub(crate) fn new(url: String, shutdown: Shutdown) -> Self {
        Self {
            url,
            shutdown,
            open_with: open_url_with,
            unregister: Unregister::default(),
        }
    }

    /// Sets the unregistration (once, at service spawn).
    pub(crate) fn set_unregister(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.unregister.once.set(Box::new(f));
    }

    /// Unregisters the icon (idempotent: the second call is a
    /// no-op — service already stopped at the first "Quit" click).
    fn unregister(&self) {
        if self
            .unregister
            .done
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        if let Some(f) = self.unregister.once.get() {
            f();
        }
    }

    /// The effect of a menu entry — THE function the menu callback
    /// calls (contract 5); also called by the shutdown test through
    /// the internal API, without DBus.
    pub(crate) fn run(&self, action: MenuAction) {
        match action {
            MenuAction::OpenDashboard => {
                let binary = open_url_binary();
                match (self.open_with)(binary, &self.url) {
                    Ok(()) => {
                        tracing::info!(target: "nexus_tray", url = %self.url, binary, "dashboard opened from the tray");
                    }
                    Err(error) => {
                        // Open failure (no xdg-open…): logged,
                        // NON-fatal (contract 2) — the server continues.
                        tracing::warn!(target: "nexus_tray", url = %self.url, binary, %error, "cannot open the dashboard from the tray");
                    }
                }
            }
            MenuAction::Quit => {
                tracing::info!(target: "nexus_tray", "Quit requested from the tray: unregistering the icon then shutdown via THE shared signal (SPEC-019)");
                // Contractual order (contract 3): the icon leaves the
                // notification area BEFORE the drain — immediate
                // feedback, the shutdown follows its bounded
                // course. NO new shutdown path: the same
                // `Shutdown` as ctrl-c/SIGTERM.
                self.unregister();
                self.shutdown.trigger();
            }
        }
    }
}

/// A decoded ARGB32 pixmap (ksni api: `Icon`, network-order ARGB32).
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrayPixmap {
    width: u32,
    height: u32,
    argb: Vec<u8>,
}

/// Decodes ONE embedded PNG into ARGB32 pixels (network order: A, R, G, B
/// per pixel). Tested without DBus in CI (contract 5):
/// the proof that the committed asset is a valid PNG with the
/// contractual dimensions (24/32) lives in this module's tests.
#[cfg(target_os = "linux")]
fn decode_tray_png(bytes: &[u8], expected: (u32, u32)) -> Result<TrayPixmap, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    // The rsvg-convert exports arrive as RGBA8 or palette-alpha:
    // normalize to RGBA8/RGB8 whatever the shape (palette →
    // direct), for a deterministic ARGB32 conversion.
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("tray PNG unreadable: {error}"))?;
    let mut buffer = vec![
        0_u8;
        reader
            .output_buffer_size()
            .expect("frame size after read_info")
    ];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|error| format!("tray PNG undecodable: {error}"))?;
    if (info.width, info.height) != expected {
        return Err(format!(
            "tray PNG: dimensions {}x{} —  expected {}x{}",
            info.width, info.height, expected.0, expected.1
        ));
    }
    if info.bit_depth != png::BitDepth::Eight
        || !matches!(info.color_type, png::ColorType::Rgba | png::ColorType::Rgb)
    {
        return Err(format!(
            "tray PNG: unexpected format ({:?}, {:?}) — RGBA8/RGB8 expected",
            info.color_type, info.bit_depth
        ));
    }
    let channels = if info.color_type == png::ColorType::Rgba {
        4_usize
    } else {
        3_usize
    };
    let mut argb = Vec::with_capacity(expected.0 as usize * expected.1 as usize * 4);
    for pixel in buffer[..info.buffer_size()].chunks_exact(channels) {
        let alpha = if channels == 4 { pixel[3] } else { u8::MAX };
        argb.extend_from_slice(&[alpha, pixel[0], pixel[1], pixel[2]]);
    }
    Ok(TrayPixmap {
        width: info.width,
        height: info.height,
        argb,
    })
}

/// The two contractual pixmaps, decoded at tray startup.
#[cfg(target_os = "linux")]
fn decode_tray_pixmaps() -> Result<Vec<TrayPixmap>, String> {
    Ok(vec![
        decode_tray_png(TRAY_PNG_24, (24, 24))?,
        decode_tray_png(TRAY_PNG_32, (32, 32))?,
    ])
}

// ---------------------------------------------------------------------------
// ksni glue — Linux only (D2-A: StatusNotifierItem; off Linux,
// documented no-op). Thin shell NOT tested in CI: no SNI host
// exists in the harness (contract 5); the real proof is the spec's
// manual pass and the shutdown test through the internal API.
// ---------------------------------------------------------------------------

/// The tray's shutdown handle, all platforms — `cmd_serve` holds it and
/// calls it before exit in EVERY clean path
/// (contract 3); off Linux or after a creation failure: no-op.
pub(crate) struct TrayHandle {
    #[cfg(target_os = "linux")]
    inner: Option<KsniTray>,
}

impl TrayHandle {
    fn none() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            inner: None,
        }
    }

    /// Unregisters the icon and waits for the DBus service to end (the
    /// icon is out of the notification area BEFORE the process exits).
    /// Idempotent: no-op if the icon already left ("Quit" click) or was
    /// never created (`--no-tray`, failure, off Linux).
    pub(crate) async fn shutdown(&self) {
        #[cfg(target_os = "linux")]
        if let Some(inner) = &self.inner {
            inner.shutdown().await;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = self; // empty struct off Linux
    }
}

/// Starts the tray per the contract (contracts 1 and 4) — called by
/// `cmd_serve` AFTER the bind, the lock and the startup log. Every
/// issue is ONE log line, never fatal:
///
/// - `no_tray`: short-circuit (not even the attempt);
/// - success: icon registered (menu, tooltip, 24/32 pixmaps);
/// - platform without SNI (off Linux): documented no-op;
/// - failure (missing DBus bus, no host/`StatusNotifierWatcher`):
///   the server runs without an icon.
pub(crate) async fn start(url: String, shutdown: Shutdown, no_tray: bool) -> TrayHandle {
    if no_tray {
        tracing::info!(target: "nexus_cli", "tray disabled (--no-tray)");
        return TrayHandle::none();
    }
    // Linux: real attempt (ksni/DBus); elsewhere: documented no-op
    // (D2-A), the same log line as the missing support.
    #[cfg(target_os = "linux")]
    match start_ksni(url, shutdown).await {
        Ok(inner) => {
            tracing::info!(target: "nexus_cli", "tray icon registered (menu: Open dashboard / Quit)");
            TrayHandle { inner: Some(inner) }
        }
        Err(reason) => {
            // Missing DBus bus, no `StatusNotifierWatcher` or no host
            // (SSH session, GNOME without the extension): ONE line,
            // NON-fatal — the server runs without an icon.
            tracing::warn!(target: "nexus_cli", %reason, "tray unavailable: the server runs without an icon");
            TrayHandle::none()
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (&url, &shutdown);
        tracing::info!(target: "nexus_cli", "tray unavailable on this platform");
        TrayHandle::none()
    }
}

#[cfg(target_os = "linux")]
struct KsniTray {
    handle: ksni::Handle<ServeTray>,
    actions: Arc<TrayActions>,
}

#[cfg(target_os = "linux")]
impl KsniTray {
    async fn shutdown(&self) {
        // Idempotent: already gone if "Quit" was just clicked
        // (the `Unregister` passes only once) — the second call
        // just waits for an already-stopped service to end.
        self.actions.unregister();
        self.handle.shutdown().await;
    }
}

/// The SNI tray: bare icon (glyph without a tile), contractual tooltip
/// (title "Nexus // Katana", description `nexus serve — <URL>`) and THE
/// two-entry menu. `Tray` requires `Send`: everything it carries is
/// `Send + Sync` — the actions never touch the server state.
#[cfg(target_os = "linux")]
struct ServeTray {
    icons: Vec<ksni::Icon>,
    actions: Arc<TrayActions>,
}

#[cfg(target_os = "linux")]
impl ksni::Tray for ServeTray {
    fn id(&self) -> String {
        "nexus-katana-serve".into()
    }

    fn title(&self) -> String {
        "Nexus // Katana".into()
    }

    fn status(&self) -> ksni::Status {
        ksni::Status::Active
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icons.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Nexus // Katana".into(),
            description: format!("nexus serve — {}", self.actions.url),
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        build_menu(&self.actions)
    }
}

/// The translation of the contractual entries into the ksni menu — the
/// mapping is covered by a test (structure + exact labels).
#[cfg(target_os = "linux")]
fn build_menu(actions: &Arc<TrayActions>) -> Vec<ksni::MenuItem<ServeTray>> {
    menu_entries()
        .into_iter()
        .map(|entry| match entry {
            MenuEntry::Item(label, action) => {
                let actions = Arc::clone(actions);
                ksni::menu::StandardItem {
                    label: label.into(),
                    activate: Box::new(move |_tray: &mut ServeTray| actions.run(action)),
                    ..Default::default()
                }
                .into()
            }
            MenuEntry::Separator => ksni::menu::MenuItem::Separator,
        })
        .collect()
}

#[cfg(target_os = "linux")]
async fn start_ksni(url: String, shutdown: Shutdown) -> Result<KsniTray, String> {
    let icons: Vec<ksni::Icon> = decode_tray_pixmaps()?
        .into_iter()
        .map(|pixmap| ksni::Icon {
            width: pixmap.width as i32,
            height: pixmap.height as i32,
            data: pixmap.argb,
        })
        .collect();
    let actions = Arc::new(TrayActions::new(url, shutdown));
    let tray = ServeTray {
        icons,
        actions: Arc::clone(&actions),
    };
    // The DBus connection + registration with the SNI watcher happen
    // here: any failure (missing bus, no watcher — SSH session,
    // GNOME without the AppIndicator extension, no host) surfaces as an
    // error and reduces to ONE log line on the `start` side.
    let handle = ksni::TrayMethods::spawn(tray)
        .await
        .map_err(|error| error.to_string())?;
    let unregister_handle = handle.clone();
    actions.set_unregister(move || drop(unregister_handle.shutdown()));
    Ok(KsniTray { handle, actions })
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use std::time::{Duration, Instant};

    use super::*;

    // -- Contract menu ------------------------------------------------------

    #[cfg(target_os = "linux")]
    #[test]
    fn the_menu_has_exactly_two_entries_with_a_separator() {
        // Contract 2: the order AND the labels are contractual (mockup
        // assets/spec-40/). Any entry beyond is out of scope.
        let entries = menu_entries();
        assert_eq!(
            entries,
            vec![
                MenuEntry::Item("Open dashboard", MenuAction::OpenDashboard),
                MenuEntry::Separator,
                MenuEntry::Item("Quit", MenuAction::Quit),
            ],
            "contract menu: two entries, separator, exact labels"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_ksni_menu_mapping_follows_the_contract_entries() {
        // The glue maps the contract menu WITHOUT enriching it: the
        // labels arrive exactly, the separator stays a separator, and
        // the "Quit" callback calls THE contractual function (the
        // trigger is visible on the handle).
        let shutdown = Shutdown::new();
        let actions = Arc::new(TrayActions::new("http://127.0.0.1:8311".into(), shutdown));
        let menu = build_menu(&actions);
        assert_eq!(menu.len(), 3, "two items + separator, nothing else");
        let ksni::menu::MenuItem::Standard(open) = &menu[0] else {
            panic!("entry 1: StandardItem expected");
        };
        assert_eq!(open.label, "Open dashboard");
        assert!(
            matches!(menu[1], ksni::menu::MenuItem::Separator),
            "separator in the middle"
        );
        let ksni::menu::MenuItem::Standard(quit) = &menu[2] else {
            panic!("entry 3: StandardItem expected");
        };
        assert_eq!(quit.label, "Quit");
        let mut tray = ServeTray {
            icons: Vec::new(),
            actions: Arc::clone(&actions),
        };
        (quit.activate)(&mut tray);
        assert!(
            actions.shutdown.is_triggered(),
            "\"Quit\" triggers THE shared signal"
        );
    }

    // -- URL of the real bind -----------------------------------------------

    #[test]
    fn dashboard_url_follows_the_bound_address() {
        let v4: SocketAddr = "127.0.0.1:8311".parse().expect("v4");
        assert_eq!(dashboard_url(&v4), "http://127.0.0.1:8311");
        let ephemeral: SocketAddr = "127.0.0.1:43210".parse().expect("v4");
        assert_eq!(dashboard_url(&ephemeral), "http://127.0.0.1:43210");
        let v6 = SocketAddr::new(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 8311);
        // The expected value is composed piecewise: the egress guard
        // (http_contract) extracts the authority from any `http://…`
        // literal, and a lone "[" does not pass — repo discipline.
        let expected = ["http://", "[::1]", ":8311"].concat();
        assert_eq!(dashboard_url(&v6), expected, "IPv6 bracketed (contract 2)");
    }

    // -- OS opening table (commands.rs pattern) ------------------------------

    #[cfg(target_os = "linux")]
    #[test]
    fn url_opener_binary_follows_the_os_table() {
        // The table is exhaustive and stable (SAME table as
        // crates/desktop/src/commands.rs::file_manager_binary) — the
        // test launches nothing.
        let binary = open_url_binary();
        assert!(!binary.is_empty());
        if cfg!(target_os = "linux") {
            assert_eq!(binary, "xdg-open");
        } else if cfg!(target_os = "macos") {
            assert_eq!(binary, "open");
        } else if cfg!(target_os = "windows") {
            assert_eq!(binary, "explorer");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_missing_opener_fails_and_spawns_no_visible_effect() {
        // Nonexistent binary (path with '/'): Command::spawn fails
        // BEFORE any effect — the error is returned (logged non-fatal
        // by `run`), never a panic.
        let error = open_url_with("/nonexistent/nexus-fake-opener", "http://127.0.0.1:8311")
            .expect_err("a missing binary must fail at spawn");
        assert!(error.kind() == std::io::ErrorKind::NotFound);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_opener_spawns_the_given_binary_with_the_url() {
        // Pattern of the fake binary (commands.rs): a witness script
        // writes ITS argument — the proof that the REAL URL goes to the
        // OS binary.
        let root = tempfile::tempdir().expect("tempdir");
        let witness = root.path().join("witness");
        let fake = root.path().join("fake-opener");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\nprintf '%s\\n' \"$1\" > {}\n", witness.display()),
        )
        .expect("write fake");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let url = "http://127.0.0.1:43210";
        open_url_with(fake.to_str().expect("utf8 fake"), url).expect("spawn fake");

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(written) = std::fs::read_to_string(&witness) {
                assert_eq!(
                    written.trim_end(),
                    url,
                    "the real URL reaches the OS binary"
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "witness never written by the fake opener"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    // -- Menu actions (contract 5, without DBus) -----------------------------

    #[cfg(target_os = "linux")]
    #[test]
    fn quit_action_triggers_the_shared_shutdown_signal_after_unregister() {
        // "Quit" = THE SPEC-019 path: unregister THEN `Shutdown::trigger`
        // on the shared handle. Here the unregister handle writes a
        // witness: BOTH effects happen, and the signal is idempotent on
        // the second click (double "Quit" = clean no-op, SPEC-040
        // risks).
        let shutdown = Shutdown::new();
        let actions = Arc::new(TrayActions::new(
            "http://127.0.0.1:8311".into(),
            shutdown.clone(),
        ));
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        actions.set_unregister(move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });

        assert!(!shutdown.is_triggered());
        actions.run(MenuAction::Quit);
        assert!(
            shutdown.is_triggered(),
            "\"Quit\" triggers THE shared signal (same handle as SIGINT)"
        );
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the icon is unregistered exactly once (before the drain)"
        );

        // Double click on "Quit": idempotent trigger (SPEC-019),
        // unregister already done — no side effect.
        actions.run(MenuAction::Quit);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn open_dashboard_failure_is_not_fatal() {
        // Contract 2: an open failure (no xdg-open) is logged NON-fatal
        // — `run` does not panic and the shutdown signal stays
        // INTACT. The open is injected as a failure to NEVER launch a
        // real browser from the harness.
        let shutdown = Shutdown::new();
        let mut actions = TrayActions::new("http://127.0.0.1:8311".into(), shutdown.clone());
        actions.open_with = |_binary, _url| {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no opener in harness",
            ))
        };
        actions.run(MenuAction::OpenDashboard);
        assert!(!shutdown.is_triggered(), "open NEVER stops the server");
    }

    // -- Embedded icon (decoder, without DBus) -------------------------------

    #[cfg(target_os = "linux")]
    #[test]
    fn embedded_tray_icons_decode_to_contract_sizes() {
        // The committed exports are valid PNGs, at the contractual
        // dimensions (contract 2: 24 and 32), and the ARGB32 conversion
        // produces exactly w*h*4 bytes.
        let pixmaps = decode_tray_pixmaps().expect("embedded tray PNGs decode");
        let sizes: Vec<(u32, u32)> = pixmaps.iter().map(|p| (p.width, p.height)).collect();
        assert_eq!(sizes, vec![(24, 24), (32, 32)], "contractual 24/32 exports");
        for pixmap in &pixmaps {
            assert_eq!(
                pixmap.argb.len(),
                pixmap.width as usize * pixmap.height as usize * 4,
                "ARGB32: 4 bytes per pixel"
            );
            // The glyph is ALIVE: at least one opaque pixel (a=255) and
            // one transparent pixel (a=0) — neither all-full nor
            // all-empty.
            let opaque = pixmap.argb.iter().step_by(4).any(|&a| a == 255);
            let transparent = pixmap.argb.iter().step_by(4).any(|&a| a == 0);
            assert!(opaque, "at least one glyph pixel is opaque");
            assert!(
                transparent,
                "the SNI icon background is transparent (glyph without a tile)"
            );
        }
    }

    // -- THE shutdown-through-menu test (SPEC-040 acceptance proof) --------

    /// PROCESS-lite in-process proof: "Quit" triggers EXACTLY the same
    /// handle as SIGINT and the server reaches the SAME final state
    /// (exit 0, lock removed, SSE streams ended).
    ///
    /// Equivalence chain: SIGINT → the ctrl-c handled WITHIN the server
    /// task triggers `shutdown.trigger()` (SPEC-019, proven at process
    /// level by `tests/serve_shutdown.rs`, in-process by
    /// `crates/api/tests/shutdown.rs`); here the "Quit" action — THE
    /// function the menu callback calls ([`TrayActions::run`])
    /// — is invoked THROUGH THE INTERNAL API on THE same injected
    /// signal: no DBus, no SNI host required (`--no-tray` on the
    /// harness side: the tested shutdown is identical, only the
    /// registration is skipped).
    #[cfg(target_os = "linux")]
    #[test]
    fn menu_quit_action_stops_serve_like_sigint() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let dir = tempfile::tempdir().expect("tempdir");
            let config = nexus_api::server::ServerConfig {
                bind: std::net::IpAddr::from([127, 0, 0, 1]),
                port: 0, // ephemeral: no conflict between parallel tests
                data_dir: dir.path().to_path_buf(),
                ui: nexus_api::server::UiSource::Absent,
                mirrors_dir: None,
                // SPEC-019: the historical behavior (the API installs
                // the ctrl-c) — exactly the real run of `nexus serve`.
                signal_policy: nexus_api::server::SignalPolicy::Intercept,
            };
            let shutdown = Shutdown::new();
            let task = tokio::spawn(crate::run_serve(config, shutdown.clone(), true));

            // The lock appears AFTER the bind (it carries the real port).
            let entry = wait_for_lock(dir.path()).await;

            // A tab keeps the SSE stream open (the pre-SPEC-019 bug must
            // NOT come back: the shutdown still hands control back).
            let sse = open_sse(entry.port).await;

            // The "Quit" action THROUGH THE INTERNAL API — the same
            // function as the menu callback — on THE server's shared
            // signal.
            let actions = Arc::new(TrayActions::new(
                dashboard_url(&format!("127.0.0.1:{}", entry.port).parse().expect("addr")),
                shutdown.clone(),
            ));
            let witness = dir.path().join("tray-unregister-witness");
            let written = witness.clone();
            actions.set_unregister(move || {
                std::fs::write(&written, b"icon gone").expect("write witness");
            });

            assert!(
                !shutdown.is_triggered(),
                "before the click, the signal is intact"
            );
            actions.run(MenuAction::Quit);
            assert!(
                shutdown.is_triggered(),
                "\"Quit\" triggers THE shared signal — same handle as SIGINT"
            );
            assert_eq!(
                std::fs::read(&witness).expect("unregister witness"),
                b"icon gone",
                "the icon is unregistered BEFORE the drain (immediate feedback)"
            );

            // The SSE streams end (bounded EOF — SPEC-019).
            assert!(
                stream_closes(sse).await,
                "the open SSE stream closes at shutdown"
            );

            // The server hands control back: exit 0, lock removed — the
            // SAME final state as a SIGINT (serve_shutdown.rs tests).
            let code = tokio::time::timeout(Duration::from_secs(20), task)
                .await
                .expect("bounded shutdown: the server hands control back with an open SSE")
                .expect("the serve task does not panic");
            assert_eq!(code, 0, "clean shutdown: exit 0");
            assert!(
                !matches!(
                    nexus_api::lock::read_lock(&nexus_api::lock::lock_path(dir.path())),
                    Ok(Some(_))
                ),
                "the nexus.lock lock is removed at shutdown"
            );
        });
    }

    /// Waits (max 10 s) for the lock to appear and returns it
    /// (`serve_lock.rs` pattern).
    #[cfg(target_os = "linux")]
    async fn wait_for_lock(data_dir: &std::path::Path) -> nexus_api::lock::LockEntry {
        let path = nexus_api::lock::lock_path(data_dir);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match nexus_api::lock::read_lock(&path) {
                Ok(Some(entry)) => return entry,
                Ok(None) if Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Ok(None) => panic!("nexus.lock never appeared under {}", data_dir.display()),
                Err(error) => panic!("nexus.lock unreadable while serve runs: {error}"),
            }
        }
    }

    /// Opens the `/api/events` SSE stream (raw tokio socket) and
    /// returns it once the headers are read (pattern:
    /// `crates/api/tests/shutdown.rs`).
    #[cfg(target_os = "linux")]
    async fn open_sse(port: u16) -> tokio::net::TcpStream {
        use tokio::io::AsyncWriteExt;
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        let request = format!(
            "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.expect("write");
        stream.flush().await.expect("flush");
        let mut head = Vec::new();
        let mut byte = [0_u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            let read = tokio::io::AsyncReadExt::read(&mut stream, &mut byte)
                .await
                .expect("read headers");
            assert!(
                read > 0,
                "connection closed before headers: {}",
                String::from_utf8_lossy(&head)
            );
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head).to_string();
        assert!(
            head.starts_with("HTTP/1.1 200"),
            "SSE must open with 200, got {head}"
        );
        stream
    }

    /// Does the SSE client see the stream CLOSE (bounded EOF/RST)? Only
    /// a timeout means "still open" (the defect fixed by SPEC-019).
    #[cfg(target_os = "linux")]
    async fn stream_closes(mut stream: tokio::net::TcpStream) -> bool {
        use tokio::io::AsyncReadExt;
        let mut byte = [0_u8; 1];
        loop {
            match tokio::time::timeout(Duration::from_secs(10), stream.read(&mut byte)).await {
                Err(_) => return false,
                Ok(Err(_)) => return true, // RST: the stream is over too
                Ok(Ok(0)) => return true,  // clean EOF
                Ok(Ok(_)) => continue,     // one more event
            }
        }
    }
}
