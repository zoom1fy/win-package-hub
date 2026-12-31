import type { SelectHTMLAttributes } from "react";
import { cx } from "../lib/cx";
import { Icon } from "./Icon";

export interface SelectOption<T extends string> {
  value: T;
  label: string;
  disabled?: boolean;
}

export interface SelectProps<T extends string>
  extends Omit<SelectHTMLAttributes<HTMLSelectElement>, "value" | "onChange"> {
  value: T;
  onValueChange: (value: T) => void;
  options: ReadonlyArray<SelectOption<T>>;
  className?: string;
}

/** Styled native select (keeps full keyboard/screen-reader behaviour). */
export function Select<T extends string>({
  value,
  onValueChange,
  options,
  className,
  disabled,
  ...rest
}: SelectProps<T>) {
  return (
    <span className={cx("select-wrap", disabled && "is-disabled", className)}>
      <select
        className="select"
        value={value}
        disabled={disabled}
        onChange={(event) => onValueChange(event.target.value as T)}
        {...rest}
      >
        {options.map((option) => (
          <option key={option.value} value={option.value} disabled={option.disabled}>
            {option.label}
          </option>
        ))}
      </select>
      <Icon name="chevron-down" size={15} className="select-wrap__chevron" />
    </span>
  );
}
