import { beforeEach, describe, expect, it } from "vitest";
import {
  isTerminalJobState,
  jobStateKind,
  resetJobsStore,
  selectActiveBatches,
  selectActiveJobCount,
  selectActiveJobForPackage,
  selectActiveJobs,
  selectFinishedSessionJobs,
  selectJobsForBatch,
  selectStandaloneActiveJobs,
  useJobsStore,
} from "./jobs";
import {
  fakeRef,
  makeBatch,
  makeEnvelope,
  makeJob,
  makeSnapshot,
} from "../test/fixtures";

const store = () => useJobsStore.getState();

beforeEach(() => {
  resetJobsStore();
});

describe("jobs store: hydrate", () => {
  it("replaces state with the snapshot, preserves order and sets lastSeq", () => {
    store().upsertJob(makeJob({ id: "stale-job", state: "running" }));
    store().advanceSeq(40);

    const jobA = makeJob({ id: "job-a", state: "running" });
    const jobB = makeJob({ id: "job-b", state: "queued", action: "uninstall" });
    const batch = makeBatch({ id: "batch-a", job_ids: ["job-a"] });
    store().hydrate(makeSnapshot({ seq: 12, active_jobs: [jobB, jobA], batches: [batch] }));

    const state = store();
    expect(state.lastSeq).toBe(12);
    expect(state.jobOrder).toEqual(["job-b", "job-a"]);
    expect(state.jobsById["job-a"]).toEqual(jobA);
    expect(state.jobsById["stale-job"]).toBeUndefined();
    expect(state.batchOrder).toEqual(["batch-a"]);
    expect(state.batchesById["batch-a"]).toEqual(batch);
    expect(state.hydrated).toBe(true);
  });
});

describe("jobs store: seq filtering", () => {
  it("ignores envelopes whose seq is not greater than lastSeq", () => {
    store().hydrate(makeSnapshot({ seq: 5 }));
    const stale = store().applyEnvelope(
      makeEnvelope(5, { type: "job_updated", data: makeJob({ id: "job-1", revision: 1 }) }),
    );
    expect(stale).toEqual({ accepted: false, reason: "stale_seq" });

    const older = store().applyEnvelope(
      makeEnvelope(4, { type: "job_updated", data: makeJob({ id: "job-1", revision: 1 }) }),
    );
    expect(older).toEqual({ accepted: false, reason: "stale_seq" });
    expect(store().lastSeq).toBe(5);
    expect(store().jobsById["job-1"]).toBeUndefined();

    const fresh = store().applyEnvelope(
      makeEnvelope(6, { type: "job_updated", data: makeJob({ id: "job-1", revision: 1 }) }),
    );
    expect(fresh.accepted).toBe(true);
    expect(store().lastSeq).toBe(6);
    expect(store().jobsById["job-1"]?.id).toBe("job-1");
  });

  it("advances the cursor for events handled by other stores without touching jobs", () => {
    store().hydrate(makeSnapshot({ seq: 1 }));
    const result = store().applyEnvelope(
      makeEnvelope(2, { type: "data_changed", data: { scope: "installed" } }),
    );
    expect(result).toEqual({ accepted: true });
    expect(store().lastSeq).toBe(2);
    expect(store().jobOrder).toEqual([]);

    expect(store().applyEnvelope(makeEnvelope(2, { type: "settings_changed", data: makeSnapshot().settings })))
      .toEqual({ accepted: false, reason: "stale_seq" });
  });
});

