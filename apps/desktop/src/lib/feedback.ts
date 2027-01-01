// Toast helpers usable from components and plain event handlers alike.

import { useUiStore, type ToastKind } from "../stores/ui";
import { describeError } from "./errors";
import { t } from "./i18n";

/** Fully resolved toast payload (ready to be pushed into the UI store). */
export interface ToastPayload {
  kind: ToastKind;
  title: string;
  description?: string;
}

export function toastSuccess(title: string, description?: string): void {
  useUiStore.getState().pushToast({
    kind: "success",
    title,
    ...(description ? { description } : {}),
  });
}

export function toastInfo(title: string, description?: string): void {
  useUiStore.getState().pushToast({
    kind: "info",
    title,
    ...(description ? { description } : {}),
  });
}

/**
 * Shows an error toast built from the mapped error code (never from the raw message
 * alone). `fallbackTitle` is the action-specific heading; the mapped title/hint/code
 * become the description.
 */
/**
 * Settles a mutation promise with callbacks that run even if the component that
 * started the mutation unmounts in the meantime (e.g. a cancel button disappearing as
 * soon as the store receives the updated job). `mutate()` callbacks are observer-bound
 * and would be skipped in that case, so UI feedback lives here instead.
 */
export function settle<T>(
  promise: Promise<T>,
  handlers: {
    onSuccess?: (value: T) => void;
    onError: (error: unknown) => void;
    onSettled?: () => void;
  },
): void {
  void promise.then(
    (value) => {
      try {
        handlers.onSuccess?.(value);
      } catch {
        // UI feedback must never surface as an unhandled rejection.
      }
      try {
        handlers.onSettled?.();
      } catch {
        // ignore
      }
    },
    (error: unknown) => {
      try {
        handlers.onError(error);
      } catch {
        // ignore
      }
      try {
        handlers.onSettled?.();
      } catch {
        // ignore
      }
    },
  );
}

/**
 * Error toast for helper stop/restart actions: `conflict` means an elevated job is
 * still running and gets a dedicated explanation; everything else is mapped generically.
 */
export function toastHelperActionError(error: unknown, action: "stop" | "restart"): void {
  const info = describeError(error);
  if (info.code === "conflict") {
    toastError(
      error,
      t(action === "stop" ? "helper.action.stopConflict" : "helper.action.restartConflict"),
    );
    return;
  }
  toastError(error, t("helper.action.error"));
}

/**
 * Builds the error toast payload without pushing it (shared with job completion
 * toasts). Toasts stay human: mapped title + hint only, never the raw error code or
 * backend diagnostic (those live in the collapsed technical details of job cards).
 */
export function describeErrorToast(error: unknown, fallbackTitle?: string): ToastPayload {
  const info = describeError(error);
  const title = fallbackTitle ?? info.title;
  const parts: string[] = [];
  if (fallbackTitle) parts.push(info.title);
  if (info.hint) parts.push(info.hint);
  const description = parts.join(" · ");
  return {
    kind: "error",
    title,
    ...(description ? { description } : {}),
  };
}

export function toastError(error: unknown, fallbackTitle?: string): void {
  useUiStore.getState().pushToast(describeErrorToast(error, fallbackTitle));
}
