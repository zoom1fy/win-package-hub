// Jobs store: active/known jobs and batches keyed by id, with a global event sequence
// cursor and strict revision monotonicity. This is the single source of truth for job
// state in the UI (server state for jobs never goes through TanStack Query).

import { create } from "zustand";
import type {
  AppSnapshotDto,
  BatchSnapshotDto,
  BatchStateDto,
  EventEnvelopeDto,
  JobSnapshotDto,
  JobStateDto,
} from "../bindings";
import { packageKey } from "../lib/format";

export type JobStateKind =
  | "queued"
  | "waiting_for_elevation"
  | "running"
  | "cancelling"
  | "succeeded"
  | "failed"
  | "cancelled"
  | "interrupted";

/** Collapses the tagged `JobStateDto` union into a plain string kind. */
export function jobStateKind(state: JobStateDto): JobStateKind {
  return typeof state === "string" ? state : "interrupted";
}

export function isTerminalJobState(state: JobStateDto): boolean {
  if (typeof state !== "string") return true;
  return state === "succeeded" || state === "failed" || state === "cancelled";
}

export function isTerminalBatchState(state: BatchStateDto): boolean {
  return state === "completed" || state === "completed_with_errors" || state === "cancelled";
}

/** `true` when the job was interrupted because the elevated helper connection was lost. */
export function isHelperLostJob(job: Pick<JobSnapshotDto, "state" | "error">): boolean {
  const stateLost =
    typeof job.state !== "string" && job.state.interrupted.reason === "helper_lost";
  return stateLost || job.error?.code === "interrupted.helper_lost";
}

/** Result of feeding one envelope into the jobs store. */
export interface EnvelopeResult {
  /** `false` when `seq <= lastSeq` (duplicate or out-of-order event). */
  accepted: boolean;
  /** Newer job snapshot was stored. */
  jobApplied?: JobSnapshotDto;
  /** Job snapshot held before this event (`null` when the job was not in the store). */
  jobPrevious?: JobSnapshotDto | null;
  /** Newer batch snapshot was stored. */
  batchApplied?: BatchSnapshotDto;
  /** Batch snapshot held before this event (`null` when the batch was not in the store). */
  batchPrevious?: BatchSnapshotDto | null;
  /** A job reached a terminal state (informational; history refresh uses `data_changed`). */
  historyDirty?: boolean;
  /** The stream lagged; the caller must re-sync via `app_snapshot()`. */
  resyncRequired?: boolean;
  /** Why an accepted envelope did not change state. */
  reason?: "stale_seq" | "stale_revision";
}

export interface JobsState {
  jobsById: Record<string, JobSnapshotDto>;
  /** Job ids in submission/arrival order (includes finished jobs of this session). */
  jobOrder: string[];
  batchesById: Record<string, BatchSnapshotDto>;
  /** Batch ids in creation order. */
  batchOrder: string[];
  /** Last applied global event sequence number (also mirrored in the session store). */
  lastSeq: number;
  hydrated: boolean;

  /** Replaces state with the contents of an `app_snapshot` and sets `lastSeq`. */
  hydrate: (snapshot: AppSnapshotDto) => void;
  /** Stores a job snapshot if its revision is newer; returns `true` when applied. */
  upsertJob: (job: JobSnapshotDto) => boolean;
  /** Stores a batch snapshot if its revision is newer; returns `true` when applied. */
  upsertBatch: (batch: BatchSnapshotDto) => boolean;
  /** Applies an event envelope with seq/revision filtering. */
  applyEnvelope: (envelope: EventEnvelopeDto) => EnvelopeResult;
  /** Advances the sequence cursor for envelopes handled outside (data/settings/providers). */
  advanceSeq: (seq: number) => void;
  reset: () => void;
}

const DATA_DEFAULTS = {
  jobsById: {} as Record<string, JobSnapshotDto>,
  jobOrder: [] as string[],
  batchesById: {} as Record<string, BatchSnapshotDto>,
  batchOrder: [] as string[],
  lastSeq: 0,
  hydrated: false,
};

