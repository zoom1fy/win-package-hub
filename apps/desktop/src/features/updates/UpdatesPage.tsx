import { useMemo, useState } from "react";
import { useShallow } from "zustand/react/shallow";
import type { PackageRefDto, UpgradeCandidateDto } from "../../bindings";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { Checkbox } from "../../components/Checkbox";
import { EmptyState } from "../../components/EmptyState";
import { ErrorState } from "../../components/ErrorState";
import { Icon } from "../../components/Icon";
import { JobStateBadge } from "../../components/JobStateBadge";
import { PageHeader } from "../../components/PageHeader";
import { SkeletonList } from "../../components/Skeleton";
import { cx } from "../../lib/cx";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import { formatVersion, isUnknownVersion, packageKey } from "../../lib/format";
import { useT } from "../../lib/i18n";
import { formatJobTitle } from "../../lib/jobTitle";
import { useForceRefreshUpgrades, useSubmitJobMutation } from "../../lib/mutations";
import { isCatalogUsable, useUpgrades } from "../../lib/queries";
import { buildUpgradeAllRequest } from "../../lib/requests";
import {
  selectActiveBatches,
  selectActiveJobForPackage,
  useJobsStore,
} from "../../stores/jobs";
import { selectPrimaryProvider, useSessionStore } from "../../stores/session";
import { BatchCard } from "../activity/BatchCard";

function scopeLabel(t: ReturnType<typeof useT>, scope: UpgradeCandidateDto["scope"]): string | null {
  return scope === "user" ? t("scope.user") : scope === "machine" ? t("scope.machine") : null;
}

function UpdateRow({
  item,
  checked,
  onCheckedChange,
  disabled,
  showScope,
}: {
  item: UpgradeCandidateDto;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  disabled: boolean;
  showScope: boolean;
}) {
  const t = useT();
  const activeJob = useJobsStore((state) => selectActiveJobForPackage(state, item.package));
  const scopeText = scopeLabel(t, item.scope);
  const meta = [item.package.id, item.publisher, item.package.source].filter(Boolean).join(" · ");
  const installedUnknown = isUnknownVersion(item.installed_version);
  const availableUnknown = isUnknownVersion(item.available_version);
  const installedLabel = formatVersion(item.installed_version, t("installed.versionUnknown"));
  const availableLabel = formatVersion(item.available_version, "—");
  const rawVersions = `${item.installed_version} → ${item.available_version}`;

  return (
    <li className="update-row">
      <Checkbox
        className="update-row__check"
        checked={checked}
        onCheckedChange={onCheckedChange}
        disabled={disabled}
        label={<span className="update-row__name">{item.name}</span>}
        description={<span className="update-row__meta">{meta}</span>}
      />
      <div className="update-row__versions" title={rawVersions}>
        <span
          className={cx("update-row__installed", installedUnknown && "is-unknown")}
          title={
            installedUnknown
              ? t("installed.versionUnknownHint", { raw: item.installed_version || "—" })
              : item.installed_version
          }
        >
          {installedLabel}
        </span>
        <Icon name="arrow-right" size={14} />
        <span className="update-row__available" title={item.available_version}>
          {availableUnknown ? availableLabel : item.available_version}
        </span>
      </div>
      {showScope ? (
        <div className="update-row__scope">
          {scopeText ? <Badge tone="neutral">{scopeText}</Badge> : null}
        </div>
      ) : null}
      <div className="update-row__status">
        {activeJob ? <JobStateBadge state={activeJob.state} /> : null}
      </div>
    </li>
  );
}

