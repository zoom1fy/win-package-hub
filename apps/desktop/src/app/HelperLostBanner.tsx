import { useMemo } from "react";
import { Button } from "../components/Button";
import { Icon } from "../components/Icon";
import { settle, toastError, toastHelperActionError, toastSuccess } from "../lib/feedback";
import { useT } from "../lib/i18n";
import { formatJobTitle } from "../lib/jobTitle";
import { useHelperRestartMutation, useRefreshCatalogLists } from "../lib/mutations";
import { isHelperLostJob, useJobsStore } from "../stores/jobs";
import { selectPrimaryProviderId, useSessionStore } from "../stores/session";
import { useUiStore } from "../stores/ui";

/**
 * Warning banner shown above the content while there is an `interrupted.helper_lost`
 * job that the user has not dismissed yet (dismissal is tracked per job id in the UI
 * store). Offers to re-read installed/upgrades (an interrupted install may have
 * partially completed) and to restart the helper.
 */
export function HelperLostBanner() {
  const t = useT();
  const jobsById = useJobsStore((state) => state.jobsById);
  const jobOrder = useJobsStore((state) => state.jobOrder);
  const dismissed = useUiStore((state) => state.dismissedHelperLostJobIds);
  const dismiss = useUiStore((state) => state.dismissHelperLostBanner);
  const providerId = useSessionStore(selectPrimaryProviderId);
  const refresh = useRefreshCatalogLists();
  const restart = useHelperRestartMutation();

  const lostJob = useMemo(() => {
    for (let index = jobOrder.length - 1; index >= 0; index -= 1) {
      const id = jobOrder[index];
      if (!id) continue;
      const job = jobsById[id];
      if (job && isHelperLostJob(job) && !dismissed.includes(job.id)) return job;
    }
    return null;
  }, [jobsById, jobOrder, dismissed]);

  if (!lostJob) return null;

  const onRefresh = () => {
    settle(refresh.mutateAsync(providerId), {
      onSuccess: () => toastSuccess(t("helper.lostBanner.refreshSuccess")),
      onError: (error) => toastError(error, t("helper.lostBanner.refreshError")),
    });
  };

  const onRestart = () => {
    settle(restart.mutateAsync(), {
      onSuccess: () =>
        toastSuccess(t("helper.action.restartSuccess"), t("helper.action.restartDescription")),
      onError: (error) => toastHelperActionError(error, "restart"),
    });
  };

  return (
    <div className="helper-lost-banner" role="alert">
      <Icon name="alert-triangle" size={18} className="helper-lost-banner__icon" />
      <div className="helper-lost-banner__body">
        <div className="helper-lost-banner__title">{t("helper.lostBanner.title")}</div>
        <div className="helper-lost-banner__text">
          {t("helper.lostBanner.text", { title: formatJobTitle(lostJob) })}
        </div>
      </div>
      <div className="helper-lost-banner__actions">
        <Button
          size="sm"
          variant="secondary"
          icon="refresh-cw"
          loading={refresh.isPending}
          onClick={onRefresh}
        >
          {t("helper.lostBanner.refresh")}
        </Button>
        <Button
          size="sm"
          variant="secondary"
          icon="shield"
          loading={restart.isPending}
          onClick={onRestart}
        >
          {t("helper.lostBanner.restart")}
        </Button>
        <Button size="sm" variant="ghost" icon="x" onClick={() => dismiss(lostJob.id)}>
          {t("helper.lostBanner.dismiss")}
        </Button>
      </div>
    </div>
  );
}
