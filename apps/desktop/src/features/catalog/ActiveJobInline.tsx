import type { JobSnapshotDto } from "../../bindings";
import { Button } from "../../components/Button";
import { JobStateBadge } from "../../components/JobStateBadge";
import { ProgressBar } from "../../components/ProgressBar";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import { formatBytes, formatPercent } from "../../lib/format";
import { useT } from "../../lib/i18n";
import { canCancelJob, jobPhaseLabel } from "../../lib/jobLabels";
import { formatJobTitle } from "../../lib/jobTitle";
import { useCancelJobMutation } from "../../lib/mutations";
import { isTerminalJobState } from "../../stores/jobs";
import { useOpenJobInActivity } from "./useOpenJobInActivity";

export interface ActiveJobInlineProps {
  job: JobSnapshotDto;
  /** Hide the "Открыть в «Активности»" button in dense rows. */
  compact?: boolean;
}

/** Inline status of an active job targeting a package (progress, cancel, open). */
export function ActiveJobInline({ job, compact = false }: ActiveJobInlineProps) {
  const t = useT();
  const openJob = useOpenJobInActivity();
  const cancel = useCancelJobMutation();
  const fraction = job.progress.fraction ?? null;
  const displayTitle = formatJobTitle(job);
  const phase = jobPhaseLabel(t, job.progress.phase, job.action);
  const bytes =
    job.progress.bytes != null && job.progress.total != null
      ? `${formatBytes(job.progress.bytes)} / ${formatBytes(job.progress.total)}`
      : job.progress.bytes != null
        ? formatBytes(job.progress.bytes)
        : null;
  const waiting = job.state === "waiting_for_elevation";
  const subParts = [
    waiting ? t("activity.job.waitingForElevationShort") : null,
    phase,
    job.progress.message ?? null,
    bytes,
  ].filter(Boolean);
  const active = !isTerminalJobState(job.state);

  return (
    <div className={compact ? "active-job active-job--compact" : "active-job"}>
      <div className="active-job__head">
        <JobStateBadge state={job.state} />
        <span className="active-job__title">{displayTitle}</span>
        {fraction != null ? <span className="active-job__percent">{formatPercent(fraction)}</span> : null}
      </div>
      <ProgressBar
        value={fraction}
        tone={job.state === "cancelling" || waiting ? "warning" : "accent"}
        label={displayTitle}
      />
      {subParts.length > 0 ? <div className="active-job__sub">{subParts.join(" · ")}</div> : null}
      <div className="active-job__actions">
        {!compact ? (
          <Button size="sm" variant="secondary" icon="activity" onClick={() => openJob(job.id)}>
            {t("action.openInActivity")}
          </Button>
        ) : null}
        {active && canCancelJob(job.state) ? (
          <Button
            size="sm"
            variant="ghost"
            icon="x-circle"
            loading={cancel.isPending}
            onClick={() =>
              settle(cancel.mutateAsync(job.id), {
                onSuccess: () => toastSuccess(t("activity.cancelRequested")),
                onError: (error) => toastError(error, t("activity.cancelError")),
              })
            }
          >
            {t("action.cancel")}
          </Button>
        ) : null}
      </div>
    </div>
  );
}
