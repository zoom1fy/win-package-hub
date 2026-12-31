import { useNavigate } from "react-router-dom";
import { useShallow } from "zustand/react/shallow";
import { Button } from "../components/Button";
import { ProgressBar } from "../components/ProgressBar";
import { Spinner } from "../components/Spinner";
import { formatPercent } from "../lib/format";
import { useT } from "../lib/i18n";
import { selectActiveJobs, useJobsStore } from "../stores/jobs";

/** Bottom dock that surfaces active jobs on every page. */
export function JobDock() {
  const t = useT();
  const navigate = useNavigate();
  const activeJobs = useJobsStore(useShallow(selectActiveJobs));

  if (activeJobs.length === 0) return null;
  const current =
    activeJobs.find((job) => job.state === "running" || job.state === "cancelling") ?? activeJobs[0];
  if (!current) return null;
  const fraction = current.progress.fraction ?? null;
  const percent = fraction != null ? ` · ${formatPercent(fraction)}` : "";

  return (
    <div className="job-dock" role="region" aria-label={t("nav.activity")}>
      <div className="job-dock__info">
        <Spinner size={14} />
        <span className="job-dock__count">{t("dock.title", { count: activeJobs.length })}</span>
        <span className="job-dock__divider" aria-hidden="true">
          ·
        </span>
        <span className="job-dock__title">
          {current.title}
          {percent}
        </span>
      </div>
      <div className="job-dock__progress">
        <ProgressBar
          value={fraction}
          tone={current.state === "cancelling" ? "warning" : "accent"}
          label={current.title}
        />
      </div>
      <Button size="sm" variant="secondary" iconAfter="arrow-right" onClick={() => navigate("/activity")}>
        {t("dock.open")}
      </Button>
    </div>
  );
}
