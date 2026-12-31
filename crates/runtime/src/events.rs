//! Application event bus: monotonic sequence numbers, typed events and broadcast fan-out.
//!
//! Every state change that the UI cares about is published as an [`EventEnvelope`]
//! `{ seq, event }`. `seq` is a single global counter starting at `1` (it never resets
//! while the process lives), so clients can drop stale snapshots and detect gaps.
//! Delivery is best-effort broadcast: when there are no subscribers `emit` is a no-op
//! that still consumes a sequence number. A slow subscriber observes
//! [`tokio::sync::broadcast::error::RecvError::Lagged`]; the event pump in the Tauri
//! layer reacts by emitting [`AppEvent::ResyncRequired`] (see
//! [`EventBus::emit_resync_required`]).

use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use wingui_core::{ProviderId, ProviderStatus};

use crate::elevation::HelperState;
use crate::jobs::{BatchSnapshot, JobSnapshot};
use crate::settings::Settings;

/// Default broadcast capacity (number of envelopes buffered per subscriber).
pub const DEFAULT_EVENT_CAPACITY: usize = 1024;

/// Which dataset changed and should be re-fetched by the UI (cache invalidation signal).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataScope {
    /// Installed package list.
    Installed,
    /// Available upgrades list.
    Upgrades,
    /// Configured sources (reserved for T5.1).
    Sources,
    /// Provider registry/statuses.
    Providers,
    /// Job history changed: the UI should re-fetch `list_history`.
    ///
    /// Emitted by the runtime whenever persisted history rows are created or changed:
    ///
    /// * once per submitted job (after the row is inserted, right after the queued
    ///   `JobUpdated`) and once per `UpgradeAll` batch (both after insert and *after*
    ///   the queued/batch events);
    /// * once after a job (or a group of queued jobs of a cancelled batch) reaches a
    ///   terminal state, **after** the SQLite write succeeded — so a `list_history` call
    ///   triggered by this event always sees the persisted final row;
    /// * after `shutdown` persisted active jobs as `Interrupted(AppExit)`;
    /// * from `AppService::start` when crash recovery rewrote unfinished rows to
    ///   `Interrupted(AppRestart)`.
    ///
    /// It is never emitted for rejected submissions, failed persistence, provider errors
    /// while refreshing lists, or `ResyncRequired`. The runtime itself does not re-query
    /// history in response, so UI invalidation cannot recurse.
    History,
}

/// Event delivered to subscribers of the [`EventBus`].
///
/// Serialized adjacently tagged: `{"type":"job_updated","data":{...}}`; the unit variant
/// is `{"type":"resync_required"}`.
///
/// The `JobUpdated` variant intentionally carries the full [`JobSnapshot`] by value (the
/// contract shape consumed by the IPC layer); the enum is therefore larger than the
/// other variants.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum AppEvent {
    /// A job snapshot changed (created, started, progress, cancelled, finished, ...).
    /// Carries the full snapshot; consumers must apply only newer `revision`s.
    JobUpdated(JobSnapshot),
    /// A batch snapshot changed (created, progress summary, completed, cancelled).
    BatchUpdated(BatchSnapshot),
    /// Data behind a cached query changed; UI should re-fetch that scope.
    DataChanged {
        /// Dataset that changed.
        scope: DataScope,
    },
    /// Cached health/status of a provider changed.
    ProviderStatusChanged(ProviderStatus),
    /// The elevated helper connection state changed (`inactive`, `starting`, `active`,
    /// `unavailable`). Emitted on every transition; carries the full new state.
    HelperStateChanged(HelperState),
    /// Settings were updated and persisted.
    SettingsChanged(Settings),
    /// The subscriber lagged behind the broadcast buffer; re-synchronize with
    /// `app_snapshot()` and invalidate cached queries.
    ResyncRequired,
}

/// Sequenced event envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    /// Global monotonically increasing sequence number (starts at `1`).
    pub seq: u64,
    /// Event payload.
    pub event: AppEvent,
}

/// Broadcast event bus with a global sequence counter.
///
/// Cheap to wrap in `Arc`; all methods take `&self` and are synchronous and
/// non-blocking.
#[derive(Debug)]
pub struct EventBus {
    seq: AtomicU64,
    tx: broadcast::Sender<EventEnvelope>,
}

