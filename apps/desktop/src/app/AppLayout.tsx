import { Link, NavLink, Outlet } from "react-router-dom";
import { StatusDot, type BadgeTone } from "../components/Badge";
import { Icon, type IconName } from "../components/Icon";
import { Spinner } from "../components/Spinner";
import { cx } from "../lib/cx";
import { describeProviderReason, describeProviderReasonHint } from "../lib/errors";
import { useT } from "../lib/i18n";
import { isCatalogUsable, useUpgrades } from "../lib/queries";
import { selectActiveJobCount, useJobsStore } from "../stores/jobs";
import {
  providerDisplayName,
  providerVersion,
  selectPrimaryProvider,
  useSessionStore,
} from "../stores/session";
import { BrandMark } from "./BrandMark";
import { HelperIndicator } from "./HelperIndicator";
import { HelperLostBanner } from "./HelperLostBanner";
import { JobDock } from "./JobDock";
import { Toasts } from "./Toasts";

interface NavItemProps {
  to: string;
  icon: IconName;
  label: string;
  badge?: number;
  badgeTone?: "accent" | "warning";
}

function NavItem({ to, icon, label, badge, badgeTone = "accent" }: NavItemProps) {
  const showBadge = badge != null && badge > 0;
  return (
    <NavLink to={to} className={({ isActive }) => cx("nav-item", isActive && "is-active")}>
      <Icon name={icon} size={18} className="nav-item__icon" />
      <span className="nav-item__label">{label}</span>
      {showBadge ? (
        <span
          className={cx("nav-item__badge", `nav-item__badge--${badgeTone}`)}
          aria-label={`${badge}`}
        >
          {badge > 99 ? "99+" : badge}
        </span>
      ) : null}
    </NavLink>
  );
}

function ProviderSummary() {
  const t = useT();
  const provider = useSessionStore(selectPrimaryProvider);

  if (!provider) {
    return (
      <Link to="/sources" className="provider-card" title={t("onboarding.noProvidersHint")}>
        <StatusDot tone="neutral" />
        <span className="provider-card__text">
          <span className="provider-card__name">{t("provider.title")}</span>
          <span className="provider-card__meta">{t("provider.unknown")}</span>
        </span>
        <Icon name="chevron-right" size={15} className="provider-card__chevron" />
      </Link>
    );
  }

  const status = provider.status;
  const tone: BadgeTone =
    status.state === "ready"
      ? "success"
      : status.state === "degraded"
        ? "warning"
        : status.state === "unavailable"
          ? "danger"
          : "info";
  const stateLabel =
    status.state === "ready"
      ? t("provider.ready")
      : status.state === "degraded"
        ? t("provider.degraded")
        : status.state === "unavailable"
          ? t("provider.unavailable")
          : t("provider.checking");
  const name = providerDisplayName(provider);
  // The sidebar is narrow: show the short provider id for winget instead of truncating
  // "Windows Package Manager"; the full name stays in the tooltip and aria-label.
  const shortName =
    provider.id === "winget" || name === "Windows Package Manager" ? "winget" : name;
  const version = providerVersion(provider);
  const reasonHint =
    status.state === "degraded" || status.state === "unavailable"
      ? describeProviderReasonHint(status.reason)
      : null;
  const tooltip =
    status.state === "degraded" || status.state === "unavailable"
      ? `${name}: ${describeProviderReason(status.reason)}${reasonHint ? ` — ${reasonHint}` : ""}`
      : `${name}${version ? ` ${version}` : ""}`;

  return (
    <Link
      to="/sources"
      className="provider-card"
      title={tooltip}
      aria-label={`${t("provider.title")}: ${name} — ${stateLabel}`}
    >
      <StatusDot tone={tone} pulse={status.state === "checking"} />
      <span className="provider-card__text">
        <span className="provider-card__name" title={name}>
          {shortName}
        </span>
        <span className="provider-card__meta">
          {stateLabel}
          {version ? ` · ${version}` : ""}
        </span>
      </span>
      <Icon name="chevron-right" size={15} className="provider-card__chevron" />
    </Link>
  );
}

/** Application shell: sidebar navigation, content outlet, job dock and toasts. */
export function AppLayout() {
  const t = useT();
  const provider = useSessionStore(selectPrimaryProvider);
  const resyncing = useSessionStore((state) => state.resyncing);
  const providerId = provider?.id ?? null;
  const upgradesQuery = useUpgrades(providerId, isCatalogUsable(provider));
  const updatesCount = upgradesQuery.data?.length ?? 0;
  const activeJobCount = useJobsStore(selectActiveJobCount);

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="sidebar__brand">
          <BrandMark size={32} />
          <div className="sidebar__brand-text">
            <span className="sidebar__brand-name">{t("app.name")}</span>
            <span className="sidebar__brand-tagline">{t("app.tagline")}</span>
          </div>
        </div>

        <nav className="sidebar__nav" aria-label={t("nav.main")}>
          <NavItem to="/discover" icon="compass" label={t("nav.discover")} />
          <NavItem to="/installed" icon="package" label={t("nav.installed")} />
          <NavItem
            to="/updates"
            icon="updates"
            label={t("nav.updates")}
            badge={updatesCount}
            badgeTone="accent"
          />
          <NavItem
            to="/activity"
            icon="activity"
            label={t("nav.activity")}
            badge={activeJobCount}
            badgeTone="warning"
          />
          <NavItem to="/sources" icon="server" label={t("nav.sources")} />
        </nav>

        <div className="sidebar__spacer" />

        <div className="sidebar__footer">
          <HelperIndicator />
          <ProviderSummary />
          <nav className="sidebar__nav sidebar__nav--footer" aria-label={t("nav.settings")}>
            <NavItem to="/settings" icon="sliders" label={t("nav.settings")} />
          </nav>
        </div>
      </aside>

      <div className="main-column">
        {resyncing ? (
          <div className="resync-bar" role="status">
            <Spinner size={13} label={null} />
            <span>{t("resync.banner")}</span>
          </div>
        ) : null}
        <HelperLostBanner />
        <main className="content" id="main-content">
          <Outlet />
        </main>
        <JobDock />
      </div>

      <Toasts />
    </div>
  );
}
