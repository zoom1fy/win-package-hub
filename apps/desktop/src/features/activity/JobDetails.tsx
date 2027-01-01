import type { JobSnapshotDto } from "../../bindings";
import { formatDateTime, formatDurationMs, durationBetween } from "../../lib/format";
import { jobStateLabel } from "../../lib/jobLabels";
import { useT } from "../../lib/i18n";

/** Human-readable facts (status, start time, duration) for a finished job. */
export function JobDetails({ job }: { job: JobSnapshotDto }) {
  const t = useT();
  const startedAt = job.started_at ?? job.created_at;
  const duration = job.finished_at ? durationBetween(startedAt, job.finished_at) : null;
  return (
    <dl className="job-details">
      <div className="job-details__row">
        <dt>{t("activity.job.status")}</dt>
        <dd>{jobStateLabel(t, job.state)}</dd>
      </div>
      <div className="job-details__row">
        <dt>{t("activity.job.started")}</dt>
        <dd className="job-details__mono">{formatDateTime(startedAt)}</dd>
      </div>
      {duration != null ? (
        <div className="job-details__row">
          <dt>{t("activity.job.duration")}</dt>
          <dd className="job-details__mono">{formatDurationMs(duration)}</dd>
        </div>
      ) : null}
    </dl>
  );
}
