import { Link } from "react-router-dom";
import { Icon } from "../components/Icon";
import { Spinner } from "../components/Spinner";
import { describeHelperCode } from "../lib/errors";
import { useT } from "../lib/i18n";
import { useSessionStore } from "../stores/session";
/**
 * Compact elevated-helper status row in the sidebar footer (links to `/sources` where
 * the full helper card lives). Hidden while the helper is `inactive`. Shows only
 * human-readable state and hints — raw helper codes, versions and PIDs stay out of
 * the sidebar.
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
    const label = t("helper.sidebar.active");
    return (
      <Link
        to="/sources"
        className="helper-indicator helper-indicator--active"
        title={t("helper.sidebar.activeHint")}
        aria-label={t("helper.sidebar.aria", { state: label })}
      >
        <Icon name="shield" size={15} className="helper-indicator__icon" />
        <span className="helper-indicator__text">
          <span className="helper-indicator__label">{label}</span>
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
      title={info.hint}
      aria-label={t("helper.sidebar.aria", { state: label })}
    >
      <Icon name="alert-triangle" size={15} className="helper-indicator__icon" />
      <span className="helper-indicator__text">
        <span className="helper-indicator__label">{label}</span>
      </span>
    </Link>
  );
}
