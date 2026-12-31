import type { ReactNode } from "react";
import { cx } from "../lib/cx";
import { Icon, type IconName } from "./Icon";

export type BadgeTone = "neutral" | "accent" | "info" | "success" | "warning" | "danger";

export interface BadgeProps {
  tone?: BadgeTone;
  size?: "sm" | "md";
  icon?: IconName;
  children: ReactNode;
  className?: string;
  title?: string;
}

export function Badge({ tone = "neutral", size = "sm", icon, children, className, title }: BadgeProps) {
  return (
    <span className={cx("badge", `badge--${tone}`, size === "md" && "badge--md", className)} title={title}>
      {icon ? <Icon name={icon} size={12} strokeWidth={2} /> : null}
      {children}
    </span>
  );
}

/** Small colored dot used for provider status indicators. */
export function StatusDot({ tone, pulse = false }: { tone: BadgeTone; pulse?: boolean }) {
  return <span className={cx("status-dot", `status-dot--${tone}`, pulse && "status-dot--pulse")} aria-hidden="true" />;
}
