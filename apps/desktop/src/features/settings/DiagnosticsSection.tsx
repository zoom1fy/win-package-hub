import { useCallback, useEffect, useRef, useState } from "react";
import type { DiagnosticsDto } from "../../bindings";
import { Button } from "../../components/Button";
import { Spinner } from "../../components/Spinner";
import { describeError } from "../../lib/errors";
import { toastError, toastInfo, toastSuccess } from "../../lib/feedback";
import { useT } from "../../lib/i18n";
import { api } from "../../lib/ipc";

async function copyToClipboard(text: string): Promise<boolean> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fall through to the legacy textarea fallback.
  }
  try {
    if (typeof document === "undefined") return false;
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = typeof document.execCommand === "function" && document.execCommand("copy");
    document.body.removeChild(area);
    return ok;
  } catch {
    return false;
  }
}

/** Settings diagnostics block: summary, copy, native export dialog, open logs folder. */
export function DiagnosticsSection() {
  const t = useT();
  const [diagnostics, setDiagnostics] = useState<DiagnosticsDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [copying, setCopying] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [opening, setOpening] = useState(false);
  const requestRef = useRef(0);

  const load = useCallback(async () => {
    const requestId = ++requestRef.current;
    setLoading(true);
    setError(null);
    try {
      const data = await api.getDiagnostics();
      if (requestId === requestRef.current) setDiagnostics(data);
    } catch (cause) {
      if (requestId === requestRef.current) {
        const info = describeError(cause, t("settings.diagnostics.loadError"));
        setError(info.diagnostic ? `${info.title}: ${info.diagnostic}` : info.title);
        setDiagnostics(null);
      }
    } finally {
      if (requestId === requestRef.current) setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    const requestId = ++requestRef.current;
    let active = true;
    api.getDiagnostics().then(
      (data) => {
        if (!active || requestId !== requestRef.current) return;
        setDiagnostics(data);
        setLoading(false);
      },
      (cause: unknown) => {
        if (!active || requestId !== requestRef.current) return;
        const info = describeError(cause, t("settings.diagnostics.loadError"));
        setError(info.diagnostic ? `${info.title}: ${info.diagnostic}` : info.title);
        setDiagnostics(null);
        setLoading(false);
      },
    );
    return () => {
      active = false;
      requestRef.current += 1;
    };
  }, [t]);

  const onCopy = async () => {
    if (copying) return;
    setCopying(true);
    try {
      const fresh = await api.getDiagnostics();
      setDiagnostics(fresh);
      setError(null);
      const copied = await copyToClipboard(fresh.text);
      if (copied) {
        toastSuccess(t("settings.diagnostics.copied"));
      } else {
        toastError(new Error("clipboard is unavailable"), t("settings.diagnostics.copyError"));
      }
    } catch (cause) {
      toastError(cause, t("settings.diagnostics.copyError"));
    } finally {
      setCopying(false);
    }
  };

  const onExport = async () => {
    if (exporting) return;
    setExporting(true);
    try {
      const result = await api.exportDiagnostics();
      if (result.saved) {
        toastSuccess(t("settings.diagnostics.exported"), result.path ?? undefined);
      } else {
        toastInfo(t("settings.diagnostics.exportCancelled"));
      }
    } catch (cause) {
      toastError(cause, t("settings.diagnostics.exportError"));
    } finally {
      setExporting(false);
    }
  };

  const onOpenFolder = async () => {
    if (opening) return;
    setOpening(true);
    try {
      await api.openLogsFolder();
    } catch (cause) {
      toastError(cause, t("settings.diagnostics.openFolderError"));
    } finally {
      setOpening(false);
    }
  };

  const providersSummary = diagnostics
    ? diagnostics.providers.length > 0
      ? diagnostics.providers.map((provider) => `${provider.id}: ${provider.status.state}`).join(", ")
      : t("settings.diagnostics.none")
    : "";

  return (
    <section className="card settings-card" aria-labelledby="settings-diagnostics-title">
      <h2 className="settings-card__title" id="settings-diagnostics-title">
        {t("settings.section.diagnostics")}
      </h2>
      <p className="settings-diagnostics__hint">{t("settings.diagnostics.hint")}</p>

      {loading && !diagnostics ? (
        <div className="settings-diagnostics__status" role="status">
          <Spinner size={14} label={null} />
          <span>{t("settings.diagnostics.loading")}</span>
        </div>
      ) : null}

      {error ? (
        <div className="settings-diagnostics__error" role="alert">
          <span>{error}</span>
          <Button size="sm" icon="refresh-cw" onClick={() => void load()}>
            {t("action.retry")}
          </Button>
        </div>
      ) : null}

      {diagnostics ? (
        <dl className="settings-diagnostics__grid">
          <div>
            <dt>{t("settings.diagnostics.appVersion")}</dt>
            <dd>{diagnostics.app_version}</dd>
          </div>
          <div>
            <dt>{t("settings.diagnostics.os")}</dt>
            <dd>{diagnostics.os}</dd>
          </div>
          <div>
            <dt>{t("settings.diagnostics.runtimeMode")}</dt>
            <dd>{diagnostics.runtime_mode}</dd>
          </div>
          <div>
            <dt>{t("settings.diagnostics.dbSchema")}</dt>
            <dd>{diagnostics.db_schema_version ?? "—"}</dd>
          </div>
          <div>
            <dt>{t("settings.diagnostics.activeJobs")}</dt>
            <dd>{diagnostics.active_jobs}</dd>
          </div>
          <div>
            <dt>{t("settings.diagnostics.providers")}</dt>
            <dd>{providersSummary}</dd>
          </div>
          <div className="settings-diagnostics__wide">
            <dt>{t("settings.diagnostics.dataDir")}</dt>
            <dd title={diagnostics.data_dir}>{diagnostics.data_dir}</dd>
          </div>
          <div className="settings-diagnostics__wide">
            <dt>{t("settings.diagnostics.logDir")}</dt>
            <dd title={diagnostics.log_dir}>{diagnostics.log_dir}</dd>
          </div>
          <div>
            <dt>{t("settings.diagnostics.failures")}</dt>
            <dd>{diagnostics.recent_failures.length}</dd>
          </div>
        </dl>
      ) : null}

      {diagnostics?.settings_load_warning ? (
        <p className="settings-diagnostics__warning" role="status">
          {t("settings.diagnostics.settingsWarning")}: {diagnostics.settings_load_warning}
        </p>
      ) : null}

      {diagnostics && diagnostics.warnings.length > 0 ? (
        <div className="settings-diagnostics__warning" role="status">
          <strong>{t("settings.diagnostics.warnings")}:</strong>
          <ul>
            {diagnostics.warnings.map((warning) => (
              <li key={warning}>{warning}</li>
            ))}
          </ul>
        </div>
      ) : null}

      <div className="settings-diagnostics__actions">
        <Button icon="copy" loading={copying} onClick={() => void onCopy()}>
          {t("settings.diagnostics.copy")}
        </Button>
        <Button icon="download" loading={exporting} onClick={() => void onExport()}>
          {t("settings.diagnostics.export")}
        </Button>
        <Button variant="ghost" icon="folder" loading={opening} onClick={() => void onOpenFolder()}>
          {t("settings.diagnostics.openFolder")}
        </Button>
      </div>
    </section>
  );
}
