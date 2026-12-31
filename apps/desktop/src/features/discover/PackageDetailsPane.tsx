import { useState } from "react";
import type { InstalledPackageDto, PackageSummaryDto, ProviderSnapshotDto } from "../../bindings";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { ErrorState } from "../../components/ErrorState";
import { Skeleton } from "../../components/Skeleton";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import {
  formatVersion,
  isLocalWingetRecord,
  monogram,
  sortVersionsNewestFirst,
} from "../../lib/format";
import { useT } from "../../lib/i18n";
import { formatJobTitle } from "../../lib/jobTitle";
import { useSubmitJobMutation } from "../../lib/mutations";
import { usePackageDetails } from "../../lib/queries";
import { buildUpgradeRequest } from "../../lib/requests";
import { selectActiveJobForPackage, useJobsStore } from "../../stores/jobs";
import { useSessionStore } from "../../stores/session";
import { ActiveJobInline } from "../catalog/ActiveJobInline";
import type { CatalogBadgeIndex } from "../catalog/catalogIndex";
import { UninstallDialog } from "../catalog/UninstallDialog";
import { InstallDialog } from "./InstallDialog";

export interface PackageDetailsPaneProps {
  provider: ProviderSnapshotDto | null;
  selected: PackageSummaryDto | null;
  badges: CatalogBadgeIndex;
  usable: boolean;
}

