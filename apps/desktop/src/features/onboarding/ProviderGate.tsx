import type { ReactNode } from "react";
import { Button, type ButtonSize, type ButtonVariant } from "../../components/Button";
import { Icon } from "../../components/Icon";
import { Spinner } from "../../components/Spinner";
import { describeProviderReason, describeProviderReasonHint } from "../../lib/errors";
import { settle, toastError, toastSuccess } from "../../lib/feedback";
import { useT } from "../../lib/i18n";
import { useRefreshProviderStatusMutation } from "../../lib/mutations";
import { providerDisplayName, selectPrimaryProvider, useSessionStore } from "../../stores/session";

export interface ProviderRetryButtonProps {
  providerId: string;
  size?: ButtonSize;
  variant?: ButtonVariant;
  label?: string;
}

/** "Повторить проверку" button: runs the provider health check and reports the result. */
export function ProviderRetryButton({
  providerId,
  size = "md",
  variant = "primary",
  label,
}: ProviderRetryButtonProps) {
  const t = useT();
  const refresh = useRefreshProviderStatusMutation();
  return (
    <Button
      variant={variant}
      size={size}
      icon="refresh-cw"
      loading={refresh.isPending}
      onClick={() => {
        settle(refresh.mutateAsync(providerId), {
          onSuccess: () => toastSuccess(t("onboarding.status.refreshed")),
          onError: (error) => toastError(error, t("onboarding.status.refreshError")),
        });
      }}
    >
      {label ?? t("onboarding.retryCheck")}
    </Button>
  );
}

/**
 * Gates catalog pages on the primary provider's health:
 *  - no providers / unavailable → explanatory panel with retry;
 *  - checking → waiting screen (the backend event updates it automatically);
 *  - degraded → warning banner above the page content (content stays usable);
 *  - ready → children.
 */
export function ProviderGate({ children }: { children: ReactNode }) {
  const t = useT();
  const provider = useSessionStore(selectPrimaryProvider);

  if (!provider) {
    return (
      <div className="page provider-gate">
        <div className="provider-gate__card provider-gate__card--warning" role="alert">
          <div className="provider-gate__icon">
            <Icon name="wifi-off" size={30} />
          </div>
          <h1 className="provider-gate__title">{t("onboarding.noProvidersTitle")}</h1>
          <p className="provider-gate__hint">{t("onboarding.noProvidersHint")}</p>
        </div>
      </div>
    );
  }

  const status = provider.status;
  const name = providerDisplayName(provider);
  const reasonHint =
    status.state === "degraded" || status.state === "unavailable"
      ? describeProviderReasonHint(status.reason)
      : null;

  if (status.state === "checking") {
    return (
      <div className="page provider-gate">
        <div className="provider-gate__card" role="status">
          <Spinner size={30} label={null} />
          <h1 className="provider-gate__title">{t("onboarding.checkingTitle")}</h1>
          <p className="provider-gate__hint">{t("onboarding.checkingHint", { provider: name })}</p>
        </div>
      </div>
    );
  }

  if (status.state === "unavailable") {
    return (
      <div className="page provider-gate">
        <div className="provider-gate__card provider-gate__card--danger" role="alert">
          <div className="provider-gate__icon">
            <Icon name="wifi-off" size={30} />
          </div>
          <h1 className="provider-gate__title">{t("onboarding.unavailableTitle")}</h1>
          <p className="provider-gate__hint">{t("onboarding.unavailableHint")}</p>
          <dl className="provider-facts">
            <div className="provider-facts__row">
              <dt>{t("provider.title")}</dt>
              <dd>
                {name} <span className="provider-facts__muted">({provider.id})</span>
              </dd>
            </div>
            <div className="provider-facts__row">
              <dt>{t("onboarding.reason")}</dt>
              <dd>
                <code className="code-chip">{status.reason}</code>{" "}
                {describeProviderReason(status.reason)}
                {reasonHint ? <div className="provider-facts__hint">{reasonHint}</div> : null}
              </dd>
            </div>
            {status.details ? (
              <div className="provider-facts__row">
                <dt>{t("onboarding.details")}</dt>
                <dd className="provider-facts__details" title={t("onboarding.details")}>
                  {status.details}
                </dd>
              </div>
            ) : null}
          </dl>
          <ProviderRetryButton providerId={provider.id} />
        </div>
      </div>
    );
  }

  if (status.state === "degraded") {
    return (
      <>
        <div className="provider-banner provider-banner--warning" role="status">
          <Icon name="alert-triangle" size={18} className="provider-banner__icon" />
          <div className="provider-banner__body">
            <div className="provider-banner__title">{t("onboarding.degradedTitle")}</div>
            <div className="provider-banner__text">
              <code className="code-chip">{status.reason}</code>{" "}
              {describeProviderReason(status.reason)}
              {reasonHint ? <span> — {reasonHint}</span> : null}
              {status.details ? (
                <details className="provider-banner__details">
                  <summary>{t("onboarding.details")}</summary>
                  <code className="provider-banner__details-text">{status.details}</code>
                </details>
              ) : null}
            </div>
          </div>
          <ProviderRetryButton providerId={provider.id} size="sm" variant="secondary" />
        </div>
        {children}
      </>
    );
  }

  return <>{children}</>;
}
