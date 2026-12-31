import { useState } from "react";
import type { CapabilitiesDto, ProviderSnapshotDto, SourceInfoDto } from "../../bindings";
import { Badge, StatusDot, type BadgeTone } from "../../components/Badge";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { ErrorState } from "../../components/ErrorState";
import { Icon } from "../../components/Icon";
import { PageHeader } from "../../components/PageHeader";
import { SkeletonList } from "../../components/Skeleton";
import { describeProviderReason, describeProviderReasonHint } from "../../lib/errors";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import { useT, type Translator } from "../../lib/i18n";
import { useRefreshProviderStatusMutation } from "../../lib/mutations";
import { isCatalogUsable, useSources } from "../../lib/queries";
import {
  providerDisplayName,
  providerVersion,
  selectPrimaryProvider,
  selectProviders,
  useSessionStore,
} from "../../stores/session";
import { HelperCard } from "./HelperCard";

const CAPABILITY_KEYS: ReadonlyArray<{ key: keyof CapabilitiesDto; labelKey: Parameters<Translator>[0] }> = [
  { key: "search", labelKey: "sources.cap.search" },
  { key: "details", labelKey: "sources.cap.details" },
  { key: "install", labelKey: "sources.cap.install" },
  { key: "uninstall", labelKey: "sources.cap.uninstall" },
  { key: "upgrade", labelKey: "sources.cap.upgrade" },
  { key: "pinning", labelKey: "sources.cap.pinning" },
  { key: "export_import", labelKey: "sources.cap.export_import" },
  { key: "source_management", labelKey: "sources.cap.source_management" },
  { key: "rich_progress", labelKey: "sources.cap.rich_progress" },
];

function statusTone(provider: ProviderSnapshotDto): BadgeTone {
  switch (provider.status.state) {
    case "ready":
      return "success";
    case "degraded":
      return "warning";
    case "unavailable":
      return "danger";
    default:
      return "info";
  }
}

function ProviderCard({
  provider,
  refreshing,
  onRefresh,
}: {
  provider: ProviderSnapshotDto;
  refreshing: boolean;
  onRefresh: () => void;
}) {
  const t = useT();
  const status = provider.status;
  const name = providerDisplayName(provider);
  const version = providerVersion(provider);
  const reasonHint =
    status.state === "degraded" || status.state === "unavailable"
      ? describeProviderReasonHint(status.reason)
      : null;
  const stateLabel =
    status.state === "ready"
      ? t("provider.ready")
      : status.state === "degraded"
        ? t("provider.degraded")
        : status.state === "unavailable"
          ? t("provider.unavailable")
          : t("provider.checking");

  return (
    <article className="provider-card-lg" aria-label={name}>
      <header className="provider-card-lg__header">
        <div className="provider-card-lg__identity">
          <StatusDot tone={statusTone(provider)} pulse={status.state === "checking"} />
          <div>
            <h2 className="provider-card-lg__name">{name}</h2>
            <div className="provider-card-lg__id">
              <code className="code-chip">{provider.id}</code>
              {version ? <span> {t("provider.version", { version })}</span> : null}
            </div>
          </div>
        </div>
        <div className="provider-card-lg__actions">
          <Badge tone={statusTone(provider)} size="md">
            {stateLabel}
          </Badge>
          <Button size="sm" icon="refresh-cw" loading={refreshing} onClick={onRefresh}>
            {t("action.checkStatus")}
          </Button>
        </div>
      </header>

      {status.state === "degraded" || status.state === "unavailable" ? (
        <div className={`provider-status-box provider-status-box--${status.state === "degraded" ? "warning" : "danger"}`}>
          <div className="provider-status-box__row">
            <span className="provider-status-box__label">{t("sources.reason")}</span>
            <code className="code-chip">{status.reason}</code>
            <span>
              {describeProviderReason(status.reason)}
              {reasonHint ? ` — ${reasonHint}` : null}
            </span>
          </div>
          {status.details ? (
            <div className="provider-status-box__row">
              <span className="provider-status-box__label">{t("sources.details")}</span>
              <span className="provider-status-box__details">{status.details}</span>
            </div>
          ) : null}
        </div>
      ) : null}

      {status.state === "ready" ? (
        <dl className="provider-facts provider-facts--inline">
          {status.version ? (
            <div className="provider-facts__row">
              <dt>{t("sources.versionLabel")}</dt>
              <dd>{status.version}</dd>
            </div>
          ) : null}
          {status.cli_available != null ? (
            <div className="provider-facts__row">
              <dt>{t("sources.cliAvailable")}</dt>
              <dd>{status.cli_available ? t("common.yes") : t("common.no")}</dd>
            </div>
          ) : null}
        </dl>
      ) : null}

      <section className="capabilities" aria-label={t("sources.capabilities")}>
        <h3 className="details-section__title">{t("sources.capabilities")}</h3>
        <ul className="capabilities__grid">
          {CAPABILITY_KEYS.map(({ key, labelKey }) => {
            const supported = provider.capabilities[key];
            return (
              <li className="capabilities__item" key={key}>
                <span className={supported ? "capabilities__icon is-on" : "capabilities__icon"}>
                  <Icon name={supported ? "check" : "x"} size={13} strokeWidth={2.2} />
                </span>
                <span className="capabilities__label">{t(labelKey)}</span>
                <span className="capabilities__state">
                  {supported ? t("sources.supported") : t("sources.notSupported")}
                </span>
              </li>
            );
          })}
        </ul>
      </section>
    </article>
  );
}