/** Updates: upgrade candidates with multi-select, "Обновить выбранные"/"Обновить всё", active batch. */
export function UpdatesPage() {
  const t = useT();
  const provider = useSessionStore(selectPrimaryProvider);
  const providerId = provider?.id ?? null;
  const usable = isCatalogUsable(provider);
  const capabilities = provider?.capabilities ?? null;
  const canUpgrade = capabilities?.upgrade ?? false;

  const upgradesQuery = useUpgrades(providerId, usable);
  const upgrades = useMemo(() => upgradesQuery.data ?? [], [upgradesQuery.data]);
  const [deselected, setDeselected] = useState<Set<string>>(() => new Set());
  const [pendingAction, setPendingAction] = useState<"selected" | "all" | null>(null);

  const refresh = useForceRefreshUpgrades();
  const submit = useSubmitJobMutation();
  const activeBatches = useJobsStore(useShallow(selectActiveBatches));
  const activeBatch = activeBatches.find((batch) => batch.provider === providerId) ?? null;

  const selectedItems = useMemo(
    () => upgrades.filter((item) => !deselected.has(packageKey(item.package))),
    [upgrades, deselected],
  );
  const selectedKeys = useMemo(
    () => new Set(selectedItems.map((item) => packageKey(item.package))),
    [selectedItems],
  );
  const allSelected = upgrades.length > 0 && selectedItems.length === upgrades.length;

  const toggleItem = (key: string, checked: boolean) => {
    setDeselected((previous) => {
      const next = new Set(previous);
      if (checked) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const toggleAll = () => {
    if (allSelected) {
      setDeselected(new Set(upgrades.map((item) => packageKey(item.package))));
    } else {
      setDeselected(new Set());
    }
  };

  const onCheckUpdates = () => {
    settle(refresh.mutateAsync(providerId), {
      onSuccess: () => toastSuccess(t("updates.checked")),
      onError: (error) => toastError(error, t("updates.checkError")),
    });
  };

  const runUpgradeAll = (targets: PackageRefDto[] | null, action: "selected" | "all", count: number) => {
    if (!providerId) return;
    setPendingAction(action);
    settle(submit.mutateAsync(buildUpgradeAllRequest(providerId, targets)), {
      onSuccess: (result) => {
        toastSuccess(
          result.deduplicated ? t("upgradeAll.dedup") : t("upgradeAll.success", { count }),
          result.batch
            ? t("activity.batchProgress", { done: result.batch.done, total: result.batch.total })
            : formatJobTitle(result.job),
        );
        if (action === "all") setDeselected(new Set());
      },
      onError: (error) => toastError(error, t("upgradeAll.error")),
      onSettled: () => setPendingAction(null),
    });
  };

  const busy = pendingAction != null || refresh.isPending || activeBatch != null;
  const hasUpgrades = upgrades.length > 0;
  const showScope = upgrades.some((item) => item.scope === "user" || item.scope === "machine");

  return (
    <div className="page updates-page">
      <PageHeader
        title={t("updates.title")}
        subtitle={t("updates.subtitle")}
        actions={
          <>
            <Button icon="refresh-cw" loading={refresh.isPending} onClick={onCheckUpdates}>
              {t("action.checkUpdates")}
            </Button>
            <Button
              variant="secondary"
              icon="arrow-up"
              disabled={!hasUpgrades || selectedItems.length === 0 || !canUpgrade || busy}
              loading={pendingAction === "selected"}
              onClick={() =>
                runUpgradeAll(
                  selectedItems.map((item) => item.package),
                  "selected",
                  selectedItems.length,
                )
              }
            >
              {t("action.upgradeSelected")}
              {selectedItems.length > 0 ? ` (${selectedItems.length})` : ""}
            </Button>
            <Button
              variant="primary"
              icon="updates"
              disabled={!hasUpgrades || !canUpgrade || busy}
              loading={pendingAction === "all"}
              onClick={() => runUpgradeAll(null, "all", upgrades.length)}
            >
              {t("action.upgradeAll")}
            </Button>
          </>
        }
      />

      {activeBatch ? (
        <section className="updates-batch" aria-label={t("updates.activeBatchTitle")}>
          <h2 className="section-title">{t("updates.activeBatchTitle")}</h2>
          <BatchCard batch={activeBatch} />
        </section>
      ) : null}

      <section className="card" aria-label={t("updates.title")}>
        {upgradesQuery.isLoading ? (
          <div className="card-pad">
            <div className="loading-hint" role="status">
              <Icon name="updates" size={14} />
              <span>{t("updates.loadingHint")}</span>
            </div>
            <SkeletonList rows={4} height={58} />
          </div>
        ) : upgradesQuery.isError && !hasUpgrades ? (
          <div className="card-pad">
            <ErrorState
              error={upgradesQuery.error}
              title={t("updates.loadError")}
              onRetry={() => void upgradesQuery.refetch()}
              retrying={upgradesQuery.isFetching}
            />
          </div>
        ) : !hasUpgrades ? (
          <EmptyState
            icon="check-circle"
            title={t("updates.emptyTitle")}
            description={t("updates.emptyHint")}
            action={
              <Button icon="refresh-cw" loading={refresh.isPending} onClick={onCheckUpdates}>
                {t("action.checkUpdates")}
              </Button>
            }
          />
        ) : (
          <>
            <div className="updates-toolbar">
              <span className="updates-toolbar__count">{t("updates.count", { count: upgrades.length })}</span>
              <span className="updates-toolbar__selected">
                {t("updates.selected", { count: selectedItems.length })}
              </span>
              <Button size="sm" variant="ghost" onClick={toggleAll} disabled={busy}>
                {allSelected ? t("updates.clearSelection") : t("updates.selectAll")}
              </Button>
            </div>
            {upgradesQuery.isError ? (
              <div className="card-pad">
                <ErrorState
                  compact
                  error={upgradesQuery.error}
                  title={t("updates.loadError")}
                  onRetry={() => void upgradesQuery.refetch()}
                  retrying={upgradesQuery.isFetching}
                />
              </div>
            ) : null}
            <ul className={cx("update-list", !showScope && "update-list--no-scope")}>
              {upgrades.map((item) => {
                const key = packageKey(item.package);
                return (
                  <UpdateRow
                    key={key}
                    item={item}
                    checked={selectedKeys.has(key)}
                    onCheckedChange={(checked) => toggleItem(key, checked)}
                    disabled={busy}
                    showScope={showScope}
                  />
                );
              })}
            </ul>
          </>
        )}
      </section>

      {!canUpgrade && hasUpgrades ? (
        <p className="page-note">{t("discover.capabilityUpgradeOff")}</p>
      ) : null}
    </div>
  );
}
