import { useEffect, useRef, useState } from "react";
import { Button } from "../../components/Button";
import { ErrorState } from "../../components/ErrorState";
import { Icon } from "../../components/Icon";
import { Spinner } from "../../components/Spinner";
import { toastError, toastSuccess } from "../../lib/feedback";
import { useT } from "../../lib/i18n";
import { useJobLog } from "../../lib/queries";

export interface LogPanelProps {
  jobId: string;
  /** While `true` the log is polled every ~300 ms; after completion it is fetched once more. */
  active: boolean;
}

/**
 * Job log viewer. Logs never arrive through events: while the job is active the tail
 * (last 32 KiB) is polled via `get_job_log`; after terminal state one final refetch
 * is made and the user can refresh manually.
 */
export function LogPanel({ jobId, active }: LogPanelProps) {
  const t = useT();
  const logQuery = useJobLog(jobId, true, active);
  const preRef = useRef<HTMLPreElement | null>(null);
  const wasActive = useRef(active);
  const [followTail, setFollowTail] = useState(true);
  const content = logQuery.data ?? "";

  const refetch = logQuery.refetch;
  useEffect(() => {
    if (wasActive.current && !active) {
      // Job just finished: grab the final bytes written after the last poll.
      void refetch();
    }
    wasActive.current = active;
  }, [active, refetch]);

  useEffect(() => {
    const element = preRef.current;
    if (followTail && element) {
      element.scrollTop = element.scrollHeight;
    }
  }, [content, followTail]);

  const onScroll = () => {
    const element = preRef.current;
    if (!element) return;
    const distanceToBottom = element.scrollHeight - element.scrollTop - element.clientHeight;
    setFollowTail(distanceToBottom < 24);
  };

  const onCopy = () => {
    if (!content) return;
    void (async () => {
      try {
        if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
          await navigator.clipboard.writeText(content);
        } else {
          // Fallback for WebViews without the async clipboard API.
          const area = document.createElement("textarea");
          area.value = content;
          area.setAttribute("readonly", "");
          area.style.position = "fixed";
          area.style.opacity = "0";
          document.body.appendChild(area);
          area.select();
          const copied =
            typeof document.execCommand === "function" ? document.execCommand("copy") : false;
          document.body.removeChild(area);
          if (!copied) throw new Error("Clipboard is not available");
        }
        toastSuccess(t("activity.logCopied"));
      } catch (cause) {
        toastError(cause, t("activity.logCopyError"));
      }
    })();
  };

  return (
    <div className="log-panel">
      <div className="log-panel__bar">
        <span className="log-panel__title">
          <Icon name="terminal" size={15} />
          {t("activity.logTitle")}
        </span>
        <span className="log-panel__spacer" />
        {content.length > 0 ? (
          <Button size="sm" variant="ghost" icon="copy" onClick={onCopy}>
            {t("activity.logCopy")}
          </Button>
        ) : null}
        <Button
          size="sm"
          variant="ghost"
          icon="refresh-cw"
          loading={logQuery.isFetching}
          onClick={() => void logQuery.refetch()}
        >
          {t("activity.logRefresh")}
        </Button>
      </div>
      {logQuery.isLoading ? (
        <div className="log-panel__state">
          <Spinner size={14} label={null} /> {t("state.loading")}
        </div>
      ) : logQuery.isError ? (
        <ErrorState
          compact
          error={logQuery.error}
          title={t("activity.logError")}
          onRetry={() => void logQuery.refetch()}
          retrying={logQuery.isFetching}
        />
      ) : content.length === 0 ? (
        <div className="log-panel__state">{t("activity.logEmpty")}</div>
      ) : (
        <pre
          ref={preRef}
          className="log-panel__pre"
          tabIndex={0}
          aria-label={t("activity.logTitle")}
          onScroll={onScroll}
        >
          {content}
        </pre>
      )}
      <div className="log-panel__note">{t("activity.logNote")}</div>
    </div>
  );
}
