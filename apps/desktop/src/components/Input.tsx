import type { InputHTMLAttributes, ReactNode, TextareaHTMLAttributes } from "react";
import { cx } from "../lib/cx";
import { Icon, type IconName } from "./Icon";

export interface TextInputProps extends InputHTMLAttributes<HTMLInputElement> {
  icon?: IconName;
  trailing?: ReactNode;
  wrapperClassName?: string;
  invalid?: boolean;
}

/** Text input with an optional leading icon and trailing slot (e.g. spinner). */
export function TextInput({ icon, trailing, wrapperClassName, invalid, className, ...rest }: TextInputProps) {
  return (
    <span className={cx("input-wrap", invalid && "input-wrap--invalid", wrapperClassName)}>
      {icon ? <Icon name={icon} size={16} className="input-wrap__icon" /> : null}
      <input
        className={cx(
          "input",
          icon ? "input--with-icon" : null,
          trailing ? "input--with-trailing" : null,
          className,
        )}
        aria-invalid={invalid || undefined}
        {...rest}
      />
      {trailing ? <span className="input-wrap__trailing">{trailing}</span> : null}
    </span>
  );
}

export function TextArea({ className, ...rest }: TextareaHTMLAttributes<HTMLTextAreaElement>) {
  return <textarea className={cx("input", "textarea", className)} {...rest} />;
}
