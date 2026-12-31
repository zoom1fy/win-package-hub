import { useState } from "react";
import type { CapabilitiesDto, ProviderSnapshotDto } from "../../bindings";
import { Badge, StatusDot, type BadgeTone } from "../../components/Badge";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { Icon } from "../../components/Icon";
import { PageHeader } from "../../components/PageHeader";
import { describeProviderReason, describeProviderReasonHint } from "../../lib/errors";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import { useT, type Translator } from "../../lib/i18n";
import { useRefreshProviderStatusMutation } from "../../lib/mutations";
import {
  providerDisplayName,
  providerVersion,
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

/** Sources: provider status, capabilities and an honest placeholder for T5.1 commands. */
export function SourcesPage() {
  const t = useT();
  const providers = useSessionStore(selectProviders);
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

      <HelperCard />
    </div>
  );
}
