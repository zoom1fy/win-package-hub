import type { ApiError } from "../bindings";
import { ErrorState } from "../components/ErrorState";
import { Spinner } from "../components/Spinner";
import { useT } from "../lib/i18n";
import { BrandMark } from "./BrandMark";

/** Full-window loading screen shown before the first snapshot is applied. */
export function BootstrapSplash() {
  const t = useT();
  return (
    <div className="boot-screen" role="status" aria-live="polite">
      <BrandMark size={46} />
      <div className="boot-screen__title">{t("app.bootstrap.loading")}</div>
      <div className="boot-screen__hint">{t("app.bootstrap.loadingHint")}</div>
      <Spinner size={20} label={null} />
    </div>
  );
}

/** Startup failure screen with a retry button. */
export function BootstrapErrorScreen({
  error,
  onRetry,
}: {
  error: ApiError | null;
  onRetry: () => void;
}) {
  const t = useT();
  return (
    <div className="boot-screen">
      <BrandMark size={46} />
      <div className="boot-screen__card">
        <ErrorState
          error={error ?? new Error("bootstrap failed")}
          title={t("app.bootstrap.errorTitle")}
          onRetry={onRetry}
        />
      </div>
    </div>
  );
}