describe("jobs store: revision monotonicity", () => {
  it("applies only newer job revisions and appends new jobs in arrival order", () => {
    store().hydrate(makeSnapshot({ seq: 0 }));

    const first = store().applyEnvelope(
      makeEnvelope(1, { type: "job_updated", data: makeJob({ id: "job-1", revision: 1, state: "queued" }) }),
    );
    expect(first.accepted).toBe(true);
    expect(first.jobApplied?.revision).toBe(1);
    expect(first.historyDirty).toBe(false);

    // Same revision with a different state must be ignored (but seq advances).
    const duplicate = store().applyEnvelope(
      makeEnvelope(2, { type: "job_updated", data: makeJob({ id: "job-1", revision: 1, state: "running" }) }),
    );
    expect(duplicate).toEqual({ accepted: true, reason: "stale_revision" });
    expect(store().jobsById["job-1"]?.state).toBe("queued");
    expect(store().lastSeq).toBe(2);

    const second = store().applyEnvelope(
      makeEnvelope(3, { type: "job_updated", data: makeJob({ id: "job-1", revision: 2, state: "running" }) }),
    );
    expect(second.jobApplied?.revision).toBe(2);
    expect(store().jobsById["job-1"]?.state).toBe("running");

    store().applyEnvelope(
      makeEnvelope(4, { type: "job_updated", data: makeJob({ id: "job-2", revision: 1, action: "uninstall" }) }),
    );
    expect(store().jobOrder).toEqual(["job-1", "job-2"]);

    // An older revision for an existing job never changes the order.
    store().applyEnvelope(
      makeEnvelope(5, { type: "job_updated", data: makeJob({ id: "job-1", revision: 1, state: "succeeded" }) }),
    );
    expect(store().jobsById["job-1"]?.state).toBe("running");
    expect(store().jobOrder).toEqual(["job-1", "job-2"]);
  });

  it("applies only newer batch revisions", () => {
    store().hydrate(makeSnapshot({ seq: 0 }));
    const batchRev1 = makeBatch({ id: "batch-1", revision: 1, state: "queued", total: 2, done: 0 });
    store().applyEnvelope(makeEnvelope(1, { type: "batch_updated", data: batchRev1 }));
    expect(store().batchesById["batch-1"]?.state).toBe("queued");

    const stale = store().applyEnvelope(
      makeEnvelope(2, { type: "batch_updated", data: makeBatch({ id: "batch-1", revision: 1, state: "running", done: 2 }) }),
    );
    expect(stale).toEqual({ accepted: true, reason: "stale_revision" });
    expect(store().batchesById["batch-1"]?.state).toBe("queued");

    const next = store().applyEnvelope(
      makeEnvelope(3, { type: "batch_updated", data: makeBatch({ id: "batch-1", revision: 2, state: "running", done: 1 }) }),
    );
    expect(next.batchApplied?.revision).toBe(2);
    expect(store().batchesById["batch-1"]?.done).toBe(1);
    expect(store().batchOrder).toEqual(["batch-1"]);
  });
});

describe("jobs store: terminal transitions and history", () => {
  it("flags historyDirty only when a job newly reaches a terminal state", () => {
    store().hydrate(makeSnapshot({ seq: 0 }));
    const running = makeJob({ id: "job-1", revision: 1, state: "running" });
    expect(store().applyEnvelope(makeEnvelope(1, { type: "job_updated", data: running })).historyDirty).toBe(false);

    const progress = makeEnvelope(2, {
      type: "job_updated",
      data: makeJob({ id: "job-1", revision: 2, state: "running" }),
    });
    expect(store().applyEnvelope(progress).historyDirty).toBe(false);

    const succeeded = makeEnvelope(3, {
      type: "job_updated",
      data: makeJob({ id: "job-1", revision: 3, state: "succeeded", finished_at: "2026-12-31T10:01:00Z" }),
    });
    const result = store().applyEnvelope(succeeded);
    expect(result.historyDirty).toBe(true);
    expect(isTerminalJobState(store().jobsById["job-1"]!.state)).toBe(true);

    // A stale duplicate of the terminal snapshot is ignored and not dirty again.
    const duplicate = store().applyEnvelope(
      makeEnvelope(4, { type: "job_updated", data: makeJob({ id: "job-1", revision: 3, state: "succeeded" }) }),
    );
    expect(duplicate).toEqual({ accepted: true, reason: "stale_revision" });
  });

  it("treats the tagged interrupted state as terminal", () => {
    const interrupted = makeJob({ id: "job-i", state: { interrupted: { reason: "app_restart" } } });
    expect(jobStateKind(interrupted.state)).toBe("interrupted");
    expect(isTerminalJobState(interrupted.state)).toBe(true);
    expect(isTerminalJobState("cancelling")).toBe(false);
    expect(isTerminalJobState("waiting_for_elevation")).toBe(false);
  });
});

