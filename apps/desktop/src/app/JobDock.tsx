import { useNavigate } from "react-router-dom";
import { useShallow } from "zustand/react/shallow";
import { Button } from "../components/Button";
import { ProgressBar } from "../components/ProgressBar";
import { Spinner } from "../components/Spinner";
import { cx } from "../lib/cx";
import { formatPercent } from "../lib/format";
import { useT } from "../lib/i18n";
import { formatJobTitle } from "../lib/jobTitle";
import { selectActiveJobs, useJobsStore } from "../stores/jobs";

/** Bottom dock that surfaces active jobs on every page. */
export function JobDock() {
  const t = useT();
  const navigate = useNavigate();
  const activeJobs = useJobsStore(useShallow(selectActiveJobs));

  if (activeJobs.length === 0) return null;
  const current =
    activeJobs.find((job) => job.state === "running" || job.state === "cancelling") ??
    activeJobs.find((job) => job.state === "waiting_for_elevation") ??
    activeJobs[0];
  if (!current) return null;
  const waiting = current.state === "waiting_for_elevation";
  const cancelling = current.state === "cancelling";
  const displayTitle = formatJobTitle(current);
  const fraction = current.progress.fraction ?? null;
  const percent = fraction != null ? ` · ${formatPercent(fraction)}` : "";
  const statusText = waiting
    ? t("dock.waitingForElevation")
    : cancelling
      ? t("job.state.cancelling")
      : null;

  return (
    <div className="job-dock" role="region" aria-label={t("nav.activity")}>
      <div className="job-dock__info">
        <Spinner size={14} />
        <span className="job-dock__count">{t("dock.title", { count: activeJobs.length })}</span>
        <span className="job-dock__divider" aria-hidden="true">
          ·
        </span>
        {statusText ? (
          <span className={cx("job-dock__status", waiting && "job-dock__status--waiting")}>
            {statusText}
          </span>
        ) : null}
        <span className="job-dock__title">
          {displayTitle}
          {percent}
        </span>
      </div>
      <div className="job-dock__progress">
        <ProgressBar
          value={fraction}
          tone={cancelling || waiting ? "warning" : "accent"}
          label={displayTitle}
        />
      </div>
      <Button size="sm" variant="secondary" iconAfter="arrow-right" onClick={() => navigate("/activity")}>
        {t("dock.open")}
      </Button>
    </div>
  );
}
