import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AppSnapshotDto, EventEnvelopeDto } from "../bindings";
import { subscribeAppEvents } from "../lib/events";
import { IpcError, api } from "../lib/ipc";
import { createQueryClient } from "../lib/queryClient";
import {
  fakeRef,
  makeBatch,
  makeEnvelope,
  makeJob,
  makeProvider,
  makeSettings,
  makeSnapshot,
} from "../test/fixtures";
import { useJobsStore } from "../stores/jobs";
import { useSessionStore } from "../stores/session";
import { useUiStore } from "../stores/ui";
import { useAppBootstrap } from "./useAppBootstrap";

vi.mock("../lib/events", () => ({ subscribeAppEvents: vi.fn() }));

const subscribeMock = vi.mocked(subscribeAppEvents);
type Handler = (envelope: EventEnvelopeDto) => void;

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeWrapper() {
  const queryClient = createQueryClient();
  const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
  return { queryClient, invalidateSpy, wrapper };
}

beforeEach(() => {
  subscribeMock.mockReset();
});

describe("useAppBootstrap", () => {
  it("subscribes before the snapshot, buffers events, filters seq and calls uiReady last", async () => {
    const order: string[] = [];
    let handler: Handler | null = null;
    const unsubscribe = vi.fn<() => void>();
    subscribeMock.mockImplementation(async (callback) => {
      order.push("subscribe");
      handler = callback;
      return unsubscribe;
    });

    const snapshotDeferred = deferred<AppSnapshotDto>();
    const snapshotSpy = vi.spyOn(api, "appSnapshot").mockImplementation(() => {
      order.push("appSnapshot");
      return snapshotDeferred.promise;
    });
    const uiReadySpy = vi.spyOn(api, "uiReady").mockImplementation(async () => {
      order.push("uiReady");
      return null;
    });

    const { queryClient, invalidateSpy, wrapper } = makeWrapper();
    const { result, unmount } = renderHook(() => useAppBootstrap(), { wrapper });
    expect(result.current.phase).toBe("loading");

    await waitFor(() => expect(snapshotSpy).toHaveBeenCalledTimes(1));
    expect(handler).not.toBeNull();
    expect(uiReadySpy).not.toHaveBeenCalled();
    expect(order).toEqual(["subscribe", "appSnapshot"]);

    // Events arriving while app_snapshot is in flight are buffered: seq 3 is already
    // covered by the snapshot (seq 5), seq 6 must be applied on top of it.
    const snapshot = makeSnapshot({
      seq: 5,
      active_jobs: [makeJob({ id: "job-a", state: "running", revision: 1 })],
    });
    act(() => {
      handler!(makeEnvelope(3, { type: "data_changed", data: { scope: "installed" } }));
      handler!(
        makeEnvelope(6, {
          type: "job_updated",
          data: makeJob({
            id: "job-b",
            state: "running",
            revision: 1,
            target: fakeRef("7zip.7zip"),
            title: "Install 7zip.7zip",
          }),
        }),
      );
    });
    snapshotDeferred.resolve(snapshot);

    await waitFor(() => expect(result.current.phase).toBe("ready"));
    expect(order).toEqual(["subscribe", "appSnapshot", "uiReady"]);
    expect(uiReadySpy).toHaveBeenCalledTimes(1);
    expect(useJobsStore.getState().lastSeq).toBe(6);
    expect(useSessionStore.getState().lastSeq).toBe(6);
    expect(Object.keys(useJobsStore.getState().jobsById).sort()).toEqual(["job-a", "job-b"]);
    expect(useSessionStore.getState().settings).toEqual(snapshot.settings);
    expect(queryClient.getQueryData(["settings"])).toEqual(snapshot.settings);
    // Stale seq 3 was discarded during the replay.
    expect(invalidateSpy).not.toHaveBeenCalledWith({ queryKey: ["installed"] });

    // Terminal job transition → debounced history invalidation (DataScope::History is
    // never emitted by the runtime, so the UI triggers it itself).
    act(() => {
      handler!(
        makeEnvelope(7, {
          type: "job_updated",
          data: makeJob({
            id: "job-b",
            state: "succeeded",
            revision: 2,
            target: fakeRef("7zip.7zip"),
            title: "Install 7zip.7zip",
            finished_at: "2026-12-31T10:00:05Z",
          }),
        }),
      );
    });
    await waitFor(() => expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ["history"] }), {
      timeout: 2000,
    });

    // data_changed → scope invalidation.
    act(() => {
      handler!(makeEnvelope(8, { type: "data_changed", data: { scope: "installed" } }));
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ["installed"] });
    expect(useJobsStore.getState().lastSeq).toBe(8);
    expect(useSessionStore.getState().lastSeq).toBe(8);

    // settings_changed → session store, query cache and theme are updated.
    const dark = makeSettings({
      ui: { theme: "dark", language: "ru", close_to_tray: true, notifications: true },
    });
    act(() => {
      handler!(makeEnvelope(9, { type: "settings_changed", data: dark }));
    });
    expect(useSessionStore.getState().settings).toEqual(dark);
    expect(queryClient.getQueryData(["settings"])).toEqual(dark);
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(useSessionStore.getState().lastSeq).toBe(9);

    // provider_status_changed for a single provider without an id → applied in place.
    act(() => {
      handler!(
        makeEnvelope(10, {
          type: "provider_status_changed",
          data: { state: "degraded", reason: "no_usable_sources", details: "no sources" },
        }),
      );
    });
    expect(useSessionStore.getState().providers[0]?.status).toEqual({
      state: "degraded",
      reason: "no_usable_sources",
      details: "no sources",
    });
    expect(useSessionStore.getState().lastSeq).toBe(10);
    expect(snapshotSpy).toHaveBeenCalledTimes(1);

    // helper_state_changed → session store only: no query invalidation, no snapshot refresh.
    const invalidationsBefore = invalidateSpy.mock.calls.length;
    act(() => {
      handler!(
        makeEnvelope(11, {
          type: "helper_state_changed",
          data: { state: "active", version: "0.1.0", winget_version: "1.9.25200", pid: 4242 },
        }),
      );
    });
    expect(useSessionStore.getState().helperState).toEqual({
      state: "active",
      version: "0.1.0",
      winget_version: "1.9.25200",
      pid: 4242,
    });
    expect(useSessionStore.getState().lastSeq).toBe(11);
    expect(useJobsStore.getState().lastSeq).toBe(11);
    expect(invalidateSpy.mock.calls.length).toBe(invalidationsBefore);
    expect(snapshotSpy).toHaveBeenCalledTimes(1);

    // Duplicate / stale seq is ignored entirely (no resync, no state change).
    act(() => {
      handler!(makeEnvelope(10, { type: "resync_required" }));
    });
    await Promise.resolve();
    expect(snapshotSpy).toHaveBeenCalledTimes(1);

    unmount();
    expect(unsubscribe).toHaveBeenCalledTimes(1);
  });

  it("resync_required fetches a fresh snapshot, buffers events during it, replaces state and invalidates everything", async () => {
    let handler: Handler | null = null;
    subscribeMock.mockImplementation(async (callback) => {
      handler = callback;
      return vi.fn<() => void>();
    });

    const snapshot1 = makeSnapshot({
      seq: 4,
      active_jobs: [makeJob({ id: "old-job", state: "running", revision: 2 })],
    });
    const snapshot2 = makeSnapshot({
      seq: 9,
      active_jobs: [
        makeJob({
          id: "new-job",
          state: "running",
          revision: 3,
          target: fakeRef("Mozilla.Firefox"),
          title: "Install Mozilla.Firefox",
        }),
      ],
      batches: [makeBatch({ id: "batch-9", job_ids: ["new-job"], revision: 2 })],
      settings: makeSettings({
        ui: { theme: "dark", language: "ru", close_to_tray: true, notifications: true },
      }),
      providers: [
        makeProvider({
          status: { state: "ready", id: "fake", name: "Fake Provider", version: "2.0.0", cli_available: true },
        }),
      ],
    });

    const second = deferred<AppSnapshotDto>();
    const snapshotSpy = vi
      .spyOn(api, "appSnapshot")
      .mockResolvedValueOnce(snapshot1)
      .mockImplementationOnce(() => second.promise);
    vi.spyOn(api, "uiReady").mockResolvedValue(null);

    const { invalidateSpy, wrapper } = makeWrapper();
    const { result, unmount } = renderHook(() => useAppBootstrap(), { wrapper });
    await waitFor(() => expect(result.current.phase).toBe("ready"));
    expect(useJobsStore.getState().jobsById["old-job"]).toBeDefined();
    const invalidationsBeforeResync = invalidateSpy.mock.calls.length;

    act(() => {
      handler!(makeEnvelope(5, { type: "resync_required" }));
    });
    await waitFor(() => expect(snapshotSpy).toHaveBeenCalledTimes(2));
    expect(useSessionStore.getState().resyncing).toBe(true);
    expect(invalidateSpy.mock.calls.length).toBe(invalidationsBeforeResync);

    // Events while the resync snapshot is in flight: seq 7 is covered by snapshot2
    // (seq 9) and must be dropped; seq 11 is newer and must be replayed on top.
    act(() => {
      handler!(
        makeEnvelope(7, {
          type: "job_updated",
          data: makeJob({ id: "ghost", state: "running", revision: 1 }),
        }),
      );
      handler!(
        makeEnvelope(11, {
          type: "job_updated",
          data: makeJob({
            id: "newer-job",
            state: "queued",
            revision: 1,
            target: fakeRef("7zip.7zip"),
            title: "Install 7zip.7zip",
          }),
        }),
      );
    });
    act(() => {
      second.resolve(snapshot2);
    });

    await waitFor(() => expect(useSessionStore.getState().resyncing).toBe(false));
    await waitFor(() => expect(useJobsStore.getState().jobsById["newer-job"]).toBeDefined());

    const jobs = useJobsStore.getState();
    expect(jobs.jobsById["old-job"]).toBeUndefined();
    expect(jobs.jobsById["ghost"]).toBeUndefined();
    expect(jobs.jobsById["new-job"]).toBeDefined();
    expect(jobs.batchesById["batch-9"]).toBeDefined();
    expect(jobs.lastSeq).toBe(11);
    expect(useSessionStore.getState().lastSeq).toBe(11);
    expect(useSessionStore.getState().settings?.ui.theme).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(useSessionStore.getState().providers[0]?.status).toMatchObject({
      state: "ready",
      version: "2.0.0",
    });
    // invalidateAll() calls invalidateQueries() with no arguments at least once after replay.
    expect(invalidateSpy).toHaveBeenCalledWith();

    // After the resync, events with seq <= 11 are discarded.
    invalidateSpy.mockClear();
    act(() => {
      handler!(makeEnvelope(11, { type: "data_changed", data: { scope: "installed" } }));
    });
    expect(invalidateSpy).not.toHaveBeenCalled();

    unmount();
  });

  it("refreshes the snapshot for data_changed(providers) without touching query scopes directly", async () => {
    let handler: Handler | null = null;
    subscribeMock.mockImplementation(async (callback) => {
      handler = callback;
      return vi.fn<() => void>();
    });
    const snapshot2 = makeSnapshot({
      seq: 8,
      providers: [makeProvider({ capabilities: { ...makeProvider().capabilities, install: false } })],
    });
    const snapshotSpy = vi
      .spyOn(api, "appSnapshot")
      .mockResolvedValueOnce(makeSnapshot({ seq: 2 }))
      .mockResolvedValueOnce(snapshot2);
    vi.spyOn(api, "uiReady").mockResolvedValue(null);
    const { wrapper } = makeWrapper();
    const { result, unmount } = renderHook(() => useAppBootstrap(), { wrapper });
    await waitFor(() => expect(result.current.phase).toBe("ready"));

    act(() => {
      handler!(makeEnvelope(3, { type: "data_changed", data: { scope: "providers" } }));
    });
    await waitFor(() => expect(snapshotSpy).toHaveBeenCalledTimes(2));
    await waitFor(() =>
      expect(useSessionStore.getState().providers[0]?.capabilities.install).toBe(false),
    );
    expect(useSessionStore.getState().lastSeq).toBe(8);
    expect(useJobsStore.getState().lastSeq).toBe(8);
    unmount();
  });

  it("shows an error when app_snapshot fails and succeeds after retry", async () => {
    subscribeMock.mockImplementation(async () => vi.fn<() => void>());
    vi.spyOn(api, "appSnapshot")
      .mockRejectedValueOnce(new IpcError({ code: "ipc_failure", message: "offline", retryable: false }))
      .mockResolvedValueOnce(makeSnapshot({ seq: 1 }));
    const uiReadySpy = vi.spyOn(api, "uiReady").mockResolvedValue(null);
    const { wrapper } = makeWrapper();
    const { result, unmount } = renderHook(() => useAppBootstrap(), { wrapper });

    await waitFor(() => expect(result.current.phase).toBe("error"));
    expect(result.current.error).toMatchObject({ code: "ipc_failure", message: "offline" });
    expect(uiReadySpy).not.toHaveBeenCalled();

    act(() => {
      result.current.retry();
    });
    await waitFor(() => expect(result.current.phase).toBe("ready"));
    expect(result.current.error).toBeNull();
    expect(uiReadySpy).toHaveBeenCalledTimes(1);
    expect(useUiStore.getState().toasts).toHaveLength(0);
    unmount();
  });
});
