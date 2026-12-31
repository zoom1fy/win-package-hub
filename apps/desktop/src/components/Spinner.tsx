import { cx } from "../lib/cx";

export interface SpinnerProps {
  size?: number;
  className?: string;
  /** Accessible label; pass `null` for a purely decorative spinner. */
  label?: string | null;
}

export function Spinner({ size = 16, className, label = "Загрузка" }: SpinnerProps) {
  return (
    <span
      className={cx("spinner", className)}
      style={{ width: size, height: size }}
      role={label ? "status" : undefined}
      aria-label={label ?? undefined}
      aria-hidden={label ? undefined : "true"}
    />
  );
}
