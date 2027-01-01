import { useEffect, useMemo, useState } from "react";
import { useInfiniteQuery } from "@tanstack/react-query";
import type {
  HistoryQueryDto,
  JobActionDto,
  JobSnapshotDto,
  JobStateDto,
  JobStateFilterDto,
} from "../../bindings";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { ErrorState } from "../../components/ErrorState";
import { Icon } from "../../components/Icon";
import { TextInput } from "../../components/Input";
import { JobStateBadge } from "../../components/JobStateBadge";
import { Select, type SelectOption } from "../../components/Select";
import { SkeletonList } from "../../components/Skeleton";
import { cx } from "../../lib/cx";
import { describeError } from "../../lib/errors";
import { formatDateTime, formatDurationMs, durationBetween, formatShortDateTime } from "../../lib/format";
import { useT, type Translator } from "../../lib/i18n";
import { api } from "../../lib/ipc";
import { jobActionIcon, jobActionLabel, jobStateLabel } from "../../lib/jobLabels";
import { formatJobTitle } from "../../lib/jobTitle";
import { queryKeys } from "../../lib/queryClient";
import { agreementsKind, canAgreementsRetry, canElevatedRetry } from "../../lib/requests";
import { isHelperLostJob } from "../../stores/jobs";
import { useUiStore } from "../../stores/ui";
import { LogPanel } from "./LogPanel";
import {
  AgreementsRetryButton,
  ElevatedRetryButton,
  RefreshListsButton,
  RetryJobButton,
} from "./JobActions";
import { JobDetails } from "./JobDetails";
import { JobErrorBlock, JobOutcome } from "./JobOutcome";

const PAGE_SIZE = 50;
const TEXT_FILTER_DEBOUNCE_MS = 300;

const STATE_FILTERS: JobStateFilterDto[] = [
  "queued",
  "waiting_for_elevation",
  "running",
  "cancelling",
  "succeeded",
  "failed",
  "cancelled",
  "interrupted",
];

const ACTION_FILTERS: JobActionDto[] = [
  "install",
  "uninstall",
  "upgrade",
  "pin",
  "export",
  "import",
  "refresh_sources",
];

function stateFilterLabel(t: Translator, filter: JobStateFilterDto): string {
  const dto: JobStateDto = filter === "interrupted" ? { interrupted: { reason: "app_exit" } } : filter;
  return jobStateLabel(t, dto);
}

interface HistoryRowProps {
  job: JobSnapshotDto;
  expanded: boolean;
  logOpen: boolean;
  onToggle: () => void;
  onToggleLog: () => void;
}

