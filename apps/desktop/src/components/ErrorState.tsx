import { describeError } from "../lib/errors";
import { cx } from "../lib/cx";
import { useT } from "../lib/i18n";
import { Button } from "./Button";
import { Icon } from "./Icon";

export interface ErrorStateProps {
  error: unknown;
  /** Action-specific heading; when omitted the mapped error title is used. */
  title?: string;
  onRetry?: () => void;
  retrying?: boolean;
  compact?: boolean;
  className?: string;
}

/**
 * Error panel: maps `code` to a localised title + hint, shows the code badge and keeps
 * the raw diagnostic message available. Never parses `message`.
 */
export function ErrorState({ error, title, onRetry, retrying = false, compact = false, className }: ErrorStateProps) {
  const t = useT();
  const info = describeError(error);
  const heading = title ?? info.title;
  const showMappedTitle = title != null && info.title !== title;
  return (
    <div className={cx("error-state", compact && "error-state--compact", className)} role="alert">
      <div className="error-state__icon">
        <Icon name="alert-triangle" size={compact ? 18 : 22} />
      </div>
      <div className="error-state__body">
        <div className="error-state__heading">
          <span className="error-state__title">{heading}</span>
          {info.code ? <code className="code-chip">{info.code}</code> : null}
        </div>
        {showMappedTitle ? <div className="error-state__mapped">{info.title}</div> : null}
        {info.hint ? <p className="error-state__hint">{info.hint}</p> : null}
        {info.diagnostic ? (
          <p className="error-state__diagnostic" title={t("error.diagnostic")}>
            {info.diagnostic}
          </p>
        ) : null}
        {onRetry ? (
          <div className="error-state__actions">
            <Button size="sm" variant="secondary" icon="rotate-ccw" loading={retrying} onClick={onRetry}>
              {t("action.retry")}
            </Button>
          </div>
        ) : null}
      </div>
    </div>
  );
}