describe("jobs store: resync_required", () => {
  it("reports resync and a following hydrate replaces state and the cursor", () => {
    store().hydrate(makeSnapshot({ seq: 3, active_jobs: [makeJob({ id: "job-old", state: "running" })] }));

    const resync = store().applyEnvelope(makeEnvelope(4, { type: "resync_required" }));
    expect(resync).toEqual({ accepted: true, resyncRequired: true });
    expect(store().lastSeq).toBe(4);

    // Snapshot taken after the gap (seq 9) replaces everything; job-old is gone.
    const freshJob = makeJob({ id: "job-new", state: "running", revision: 4 });
    store().hydrate(makeSnapshot({ seq: 9, active_jobs: [freshJob], batches: [] }));
    expect(store().lastSeq).toBe(9);
    expect(store().jobsById["job-old"]).toBeUndefined();
    expect(store().jobsById["job-new"]).toEqual(freshJob);

    // Events with seq <= snapshot seq are discarded, newer ones apply on top.
    expect(
      store().applyEnvelope(makeEnvelope(8, { type: "job_updated", data: makeJob({ id: "late", revision: 1 }) })),
    ).toEqual({ accepted: false, reason: "stale_seq" });
    expect(store().jobsById["late"]).toBeUndefined();

    const newer = store().applyEnvelope(
      makeEnvelope(10, {
        type: "job_updated",
        data: makeJob({ id: "job-new", revision: 5, state: "succeeded" }),
      }),
    );
    expect(newer.accepted).toBe(true);
    expect(newer.historyDirty).toBe(true);
    expect(store().jobsById["job-new"]?.state).toBe("succeeded");
  });
});

describe("jobs store: selectors", () => {
  it("derives active jobs, standalone jobs, batches and finished session jobs", () => {
    const batchJob1 = makeJob({ id: "b-1", batch_id: "batch-1", state: "running", revision: 2 });
    const batchJob2 = makeJob({ id: "b-2", batch_id: "batch-1", state: "succeeded", revision: 3 });
    const standalone = makeJob({ id: "s-1", state: "queued" });
    const done = makeJob({ id: "d-1", state: "failed", revision: 4 });
    const batch = makeBatch({ id: "batch-1", state: "running", job_ids: ["b-1", "b-2"], total: 2, done: 1 });
    store().hydrate(
      makeSnapshot({ seq: 5, active_jobs: [batchJob1, standalone], batches: [batch] }),
    );
    // b-2 and d-1 arrive as terminal events (not part of active_jobs in the snapshot).
    store().applyEnvelope(makeEnvelope(6, { type: "job_updated", data: batchJob2 }));
    store().applyEnvelope(makeEnvelope(7, { type: "job_updated", data: done }));

    const state = store();
    expect(selectActiveJobs(state).map((job) => job.id)).toEqual(["b-1", "s-1"]);
    expect(selectActiveJobCount(state)).toBe(2);
    expect(selectActiveBatches(state).map((b) => b.id)).toEqual(["batch-1"]);
    expect(selectStandaloneActiveJobs(state).map((job) => job.id)).toEqual(["s-1"]);
    expect(selectJobsForBatch(state, batch).map((job) => job.id)).toEqual(["b-1", "b-2"]);
    // b-2 belongs to an active batch (shown inside the batch card), so only d-1 is listed.
    expect(selectFinishedSessionJobs(state).map((job) => job.id)).toEqual(["d-1"]);
    expect(selectActiveJobForPackage(state, fakeRef("Git.Git"))?.id).toBe("b-1");
    expect(selectActiveJobForPackage(state, fakeRef("Other.Pkg"))).toBeNull();
  });
});
