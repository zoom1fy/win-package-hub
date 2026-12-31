import { useShallow } from "zustand/react/shallow";
import type { BatchSnapshotDto } from "../../bindings";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { Icon } from "../../components/Icon";
import { BatchStateBadge } from "../../components/JobStateBadge";
import { ProgressBar } from "../../components/ProgressBar";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import { useT } from "../../lib/i18n";
import { useCancelBatchMutation } from "../../lib/mutations";
import { selectJobsForBatch, useJobsStore } from "../../stores/jobs";
import { JobCard } from "./JobCard";

export interface BatchCardProps {
  batch: BatchSnapshotDto;
}

/** Batch (`upgrade_all`) card: aggregate progress, cancel action and nested jobs. */
export function BatchCard({ batch }: BatchCardProps) {
  const t = useT();
  const cancel = useCancelBatchMutation();
  const jobs = useJobsStore(useShallow((state) => selectJobsForBatch(state, batch)));
  const fraction = batch.total > 0 ? batch.done / batch.total : null;
  const canCancel = batch.state === "queued" || batch.state === "running";
  const tone =
    batch.state === "completed"
      ? "success"
      : batch.state === "completed_with_errors"
        ? "danger"
        : batch.state === "cancelled"
          ? "warning"
          : "accent";

  return (
    <article className="batch-card" aria-label={t("activity.batchTitle")} data-batch-id={batch.id}>
      <header className="batch-card__header">
        <span className="batch-card__icon">
          <Icon name="updates" size={18} />
        </span>
        <div className="batch-card__heading">
          <div className="batch-card__title-line">
            <span className="batch-card__title">{t("activity.batchTitle")}</span>
            <BatchStateBadge state={batch.state} />
            <Badge tone="neutral">{batch.provider}</Badge>
          </div>
          <div className="batch-card__meta">
            <span>{t("activity.batchProgress", { done: batch.done, total: batch.total })}</span>
            <span className="job-card__dot" aria-hidden="true">
              ·
            </span>
            <span>
              {t("activity.batchStats", {
                succeeded: batch.succeeded,
                failed: batch.failed,
                cancelled: batch.cancelled,
              })}
            </span>
          </div>
        </div>
        {canCancel ? (
          <div className="batch-card__actions">
            <Button
              size="sm"
              variant="ghost"
              icon="x-circle"
              loading={cancel.isPending}
              onClick={() =>
                settle(cancel.mutateAsync(batch.id), {
                  onSuccess: () => toastSuccess(t("activity.cancelBatchRequested")),
                  onError: (error) => toastError(error, t("activity.cancelError")),
                })
              }
            >
              {t("activity.cancelBatch")}
            </Button>
          </div>
        ) : null}
      </header>

      <div className="batch-card__progress">
        <ProgressBar value={fraction} tone={tone} size="md" label={t("activity.batchTitle")} />
      </div>

      {jobs.length > 0 ? (
        <div className="batch-card__jobs">
          {jobs.map((job) => (
            <JobCard key={job.id} job={job} nested />
          ))}
        </div>
      ) : null}
    </article>
  );
}
