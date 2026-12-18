//! The shared shutdown signal (SPEC-019): a single `watch` channel links the
//! trigger (ctrl-c handled by `serve`, SIGTERM intercepted by the CLI,
//! injected trigger — tests, integrations) to the consumers, first among
//! them the `/api/events` SSE streams.
//!
//! Why it exists: before SPEC-019, ctrl-c only started
//! the drain of `axum::serve(...).with_graceful_shutdown` — but an SSE
//! stream had NO stop condition, the drain waited for the close of
//! all the connections that never came. At the user's:
//! `Ctrl-C` on `nexus serve` did not hand back control while a dashboard
//! tab was open — the process stayed alive, kept the port and
//! the `nexus.lock` lock.
//!
//! `watch` (and not a `CancellationToken`): zero new dependency —
//! the workspace pin `tokio-stream` (SSE companion of the crate) already
//! carries the adapter — and the intended multi-consumer semantics: each
//! SSE stream holds its own receiver and ends at the trigger,
//! whatever the others do.
//!
//! The channel carries a `bool` (shutdown triggered?): [`Shutdown::wait`]
//! reads the CURRENT value (`borrow_and_update`) before waiting for the
//! next send — a stream opened AFTER the trigger (reconnection during
//! shutdown) ends immediately, without depending on the "seen" state of a
//! clone or a race with the sender.

use std::sync::Arc;

use nexus_core::git::CancelFlag;

/// The shared shutdown signal (SPEC-019) — clonable, a single `watch`
/// channel under an [`Arc`]: [`Shutdown::trigger`] is idempotent, each
/// [`Shutdown::wait`] resolves at the trigger (or immediately if it has
/// already happened). One instance lives in [`crate::server::AppState`];
/// SSE streams receive it at every request (the state is cloned per
/// connection).
#[derive(Debug, Clone)]
pub struct Shutdown {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    tx: tokio::sync::watch::Sender<bool>,
    rx: tokio::sync::watch::Receiver<bool>,
    /// The git cancellation flag carried BY THIS signal (SPEC-029): each
    /// server owns its own — git calls born under its scope
    /// ([`nexus_core::git::scoped_cancel`], set by `MirrorManager` and
    /// the scan layer) get killed with their group when THIS signal
    /// triggers, never when another server stops.
    cancel: CancelFlag,
}

impl Default for Shutdown {
    fn default() -> Self {
        Self::new()
    }
}

impl Shutdown {
    #[must_use]
    pub fn new() -> Self {
        let (tx, rx) = tokio::sync::watch::channel(false);
        Self {
            inner: Arc::new(Inner {
                tx,
                rx,
                cancel: CancelFlag::new(),
            }),
        }
    }

    /// Triggers the shutdown (idempotent: further triggers are
    /// no-ops — two signals arriving together are one).
    ///
    /// SPEC-029 order: the `watch` channel goes FIRST (the jobs listen
    /// to the signal — their runs are closed `cancelled` by the
    /// SPEC-023/024 semantics BEFORE the kill can let the "scan
    /// issue" branch of their `select` win), then the git flag goes —
    /// children killed with their group a few milliseconds later.
    pub fn trigger(&self) {
        let _ = self.inner.tx.send(true);
        self.inner.cancel.request();
    }

    /// The git cancellation flag carried by THIS signal (SPEC-029): the
    /// app state construction hands it to the `MirrorManager` and the
    /// scan layer, so every git call of the server is born
    /// in ITS scope.
    #[must_use]
    pub fn git_cancel(&self) -> CancelFlag {
        self.inner.cancel.clone()
    }

    /// Is the shutdown already triggered?
    #[must_use]
    pub fn is_triggered(&self) -> bool {
        *self.inner.rx.borrow()
    }

    /// Waits for the trigger. Resolves IMMEDIATELY if the shutdown has
    /// already happened (reconnection during shutdown: the stream ends
    /// at once); the loop covers the window between the value read and
    /// the wait (a trigger in that gap is properly seen).
    pub async fn wait(&self) {
        let mut rx = self.inner.rx.clone();
        loop {
            if *rx.borrow_and_update() {
                return;
            }
            // Err = sender gone without a send: impossible here (the Arc
            // keeps the sender alive as long as the signal);
            // treated as a shutdown out of caution.
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wait_resolves_when_triggered() {
        let shutdown = Shutdown::new();
        let listener = shutdown.clone();
        let waiter = tokio::spawn(async move {
            listener.wait().await;
        });
        // One loop turn: the waiter is indeed blocked waiting.
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(!shutdown.is_triggered(), "nothing triggers before trigger");
        shutdown.trigger();
        tokio::time::timeout(std::time::Duration::from_secs(1), waiter)
            .await
            .expect("wait must resolve on trigger")
            .expect("task");
        assert!(shutdown.is_triggered());
    }

    #[tokio::test]
    async fn wait_resolves_immediately_when_already_triggered() {
        // Reconnection during shutdown: the stream opened AFTER the
        // trigger ends without waiting for a second send.
        let shutdown = Shutdown::new();
        shutdown.trigger();
        let started = std::time::Instant::now();
        tokio::time::timeout(std::time::Duration::from_secs(1), shutdown.wait())
            .await
            .expect("wait must resolve right away when already triggered");
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
    }

    #[tokio::test]
    async fn clones_share_one_signal_and_trigger_is_idempotent() {
        let shutdown = Shutdown::new();
        let a = shutdown.clone();
        let b = shutdown.clone();
        let waiter = tokio::spawn(async move {
            a.wait().await;
            b.wait().await;
        });
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        shutdown.trigger();
        shutdown.trigger(); // idempotent: nothing to see on the receivers side
        tokio::time::timeout(std::time::Duration::from_secs(1), waiter)
            .await
            .expect("both waits must resolve on ONE trigger")
            .expect("task");
    }
}
