import type { ReactNode } from "react";
import { cx } from "../lib/cx";
import { Icon, type IconName } from "./Icon";

export interface EmptyStateProps {
  icon: IconName;
  title: string;
  description?: string;
  action?: ReactNode;
  tone?: "neutral" | "warning" | "danger";
  compact?: boolean;
  className?: string;
}

export function EmptyState({
  icon,
  title,
  description,
  action,
  tone = "neutral",
  compact = false,
  className,
}: EmptyStateProps) {
  return (
    <div className={cx("empty-state", `empty-state--${tone}`, compact && "empty-state--compact", className)}>
      <div className="empty-state__icon">
        <Icon name={icon} size={compact ? 22 : 28} />
      </div>
      <div className="empty-state__body">
        <div className="empty-state__title">{title}</div>
        {description ? <p className="empty-state__description">{description}</p> : null}
        {action ? <div className="empty-state__action">{action}</div> : null}
      </div>
    </div>
  );
}