function SourceRow({ source }: { source: SourceInfoDto }) {
  const t = useT();
  return (
    <li className="source-row">
      <div className="source-row__head">
        <span className="source-row__name">{source.name}</span>
        <code className="code-chip source-row__id">{source.id}</code>
        {source.explicit ? (
          <Badge tone="info" size="sm">
            {t("sources.explicitBadge")}
          </Badge>
        ) : null}
      </div>
      <dl className="source-row__facts">
        <div className="source-row__fact">
          <dt>{t("sources.typeLabel")}</dt>
          <dd>
            <code className="source-row__type">{source.type}</code>
          </dd>
        </div>
        {source.argument ? (
          <div className="source-row__fact source-row__fact--argument">
            <dt>{t("sources.argumentLabel")}</dt>
            <dd className="source-row__argument">{source.argument}</dd>
          </div>
        ) : null}
      </dl>
    </li>
  );
}

/** Read-only list of the sources configured in the primary provider (GET-like query). */
function ProviderSources({ provider }: { provider: ProviderSnapshotDto }) {
  const t = useT();
  const usable = isCatalogUsable(provider);
  const query = useSources(provider.id, usable);
  const providerName = providerDisplayName(provider);

  return (
    <section className="card sources-panel" aria-label={t("sources.listTitle")}>
      <header className="sources-panel__header">
        <h2 className="section-title">{t("sources.listTitle")}</h2>
        <span className="sources-panel__provider">{providerName}</span>
      </header>
      {!usable ? (
        <p className="sources-panel__note">{t("sources.listUnavailable")}</p>
      ) : query.isLoading ? (
        <div
          className="sources-panel__loading"
          role="status"
          aria-busy="true"
          aria-label={t("state.loading")}
        >
          <SkeletonList rows={3} height={56} />
        </div>
      ) : query.isError && !query.data ? (
        <ErrorState
          error={query.error}
          title={t("sources.listError")}
          onRetry={() => void query.refetch()}
          retrying={query.isFetching}
        />
      ) : (query.data?.length ?? 0) === 0 ? (
        <EmptyState
          icon="server"
          title={t("sources.emptyTitle")}
          description={t("sources.emptyHint")}
        />
      ) : (
        <>
          {query.isError ? (
            <ErrorState
              compact
              error={query.error}
              title={t("sources.listError")}
              onRetry={() => void query.refetch()}
              retrying={query.isFetching}
            />
          ) : null}
          <ul className="sources-items">
            {(query.data ?? []).map((source) => (
              <SourceRow key={`${source.id}:${source.name}`} source={source} />
            ))}
          </ul>
        </>
      )}
    </section>
  );
}

/** Sources: provider status/capabilities, read-only source list of the primary provider, helper. */
export function SourcesPage() {
  const t = useT();
  const providers = useSessionStore(selectProviders);
  const primary = useSessionStore(selectPrimaryProvider);
  const refresh = useRefreshProviderStatusMutation();
  const [refreshingId, setRefreshingId] = useState<string | null>(null);

  const onRefresh = (providerId: string) => {
    setRefreshingId(providerId);
    settle(refresh.mutateAsync(providerId), {
      onSuccess: () => {
        toastSuccess(t("sources.statusRefreshed"));
        setRefreshingId(null);
      },
      onError: (error) => {
        toastError(error, t("sources.statusRefreshError"));
        setRefreshingId(null);
      },
    });
  };

  return (
    <div className="page sources-page">
      <PageHeader title={t("sources.title")} subtitle={t("sources.subtitle")} />

      <div className="info-banner" role="note">
        <span className="info-banner__icon">
          <Icon name="info" size={18} />
        </span>
        <div className="info-banner__body">
          <div className="info-banner__title">{t("sources.aboutTitle")}</div>
          <p className="info-banner__text">{t("sources.aboutText")}</p>
        </div>
      </div>

      {providers.length === 0 ? (
        <div className="card">
          <EmptyState
            icon="server"
            title={t("sources.noProvidersTitle")}
            description={t("sources.noProvidersHint")}
          />
        </div>
      ) : (
        <div className="sources-list">
          {providers.map((provider) => (
            <ProviderCard
              key={provider.id}
              provider={provider}
              refreshing={refreshingId === provider.id && refresh.isPending}
              onRefresh={() => onRefresh(provider.id)}
            />
          ))}
        </div>
      )}

      {primary ? <ProviderSources provider={primary} /> : null}

      <HelperCard />
    </div>
  );
}
