import type { ReactNode } from "react";
import { cx } from "../lib/cx";

export interface SwitchProps {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  label?: ReactNode;
  description?: ReactNode;
  disabled?: boolean;
  id?: string;
  /** Accessible name when no visible `label` is rendered. */
  ariaLabel?: string;
  className?: string;
}

/** Native checkbox styled as a switch; the whole row is a label. */
export function Switch({
  checked,
  onCheckedChange,
  label,
  description,
  disabled = false,
  id,
  ariaLabel,
  className,
}: SwitchProps) {
  const hasText = label != null || description != null;
  return (
    <label className={cx("switch-field", disabled && "is-disabled", className)}>
      {hasText ? (
        <span className="switch-field__text">
          {label != null ? <span className="switch-field__label">{label}</span> : null}
          {description != null ? <span className="switch-field__desc">{description}</span> : null}
        </span>
      ) : null}
      <input
        id={id}
        type="checkbox"
        role="switch"
        className="switch"
        checked={checked}
        disabled={disabled}
        aria-label={label == null ? ariaLabel : undefined}
        onChange={(event) => onCheckedChange(event.target.checked)}
      />
    </label>
  );
}
