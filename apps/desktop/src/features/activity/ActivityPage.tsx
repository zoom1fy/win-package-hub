import { useShallow } from "zustand/react/shallow";
import { EmptyState } from "../../components/EmptyState";
import { PageHeader } from "../../components/PageHeader";
import { Tabs } from "../../components/Tabs";
import { tabPanelProps } from "../../components/tabPanel";
import { useT } from "../../lib/i18n";
import {
  selectActiveBatches,
  selectActiveJobs,
  selectFinishedSessionJobs,
  selectStandaloneActiveJobs,
  useJobsStore,
} from "../../stores/jobs";
import { useUiStore, type ActivityTab } from "../../stores/ui";
import { BatchCard } from "./BatchCard";
import { HistoryList } from "./HistoryList";
import { JobCard } from "./JobCard";

/** Activity: active jobs/batches (from the jobs store) and persisted history. */
export function ActivityPage() {
  const t = useT();
  const tab = useUiStore((state) => state.activityTab);
  const setTab = useUiStore((state) => state.setActivityTab);

  const activeJobs = useJobsStore(useShallow(selectActiveJobs));
  const activeBatches = useJobsStore(useShallow(selectActiveBatches));
  const standaloneJobs = useJobsStore(useShallow(selectStandaloneActiveJobs));
  const finishedJobs = useJobsStore(useShallow(selectFinishedSessionJobs));

  return (
    <div className="page activity-page">
      <PageHeader title={t("activity.title")} subtitle={t("activity.subtitle")} />

      <Tabs<ActivityTab>
        value={tab}
        onChange={setTab}
        ariaLabel={t("activity.title")}
        idPrefix="activity"
        items={[
          { value: "active", label: t("activity.tab.active"), count: activeJobs.length },
          { value: "history", label: t("activity.tab.history") },
        ]}
      />

      {tab === "active" ? (
        <div className="activity-panel" {...tabPanelProps("activity", "active")}>
          {activeBatches.length === 0 && standaloneJobs.length === 0 ? (
            <div className="card">
              <EmptyState
                icon="activity"
                title={t("activity.active.emptyTitle")}
                description={t("activity.active.emptyHint")}
              />
            </div>
          ) : (
            <div className="activity-list">
              {activeBatches.map((batch) => (
                <BatchCard key={batch.id} batch={batch} />
              ))}
              {standaloneJobs.map((job) => (
                <JobCard key={job.id} job={job} />
              ))}
            </div>
          )}

          {finishedJobs.length > 0 ? (
            <section className="activity-recent" aria-label={t("activity.recent.title")}>
              <h2 className="section-title">{t("activity.recent.title")}</h2>
              <div className="activity-list">
                {finishedJobs.map((job) => (
                  <JobCard key={job.id} job={job} showDetails />
                ))}
              </div>
            </section>
          ) : null}
        </div>
      ) : (
        <div className="activity-panel" {...tabPanelProps("activity", "history")}>
          <HistoryList />
        </div>
      )}
    </div>
  );
}