/** Right-hand master-detail pane: package info + install/uninstall/upgrade actions. */
export function PackageDetailsPane({ provider, selected, badges, usable }: PackageDetailsPaneProps) {
  const t = useT();
  const settings = useSessionStore((state) => state.settings);
  const detailsQuery = usePackageDetails(
    selected?.package.provider ?? null,
    selected?.package ?? null,
    usable && !!selected,
  );
  const activeJob = useJobsStore((state) =>
    selected ? selectActiveJobForPackage(state, selected.package) : null,
  );
  const upgradeMutation = useSubmitJobMutation();
  const [installOpen, setInstallOpen] = useState(false);
  const [uninstallTarget, setUninstallTarget] = useState<InstalledPackageDto | null>(null);

  if (!selected) {
    return (
      <div className="details-empty">
        <EmptyState
          icon="compass"
          title={t("discover.selectPrompt")}
          description={t("discover.selectPromptHint")}
        />
      </div>
    );
  }

  const installed = badges.findInstalled(selected.package);
  const localRecord = isLocalWingetRecord(selected.package);
  // ARP/MSIX local records (winget without a source) have no catalog upgrade path.
  const upgrade = localRecord ? null : badges.findUpgrade(selected.package);
  const capabilities = provider?.capabilities ?? null;
  const details = detailsQuery.data ?? null;
  const canInstall = capabilities?.install ?? false;
  const canUninstall = capabilities?.uninstall ?? false;
  const canUpgrade = capabilities?.upgrade ?? false;
  const source = selected.package.source;
  const versions = details?.versions ?? [];
  const versionsNewestFirst = sortVersionsNewestFirst(versions);

  return (
    <div className="details-pane">
      <header className="details-header">
        <span className="monogram monogram--lg" aria-hidden="true">
          {monogram(selected.name)}
        </span>
        <div className="details-header__text">
          <h2 className="details-header__name">{selected.name}</h2>
          {selected.publisher ? <div className="details-header__publisher">{selected.publisher}</div> : null}
          <div className="details-header__id">
            <span className="details-id">{selected.package.id}</span>
            <Badge tone={source === "msstore" ? "info" : "neutral"}>
              {source ?? t("discover.details.sourceDefault")}
            </Badge>
          </div>
          <div className="details-header__badges">
            {installed ? (
              <Badge tone="success" icon="check" size="md">
                {t("discover.badge.installed")} ·{" "}
                {formatVersion(installed.installed_version, t("installed.versionUnknown"))}
              </Badge>
            ) : null}
            {upgrade ? (
              <Badge tone="warning" icon="arrow-up" size="md">
                {t("discover.badge.upgrade")} · {upgrade.available_version}
              </Badge>
            ) : null}
            {!installed && !upgrade ? (
              <Badge tone="neutral" size="md">
                {t("discover.details.notInstalled")}
              </Badge>
            ) : null}
          </div>
        </div>
      </header>

      {selected.summary ? <p className="details-summary">{selected.summary}</p> : null}

      {source === "msstore" ? <p className="details-note">{t("discover.msstoreNote")}</p> : null}

      <div className="details-actions">
        {activeJob ? (
          <ActiveJobInline job={activeJob} />
        ) : !installed ? (
          <>
            <Button
              variant="primary"
              icon="download"
              disabled={!canInstall}
              onClick={() => setInstallOpen(true)}
            >
              {t("action.install")}
            </Button>
            {!canInstall ? (
              <span className="details-actions__hint">{t("discover.capabilityInstallOff")}</span>
            ) : null}
          </>
        ) : (
          <>
            {upgrade ? (
              <Button
                variant="primary"
                icon="arrow-up"
                disabled={!canUpgrade || upgradeMutation.isPending}
                loading={upgradeMutation.isPending}
                onClick={() =>
                  settle(upgradeMutation.mutateAsync(buildUpgradeRequest(upgrade, settings)), {
                    onSuccess: (result) =>
                      toastSuccess(
                        result.deduplicated ? t("upgrade.dedup") : t("upgrade.success"),
                        formatJobTitle(result.job),
                      ),
                    onError: (error) => toastError(error, t("upgrade.error")),
                  })
                }
              >
                {t("action.upgrade")}
              </Button>
            ) : null}
            <Button
              variant="danger-ghost"
              icon="trash"
              disabled={!canUninstall}
              onClick={() => setUninstallTarget(installed)}
            >
              {t("action.uninstall")}
            </Button>
            {upgrade && !canUpgrade ? (
              <span className="details-actions__hint">{t("discover.capabilityUpgradeOff")}</span>
            ) : null}
            {!canUninstall ? (
              <span className="details-actions__hint">{t("discover.capabilityUninstallOff")}</span>
            ) : null}
          </>
        )}
      </div>

      <section className="details-section">
        <h3 className="details-section__title">{t("discover.details.description")}</h3>
        {detailsQuery.isLoading ? (
          <div className="details-skeleton" aria-hidden="true">
            <Skeleton height={13} />
            <Skeleton height={13} width="92%" />
            <Skeleton height={13} width="74%" />
          </div>
        ) : detailsQuery.isError ? (
          <ErrorState
            compact
            error={detailsQuery.error}
            title={t("discover.detailsError")}
            onRetry={() => void detailsQuery.refetch()}
            retrying={detailsQuery.isFetching}
          />
        ) : (
          <p className="details-description">
            {details?.description || selected.summary || t("discover.details.noDescription")}
          </p>
        )}
      </section>

      {details ? (
        <section className="details-section">
          <h3 className="details-section__title">{t("activity.job.details")}</h3>
          <dl className="details-meta">
            <div className="details-meta__row">
              <dt>{t("discover.details.latestVersion")}</dt>
              <dd>{details.latest_version ?? selected.latest_version ?? "—"}</dd>
            </div>
            <div className="details-meta__row">
              <dt>{t("discover.details.publisher")}</dt>
              <dd>{details.publisher ?? "—"}</dd>
            </div>
            <div className="details-meta__row">
              <dt>{t("discover.details.homepage")}</dt>
              <dd className="details-meta__break">{details.homepage ?? "—"}</dd>
            </div>
            <div className="details-meta__row">
              <dt>{t("discover.details.license")}</dt>
              <dd>{details.license ?? "—"}</dd>
            </div>
            <div className="details-meta__row">
              <dt>{t("discover.details.versionsCount", { count: versions.length })}</dt>
              <dd className="details-meta__break">
                {versionsNewestFirst.length > 0 ? (
                  <div
                    className="details-versions"
                    tabIndex={0}
                    aria-label={t("discover.details.versionsCount", { count: versions.length })}
                  >
                    {versionsNewestFirst.map((version, index) => (
                      <span className="chip chip--mono" key={`${version}-${index}`}>
                        {version}
                      </span>
                    ))}
                  </div>
                ) : (
                  "—"
                )}
              </dd>
            </div>
            {details.installer_types.length > 0 ? (
              <div className="details-meta__row">
                <dt>{t("discover.details.installerTypes")}</dt>
                <dd>
                  <span className="chips">
                    {details.installer_types.map((type) => (
                      <span className="chip" key={type}>
                        {type}
                      </span>
                    ))}
                  </span>
                </dd>
              </div>
            ) : null}
            {details.tags.length > 0 ? (
              <div className="details-meta__row">
                <dt>{t("discover.details.tags")}</dt>
                <dd>
                  <span className="chips">
                    {details.tags.map((tag) => (
                      <span className="chip" key={tag}>
                        {tag}
                      </span>
                    ))}
                  </span>
                </dd>
              </div>
            ) : null}
          </dl>
        </section>
      ) : null}

      {installOpen ? (
        <InstallDialog
          pkg={selected}
          details={details}
          settings={settings}
          onClose={() => setInstallOpen(false)}
        />
      ) : null}
      {uninstallTarget ? (
        <UninstallDialog pkg={uninstallTarget} onClose={() => setUninstallTarget(null)} />
      ) : null}
    </div>
  );
}
