//! Event pump: forwards runtime [`EventEnvelope`]s to the WebView as the `app://event` Tauri
//! event carrying [`EventEnvelopeDto`].
//!
//! The pump consumes [`EventBus::recv_or_resync`]: when its broadcast receiver lags behind, the
//! bus drains the stale backlog and emits [`wingui_runtime::AppEvent::ResyncRequired`], which the
//! pump forwards like any other envelope. The UI reacts to `resync_required` by calling
//! `app_snapshot()` and dropping events with `seq <= snapshot.seq`.

use std::sync::Arc;

use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast;
use wingui_runtime::{AppService, EventBus, EventEnvelope};

use crate::ipc::{EventEnvelopeDto, APP_EVENT};

/// Forwards envelopes from `rx` to `emit` until the broadcast channel is closed.
///
/// This is the transport-independent core of the pump, so it can be tested with a plain Tokio
/// task and without a Tauri runtime.
pub async fn pump_events<F>(
    bus: Arc<EventBus>,
    mut rx: broadcast::Receiver<EventEnvelope>,
    mut emit: F,
) where
    F: FnMut(EventEnvelopeDto),
{
    while let Some(envelope) = bus.recv_or_resync(&mut rx).await {
        emit(EventEnvelopeDto::from(envelope));
    }
    tracing::debug!("event bus closed; event pump stopped");
}

/// Subscribes to the service event stream and spawns the WebView pump on Tauri's async runtime.
///
/// The subscription is created synchronously (before this function returns), so call it before
/// `AppService::start()` to observe every event from the very first one.
/// Each envelope is emitted as the Tauri event [`APP_EVENT`] (`app://event`).
pub fn spawn_event_pump(app: AppHandle, svc: &AppService) -> tauri::async_runtime::JoinHandle<()> {
    let bus = svc.events();
    let rx = svc.subscribe();
    tauri::async_runtime::spawn(async move {
        pump_events(bus, rx, |envelope| {
            if let Err(error) = app.emit(APP_EVENT, envelope) {
                tracing::warn!(%error, "failed to emit `{APP_EVENT}` to the webview");
            }
        })
        .await;
    })
}
