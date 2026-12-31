import { Link } from "react-router-dom";
import { Icon } from "../components/Icon";
import { Spinner } from "../components/Spinner";
import { describeHelperCode } from "../lib/errors";
import { useT } from "../lib/i18n";
import { useSessionStore } from "../stores/session";

/**
 * Compact elevated-helper status row in the sidebar footer (links to `/sources` where
 * the full helper card lives). Hidden while the helper is `inactive`.
 */
export function HelperIndicator() {
  const t = useT();
  const helper = useSessionStore((state) => state.helperState);

  if (helper.state === "inactive") return null;

  if (helper.state === "starting") {
    const label = t("helper.sidebar.starting");
    return (
      <Link
        to="/sources"
        className="helper-indicator helper-indicator--starting"
        title={t("helper.startingHint")}
        aria-label={t("helper.sidebar.aria", { state: label })}
      >
        <Spinner size={13} className="helper-indicator__spinner" label={null} />
        <span className="helper-indicator__text">
          <span className="helper-indicator__label">{label}</span>
        </span>
      </Link>
    );
  }

  if (helper.state === "active") {
    const tooltipParts = [`${t("helper.version")}: ${helper.version}`];
    if (helper.winget_version) {
      tooltipParts.push(`${t("helper.wingetVersion")}: ${helper.winget_version}`);
    }
    if (helper.pid != null) {
      tooltipParts.push(`PID: ${helper.pid}`);
    }
    const label = t("helper.sidebar.active");
    return (
      <Link
        to="/sources"
        className="helper-indicator helper-indicator--active"
        title={tooltipParts.join(" · ")}
        aria-label={t("helper.sidebar.aria", { state: label })}
      >
        <Icon name="shield" size={15} className="helper-indicator__icon" />
        <span className="helper-indicator__text">
          <span className="helper-indicator__label">{label}</span>
          <span className="helper-indicator__meta">{helper.version}</span>
        </span>
      </Link>
    );
  }

  const info = describeHelperCode(helper.code);
  const label = t("helper.sidebar.unavailable");
  return (
    <Link
      to="/sources"
      className="helper-indicator helper-indicator--unavailable"
      title={helper.message || info.hint}
      aria-label={t("helper.sidebar.aria", { state: label })}
    >
      <Icon name="alert-triangle" size={15} className="helper-indicator__icon" />
      <span className="helper-indicator__text">
        <span className="helper-indicator__label">{label}</span>
        <span className="helper-indicator__meta">{helper.code}</span>
      </span>
    </Link>
  );
}
