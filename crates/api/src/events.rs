//! Server events (`/api/events`, SSE — SPEC-005 extended by SPEC-013):
//! scan progress. Four application events (`scan.started`,
//! `scan.progress`, `scan.done`, `scan.failed`), an incremental `id:` on
//! each — the `Last-Event-ID` resume replays the missing events
//! from an in-memory ring — plus the heartbeats (`: ping` every 15 s)
//! that come from axum's `Sse::keep_alive`. The live stream ENDS at the
//! shared shutdown signal (SPEC-019) — without it, axum's graceful drain
//! waited for a close that never came and `Ctrl-C` never handed
//! back control. This module only broadcasts; the orchestration
//! (`crate::scan`) emits.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;
use tokio::sync::broadcast;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::{BroadcastStream, ReceiverStream};

/// Size of the resume ring (`Last-Event-ID`): a reconnecting client
/// replays at most this many missing events.
const REPLAY_CAPACITY: usize = 1024;

/// Application event broadcast to SSE clients. The name (`event:`) carries
/// the nature (SPEC-013 table), the payload (`data:`) is the exact JSON of
/// the table; the incremental `id:` is set by [`Events::send`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanEvent {
    /// `scan.started` | `scan.progress` | `scan.done` | `scan.failed`.
    pub name: &'static str,
    /// JSON payload (`data:`).
    pub data: serde_json::Value,
}

impl ScanEvent {
    /// Start of a scan: `{ project_id, kind }` (kind = nature of the run).
    #[must_use]
    pub fn started(project_id: i64, kind: &str) -> Self {
        Self {
            name: "scan.started",
            data: json!({ "project_id": project_id.to_string(), "kind": kind }),
        }
    }

    /// Progress: `{ project_id, step, files_done, files_total? }`.
    #[must_use]
    pub fn progress(
        project_id: i64,
        step: &str,
        files_done: u64,
        files_total: Option<u64>,
    ) -> Self {
        let mut data = json!({
            "project_id": project_id.to_string(),
            "step": step,
            "files_done": files_done,
        });
        if let Some(total) = files_total {
            data["files_total"] = json!(total);
        }
        Self {
            name: "scan.progress",
            data,
        }
    }

    /// Successful end: `{ project_id, duration_ms, snapshots_written }`.
    #[must_use]
    pub fn done(project_id: i64, duration_ms: i64, snapshots_written: u64) -> Self {
        Self {
            name: "scan.done",
            data: json!({
                "project_id": project_id.to_string(),
                "duration_ms": duration_ms,
                "snapshots_written": snapshots_written,
            }),
        }
    }

    /// Failed end: `{ project_id, error, duration_ms }` — the message
    /// (SPEC-008 taxonomy reworded for the screen, SPEC-023) and the total
    /// duration of the run, same definition as `scan.done` (SPEC-023: the
    /// failure modal displays both).
    #[must_use]
    pub fn failed(project_id: i64, error: &str, duration_ms: i64) -> Self {
        Self {
            name: "scan.failed",
            data: json!({
                "project_id": project_id.to_string(),
                "error": error,
                "duration_ms": duration_ms,
            }),
        }
    }

    /// The full SSE event (`event:` + `id:` + `data:`).
    fn to_sse(&self, id: u64) -> axum::response::sse::Event {
        axum::response::sse::Event::default()
            .event(self.name)
            .id(id.to_string())
            .data(self.data.to_string())
    }
}

/// Shared broadcaster (a single channel, bounded capacity: a slow client loses
/// events, the server never blocks) + in-memory ring for the
/// `Last-Event-ID` resume (SPEC-013).
#[derive(Debug, Clone)]
pub struct Events {
    tx: broadcast::Sender<(u64, ScanEvent)>,
    /// Ring of the last broadcast events `(id, event)` — the resume
    /// replays `id > Last-Event-ID` (at most [`REPLAY_CAPACITY`]).
    replay: std::sync::Arc<Mutex<VecDeque<(u64, ScanEvent)>>>,
    /// Global id counter (increasing, never reused).
    next_id: std::sync::Arc<AtomicU64>,
}

