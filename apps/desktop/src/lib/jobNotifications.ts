// Completion toasts for jobs and batches that transitioned from an active state to a
// terminal one during the live event stream. Pure functions: the bootstrap hook feeds
// them the snapshots before/after `applyEnvelope` and pushes the returned toast.

import type { BatchSnapshotDto, JobSnapshotDto } from "../bindings";
import {
  isHelperLostJob,
  isTerminalBatchState,
  isTerminalJobState,
  jobStateKind,
} from "../stores/jobs";
import { describeErrorToast, type ToastPayload } from "./feedback";
import { t } from "./i18n";
import { formatJobTitle, jobTargetLabel } from "./jobTitle";

function successToast(job: JobSnapshotDto): ToastPayload {
  const actionKey =
    job.action === "install"
      ? "toast.job.installed"
      : job.action === "uninstall"
        ? "toast.job.uninstalled"
        : job.action === "upgrade"
          ? "toast.job.upgraded"
          : null;
  const title = actionKey ? t(actionKey) : t("toast.job.done", { title: formatJobTitle(job) });
  const parts: string[] = [];
  if (actionKey) {
    const subject = jobTargetLabel(job);
    if (subject) parts.push(subject);
  }
  if (job.outcome?.reboot_required) parts.push(t("activity.job.rebootRequired"));
  return {
    kind: "success",
    title,
    ...(parts.length > 0 ? { description: parts.join(" · ") } : {}),
  };
}

/**
 * Toast for a single (non-batch) job that just reached a terminal state. Returns `null`
 * when no toast should be shown:
 *  - the job belongs to a batch (`batch_id` is set) — the batch summary reports it;
 *  - the job was already terminal before this event (duplicate/older state);
 *  - the state is not terminal yet;
 *  - `interrupted` (app exit/restart, or `helper_lost` which already has a global banner).
 * An absent `previous` snapshot counts as "was active": live events for a new job that
 * finishes immediately still produce a toast.
 */
export function jobCompletionToast(
  previous: JobSnapshotDto | null,
  job: JobSnapshotDto,
): ToastPayload | null {
  if (job.batch_id) return null;
  if (!isTerminalJobState(job.state)) return null;
  if (previous && isTerminalJobState(previous.state)) return null;
  if (isHelperLostJob(job)) return null;

  switch (jobStateKind(job.state)) {
    case "succeeded":
      return successToast(job);
    case "failed": {
      const title = t("toast.job.failed", { title: formatJobTitle(job) });
      return job.error ? describeErrorToast(job.error, title) : { kind: "error", title };
    }
    case "cancelled":
      return { kind: "info", title: t("toast.job.cancelled", { title: formatJobTitle(job) }) };
    default:
      // interrupted (app_exit / app_restart / helper_lost): never toast.
      return null;
  }
}

/**
 * Aggregated toast for a batch (`upgrade_all`) reaching a terminal state. Suppressed when
 * the batch was already terminal in the store (repeated event / late revision).
 */
export function batchCompletionToast(
  previous: BatchSnapshotDto | null,
  batch: BatchSnapshotDto,
): ToastPayload | null {
  if (!isTerminalBatchState(batch.state)) return null;
  if (previous && isTerminalBatchState(previous.state)) return null;

  switch (batch.state) {
    case "completed":
      return {
        kind: "success",
        title: t("toast.batch.completedTitle"),
        description: t("toast.batch.completedDesc", {
          succeeded: batch.succeeded,
          total: batch.total,
        }),
      };
    case "completed_with_errors": {
      const parts = [
        t("toast.batch.completedWithErrorsDesc", {
          succeeded: batch.succeeded,
          failed: batch.failed,
        }),
      ];
      if (batch.cancelled > 0) {
        parts.push(t("toast.batch.cancelledCount", { cancelled: batch.cancelled }));
      }
      return {
        kind: "error",
        title: t("toast.batch.completedWithErrorsTitle"),
        description: parts.join(" · "),
      };
    }
    case "cancelled":
      return {
        kind: "info",
        title: t("toast.batch.cancelledTitle"),
        description: t("toast.batch.cancelledDesc", { done: batch.done, total: batch.total }),
      };
    default:
      return null;
  }
}