export const useJobsStore = create<JobsState>((set, get) => ({
  ...DATA_DEFAULTS,

  hydrate: (snapshot) => {
    const jobsById: Record<string, JobSnapshotDto> = {};
    const jobOrder: string[] = [];
    for (const job of snapshot.active_jobs) {
      jobsById[job.id] = job;
      if (!jobOrder.includes(job.id)) jobOrder.push(job.id);
    }
    const batchesById: Record<string, BatchSnapshotDto> = {};
    const batchOrder: string[] = [];
    for (const batch of snapshot.batches) {
      batchesById[batch.id] = batch;
      if (!batchOrder.includes(batch.id)) batchOrder.push(batch.id);
    }
    set({ jobsById, jobOrder, batchesById, batchOrder, lastSeq: snapshot.seq, hydrated: true });
  },

  upsertJob: (job) => {
    const state = get();
    const existing = state.jobsById[job.id];
    if (existing && job.revision <= existing.revision) return false;
    set({
      jobsById: { ...state.jobsById, [job.id]: job },
      jobOrder: existing ? state.jobOrder : [...state.jobOrder, job.id],
    });
    return true;
  },

  upsertBatch: (batch) => {
    const state = get();
    const existing = state.batchesById[batch.id];
    if (existing && batch.revision <= existing.revision) return false;
    set({
      batchesById: { ...state.batchesById, [batch.id]: batch },
      batchOrder: existing ? state.batchOrder : [...state.batchOrder, batch.id],
    });
    return true;
  },

  applyEnvelope: (envelope) => {
    const state = get();
    if (envelope.seq <= state.lastSeq) {
      return { accepted: false, reason: "stale_seq" };
    }
    // Every accepted envelope advances the cursor, including events handled elsewhere.
    set({ lastSeq: envelope.seq });

    const { event } = envelope;
    switch (event.type) {
      case "job_updated": {
        const job = event.data;
        const previous = state.jobsById[job.id];
        if (previous && job.revision <= previous.revision) {
          return { accepted: true, reason: "stale_revision" };
        }
        get().upsertJob(job);
        const wasTerminal = previous ? isTerminalJobState(previous.state) : false;
        const nowTerminal = isTerminalJobState(job.state);
        return {
          accepted: true,
          jobApplied: job,
          jobPrevious: previous ?? null,
          historyDirty: nowTerminal && !wasTerminal,
        };
      }
      case "batch_updated": {
        const batch = event.data;
        const previous = state.batchesById[batch.id];
        if (previous && batch.revision <= previous.revision) {
          return { accepted: true, reason: "stale_revision" };
        }
        get().upsertBatch(batch);
        return { accepted: true, batchApplied: batch, batchPrevious: previous ?? null };
      }
      case "resync_required":
        return { accepted: true, resyncRequired: true };
      default:
        // data_changed / provider_status_changed / settings_changed: cursor advanced,
        // payload handled by the bootstrap hook and/or session store.
        return { accepted: true };
    }
  },

  advanceSeq: (seq) => {
    if (seq > get().lastSeq) set({ lastSeq: seq });
  },

  reset: () => set({ ...DATA_DEFAULTS }),
}));

/** Resets the store to its initial state (used by tests). */
export function resetJobsStore(): void {
  useJobsStore.setState({ ...DATA_DEFAULTS });
}

// ----- selectors ---------------------------------------------------------------------

export function selectJob(state: JobsState, jobId: string | null | undefined): JobSnapshotDto | null {
  if (!jobId) return null;
  return state.jobsById[jobId] ?? null;
}

/** Active (non-terminal) jobs in submission order. */
export function selectActiveJobs(state: JobsState): JobSnapshotDto[] {
  const result: JobSnapshotDto[] = [];
  for (const id of state.jobOrder) {
    const job = state.jobsById[id];
    if (job && !isTerminalJobState(job.state)) result.push(job);
  }
  return result;
}

/** Active jobs that do not belong to an active batch. */
export function selectStandaloneActiveJobs(state: JobsState): JobSnapshotDto[] {
  return selectActiveJobs(state).filter((job) => {
    if (!job.batch_id) return true;
    const batch = state.batchesById[job.batch_id];
    return !batch || isTerminalBatchState(batch.state);
  });
}

export function selectActiveJobCount(state: JobsState): number {
  return selectActiveJobs(state).length;
}

export function selectActiveBatches(state: JobsState): BatchSnapshotDto[] {
  const result: BatchSnapshotDto[] = [];
  for (const id of state.batchOrder) {
    const batch = state.batchesById[id];
    if (batch && !isTerminalBatchState(batch.state)) result.push(batch);
  }
  return result;
}

/** Jobs of a batch in batch order; snapshots not present in the store are skipped. */
export function selectJobsForBatch(state: JobsState, batch: BatchSnapshotDto): JobSnapshotDto[] {
  const result: JobSnapshotDto[] = [];
  for (const id of batch.job_ids) {
    const job = state.jobsById[id];
    if (job) result.push(job);
  }
  return result;
}

/** Terminal jobs that are still kept in the session store (not part of an active batch). */
export function selectFinishedSessionJobs(state: JobsState): JobSnapshotDto[] {
  const result: JobSnapshotDto[] = [];
  for (const id of state.jobOrder) {
    const job = state.jobsById[id];
    if (!job) continue;
    if (!isTerminalJobState(job.state)) continue;
    if (job.batch_id) {
      const batch = state.batchesById[job.batch_id];
      if (batch && !isTerminalBatchState(batch.state)) continue;
    }
    result.push(job);
  }
  return result;
}

/**
 * Active job currently targeting the given package reference (install/uninstall/upgrade),
 * regardless of the active job being standalone or part of a batch. `null` when idle.
 */
export function selectActiveJobForPackage(
  state: JobsState,
  packageRef: { provider: string; id: string; source?: string | null } | null | undefined,
): JobSnapshotDto | null {
  if (!packageRef) return null;
  const key = packageKey(packageRef);
  for (const id of state.jobOrder) {
    const job = state.jobsById[id];
    if (!job || isTerminalJobState(job.state)) continue;
    if (job.target && packageKey(job.target) === key) return job;
  }
  return null;
}

/** Active job targeting a package id, ignoring the source (lenient fallback). */
export function selectActiveJobForPackageId(
  state: JobsState,
  provider: string,
  packageId: string,
): JobSnapshotDto | null {
  const needle = packageId.toLowerCase();
  for (const id of state.jobOrder) {
    const job = state.jobsById[id];
    if (!job || isTerminalJobState(job.state)) continue;
    if (job.target && job.target.provider === provider && job.target.id.toLowerCase() === needle) {
      return job;
    }
  }
  return null;
}
