import type { JobErrorDto, JobSnapshotDto } from "../../bindings";
import { Badge } from "../../components/Badge";
import { Icon } from "../../components/Icon";
import { describeError } from "../../lib/errors";
import { useT } from "../../lib/i18n";

function formatErrorDetails(details: unknown): string | null {
  if (details == null) return null;
  if (typeof details === "string") return details.trim() || null;
  try {
    return JSON.stringify(details, null, 2);
  } catch {
    return String(details);
  }
}

/**
 * Structured error block of a failed/interrupted job: human title, hint and note first.
 * Raw error code, diagnostic message and provider details live in a collapsed
 * "Технические подробности" section (only for failed jobs).
 */
export function JobErrorBlock({
  error,
  note,
  showTechnical = true,
}: {
  error: JobErrorDto;
  note?: string | null;
  showTechnical?: boolean;
}) {
  const t = useT();
  const info = describeError(error);
  const detailsText = formatErrorDetails(error.details);
  const hasTechnical = Boolean(info.code || info.diagnostic || detailsText);
  return (
    <div className="job-error" role="alert">
      <Icon name="alert-triangle" size={17} className="job-error__icon" />
      <div className="job-error__body">
        <div className="job-error__title">{info.title}</div>
        {info.hint ? <div className="job-error__hint">{info.hint}</div> : null}
        {note ? <div className="job-error__note">{note}</div> : null}
        {showTechnical && hasTechnical ? (
          <details className="tech-details job-tech">
            <summary>{t("activity.job.technicalDetails")}</summary>
            <div className="tech-details__body">
              {info.code ? (
                <div className="tech-details__row">
                  <span className="tech-details__label">{t("activity.job.errorCode")}</span>
                  <code className="tech-details__value">{info.code}</code>
                </div>
              ) : null}
              {info.diagnostic ? (
                <div className="tech-details__row">
                  <span className="tech-details__label">{t("error.diagnostic")}</span>
                  <code className="tech-details__value">{info.diagnostic}</code>
                </div>
              ) : null}
              {detailsText ? (
                <div className="tech-details__row">
                  <span className="tech-details__label">{t("activity.job.errorDetails")}</span>
                  <pre className="tech-details__value">{detailsText}</pre>
                </div>
              ) : null}
            </div>
          </details>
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
