import { useEffect, useState } from "react";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { ErrorState } from "../../components/ErrorState";
import { Icon } from "../../components/Icon";
import { TextInput } from "../../components/Input";
import { PageHeader } from "../../components/PageHeader";
import { Select, type SelectOption } from "../../components/Select";
import { SkeletonList } from "../../components/Skeleton";
import { Spinner } from "../../components/Spinner";
import { cx } from "../../lib/cx";
import { packageKey } from "../../lib/format";
import { useT } from "../../lib/i18n";
import {
  SEARCH_MIN_CHARS,
  isCatalogUsable,
  useSearchPackages,
  useSources,
} from "../../lib/queries";
import { selectPrimaryProvider, useSessionStore } from "../../stores/session";
import { useUiStore } from "../../stores/ui";
import { useCatalogBadges } from "../catalog/useCatalogBadges";
import { PackageDetailsPane } from "./PackageDetailsPane";
import { ResultList } from "./ResultList";

/** Debounce between the last keystroke and a search request. */
export const SEARCH_DEBOUNCE_MS = 300;

/** Discover: master-detail package search with debounce, badges and install actions. */
export function DiscoverPage() {
  const t = useT();
  const provider = useSessionStore(selectPrimaryProvider);
  const providerId = provider?.id ?? null;
  const usable = isCatalogUsable(provider);

  const [input, setInput] = useState("");
  // Debounced mirror of the trimmed input; `query` below is derived synchronously
  // so clearing/shortening the input resets the search state without an effect.
  const [debouncedInput, setDebouncedInput] = useState("");
  // Selection is scoped to the provider: switching providers (or a vanished source) makes
  // it ineffective without any state-syncing effect.
  const [sourceSelection, setSourceSelection] = useState<{
    providerId: string;
    source: string;
  } | null>(null);
  const selected = useUiStore((state) => state.selectedPackage);
  const selectPackage = useUiStore((state) => state.selectPackage);

  const trimmedInput = input.trim();
  const query = trimmedInput.length >= SEARCH_MIN_CHARS ? debouncedInput : "";

  // Debounce: the delayed update only fires from a timer callback, never synchronously.
  useEffect(() => {
    const timer = window.setTimeout(() => setDebouncedInput(trimmedInput), SEARCH_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [trimmedInput]);

  const { index } = useCatalogBadges(providerId, usable);
  const sourcesQuery = useSources(providerId, usable);
  const sources = sourcesQuery.data ?? [];
  // Only an existing source of the current provider filters the search; while the list is
  // loading or failed the filter is hidden and the search runs across all sources.
  const activeSource =
    sourceSelection &&
    sourceSelection.providerId === (providerId ?? "") &&
    sources.some((source) => source.name === sourceSelection.source)
      ? sourceSelection.source
      : "";
  const searchSources = activeSource ? [activeSource] : null;

  const searchQuery = useSearchPackages(providerId ?? "", query, usable, searchSources);

  const submitNow = () => {
    if (trimmedInput.length < SEARCH_MIN_CHARS) return;
    if (trimmedInput === debouncedInput) {
      // Same query: never issue a duplicate request, but let Enter/"Найти" retry a failed search.
      if (searchQuery.isError && !searchQuery.isFetching) void searchQuery.refetch();
      return;
    }
    setDebouncedInput(trimmedInput);
  };

  const hits = searchQuery.data?.hits ?? [];
  const resolvedQuery = searchQuery.data?.resolvedText ?? null;
  const hasData = searchQuery.data != null;
  const waitingForFirstResult = query.length >= SEARCH_MIN_CHARS && !hasData && searchQuery.isFetching;
  const selectedKey = selected ? packageKey(selected.package) : null;
  const searchingLabel =
    providerId === "winget"
      ? activeSource
        ? t("discover.searchingSource", { source: activeSource })
        : t("discover.searchingSources")
      : t("discover.searching");
  const sourceOptions: SelectOption<string>[] =
    sources.length >= 2
      ? [
          { value: "", label: t("discover.sourceFilterAll") },
          ...sources.map((source) => ({ value: source.name, label: source.name })),
        ]
      : [];

  return (
    <div className="page discover-page">
      <PageHeader title={t("discover.title")} subtitle={t("discover.subtitle")} />
      <div className="discover-layout">
        <section className="discover-left" aria-label={t("discover.title")}>
          <form
            className="search-form"
            role="search"
            onSubmit={(event) => {
              event.preventDefault();
              submitNow();
            }}
          >
            <TextInput
              icon="search"
              value={input}
              onChange={(event) => setInput(event.target.value)}
              placeholder={t("discover.placeholder")}
              aria-label={t("discover.searchLabel")}
              autoComplete="off"
              spellCheck={false}
              trailing={
                query.length >= SEARCH_MIN_CHARS && searchQuery.isFetching ? (
                  <Spinner size={14} label={null} />
                ) : undefined
              }
            />
            <Button type="submit" variant="primary" disabled={trimmedInput.length < SEARCH_MIN_CHARS}>
              {t("action.find")}
            </Button>
          </form>

          {sources.length >= 2 ? (
            <div className="discover-source-filter">
              <label className="field__label" htmlFor="discover-source">
                {t("discover.sourceFilterLabel")}
              </label>
              <Select
                id="discover-source"
                aria-label={t("discover.sourceFilterLabel")}
                value={activeSource}
                onValueChange={(value) =>
                  setSourceSelection(
                    value ? { providerId: providerId ?? "", source: value } : null,
                  )
                }
                options={sourceOptions}
              />
            </div>
          ) : null}

          <div className="discover-status" aria-live="polite">
            {trimmedInput.length === 1 ? (
              <span className="discover-status__hint">{t("discover.minChars")}</span>
            ) : null}
            {waitingForFirstResult ? (
              <span className="discover-status__fetching" role="status">
                <Spinner size={12} label={null} />
                {searchingLabel}
              </span>
            ) : null}
            {query.length >= SEARCH_MIN_CHARS && hasData && !searchQuery.isError ? (
              <>
                <span className="discover-status__count">
                  {t("discover.found", { count: hits.length })}
                </span>
                {searchQuery.data?.truncated ? (
                  <span className="discover-status__truncated">
                    <Icon name="alert-circle" size={14} />
                    {t("discover.truncated")}
                  </span>
                ) : null}
                {resolvedQuery ? (
                  <span className="discover-status__fallback">
                    {t("discover.fallbackQuery", { query: resolvedQuery })}
                  </span>
                ) : null}
                {searchQuery.isFetching ? (
                  <span className="discover-status__fetching">
                    <Spinner size={12} label={null} />
                    {t("discover.searchingIndicator")}
                  </span>
                ) : null}
              </>
            ) : null}
          </div>

          <div
            className={cx("card", "discover-results", searchQuery.isPlaceholderData && "is-stale")}
            aria-busy={searchQuery.isFetching || undefined}
          >
            {query.length < SEARCH_MIN_CHARS ? (
              <EmptyState
                icon="search"
                title={t("discover.startTitle")}
                description={trimmedInput.length === 1 ? t("discover.minChars") : t("discover.startHint")}
              />
            ) : waitingForFirstResult ? (
              <div className="card-pad discover-loading" role="status" aria-live="polite">
                <div className="discover-loading__title">
                  <Spinner size={14} label={null} />
                  <span>{searchingLabel}</span>
                </div>
                {activeSource ? null : (
                  <div className="discover-loading__hint">{t("discover.searchingSlowHint")}</div>
                )}
                <SkeletonList rows={5} height={62} />
              </div>
            ) : searchQuery.isError && !hasData ? (
              <div className="card-pad">
                <ErrorState
                  error={searchQuery.error}
                  title={t("discover.searchError")}
                  onRetry={() => void searchQuery.refetch()}
                  retrying={searchQuery.isFetching}
                />
              </div>
            ) : hasData && hits.length === 0 && !searchQuery.isError ? (
              <EmptyState
                icon="search"
                title={t("discover.nothingFound")}
                description={t("discover.nothingFoundHint")}
              />
            ) : (
              <>
                {searchQuery.isError ? (
                  <div className="card-pad">
                    <ErrorState
                      compact
                      error={searchQuery.error}
                      title={t("discover.searchError")}
                      onRetry={() => void searchQuery.refetch()}
                      retrying={searchQuery.isFetching}
                    />
                  </div>
                ) : null}
                <ResultList
                  hits={hits}
                  selectedKey={selectedKey}
                  onSelect={selectPackage}
                  badges={index}
                />
              </>
            )}
          </div>
        </section>

        <section className="card discover-details" aria-label={t("discover.details.description")}>
          <PackageDetailsPane provider={provider} selected={selected} badges={index} usable={usable} />
        </section>
      </div>
    </div>
  );
}
