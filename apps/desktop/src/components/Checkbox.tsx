import type { ReactNode } from "react";
import { cx } from "../lib/cx";

export interface CheckboxProps {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  label: ReactNode;
  description?: ReactNode;
  disabled?: boolean;
  id?: string;
  className?: string;
}

/** Native checkbox with a label and optional description. */
export function Checkbox({
  checked,
  onCheckedChange,
  label,
  description,
  disabled = false,
  id,
  className,
}: CheckboxProps) {
  return (
    <label className={cx("checkbox-field", disabled && "is-disabled", className)}>
      <input
        id={id}
        type="checkbox"
        className="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(event) => onCheckedChange(event.target.checked)}
      />
      <span className="checkbox-field__text">
        <span className="checkbox-field__label">{label}</span>
        {description != null ? <span className="checkbox-field__desc">{description}</span> : null}
      </span>
    </label>
  );
}
