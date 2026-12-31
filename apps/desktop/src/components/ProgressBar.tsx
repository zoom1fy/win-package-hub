import { cx } from "../lib/cx";
import { formatPercent } from "../lib/format";

export type ProgressTone = "accent" | "success" | "warning" | "danger";

export interface ProgressBarProps {
  /** `0..1`, or `null`/`undefined` for an indeterminate bar. */
  value?: number | null;
  tone?: ProgressTone;
  size?: "sm" | "md";
  label?: string;
  className?: string;
}

export function ProgressBar({ value, tone = "accent", size = "sm", label, className }: ProgressBarProps) {
  const indeterminate = value == null || !Number.isFinite(value);
  const clamped = indeterminate ? 0 : Math.min(1, Math.max(0, value));
  return (
    <div
      className={cx(
        "progress",
        `progress--${tone}`,
        size === "md" && "progress--md",
        indeterminate && "progress--indeterminate",
        className,
      )}
      role="progressbar"
      aria-label={label}
      aria-valuemin={indeterminate ? undefined : 0}
      aria-valuemax={indeterminate ? undefined : 100}
      aria-valuenow={indeterminate ? undefined : Math.round(clamped * 100)}
      aria-valuetext={label ? `${label}${indeterminate ? "" : `: ${formatPercent(clamped)}`}` : undefined}
    >
      <div className="progress__bar" style={indeterminate ? undefined : { width: `${clamped * 100}%` }} />
    </div>
  );
}
