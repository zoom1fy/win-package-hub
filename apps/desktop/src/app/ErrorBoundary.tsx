import { Component, type ErrorInfo, type ReactNode } from "react";
import { Button } from "../components/Button";
import { Icon } from "../components/Icon";
import { describeError } from "../lib/errors";
import { t } from "../lib/i18n";
import { api } from "../lib/ipc";

interface ErrorBoundaryProps {
  children: ReactNode;
}

interface ErrorBoundaryState {
  error: Error | null;
}

/** Last line of defence against render-time crashes; shows a reload action. */
export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  override state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  override componentDidCatch(error: Error, info: ErrorInfo): void {
    console.error("Unhandled UI error", error, info.componentStack);
    // Fire-and-forget: reporting must never break the fallback screen (or tests without Tauri).
    const route =
      typeof window !== "undefined" && window.location
        ? `${window.location.pathname}${window.location.search}`
        : null;
    void api
      .reportFrontendError({
        message: error.message || error.name || "Unknown UI error",
        stack: error.stack ?? null,
        component_stack: info.componentStack ?? null,
        route,
      })
      .catch(() => {});
  }

  private readonly reload = () => {
    window.location.reload();
  };

  override render(): ReactNode {
    const { error } = this.state;
    if (!error) return this.props.children;
    const info = describeError(error, t("app.crash.title"));
    return (
      <div className="crash-screen" role="alert">
        <div className="crash-screen__card">
          <div className="crash-screen__icon">
            <Icon name="alert-triangle" size={28} />
          </div>
          <h1 className="crash-screen__title">{info.title}</h1>
          <p className="crash-screen__hint">{t("app.crash.hint")}</p>
          {info.diagnostic ? <pre className="crash-screen__diagnostic">{info.diagnostic}</pre> : null}
          <Button variant="primary" icon="refresh-cw" onClick={this.reload}>
            {t("app.crash.reload")}
          </Button>
        </div>
      </div>
    );
  }
}
