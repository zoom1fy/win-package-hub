import type { JobSnapshotDto } from "../../bindings";
import { Button, type ButtonSize, type ButtonVariant } from "../../components/Button";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import { useT } from "../../lib/i18n";
import { formatJobTitle } from "../../lib/jobTitle";
import {
  useAgreementsRetry,
  useCancelJobMutation,
  useElevatedRetry,
  useRefreshCatalogLists,
  useRetryJobMutation,
} from "../../lib/mutations";
import { canAgreementsRetry, canElevatedRetry } from "../../lib/requests";
import { selectPrimaryProviderId, useSessionStore } from "../../stores/session";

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
          onSuccess: () => toastSuccess(t("activity.cancelRequested"), formatJobTitle(job)),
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
              formatJobTitle(result.job),
            ),
          onError: (error) => toastError(error, t("activity.retryError")),
        })
      }
    >
      {t("action.retry")}
    </Button>
  );
}

/**
 * "Повторить от имени администратора" / "Повторить с правами администратора": submits a
 * NEW machine-scope job (helper + UAC) rebuilt from the failed job's action/target and the
 * current install defaults. Shown only when `canElevatedRetry(job)` is true.
 */
export function ElevatedRetryButton({ job, size = "sm" }: { job: JobSnapshotDto; size?: ButtonSize }) {
  const t = useT();
  const elevatedRetry = useElevatedRetry();
  if (!canElevatedRetry(job)) return null;
  const label =
    job.error?.code === "helper_uac_declined"
      ? t("activity.elevatedRetry.uacDeclined")
      : t("activity.elevatedRetry.admin");
  return (
    <Button
      size={size}
      variant="primary"
      icon="shield"
      title={t("activity.elevatedRetry.hint")}
      loading={elevatedRetry.isPending}
      onClick={() =>
        settle(elevatedRetry.mutateAsync(job), {
          onSuccess: (result) =>
            toastSuccess(
              result.deduplicated ? t("install.dedup") : t("activity.elevatedRetry.success"),
              formatJobTitle(result.job),
            ),
          onError: (error) => toastError(error, t("activity.elevatedRetry.error")),
        })
      }
    >
      {label}
    </Button>
  );
}

/**
 * "Повторить с принятием соглашений" for `agreements_required` jobs whose agreements are
 * package-level (`kind = "package"`): submits a NEW install/upgrade request with
 * `accept_package_agreements: true` built from the failed job and current install defaults.
 * Shown only when `canAgreementsRetry(job)` is true.
 */
export function AgreementsRetryButton({
  job,
  size = "sm",
}: {
  job: JobSnapshotDto;
  size?: ButtonSize;
}) {
  const t = useT();
  const agreementsRetry = useAgreementsRetry();
  if (!canAgreementsRetry(job)) return null;
  return (
    <Button
      size={size}
      variant="primary"
      icon="check-circle"
      title={t("activity.agreementsRetry.hint")}
      loading={agreementsRetry.isPending}
      onClick={() =>
        settle(agreementsRetry.mutateAsync(job), {
          onSuccess: (result) =>
            toastSuccess(
              result.deduplicated ? t("install.dedup") : t("activity.agreementsRetry.success"),
              formatJobTitle(result.job),
            ),
          onError: (error) => toastError(error, t("activity.agreementsRetry.error")),
        })
      }
    >
      {t("activity.agreementsRetry.button")}
    </Button>
  );
}

/** "Проверить установленные" / "Обновить списки": force-refreshes installed and upgrades. */
export function RefreshListsButton({
  size = "sm",
  variant = "secondary",
  label,
}: {
  size?: ButtonSize;
  variant?: ButtonVariant;
  label?: string;
}) {
  const t = useT();
  const refresh = useRefreshCatalogLists();
  const providerId = useSessionStore(selectPrimaryProviderId);
  return (
    <Button
      size={size}
      variant={variant}
      icon="refresh-cw"
      loading={refresh.isPending}
      onClick={() =>
        settle(refresh.mutateAsync(providerId), {
          onSuccess: () => toastSuccess(t("activity.refreshLists.success")),
          onError: (error) => toastError(error, t("activity.refreshLists.error")),
        })
      }
    >
      {label ?? t("activity.job.checkInstalled")}
    </Button>
  );
}
