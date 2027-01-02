import { useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import type { InstalledPackageDto, UpgradeCandidateDto } from "../../bindings";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { ErrorState } from "../../components/ErrorState";
import { TextInput } from "../../components/Input";
import { PageHeader } from "../../components/PageHeader";
import { SkeletonList } from "../../components/Skeleton";
import { Spinner } from "../../components/Spinner";
import { Switch } from "../../components/Switch";
import { cx } from "../../lib/cx";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import { formatVersion, isLocalWingetRecord, isUnknownVersion, packageKey } from "../../lib/format";
import { useT } from "../../lib/i18n";
import { formatJobTitle } from "../../lib/jobTitle";
import { useForceRefreshInstalled, useSubmitJobMutation } from "../../lib/mutations";
import { isCatalogUsable } from "../../lib/queries";
import { buildUpgradeRequest } from "../../lib/requests";
import { selectActiveJobForPackage, useJobsStore } from "../../stores/jobs";
import { selectPrimaryProvider, useSessionStore } from "../../stores/session";
import { ActiveJobInline } from "../catalog/ActiveJobInline";
import { UninstallDialog } from "../catalog/UninstallDialog";
import { useCatalogBadges, type CatalogBadgesResult } from "../catalog/useCatalogBadges";

function scopeLabel(t: ReturnType<typeof useT>, scope: InstalledPackageDto["scope"]): string | null {
  return scope === "user" ? t("scope.user") : scope === "machine" ? t("scope.machine") : null;
}

interface InstalledRowProps {
  item: InstalledPackageDto;
  upgrade: UpgradeCandidateDto | null;
  canUpgrade: boolean;
  canUninstall: boolean;
  upgrading: boolean;
  upgradePending: boolean;
  showScope: boolean;
  onUpgrade: (upgrade: UpgradeCandidateDto) => void;
  onUninstall: (item: InstalledPackageDto) => void;
}

function InstalledRow({
  item,
  upgrade,
  canUpgrade,
  canUninstall,
  upgrading,
  upgradePending,
  showScope,
  onUpgrade,
  onUninstall,
}: InstalledRowProps) {
  const t = useT();
  const activeJob = useJobsStore((state) => selectActiveJobForPackage(state, item.package));
  const localRecord = isLocalWingetRecord(item.package);
  const unknownVersion = isUnknownVersion(item.installed_version);
  const scope = scopeLabel(t, item.scope);
  // Local ARP/MSIX entries have no catalog source: there is no upgrade path for them,
  // only uninstall (even if a candidate with the same id somehow showed up).
  const availableUpgrade = localRecord ? null : upgrade;

  return (
    <li className="pkg-row">
      <div className="pkg-row__main">
        <div className="pkg-row__package">
          <div className="pkg-row__name-line">
            <span className="pkg-row__name" title={item.name}>
              {item.name}
            </span>
            {availableUpgrade ? (
              <Badge tone="warning" icon="arrow-up" title={`${item.installed_version} → ${availableUpgrade.available_version}`}>
                {t("installed.upgradeAvailable", {
                  version: formatVersion(availableUpgrade.available_version, "—"),
                })}
              </Badge>
            ) : null}
            {localRecord ? (
              <Badge tone="neutral" icon="info" title={t("installed.localRecordHint")}>
                {t("installed.localRecord")}
              </Badge>
            ) : null}
          </div>
          <div className="pkg-row__meta">
            <span className="pkg-row__id" title={item.package.id}>
              {item.package.id}
            </span>
            {item.publisher ? <span> · {item.publisher}</span> : null}
            {item.package.source ? <span> · {item.package.source}</span> : null}
          </div>
        </div>
        <div
          className={cx("pkg-row__version", unknownVersion && "is-unknown")}
          title={
            unknownVersion
              ? t("installed.versionUnknownHint", { raw: item.installed_version || "—" })
              : item.installed_version
          }
        >
          {formatVersion(item.installed_version, t("installed.versionUnknown"))}
        </div>
        {showScope ? (
          <div className="pkg-row__scope">
            {scope ? <Badge tone="neutral">{scope}</Badge> : null}
          </div>
        ) : null}
        <div className="pkg-row__actions">
          {availableUpgrade ? (
            <Button
              size="sm"
              variant="primary"
              icon="arrow-up"
              disabled={!canUpgrade || upgradePending}
              loading={upgrading}
              title={!canUpgrade ? t("discover.capabilityUpgradeOff") : undefined}
              onClick={() => onUpgrade(availableUpgrade)}
            >
              {t("action.upgrade")}
            </Button>
          ) : null}
          <Button
            size="sm"
            variant="ghost"
            icon="trash"
            disabled={!canUninstall}
            title={!canUninstall ? t("discover.capabilityUninstallOff") : undefined}
            onClick={() => onUninstall(item)}
          >
            {t("action.uninstall")}
          </Button>
        </div>
      </div>
      {activeJob ? (
        <div className="pkg-row__job">
          <ActiveJobInline job={activeJob} compact />
        </div>
      ) : null}
    </li>
  );
}

/** Installed packages: local filter/search, upgrade badge, refresh, upgrade & uninstall. */
export function InstalledPage() {
  const t = useT();
  const navigate = useNavigate();
  const provider = useSessionStore(selectPrimaryProvider);
  const providerId = provider?.id ?? null;
  const usable = isCatalogUsable(provider);
  const capabilities = provider?.capabilities ?? null;

  const settings = useSessionStore((state) => state.settings);
  const [filter, setFilter] = useState("");
  const [onlyUpgradable, setOnlyUpgradable] = useState(false);
  const [uninstallTarget, setUninstallTarget] = useState<InstalledPackageDto | null>(null);

  const badges: CatalogBadgesResult = useCatalogBadges(providerId, usable);
  const installedQuery = badges.installedQuery;
  const refresh = useForceRefreshInstalled();
  const upgradeMutation = useSubmitJobMutation();

  const allItems = useMemo(() => installedQuery.data ?? [], [installedQuery.data]);
  const items = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    return allItems.filter((item) => {
      if (
        onlyUpgradable &&
        (isLocalWingetRecord(item.package) || !badges.index.findUpgrade(item.package))
      ) {
        return false;
      }
      if (!needle) return true;
      return (
        item.name.toLowerCase().includes(needle) ||
        item.package.id.toLowerCase().includes(needle) ||
        (item.publisher ?? "").toLowerCase().includes(needle)
      );
    });
  }, [allItems, filter, onlyUpgradable, badges.index]);

  const onRefresh = () => {
    settle(refresh.mutateAsync(providerId), {
      onSuccess: () => toastSuccess(t("installed.refreshed")),
      onError: (error) => toastError(error, t("installed.refreshError")),
    });
  };

  const onUpgrade = (upgrade: UpgradeCandidateDto) => {
    settle(upgradeMutation.mutateAsync(buildUpgradeRequest(upgrade, settings)), {
      onSuccess: (result) => {
        toastSuccess(
          result.deduplicated ? t("upgrade.dedup") : t("upgrade.success"),
          formatJobTitle(result.job),
        );
      },
      onError: (error) => toastError(error, t("upgrade.error")),
    });
  };

  const upgradingKey =
    upgradeMutation.isPending &&
    upgradeMutation.variables?.action === "upgrade" &&
    upgradeMutation.variables.package
      ? packageKey(upgradeMutation.variables.package)
      : null;

  const hasInstalled = allItems.length > 0;
  const filtersActive = filter.trim().length > 0 || onlyUpgradable;
  const loadingPartial = installedQuery.isFetching && hasInstalled;
  // winget's COM read DTOs do not report install scope, so hiding the column avoids
  // a table full of "Неизвестно"; it returns automatically if a provider reports it.
  const showScope = allItems.some((item) => item.scope === "user" || item.scope === "machine");

  return (
    <div className="page">
      <PageHeader
        title={t("installed.title")}
        subtitle={t("installed.subtitle")}
        actions={
          <Button icon="refresh-cw" loading={refresh.isPending} onClick={onRefresh}>
            {t("action.refresh")}
          </Button>
        }
      />

      <div className="toolbar">
        <TextInput
          icon="search"
          value={filter}
          onChange={(event) => setFilter(event.target.value)}
          placeholder={t("installed.searchPlaceholder")}
          aria-label={t("installed.searchLabel")}
          wrapperClassName="toolbar__search"
        />
        <Switch
          checked={onlyUpgradable}
          onCheckedChange={setOnlyUpgradable}
          label={t("installed.onlyUpgradable")}
        />
        <span className="toolbar__count" aria-live="polite">
          {installedQuery.data
            ? loadingPartial && !filtersActive
              ? (
                <span className="toolbar__loading" role="status">
                  <Spinner size={12} label={null} />
                  {t("installed.loadedSoFar", { count: allItems.length })}
                </span>
              )
              : filtersActive
                ? t("installed.shown", { shown: items.length, total: allItems.length })
                : t("installed.count", { count: allItems.length })
            : null}
        </span>
      </div>

      <section className="card" aria-label={t("installed.title")}>
        {installedQuery.isLoading ? (
          <div className="card-pad installed-loading" role="status" aria-live="polite">
            <div className="installed-loading__status">
              <Spinner size={14} label={null} />
              <span>{t("installed.loading")}</span>
            </div>
            <SkeletonList rows={4} height={64} />
          </div>
        ) : installedQuery.isError && !hasInstalled ? (
          <div className="card-pad">
            <ErrorState
              error={installedQuery.error}
              title={t("installed.loadError")}
              onRetry={() => void installedQuery.refetch()}
              retrying={installedQuery.isFetching}
            />
          </div>
        ) : !hasInstalled ? (
          <EmptyState
            icon="package"
            title={t("installed.emptyTitle")}
            description={t("installed.emptyHint")}
            action={
              <Button variant="primary" icon="compass" onClick={() => navigate("/discover")}>
                {t("installed.goToDiscover")}
              </Button>
            }
          />
        ) : items.length === 0 ? (
          <EmptyState
            icon="search"
            title={t("installed.noMatchesTitle")}
            description={t("installed.noMatchesHint")}
            action={
              <Button
                icon="x"
                onClick={() => {
                  setFilter("");
                  setOnlyUpgradable(false);
                }}
              >
                {t("installed.resetFilters")}
              </Button>
            }
          />
        ) : (
          <ul className={cx("pkg-list", !showScope && "pkg-list--no-scope")}>
            <li className="pkg-list__head" aria-hidden="true">
              <span>{t("installed.col.package")}</span>
              <span>{t("installed.col.version")}</span>
              {showScope ? <span>{t("installed.col.scope")}</span> : null}
              <span />
            </li>
            {items.map((item) => {
              const key = packageKey(item.package);
              return (
                <InstalledRow
                  key={key}
                  item={item}
                  upgrade={badges.index.findUpgrade(item.package)}
                  canUpgrade={capabilities?.upgrade ?? false}
                  canUninstall={capabilities?.uninstall ?? false}
                  upgrading={upgradingKey === key}
                  upgradePending={upgradeMutation.isPending}
                  showScope={showScope}
                  onUpgrade={onUpgrade}
                  onUninstall={setUninstallTarget}
                />
              );
            })}
          </ul>
        )}
      </section>

      {uninstallTarget ? (
        <UninstallDialog pkg={uninstallTarget} onClose={() => setUninstallTarget(null)} />
      ) : null}
    </div>
  );
}
