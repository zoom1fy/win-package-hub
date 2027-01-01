import { useState } from "react";
import type { ProviderSnapshotDto, SourceInfoDto } from "../../bindings";
import { Badge, StatusDot, type BadgeTone } from "../../components/Badge";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { ErrorState } from "../../components/ErrorState";
import { PageHeader } from "../../components/PageHeader";
import { SkeletonList } from "../../components/Skeleton";
import { describeProviderReason, describeProviderReasonHint } from "../../lib/errors";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import { useT, type MessageKey } from "../../lib/i18n";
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

const SOURCE_DESCRIPTIONS: Record<string, MessageKey> = {
  msstore: "sources.desc.msstore",
  winget: "sources.desc.winget",
  "winget-font": "sources.desc.wingetFont",
};

function sourceDescriptionKey(source: SourceInfoDto): MessageKey {
  return (
    SOURCE_DESCRIPTIONS[source.name] ??
    SOURCE_DESCRIPTIONS[source.id] ??
    "sources.desc.default"
  );
}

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
  const degraded = status.state === "degraded" || status.state === "unavailable";
  const reasonHint = degraded ? describeProviderReasonHint(status.reason) : null;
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
            {version ? (
              <div className="provider-card-lg__meta">
                {t("provider.version", { version })}
              </div>
            ) : null}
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

      {degraded ? (
        <div
          className={`provider-status-box provider-status-box--${status.state === "degraded" ? "warning" : "danger"}`}
          role="status"
        >
          <span className="provider-status-box__title">
            {describeProviderReason(status.reason)}
          </span>
          {reasonHint ? <span className="provider-status-box__hint">{reasonHint}</span> : null}
        </div>
      ) : null}
    </article>
  );
}

function SourceRow({ source }: { source: SourceInfoDto }) {
  const t = useT();
  return (
    <li className="source-row">
      <div className="source-row__head">
        <span className="source-row__name">{source.name}</span>
        <span className="source-row__desc">{t(sourceDescriptionKey(source))}</span>
      </div>
      {source.explicit ? (
        <Badge tone="info" size="sm">
          {t("sources.explicitBadge")}
        </Badge>
      ) : null}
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

/** Sources: provider status, read-only source list of the primary provider and the helper card. */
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
