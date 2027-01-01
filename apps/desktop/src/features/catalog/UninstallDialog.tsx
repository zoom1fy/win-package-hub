import type { InstalledPackageDto } from "../../bindings";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { Modal } from "../../components/Modal";
import { toastError, toastSuccess } from "../../lib/feedback";
import { formatVersion, isLocalWingetRecord } from "../../lib/format";
import { useT } from "../../lib/i18n";
import { formatJobTitle } from "../../lib/jobTitle";
import { useSubmitJobMutation } from "../../lib/mutations";
import { buildUninstallRequest } from "../../lib/requests";

export interface UninstallDialogProps {
  pkg: InstalledPackageDto;
  onClose: () => void;
}

/** Confirmation dialog for uninstalling a package. */
export function UninstallDialog({ pkg, onClose }: UninstallDialogProps) {
  const t = useT();
  const mutation = useSubmitJobMutation();

  const scopeLabel =
    pkg.scope === "user"
      ? t("scope.user")
      : pkg.scope === "machine"
        ? t("scope.machine")
        : null;
  const localRecord = isLocalWingetRecord(pkg.package);
  const sourceLabel =
    pkg.package.source ??
    (localRecord ? t("uninstall.sourceLocal") : t("discover.details.sourceDefault"));

  const submit = () => {
    mutation.mutate(buildUninstallRequest(pkg), {
      onSuccess: (result) => {
        toastSuccess(t("uninstall.success"), formatJobTitle(result.job));
        onClose();
      },
      onError: (error) => toastError(error, t("uninstall.error")),
    });
  };

  return (
    <Modal
      open
      title={t("uninstall.title")}
      onClose={onClose}
      size="sm"
      busy={mutation.isPending}
      footer={
        <>
          <Button variant="secondary" onClick={onClose} disabled={mutation.isPending}>
            {t("action.cancelDialog")}
          </Button>
          <Button variant="danger" icon="trash" loading={mutation.isPending} onClick={submit}>
            {t("uninstall.submit")}
          </Button>
        </>
      }
    >
      <p className="modal__lead">{t("uninstall.confirm", { name: pkg.name })}</p>
      <dl className="modal-facts">
        <div className="modal-facts__row">
          <dt>{t("discover.details.packageId")}</dt>
          <dd>{pkg.package.id}</dd>
        </div>
        <div className="modal-facts__row">
          <dt>{t("discover.details.source")}</dt>
          <dd>{sourceLabel}</dd>
        </div>
        <div className="modal-facts__row">
          <dt>{t("installed.col.version")}</dt>
          <dd>{formatVersion(pkg.installed_version, t("installed.versionUnknown"))}</dd>
        </div>
        {scopeLabel ? (
          <div className="modal-facts__row">
            <dt>{t("installed.col.scope")}</dt>
            <dd>
              <Badge tone="neutral">{scopeLabel}</Badge>
            </dd>
          </div>
        ) : null}
      </dl>
      <p className="modal__hint">
        {localRecord
          ? t("uninstall.localRecordNote", { provider: pkg.package.provider })
          : t("uninstall.hint", { provider: pkg.package.provider })}
      </p>
    </Modal>
  );
}