impl EventBus {
    /// Creates a bus with the given per-subscriber buffer capacity (clamped to at least 1).
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(1));
        Self {
            seq: AtomicU64::new(0),
            tx,
        }
    }

    /// Subscribes to all events emitted after this call.
    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.tx.subscribe()
    }

    /// Publishes an event and returns the sequence number assigned to it (`1, 2, 3, ...`).
    ///
    /// Sending never fails: with zero subscribers the event is simply dropped.
    pub fn emit(&self, event: AppEvent) -> u64 {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let envelope = EventEnvelope { seq, event };
        let _ = self.tx.send(envelope);
        seq
    }

    /// Sequence number of the most recently emitted event (`0` if nothing was emitted).
    pub fn last_seq(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
    }

    /// Number of active subscribers.
    pub fn subscriber_count(&self) -> usize {
        self.tx.receiver_count()
    }

    /// Emits [`AppEvent::ResyncRequired`] and returns its sequence number.
    ///
    /// Intended for the event pump: when its receiver reports
    /// [`tokio::sync::broadcast::error::RecvError::Lagged`], it should forward this
    /// event so clients re-synchronize via `app_snapshot()`.
    pub fn emit_resync_required(&self) -> u64 {
        self.emit(AppEvent::ResyncRequired)
    }

    /// Receives the next envelope the way an event pump should.
    ///
    /// Returns `None` once the channel is closed. When the receiver lagged behind (the
    /// broadcast buffer dropped events), the stale backlog is drained first and then
    /// [`AppEvent::ResyncRequired`] is emitted on this bus, so the pump forwards the
    /// resync marker (possibly after one fresh event) instead of a burst of stale ones.
    ///
    /// Draining before emitting matters: emitting into a full buffer while the receiver
    /// still points at the oldest buffered item would evict exactly that item and make
    /// the receiver report `Lagged` again on the next call, forever. The desktop event
    /// pump should loop over this method:
    ///
    /// ```no_run
    /// # use wingui_runtime::{AppService, AppEvent};
    /// # async fn pump(service: &AppService) {
    /// let bus = service.events();
    /// let mut rx = service.subscribe();
    /// while let Some(envelope) = bus.recv_or_resync(&mut rx).await {
    ///     // forward `envelope` to the WebView; on `ResyncRequired` the UI re-fetches
    ///     // `app_snapshot()` and invalidates its queries.
    ///     let _ = matches!(envelope.event, AppEvent::ResyncRequired);
    /// }
    /// # }
    /// ```
    pub async fn recv_or_resync(
        &self,
        rx: &mut broadcast::Receiver<EventEnvelope>,
    ) -> Option<EventEnvelope> {
        loop {
            match rx.recv().await {
                Ok(envelope) => return Some(envelope),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(
                        skipped,
                        "event subscriber lagged; draining backlog and emitting ResyncRequired"
                    );
                    while let Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) = rx.try_recv()
                    {
                    }
                    self.emit_resync_required();
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(DEFAULT_EVENT_CAPACITY)
    }
}

/// Snapshot of a registered provider and its cached health/status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderSnapshot {
    /// Provider identifier.
    pub id: ProviderId,
    /// Last known status (`Checking` until the first health check completes).
    pub status: ProviderStatus,
    /// Feature flags advertised by the provider.
    pub capabilities: wingui_core::Capabilities,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emit_without_subscribers_works_and_seq_is_monotonic() {
        let bus = EventBus::new(1);
        assert_eq!(bus.last_seq(), 0);
        assert_eq!(bus.emit(AppEvent::ResyncRequired), 1);
        assert_eq!(
            bus.emit(AppEvent::DataChanged {
                scope: DataScope::Installed
            }),
            2
        );
        assert_eq!(bus.last_seq(), 2);
        assert_eq!(bus.subscriber_count(), 0);
    }

    #[test]
    fn subscriber_receives_envelopes_in_order() {
        let bus = EventBus::new(8);
        let mut rx = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 1);
        let seq = bus.emit_resync_required();
        let envelope = rx.try_recv().unwrap();
        assert_eq!(envelope.seq, seq);
        assert_eq!(envelope.event, AppEvent::ResyncRequired);
    }

    #[tokio::test]
    async fn recv_or_resync_drains_and_emits_resync_on_lag() {
        let bus = EventBus::new(2);
        let mut rx = bus.subscribe();
        for _ in 0..10 {
            bus.emit(AppEvent::ResyncRequired);
        }
        let first = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            bus.recv_or_resync(&mut rx),
        )
        .await
        .expect("must not hang");
        let first = first.expect("channel open");
        assert!(matches!(first.event, AppEvent::ResyncRequired));
        assert_eq!(first.seq, 11);
        // Next emission is delivered normally.
        bus.emit(AppEvent::DataChanged {
            scope: DataScope::History,
        });
        let second = bus.recv_or_resync(&mut rx).await.unwrap();
        assert_eq!(second.seq, 12);
    }

    #[test]
    fn app_event_json_shape_is_adjacently_tagged() {
        let json = serde_json::to_value(AppEvent::DataChanged {
            scope: DataScope::Upgrades,
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "data_changed", "data": {"scope": "upgrades"}})
        );
        let json = serde_json::to_value(AppEvent::ResyncRequired).unwrap();
        assert_eq!(json, serde_json::json!({"type": "resync_required"}));
        let back: AppEvent = serde_json::from_value(json).unwrap();
        assert_eq!(back, AppEvent::ResyncRequired);

        let helper = HelperState::Unavailable {
            code: "helper_lost".into(),
            message: "gone".into(),
        };
        let json = serde_json::to_value(AppEvent::HelperStateChanged(helper.clone())).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "helper_state_changed",
                "data": {"state": "unavailable", "code": "helper_lost", "message": "gone"}
            })
        );
        let back: AppEvent = serde_json::from_value(json).unwrap();
        assert_eq!(back, AppEvent::HelperStateChanged(helper));
    }
}