function HistoryRow({ job, expanded, logOpen, onToggle, onToggleLog }: HistoryRowProps) {
  const t = useT();
  const duration = job.finished_at
    ? durationBetween(job.started_at ?? job.created_at, job.finished_at)
    : null;
  const displayTitle = formatJobTitle(job);
  const metaParts = [
    job.target?.id ?? null,
    formatShortDateTime(job.started_at ?? job.created_at),
    duration != null ? formatDurationMs(duration) : null,
  ].filter(Boolean);
  const errorTitle = job.error ? describeError(job.error).title : null;
  const unsuccessful = job.state !== "succeeded";
  const helperLost = isHelperLostJob(job);
  const elevatedRetry = job.state === "failed" && canElevatedRetry(job);
  const agreementKind = job.state === "failed" ? agreementsKind(job) : null;
  const agreementsRetry = job.state === "failed" && canAgreementsRetry(job, agreementKind);
  const requiresElevationElevated =
    job.state === "failed" && job.execution === "elevated" && job.error?.code === "requires_elevation";
  const errorNote = requiresElevationElevated
    ? t("activity.job.requiresElevationElevatedHint")
    : helperLost
      ? t("activity.job.helperLostNote")
      : agreementKind === "source"
        ? t("activity.job.agreementsSourceNote")
        : null;

  return (
    <li className={cx("history-row", expanded && "is-expanded")}>
      <button
        type="button"
        className="history-row__summary"
        aria-expanded={expanded}
        onClick={onToggle}
      >
        <span className="job-card__icon job-card__icon--sm">
          <Icon name={jobActionIcon(job.action)} size={15} />
        </span>
        <span className="history-row__main">
          <span className="history-row__title-line">
            <span className="history-row__title">{displayTitle}</span>
            <JobStateBadge state={job.state} />
          </span>
          <span className="history-row__meta">{metaParts.join(" · ")}</span>
          {errorTitle ? (
            <span className="history-row__error">
              <Icon name="alert-triangle" size={13} />
              {errorTitle}
            </span>
          ) : null}
        </span>
        <Icon name="chevron-right" size={16} className="history-row__chevron" />
      </button>

      {expanded ? (
        <div className="history-row__details">
          <JobDetails job={job} />
          {job.error ? (
            <JobErrorBlock
              error={job.error}
              note={errorNote}
              showTechnical={job.state === "failed"}
            />
          ) : null}
          <JobOutcome job={job} />
          <div className="history-row__actions">
            {unsuccessful ? (
              <Button
                size="sm"
                variant="ghost"
                icon="terminal"
                aria-expanded={logOpen}
                onClick={onToggleLog}
              >
                {logOpen ? t("activity.logHide") : t("activity.logOpen")}
              </Button>
            ) : null}
            {job.state === "failed" && job.error?.retryable ? <RetryJobButton job={job} /> : null}
            {elevatedRetry ? <ElevatedRetryButton job={job} /> : null}
            {agreementsRetry ? <AgreementsRetryButton job={job} /> : null}
            {helperLost ? <RefreshListsButton /> : null}
            <span className="history-row__stamp">{formatDateTime(job.finished_at ?? job.created_at)}</span>
          </div>
          {unsuccessful && logOpen ? <LogPanel jobId={job.id} active={false} /> : null}
        </div>
      ) : null}
    </li>
  );
}

