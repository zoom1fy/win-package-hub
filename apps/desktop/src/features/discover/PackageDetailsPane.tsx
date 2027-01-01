import { useId, useState } from "react";
import type {
  InstalledPackageDto,
  PackageDetailsDto,
  PackageSummaryDto,
  ProviderSnapshotDto,
} from "../../bindings";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { ErrorState } from "../../components/ErrorState";
import { Icon } from "../../components/Icon";
import { Skeleton } from "../../components/Skeleton";
import { cx } from "../../lib/cx";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import {
  formatVersion,
  isLocalWingetRecord,
  monogram,
  packageKey,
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

/** Number of newest versions shown before the "show all" toggle. */
const INITIAL_VERSIONS = 8;

export interface PackageDetailsPaneProps {
  provider: ProviderSnapshotDto | null;
  selected: PackageSummaryDto | null;
  badges: CatalogBadgeIndex;
  usable: boolean;
}

function VersionsBlock({ versions }: { versions: string[] }) {
  const t = useT();
  const [expanded, setExpanded] = useState(false);
  const collapsible = versions.length > INITIAL_VERSIONS;
  const shown = expanded || !collapsible ? versions : versions.slice(0, INITIAL_VERSIONS);
  const label = t("discover.details.versionsCount", { count: versions.length });

  return (
    <div className="details-versions-block">
      <div className="details-versions-head">
        <div className="details-versions-title">
          {t("discover.details.versionsTitle")}
          <span className="details-versions-count">{versions.length}</span>
        </div>
        {collapsible ? (
          <Button
            size="sm"
            variant="secondary"
            className="details-versions-toggle"
            onClick={() => setExpanded((value) => !value)}
          >
            {expanded
              ? t("discover.details.versionsCollapse")
              : t("discover.details.versionsShowAll", { count: versions.length })}
          </Button>
        ) : null}
      </div>
      <div
        className={cx("details-versions", expanded && collapsible && "details-versions--expanded")}
        tabIndex={0}
        aria-label={label}
      >
        {shown.map((version, index) => (
          <span className="chip chip--mono" key={`${version}-${index}`}>
            {version}
          </span>
        ))}
      </div>
    </div>
  );
}

interface PackageFactsProps {
  details: PackageDetailsDto;
  latestVersion: string | null;
  publisher: string | null;
  versions: string[];
}

/** Key facts are always visible; secondary metadata and versions sit behind a disclosure. */
function PackageFacts({ details, latestVersion, publisher, versions }: PackageFactsProps) {
  const t = useT();
  const [expanded, setExpanded] = useState(false);
  const contentId = useId();
  const hasExtraFacts = Boolean(
    details.license ||
      details.installer_types.length > 0 ||
      details.homepage ||
      details.tags.length > 0,
  );
  const hasMore = hasExtraFacts || versions.length > 0;

  return (
    <section className="details-section">
      <h3 className="details-section__title">{t("discover.details.factsTitle")}</h3>
      <dl className="details-facts">
        <div className="details-fact">
          <dt>{t("discover.details.latestVersion")}</dt>
          <dd className="details-fact__mono">{latestVersion ?? "—"}</dd>
        </div>
        {publisher ? (
          <div className="details-fact">
            <dt>{t("discover.details.publisher")}</dt>
            <dd>{publisher}</dd>
          </div>
        ) : null}
      </dl>
      {hasMore ? (
        <div className="details-more">
          <button
            type="button"
            className="details-more__toggle"
            aria-expanded={expanded}
            aria-controls={contentId}
            onClick={() => setExpanded((value) => !value)}
          >
            {t("discover.details.more")}
            <Icon
              name="chevron-down"
              size={16}
              className={cx("details-more__chevron", expanded && "is-open")}
            />
          </button>
          {expanded ? (
            <div className="details-more__content" id={contentId}>
              {hasExtraFacts ? (
                <dl className="details-facts">
                  {details.license ? (
                    <div className="details-fact">
                      <dt>{t("discover.details.license")}</dt>
                      <dd>{details.license}</dd>
                    </div>
                  ) : null}
                  {details.installer_types.length > 0 ? (
                    <div className="details-fact">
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
                  {details.homepage ? (
                    <div className="details-fact details-fact--wide">
                      <dt>{t("discover.details.homepage")}</dt>
                      <dd className="details-fact__mono details-fact__break">{details.homepage}</dd>
                    </div>
                  ) : null}
                  {details.tags.length > 0 ? (
                    <div className="details-fact details-fact--wide">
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
              ) : null}
              {versions.length > 0 ? <VersionsBlock versions={versions} /> : null}
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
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
  const publisher = details?.publisher ?? selected.publisher ?? null;
  const latestVersion = details?.latest_version ?? selected.latest_version ?? null;

  const actionHints: string[] = [];
  if (!installed && !canInstall) actionHints.push(t("discover.capabilityInstallOff"));
  if (installed) {
    if (upgrade && !canUpgrade) actionHints.push(t("discover.capabilityUpgradeOff"));
    if (!canUninstall) actionHints.push(t("discover.capabilityUninstallOff"));
  }

  return (
    <div className="details-pane">
      <header className="details-header">
        <span className="monogram monogram--lg" aria-hidden="true">
          {monogram(selected.name)}
        </span>
        <div className="details-header__text">
          <h2 className="details-header__name">{selected.name}</h2>
          {publisher ? <div className="details-header__publisher">{publisher}</div> : null}
          <div className="details-header__meta">
            <span className="details-id">{selected.package.id}</span>
            <Badge tone={source === "msstore" ? "info" : "neutral"}>
              {source ?? t("discover.details.sourceDefault")}
            </Badge>
          </div>
        </div>
      </header>

      {source === "msstore" ? <p className="details-note">{t("discover.msstoreNote")}</p> : null}

      <div className="details-actions">
        {activeJob ? (
          <ActiveJobInline job={activeJob} />
        ) : (
          <>
            <div className="details-actions__row">
              <div className="details-actions__status">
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
                {!installed ? (
                  <Badge tone="neutral" size="md">
                    {t("discover.details.notInstalled")}
                  </Badge>
                ) : null}
              </div>
              <div className="details-actions__buttons">
                {!installed ? (
                  <Button
                    variant="primary"
                    icon="download"
                    disabled={!canInstall}
                    onClick={() => setInstallOpen(true)}
                  >
                    {t("action.install")}
                  </Button>
                ) : (
                  <>
                    {upgrade ? (
                      <Button
                        variant="primary"
                        icon="arrow-up"
                        disabled={!canUpgrade || upgradeMutation.isPending}
                        loading={upgradeMutation.isPending}
                        onClick={() =>
                          settle(
                            upgradeMutation.mutateAsync(buildUpgradeRequest(upgrade, settings)),
                            {
                              onSuccess: (result) =>
                                toastSuccess(
                                  result.deduplicated ? t("upgrade.dedup") : t("upgrade.success"),
                                  formatJobTitle(result.job),
                                ),
                              onError: (error) => toastError(error, t("upgrade.error")),
                            },
                          )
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
                  </>
                )}
              </div>
            </div>
            {actionHints.length > 0 ? (
              <div className="details-actions__hints">
                {actionHints.map((hint) => (
                  <span className="details-actions__hint" key={hint}>
                    {hint}
                  </span>
                ))}
              </div>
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
        <PackageFacts
          key={packageKey(selected.package)}
          details={details}
          latestVersion={latestVersion}
          publisher={publisher}
          versions={versionsNewestFirst}
        />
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
