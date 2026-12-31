import type { JobSnapshotDto } from "../../bindings";
import { formatDateTime, formatDurationMs, durationBetween } from "../../lib/format";
import { useT } from "../../lib/i18n";

/** Detailed facts (ids, timestamps, duration) for a job. */
export function JobDetails({ job }: { job: JobSnapshotDto }) {
  const t = useT();
  const duration = job.finished_at
    ? durationBetween(job.started_at ?? job.created_at, job.finished_at)
    : null;
  return (
    <dl className="job-details">
      <div className="job-details__row">
        <dt>{t("activity.job.id")}</dt>
        <dd>
          <code className="job-details__code">{job.id}</code>
        </dd>
      </div>
      <div className="job-details__row">
        <dt>{t("activity.job.created")}</dt>
        <dd>{formatDateTime(job.created_at)}</dd>
      </div>
      {job.started_at ? (
        <div className="job-details__row">
          <dt>{t("activity.job.started")}</dt>
          <dd>{formatDateTime(job.started_at)}</dd>
        </div>
      ) : null}
      {job.finished_at ? (
        <div className="job-details__row">
          <dt>{t("activity.job.finished")}</dt>
          <dd>{formatDateTime(job.finished_at)}</dd>
        </div>
      ) : null}
      {duration != null ? (
        <div className="job-details__row">
          <dt>{t("activity.job.duration")}</dt>
          <dd>{formatDurationMs(duration)}</dd>
        </div>
      ) : null}
      <div className="job-details__row">
        <dt>{t("nav.sources")}</dt>
        <dd>
          {job.provider}
          {job.target?.source ? ` · ${job.target.source}` : ""}
        </dd>
      </div>
    </dl>
  );
}
