import { useEffect } from "react";
import { Icon } from "../components/Icon";
import { useT } from "../lib/i18n";
import { cx } from "../lib/cx";
import { useUiStore, type Toast } from "../stores/ui";

const AUTO_DISMISS_MS = 4500;
const ERROR_AUTO_DISMISS_MS = 7000;

function ToastItem({ toast, onDismiss }: { toast: Toast; onDismiss: (id: string) => void }) {
  const t = useT();
  useEffect(() => {
    const timeout = toast.kind === "error" ? ERROR_AUTO_DISMISS_MS : AUTO_DISMISS_MS;
    const timer = setTimeout(() => onDismiss(toast.id), timeout);
    return () => clearTimeout(timer);
  }, [toast.id, toast.kind, onDismiss]);

  const icon = toast.kind === "success" ? "check-circle" : toast.kind === "error" ? "alert-circle" : "info";
  return (
    <div className={cx("toast", `toast--${toast.kind}`)} role={toast.kind === "error" ? "alert" : "status"}>
      <Icon name={icon} size={18} className="toast__icon" />
      <div className="toast__body">
        <div className="toast__title">{toast.title}</div>
        {toast.description ? <div className="toast__description">{toast.description}</div> : null}
      </div>
      <button
        type="button"
        className="toast__close"
        aria-label={t("toast.dismiss")}
        onClick={() => onDismiss(toast.id)}
      >
        <Icon name="x" size={15} />
      </button>
    </div>
  );
}

/** Fixed toast stack (auto-dismisses; errors stay a little longer). */
export function Toasts() {
  const toasts = useUiStore((state) => state.toasts);
  const dismissToast = useUiStore((state) => state.dismissToast);
  return (
    <div className="toasts" aria-live="polite">
      {toasts.map((toast) => (
        <ToastItem key={toast.id} toast={toast} onDismiss={dismissToast} />
      ))}
    </div>
  );
}