impl Default for Events {
    fn default() -> Self {
        Self::new()
    }
}

impl Events {
    #[must_use]
    pub fn new() -> Self {
        Self {
            tx: broadcast::channel(64).0,
            replay: std::sync::Arc::new(Mutex::new(VecDeque::with_capacity(REPLAY_CAPACITY))),
            next_id: std::sync::Arc::new(AtomicU64::new(1)),
        }
    }

    /// Broadcasts an event (no subscriber = no-op) and stores it in
    /// the resume ring. Returns the incremental `id` set on the event.
    pub fn send(&self, event: ScanEvent) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut ring = self.replay.lock().expect("events replay ring poisoned");
            ring.push_back((id, event.clone()));
            while ring.len() > REPLAY_CAPACITY {
                ring.pop_front();
            }
        }
        // Err = no recipient: normal, the UI is not connected.
        let _ = self.tx.send((id, event));
        id
    }

    /// The SSE stream of upcoming events (heartbeat handled by `Sse`),
    /// preceded by the REPLAY of missing events when the client
    /// reconnects with `Last-Event-ID: n` (every `id > n` known to
    /// the ring; beyond capacity, what is lost is lost —
    /// the UI catches up afterwards through its silent reloads). A
    /// FIRST client (no `Last-Event-ID`) replays nothing.
    ///
    /// SPEC-019: the live stream ENDS at the shared shutdown signal —
    /// the server's graceful drain can then finish instead of waiting
    /// for the close of a connection that never comes. The replay (already
    /// in memory) always goes first.
    ///
    /// Mechanics: a small bridge task serves the broadcast events into
    /// an mpsc channel and STOPS at the signal — the channel closes
    /// (sender dropped), the `ReceiverStream` ends, the SSE response
    /// closes cleanly (the client sees an EOF, not a process killed
    /// under it). `tokio-stream` carries no `take_until` adapter (a
    /// `futures` specialty, not introduced for a single route); the
    /// bridge gives the exact semantics with the existing dependencies
    /// and correct wake-ups by construction (a stream with no event at
    /// all — no scan running — still ends at the signal). One task per
    /// SSE connection: it also dies when the client leaves
    /// (`send` failing) or when the broadcaster disappears.
    /// Takes `self` by value ([`Events`] is `Clone`): the returned stream
    /// depends on no borrow (edition 2024, `impl Trait` capture).
    pub fn stream(
        self,
        last_event_id: Option<u64>,
        shutdown: crate::shutdown::Shutdown,
    ) -> impl futures_core::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>
    {
        let replay = self.replay_after(last_event_id);
        let rx = self.tx.subscribe();
        let replayed =
            tokio_stream::iter(replay.into_iter().map(|(id, event)| Ok(event.to_sse(id))));
        let (bridge_tx, bridge_rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            let mut live = BroadcastStream::new(rx);
            loop {
                tokio::select! {
                    item = live.next() => match item {
                        Some(Ok((id, event))) => {
                            // The SSE client left (response closed):
                            // nothing left to serve, the task stops.
                            if bridge_tx.send(Ok(event.to_sse(id))).await.is_err() {
                                return;
                            }
                        }
                        // A lagging subscriber lost events: continue.
                        Some(Err(_lagged)) => continue,
                        // The broadcaster (`Events`) disappears: end of stream.
                        None => return,
                    },
                    // SPEC-019: the shared shutdown signal — end of stream.
                    _ = shutdown.wait() => return,
                }
            }
        });
        replayed.chain(ReceiverStream::new(bridge_rx))
    }

    /// The subset of the ring to replay for `Last-Event-ID: last`:
    /// the `id > last` in emission order, NOTHING without `Last-Event-ID`
    /// (a first client does not catch up on history).
    #[must_use]
    fn replay_after(&self, last_event_id: Option<u64>) -> Vec<(u64, ScanEvent)> {
        self.replay
            .lock()
            .expect("events replay ring poisoned")
            .iter()
            .filter(|(id, _)| last_event_id.is_some_and(|last| *id > last))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_assign_incremental_ids() {
        let events = Events::new();
        let first = events.send(ScanEvent::started(7, "cold"));
        let second = events.send(ScanEvent::done(7, 1234, 3));
        assert_eq!(first, 1);
        assert_eq!(second, 2, "incremental ids, starting at 1");
    }

    #[test]
    fn event_payloads_match_the_spec_table() {
        let started = ScanEvent::started(7, "cold");
        assert_eq!(started.name, "scan.started");
        assert_eq!(started.data, json!({ "project_id": "7", "kind": "cold" }));
        let progress = ScanEvent::progress(7, "files", 128, Some(300));
        assert_eq!(
            progress.data,
            json!({ "project_id": "7", "step": "files", "files_done": 128, "files_total": 300 })
        );
        let progress_open = ScanEvent::progress(7, "log", 0, None);
        assert!(
            progress_open.data.get("files_total").is_none(),
            "files_total is optional (absent when unknown)"
        );
        let done = ScanEvent::done(7, 1234, 3);
        assert_eq!(
            done.data,
            json!({ "project_id": "7", "duration_ms": 1234, "snapshots_written": 3 })
        );
        let failed = ScanEvent::failed(7, "ref not found: main", 1500);
        assert_eq!(
            failed.data,
            json!({ "project_id": "7", "error": "ref not found: main", "duration_ms": 1500 })
        );
    }

    #[test]
    fn last_event_id_replays_missing_events() {
        let events = Events::new();
        let first = events.send(ScanEvent::started(1, "cold"));
        let second = events.send(ScanEvent::progress(1, "files", 10, Some(10)));
        let third = events.send(ScanEvent::done(1, 500, 2));

        // A client coming back with Last-Event-ID = first id replays
        // the later events, in order.
        let replayed = events.replay_after(Some(first));
        assert_eq!(
            replayed.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![second, third],
            "resume: the missing events, in order"
        );
        // Beyond the last known id: nothing to replay.
        assert!(events.replay_after(Some(third)).is_empty());
        // A FIRST client (no Last-Event-ID) replays nothing: past
        // events are not history to catch up on.
        assert!(events.replay_after(None).is_empty());
    }

    // -------------------------------------------------------------------
    // SPEC-019: the live stream ENDS on the shared shutdown signal —
    // without that end, the graceful drain of the server waited for a
    // close that never came (ctrl-c without effect, SSE left open).
    // -------------------------------------------------------------------

    #[tokio::test]
    async fn stream_ends_when_the_shutdown_signal_fires() {
        let events = Events::new();
        let shutdown = crate::shutdown::Shutdown::new();
        let mut stream = std::pin::pin!(events.clone().stream(None, shutdown.clone()));
        // The stream is open, the shutdown is triggered: exhausting the
        // stream (empty replay + live cut) must FINISH — otherwise the
        // test would hang until the timeout like the pre-SPEC-019 server.
        shutdown.trigger();
        let drained = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while stream.as_mut().next().await.is_some() {}
        })
        .await;
        assert!(
            drained.is_ok(),
            "the SSE stream must END on the shutdown signal (SPEC-019)"
        );
    }

    #[tokio::test]
    async fn replay_still_passes_before_the_shutdown_end() {
        // The Last-Event-ID resume stays EXACT (SPEC-019 contract: nothing
        // else changes): the replay passes in full before the end of the
        // stream triggered by the signal.
        let events = Events::new();
        let shutdown = crate::shutdown::Shutdown::new();
        let first = events.send(ScanEvent::started(9, "cold"));
        let _second = events.send(ScanEvent::done(9, 42, 1));
        let mut stream = std::pin::pin!(events.clone().stream(Some(first), shutdown.clone()));
        shutdown.trigger();
        let mut items = Vec::new();
        let drained = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while let Some(item) = stream.as_mut().next().await {
                items.push(item.expect("infallible"));
            }
        })
        .await;
        assert!(drained.is_ok(), "the stream must end on the signal");
        assert_eq!(
            items.len(),
            1,
            "the replay (id > first) passes in full before the signal-borne end"
        );
    }
}