/** History tab: filters, paginated `list_history`, expandable rows with details and log. */
export function HistoryList() {
  const t = useT();
  const [stateFilter, setStateFilter] = useState<JobStateFilterDto | "">("");
  const [actionFilter, setActionFilter] = useState<JobActionDto | "">("");
  const [textInput, setTextInput] = useState("");
  const [text, setText] = useState("");

  const expandedId = useUiStore((state) => state.expandedHistoryJobId);
  const setExpandedId = useUiStore((state) => state.setExpandedHistoryJobId);
  const logJobId = useUiStore((state) => state.expandedLogJobId);
  const toggleLog = useUiStore((state) => state.toggleLog);

  useEffect(() => {
    const trimmed = textInput.trim();
    if (trimmed === text) return;
    const timer = window.setTimeout(() => setText(trimmed), TEXT_FILTER_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [textInput, text]);

  const filters = useMemo(
    () => ({
      state: stateFilter === "" ? null : stateFilter,
      action: actionFilter === "" ? null : actionFilter,
      text: text === "" ? null : text,
    }),
    [stateFilter, actionFilter, text],
  );

  const query = useInfiniteQuery({
    queryKey: queryKeys.history(filters),
    queryFn: ({ pageParam }) => {
      const request: HistoryQueryDto = {
        limit: PAGE_SIZE,
        offset: pageParam,
        state: filters.state,
        action: filters.action,
        text: filters.text,
      };
      return api.listHistory(request);
    },
    initialPageParam: 0,
    getNextPageParam: (lastPage, allPages) => {
      const loaded = allPages.reduce((sum, page) => sum + page.items.length, 0);
      return loaded < lastPage.total && lastPage.items.length > 0 ? loaded : undefined;
    },
  });

  const items = useMemo(() => {
    const seen = new Set<string>();
    const result: JobSnapshotDto[] = [];
    for (const page of query.data?.pages ?? []) {
      for (const item of page.items) {
        if (!seen.has(item.id)) {
          seen.add(item.id);
          result.push(item);
        }
      }
    }
    return result;
  }, [query.data]);

  const total = query.data?.pages[0]?.total ?? 0;
  const filtersActive = stateFilter !== "" || actionFilter !== "" || text !== "";

  const stateOptions: SelectOption<string>[] = [
    { value: "", label: t("activity.history.all") },
    ...STATE_FILTERS.map((value) => ({ value, label: stateFilterLabel(t, value) })),
  ];
  const actionOptions: SelectOption<string>[] = [
    { value: "", label: t("activity.history.all") },
    ...ACTION_FILTERS.map((value) => ({ value, label: jobActionLabel(t, value) })),
  ];

  const resetFilters = () => {
    setStateFilter("");
    setActionFilter("");
    setTextInput("");
    setText("");
  };

  return (
    <div className="history">
      <div className="history__filters card">
        <div className="history__filter">
          <label className="field__label" htmlFor="history-state">
            {t("activity.history.filterState")}
          </label>
          <Select
            id="history-state"
            value={stateFilter}
            onValueChange={(value) => setStateFilter(value as JobStateFilterDto | "")}
            options={stateOptions}
          />
        </div>
        <div className="history__filter">
          <label className="field__label" htmlFor="history-action">
            {t("activity.history.filterAction")}
          </label>
          <Select
            id="history-action"
            value={actionFilter}
            onValueChange={(value) => setActionFilter(value as JobActionDto | "")}
            options={actionOptions}
          />
        </div>
        <div className="history__filter history__filter--text">
          <label className="field__label" htmlFor="history-text">
            {t("activity.history.filterText")}
          </label>
          <TextInput
            id="history-text"
            icon="search"
            value={textInput}
            onChange={(event) => setTextInput(event.target.value)}
            placeholder={t("activity.history.filterText")}
          />
        </div>
        {filtersActive ? (
          <Button
            className="history__reset"
            size="sm"
            variant="ghost"
            icon="x"
            onClick={resetFilters}
          >
            {t("activity.history.resetFilters")}
          </Button>
        ) : null}
      </div>

      <div className="card" aria-busy={query.isFetching || undefined}>
        {query.isLoading ? (
          <div className="card-pad">
            <SkeletonList rows={5} height={56} />
          </div>
        ) : query.isError && items.length === 0 ? (
          <div className="card-pad">
            <ErrorState
              error={query.error}
              title={t("activity.history.loadError")}
              onRetry={() => void query.refetch()}
              retrying={query.isFetching}
            />
          </div>
        ) : items.length === 0 ? (
          <EmptyState
            icon="history"
            title={filtersActive ? t("activity.history.noMatchesTitle") : t("activity.history.emptyTitle")}
            description={filtersActive ? t("activity.history.noMatchesHint") : t("activity.history.emptyHint")}
            action={
              filtersActive ? (
                <Button size="sm" icon="x" onClick={resetFilters}>
                  {t("activity.history.resetFilters")}
                </Button>
              ) : undefined
            }
          />
        ) : (
          <>
            {query.isError ? (
              <div className="card-pad">
                <ErrorState
                  compact
                  error={query.error}
                  title={t("activity.history.loadError")}
                  onRetry={() => void query.refetch()}
                  retrying={query.isFetching}
                />
              </div>
            ) : null}
            <ul className="history-list">
              {items.map((job) => (
                <HistoryRow
                  key={job.id}
                  job={job}
                  expanded={expandedId === job.id}
                  logOpen={logJobId === job.id}
                  onToggle={() => setExpandedId(expandedId === job.id ? null : job.id)}
                  onToggleLog={() => toggleLog(job.id)}
                />
              ))}
            </ul>
            <div className="history__footer">
              <span className="history__count">
                {t("activity.history.shown", { shown: items.length, total })}
              </span>
              {query.hasNextPage ? (
                <Button
                  size="sm"
                  variant="secondary"
                  loading={query.isFetchingNextPage}
                  onClick={() => void query.fetchNextPage()}
                >
                  {query.isFetchingNextPage ? t("activity.history.loadingMore") : t("activity.history.loadMore")}
                </Button>
              ) : null}
            </div>
          </>
        )}
      </div>
    </div>
  );
}
