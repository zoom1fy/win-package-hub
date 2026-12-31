import type { JobSnapshotDto } from "../../bindings";
import { Button, type ButtonSize } from "../../components/Button";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import { useT } from "../../lib/i18n";
import { useCancelJobMutation, useRetryJobMutation } from "../../lib/mutations";

/** "Отменить" action for jobs in queued / waiting_for_elevation / running. */
export function CancelJobButton({ job, size = "sm" }: { job: JobSnapshotDto; size?: ButtonSize }) {
  const t = useT();
  const cancel = useCancelJobMutation();
  return (
    <Button
      size={size}
      variant="ghost"
      icon="x-circle"
      loading={cancel.isPending}
      onClick={() =>
        settle(cancel.mutateAsync(job.id), {
          onSuccess: () => toastSuccess(t("activity.cancelRequested"), job.title),
          onError: (error) => toastError(error, t("activity.cancelError")),
        })
      }
    >
      {t("action.cancel")}
    </Button>
  );
}

/** "Повторить" action for failed jobs whose error is retryable. */
export function RetryJobButton({ job, size = "sm" }: { job: JobSnapshotDto; size?: ButtonSize }) {
  const t = useT();
  const retry = useRetryJobMutation();
  return (
    <Button
      size={size}
      variant="secondary"
      icon="rotate-ccw"
      loading={retry.isPending}
      onClick={() =>
        settle(retry.mutateAsync(job.id), {
          onSuccess: (result) =>
            toastSuccess(
              result.deduplicated ? t("install.dedup") : t("activity.retrySuccess"),
              result.job.title,
            ),
          onError: (error) => toastError(error, t("activity.retryError")),
        })
      }
    >
      {t("action.retry")}
    </Button>
  );
}
