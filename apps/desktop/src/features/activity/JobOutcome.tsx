import type { JobErrorDto, JobSnapshotDto } from "../../bindings";
import { Badge } from "../../components/Badge";
import { Icon } from "../../components/Icon";
import { describeError } from "../../lib/errors";
import { useT } from "../../lib/i18n";

/** Structured error block of a failed/interrupted job (code mapped to Russian text). */
export function JobErrorBlock({ error, note }: { error: JobErrorDto; note?: string | null }) {
  const t = useT();
  const info = describeError(error);
  return (
    <div className="job-error" role="alert">
      <Icon name="alert-triangle" size={17} className="job-error__icon" />
      <div className="job-error__body">
        <div className="job-error__heading">
          <span className="job-error__title">{info.title}</span>
          {info.code ? <code className="code-chip">{info.code}</code> : null}
        </div>
        {info.hint ? <div className="job-error__hint">{info.hint}</div> : null}
        {note ? <div className="job-error__note">{note}</div> : null}
        {info.diagnostic ? (
          <div className="job-error__diagnostic" title={t("error.diagnostic")}>
            {info.diagnostic}
          </div>
        ) : null}
      </div>
    </div>
  );
}

/** Outcome summary of a succeeded job (version, reboot flag, already-satisfied note). */
export function JobOutcome({ job }: { job: JobSnapshotDto }) {
  const t = useT();
  const outcome = job.outcome;
  if (job.state !== "succeeded" || !outcome) return null;
  const parts: string[] = [];
  if (outcome.message) parts.push(outcome.message);
  if (outcome.installed_version) {
    parts.push(`${t("activity.job.installedVersion")}: ${outcome.installed_version}`);
  }
  if (outcome.already_satisfied) parts.push(t("activity.job.alreadySatisfied"));
  return (
    <div className="job-outcome">
      <Icon name="check-circle" size={16} className="job-outcome__icon" />
      <span className="job-outcome__text">
        {parts.length > 0 ? parts.join(" · ") : t("job.state.succeeded")}
      </span>
      {outcome.reboot_required ? (
        <Badge tone="warning" icon="alert-triangle">
          {t("activity.job.rebootRequired")}
        </Badge>
      ) : null}
    </div>
  );
}
