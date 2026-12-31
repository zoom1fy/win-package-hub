// Application bootstrap: event subscription -> app_snapshot -> hydrate -> ui_ready.
//
// Contract (docs/ipc.md):
//  1. subscribe to `app://event` BEFORE requesting the snapshot;
//  2. fetch `app_snapshot()` and apply it as the base state;
//  3. apply only events with `seq > snapshot.seq` (events that arrive while the
//     snapshot request is in flight are buffered and replayed afterwards);
//  4. call `ui_ready()` so the backend shows the hidden window;
//  5. on `resync_required`, fetch a fresh snapshot, replace state, invalidate every
//     query cache and keep discarding events with `seq <= snapshot.seq`.

import { useCallback, useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { ApiError, AppSnapshotDto, EventEnvelopeDto, SettingsDto } from "../bindings";
import { subscribeAppEvents, type Unsubscribe } from "../lib/events";
import { toastError } from "../lib/feedback";
import { setLocale, t } from "../lib/i18n";
import { IpcError, api } from "../lib/ipc";
import { batchCompletionToast, jobCompletionToast } from "../lib/jobNotifications";
import { invalidateAll, invalidateScope, queryKeys } from "../lib/queryClient";
import { applyTheme } from "../lib/theme";
import { useJobsStore } from "../stores/jobs";
import { useSessionStore } from "../stores/session";
import { useUiStore } from "../stores/ui";

export type BootstrapPhase = "loading" | "ready" | "error";

export interface AppBootstrap {
  phase: BootstrapPhase;
  error: ApiError | null;
  retry: () => void;
}

type SnapshotKind = "resync" | "refresh";

export function useAppBootstrap(): AppBootstrap {
  const queryClient = useQueryClient();
  const [phase, setPhase] = useState<BootstrapPhase>("loading");
  const [error, setError] = useState<ApiError | null>(null);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    let disposed = false;
    let unsubscribe: Unsubscribe | null = null;
    let hydrated = false;
    let snapshotInFlight = false;
    let buffered: EventEnvelopeDto[] = [];

    // Serialized snapshot fetches (initial load runs separately below).
    let snapshotBusy = false;
    let queuedResync = false;
    let queuedRefresh = false;

    const applySettingsLocally = (settings: SettingsDto) => {
      applyTheme(settings.ui.theme);
      setLocale(settings.ui.language);
      queryClient.setQueryData(queryKeys.settings(), settings);
    };

    const applySnapshot = (snapshot: AppSnapshotDto) => {
      useJobsStore.getState().hydrate(snapshot);
      const session = useSessionStore.getState();
      session.hydrateFromSnapshot(snapshot);
      session.setResyncing(false);
      applySettingsLocally(snapshot.settings);
    };

    const pumpSnapshotsRef: { current: () => void } = { current: () => undefined };

    const processEnvelope = (envelope: EventEnvelopeDto) => {
      if (envelope.seq <= useJobsStore.getState().lastSeq) return;
      const { event } = envelope;

      switch (event.type) {
        case "job_updated": {
          const result = useJobsStore.getState().applyEnvelope(envelope);
          useSessionStore.getState().setLastSeq(useJobsStore.getState().lastSeq);
          // Live terminal transitions produce a toast; snapshots/hydration and
          // resync (handled outside processEnvelope) never do. History refresh is
          // driven by the runtime's `data_changed(history)` after the SQLite write.
          if (result.jobApplied && result.jobPrevious !== undefined) {
            const toast = jobCompletionToast(result.jobPrevious, result.jobApplied);
            if (toast) useUiStore.getState().pushToast(toast);
          }
          break;
        }
        case "batch_updated": {
          const result = useJobsStore.getState().applyEnvelope(envelope);
          useSessionStore.getState().setLastSeq(useJobsStore.getState().lastSeq);
          if (result.batchApplied && result.batchPrevious !== undefined) {
            const toast = batchCompletionToast(result.batchPrevious, result.batchApplied);
            if (toast) useUiStore.getState().pushToast(toast);
          }
          break;
        }
        case "resync_required": {
          useJobsStore.getState().applyEnvelope(envelope);
          useSessionStore.getState().setLastSeq(useJobsStore.getState().lastSeq);
          queuedResync = true;
          pumpSnapshotsRef.current();
          break;
        }
        case "data_changed": {
          useJobsStore.getState().advanceSeq(envelope.seq);
          useSessionStore.getState().setLastSeq(envelope.seq);
          const scope = event.data.scope;
          if (scope === "providers") {
            // Providers live in the session store: refresh the whole snapshot and
            // refresh catalog queries that depend on provider capabilities.
            invalidateScope(queryClient, "installed");
            invalidateScope(queryClient, "upgrades");
            queuedRefresh = true;
            pumpSnapshotsRef.current();
          } else {
            invalidateScope(queryClient, scope);
          }
          break;
        }
        case "provider_status_changed": {
          useJobsStore.getState().advanceSeq(envelope.seq);
          const session = useSessionStore.getState();
          session.setLastSeq(envelope.seq);
          const handled = session.setProviderStatus(event.data);
          if (!handled) {
            // The DTO has no provider id for degraded/unavailable/checking and
            // several providers are registered: resolve via a fresh snapshot.
            queuedRefresh = true;
            pumpSnapshotsRef.current();
          }
          break;
        }
        case "helper_state_changed": {
          useJobsStore.getState().advanceSeq(envelope.seq);
          const session = useSessionStore.getState();
          session.setLastSeq(envelope.seq);
          session.setHelperState(event.data);
          break;
        }
        case "settings_changed": {
          useJobsStore.getState().advanceSeq(envelope.seq);
          const session = useSessionStore.getState();
          session.setLastSeq(envelope.seq);
          session.applySettings(event.data);
          applySettingsLocally(event.data);
          break;
        }
      }
    };

    const onEnvelope = (envelope: EventEnvelopeDto) => {
      if (disposed) return;
      // Buffer until the initial snapshot is applied and while a resync/refresh
      // snapshot request is in flight (those events are replayed on top of it).
      if (!hydrated || snapshotInFlight) {
        buffered.push(envelope);
        return;
      }
      processEnvelope(envelope);
    };

    const performSnapshot = async (kind: SnapshotKind) => {
      const hold: EventEnvelopeDto[] = [];
      snapshotInFlight = true;
      buffered = hold;
      try {
        const snapshot = await api.appSnapshot();
        if (disposed) return;
        applySnapshot(snapshot);
        snapshotInFlight = false;
        buffered = [];
        // Replay events that arrived while the snapshot was in flight: stale seqs are
        // discarded by `processEnvelope`, newer ones are applied on top of the snapshot.
        for (const envelope of hold.slice().sort((a, b) => a.seq - b.seq)) {
          processEnvelope(envelope);
        }
        if (kind === "resync") {
          invalidateAll(queryClient);
        }
      } finally {
        if (snapshotInFlight) {
          snapshotInFlight = false;
          buffered = [];
        }
      }
    };

    const pumpSnapshots = () => {
      if (snapshotBusy || disposed || !hydrated) return;
      snapshotBusy = true;
      void (async () => {
        try {
          while (!disposed && (queuedResync || queuedRefresh)) {
            const kind: SnapshotKind = queuedResync ? "resync" : "refresh";
            if (queuedResync) {
              queuedResync = false;
              queuedRefresh = false;
            } else {
              queuedRefresh = false;
            }
            if (kind === "resync") useSessionStore.getState().setResyncing(true);
            try {
              await performSnapshot(kind);
            } catch (cause) {
              if (!disposed) toastError(cause, t("resync.error"));
            } finally {
              if (kind === "resync" && !disposed) useSessionStore.getState().setResyncing(false);
            }
          }
        } finally {
          snapshotBusy = false;
          if (!disposed) useSessionStore.getState().setResyncing(false);
        }
      })();
    };
    pumpSnapshotsRef.current = pumpSnapshots;

    const start = async () => {
      try {
        const unsub = await subscribeAppEvents(onEnvelope);
        if (disposed) {
          unsub();
          return;
        }
        unsubscribe = unsub;

        const snapshot = await api.appSnapshot();
        if (disposed) return;
        applySnapshot(snapshot);
        hydrated = true;

        const pending = buffered;
        buffered = [];
        for (const envelope of pending.slice().sort((a, b) => a.seq - b.seq)) {
          processEnvelope(envelope);
        }

        try {
          await api.uiReady();
        } catch (cause) {
          // The backend still reveals the window with its 3 s fallback timer.
          if (!disposed) toastError(cause);
        }
        if (disposed) return;
        setPhase("ready");
      } catch (cause) {
        if (disposed) return;
        const unsub = unsubscribe;
        unsubscribe = null;
        if (unsub) unsub();
        setError(IpcError.fromUnknown(cause).toApiError());
        setPhase("error");
      }
    };

    void start();

    return () => {
      disposed = true;
      const unsub = unsubscribe;
      unsubscribe = null;
      if (unsub) unsub();
    };
  }, [attempt, queryClient]);

  const retry = useCallback(() => {
    setError(null);
    setPhase("loading");
    setAttempt((value) => value + 1);
  }, []);

  return { phase, error, retry };
}
