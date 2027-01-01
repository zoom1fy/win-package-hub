import type { HelperStateDto } from "../../bindings";
import { Badge, StatusDot, type BadgeTone } from "../../components/Badge";
import { Button } from "../../components/Button";
import { Spinner } from "../../components/Spinner";
import { describeHelperCode } from "../../lib/errors";
import { settle, toastHelperActionError, toastSuccess } from "../../lib/feedback";
import { useT, type Translator } from "../../lib/i18n";
import { useHelperRestartMutation, useHelperStopMutation } from "../../lib/mutations";
import { useSessionStore } from "../../stores/session";

function helperTone(state: HelperStateDto["state"]): BadgeTone {
  switch (state) {
    case "active":
      return "success";
    case "starting":
      return "info";
    case "unavailable":
      return "danger";
    default:
      return "neutral";
  }
}

function helperStateLabel(t: Translator, state: HelperStateDto["state"]): string {
  switch (state) {
    case "active":
      return t("helper.state.active");
    case "starting":
      return t("helper.state.starting");
    case "unavailable":
      return t("helper.state.unavailable");
    default:
      return t("helper.state.inactive");
  }
}

/**
 * Elevated helper card on the Sources page: state, versions/pid, unavailable code with
 * a human explanation and the `helperRestart` / `helperStop` actions.
 */
export function HelperCard() {
  const t = useT();
  const helper = useSessionStore((state) => state.helperState);
  const stop = useHelperStopMutation();
  const restart = useHelperRestartMutation();

  const tone = helperTone(helper.state);
  const stateLabel = helperStateLabel(t, helper.state);
  // Stop/restart make sense only while a helper process exists (active/unavailable);
  // during `starting` the launch/UAC handshake is already in flight, `inactive` is a no-op.
  const actionable = helper.state === "active" || helper.state === "unavailable";

  const onStop = () => {
    settle(stop.mutateAsync(), {
      onSuccess: () => toastSuccess(t("helper.action.stopSuccess")),
      onError: (error) => toastHelperActionError(error, "stop"),
    });
  };

  const onRestart = () => {
    settle(restart.mutateAsync(), {
      onSuccess: () =>
        toastSuccess(t("helper.action.restartSuccess"), t("helper.action.restartDescription")),
      onError: (error) => toastHelperActionError(error, "restart"),
    });
  };

  const info = helper.state === "unavailable" ? describeHelperCode(helper.code) : null;

  return (
    <article className="provider-card-lg helper-card" aria-label={t("helper.title")}>
      <header className="provider-card-lg__header">
        <div className="provider-card-lg__identity">
          <StatusDot tone={tone} pulse={helper.state === "starting"} />
          <div>
            <h2 className="provider-card-lg__name">{t("helper.title")}</h2>
            <div className="provider-card-lg__id">
              <code className="code-chip">win-package-hub-helper</code>
              {helper.state === "active" ? (
                <span>{t("provider.version", { version: helper.version })}</span>
              ) : null}
            </div>
          </div>
        </div>
        <div className="provider-card-lg__actions">
          <Badge tone={tone} size="md">
            {stateLabel}
          </Badge>
          <Button
            size="sm"
            icon="refresh-cw"
            loading={restart.isPending}
            disabled={!actionable || stop.isPending}
            onClick={onRestart}
          >
            {t("helper.action.restart")}
          </Button>
          <Button
            size="sm"
            icon="x-circle"
            loading={stop.isPending}
            disabled={!actionable || restart.isPending}
            onClick={onStop}
          >
            {t("helper.action.stop")}
          </Button>
        </div>
      </header>

      {helper.state === "inactive" ? (
        <p className="helper-card__text">{t("helper.inactiveHint")}</p>
      ) : null}

      {helper.state === "starting" ? (
        <div className="helper-card__status-row" role="status">
          <Spinner size={15} label={null} />
          <span className="helper-card__text">{t("helper.startingHint")}</span>
        </div>
      ) : null}

      {helper.state === "active" ? (
        <dl className="provider-facts provider-facts--inline">
          <div className="provider-facts__row">
            <dt>{t("helper.version")}</dt>
            <dd>{helper.version}</dd>
          </div>
          {helper.winget_version ? (
            <div className="provider-facts__row">
              <dt>{t("helper.wingetVersion")}</dt>
              <dd>{helper.winget_version}</dd>
            </div>
          ) : null}
          {helper.pid != null ? (
            <div className="provider-facts__row">
              <dt>{t("helper.pid")}</dt>
              <dd>{helper.pid}</dd>
            </div>
          ) : null}
        </dl>
      ) : null}

      {helper.state === "unavailable" && info ? (
        <div className="provider-status-box provider-status-box--danger">
          <div className="provider-status-box__row">
            <span className="provider-status-box__label">{t("sources.reason")}</span>
            <code className="code-chip">{helper.code}</code>
            <span>
              {info.title} — {info.hint}
            </span>
          </div>
          <div className="provider-status-box__row">
            <span className="provider-status-box__label">{t("sources.details")}</span>
            <span className="provider-status-box__details">{helper.message}</span>
          </div>
        </div>
      ) : null}

    </article>
  );
}
