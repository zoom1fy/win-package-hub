import { useEffect, useRef } from "react";
import type { JobSnapshotDto } from "../../bindings";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { Icon } from "../../components/Icon";
import { JobStateBadge } from "../../components/JobStateBadge";
import { ProgressBar } from "../../components/ProgressBar";
import { Spinner } from "../../components/Spinner";
import { cx } from "../../lib/cx";
import { formatBytes, formatPercent, formatShortDateTime } from "../../lib/format";
import { useT } from "../../lib/i18n";
import {
  canCancelJob,
  jobActionIcon,
  jobActionLabel,
  jobPhaseLabel,
} from "../../lib/jobLabels";
import { formatJobTitle } from "../../lib/jobTitle";
import { agreementsKind, canAgreementsRetry, canElevatedRetry } from "../../lib/requests";
import { isHelperLostJob, isTerminalJobState, jobStateKind } from "../../stores/jobs";
import { useUiStore } from "../../stores/ui";
import {
  AgreementsRetryButton,
  CancelJobButton,
  ElevatedRetryButton,
  RefreshListsButton,
  RetryJobButton,
} from "./JobActions";
import { JobDetails } from "./JobDetails";
import { JobErrorBlock, JobOutcome } from "./JobOutcome";
import { LogPanel } from "./LogPanel";

export interface JobCardProps {
  job: JobSnapshotDto;
  /** Rendered inside a batch card. */
  nested?: boolean;
  /** Show ids/timestamps/duration (used for finished jobs). */
  showDetails?: boolean;
}

/** Card for one job: state, progress, error/outcome, actions and the collapsible log. */
export function JobCard({ job, nested = false, showDetails = false }: JobCardProps) {
  const t = useT();
  const cardRef = useRef<HTMLElement | null>(null);
  const logOpen = useUiStore((state) => state.expandedLogJobId === job.id);
  const toggleLog = useUiStore((state) => state.toggleLog);

  const active = !isTerminalJobState(job.state);
  const kind = jobStateKind(job.state);
  const waitingForElevation = kind === "waiting_for_elevation";
  const fraction = job.progress.fraction ?? null;
  const displayTitle = formatJobTitle(job);
  const phaseLabel = jobPhaseLabel(t, job.progress.phase, job.action);
  const progressText = job.progress.message ?? phaseLabel ?? null;
  const bytesText =
    job.progress.bytes != null && job.progress.total != null
      ? `${formatBytes(job.progress.bytes)} / ${formatBytes(job.progress.total)}`
      : job.progress.bytes != null
        ? formatBytes(job.progress.bytes)
        : null;
  const showProgress =
    fraction != null ||
    job.progress.bytes != null ||
    kind === "running" ||
    kind === "cancelling" ||
    waitingForElevation;
  const error = job.error ?? null;
  const retryable = job.state === "failed" && error?.retryable === true;
  const canCancel = active && canCancelJob(job.state);
  const helperLost = isHelperLostJob(job);
  const elevatedRetry = job.state === "failed" && canElevatedRetry(job);
  const agreementKind = job.state === "failed" ? agreementsKind(job) : null;
  const agreementsRetry = job.state === "failed" && canAgreementsRetry(job, agreementKind);
  const requiresElevationElevated =
    job.state === "failed" && job.execution === "elevated" && error?.code === "requires_elevation";
  const errorNote = requiresElevationElevated
    ? t("activity.job.requiresElevationElevatedHint")
    : helperLost
      ? t("activity.job.helperLostNote")
      : agreementKind === "source"
        ? t("activity.job.agreementsSourceNote")
        : null;

  // Bring the card into view when its log was just opened (e.g. "Открыть в «Активности»").
  useEffect(() => {
    if (logOpen && cardRef.current && typeof cardRef.current.scrollIntoView === "function") {
      cardRef.current.scrollIntoView({ block: "nearest" });
    }
  }, [logOpen]);

  const progressTone =
    kind === "failed" || kind === "interrupted"
      ? "danger"
      : kind === "cancelling" || waitingForElevation
        ? "warning"
        : kind === "succeeded"
          ? "success"
          : "accent";

  return (
    <article
      ref={cardRef}
      className={cx(
        "job-card",
        nested && "job-card--nested",
        active && "job-card--active",
        waitingForElevation && "job-card--waiting-elevation",
      )}
      aria-label={displayTitle}
      data-job-id={job.id}
    >
      <header className="job-card__header">
        <span className={cx("job-card__icon", `job-card__icon--${kind}`)}>
          <Icon name={jobActionIcon(job.action)} size={nested ? 15 : 17} />
        </span>
        <div className="job-card__heading">
          <div className="job-card__title-line">
            <span className="job-card__title">{displayTitle}</span>
            <JobStateBadge state={job.state} />
            {job.execution === "elevated" ? (
              <Badge tone="warning" icon="shield">
                {t("activity.job.execution.elevated")}
              </Badge>
            ) : null}
          </div>
          <div className="job-card__meta">
            <span>{jobActionLabel(t, job.action)}</span>
            {job.target ? (
              <>
                <span className="job-card__dot" aria-hidden="true">
                  ·
                </span>
                <span className="job-card__target">{job.target.id}</span>
              </>
            ) : null}
            <span className="job-card__dot" aria-hidden="true">
              ·
            </span>
            <span>{formatShortDateTime(job.created_at)}</span>
          </div>
        </div>
        <div className="job-card__actions">
          {canCancel ? <CancelJobButton job={job} /> : null}
          {retryable ? <RetryJobButton job={job} /> : null}
          {elevatedRetry ? <ElevatedRetryButton job={job} /> : null}
          {agreementsRetry ? <AgreementsRetryButton job={job} /> : null}
          {helperLost ? <RefreshListsButton /> : null}
          {job.state !== "succeeded" ? (
            <Button
              size="sm"
              variant="secondary"
              icon="terminal"
              aria-expanded={logOpen}
              onClick={() => toggleLog(job.id)}
            >
              {logOpen ? t("activity.logHideShort") : t("activity.logOpenShort")}
            </Button>
          ) : null}
        </div>
      </header>

      {showProgress ? (
        <div className="job-card__progress">
          <div className="job-card__progress-line">
            <ProgressBar value={fraction} tone={progressTone} size="md" label={displayTitle} />
            {fraction != null ? (
              <span className="job-card__percent">{formatPercent(fraction)}</span>
            ) : null}
          </div>
          {progressText || bytesText ? (
            <div className="job-card__progress-meta">
              <span>{progressText}</span>
              {bytesText ? <span>{bytesText}</span> : null}
            </div>
          ) : null}
        </div>
      ) : null}

      {waitingForElevation ? (
        <div className="job-uac-note" role="status">
          <Spinner size={14} label={null} />
          <span>{t("activity.job.waitingForElevationHint")}</span>
        </div>
      ) : null}

      {error ? (
        <JobErrorBlock error={error} note={errorNote} showTechnical={job.state === "failed"} />
      ) : null}
      <JobOutcome job={job} />
      {showDetails ? <JobDetails job={job} /> : null}
      {logOpen ? <LogPanel jobId={job.id} active={active} /> : null}
    </article>
  );
}
