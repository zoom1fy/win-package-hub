// Shared TanStack Query hooks for server state (catalog, installed, upgrades, logs).
// Jobs/batches live in the Zustand jobs store instead.

import { keepPreviousData, useQuery } from "@tanstack/react-query";
import type { PackageRefDto, ProviderSnapshotDto, SearchResultDto } from "../bindings";
import { api } from "./ipc";
import { queryKeys } from "./queryClient";
import { packageKey } from "./format";
import { searchFallbackQueries } from "./searchFallback";

/** Maximum number of tail bytes requested for the job log viewer. */
export const JOB_LOG_TAIL_BYTES = 32768;
/** Poll interval (ms) for the log of an active job while its panel is open. */
export const JOB_LOG_POLL_MS = 300;

export const SEARCH_LIMIT = 50;
export const SEARCH_MIN_CHARS = 2;

/** Catalog requests need a provider that is at least partially usable. */
export function isCatalogUsable(provider: ProviderSnapshotDto | null): boolean {
  if (!provider) return false;
  return provider.status.state === "ready" || provider.status.state === "degraded";
}

/** Installed packages of a provider (`null` = aggregate across all providers). */
export function useInstalled(providerId: string | null, enabled = true) {
  return useQuery({
    queryKey: queryKeys.installed(providerId),
    queryFn: () => api.listInstalled({ provider: providerId }),
    enabled,
  });
}

/** Available upgrades of a provider (`null` = aggregate across all providers). */
export function useUpgrades(providerId: string | null, enabled = true) {
  return useQuery({
    queryKey: queryKeys.upgrades(providerId),
    queryFn: () => api.listUpgrades({ provider: providerId }),
    enabled,
  });
}

/**
 * Configured package sources of a provider (read-only listing). Disabled without a
 * provider id / usable provider; a failure is local to the sources UI and never blocks
 * catalog searches.
 */
export function useSources(providerId: string | null, enabled = true) {
  return useQuery({
    queryKey: queryKeys.sources(providerId),
    queryFn: () => api.listSources(providerId ?? ""),
    enabled: enabled && !!providerId,
    staleTime: 5 * 60_000,
  });
}

/** Search results plus the fallback query that produced them, when one was needed. */
export interface SearchPackagesResult extends SearchResultDto {
  /** Latin fallback query (alias/transliteration/layout) that matched, if any. */
  resolvedText?: string;
}

/** A broader result (truncated at the limit, or more hits) wins over a narrow accidental one. */
function isBetterSearchResult(candidate: SearchResultDto, current: SearchResultDto): boolean {
  if (candidate.truncated !== current.truncated) return candidate.truncated;
  return candidate.hits.length > current.hits.length;
}

/**
 * Package search; disabled below `SEARCH_MIN_CHARS` characters. `sources` is the optional
 * source-name filter (`null` = all sources); it is part of the query key so changing the
 * source filter starts a new search.
 *
 * A narrow or empty Cyrillic query is compared with Latin fallbacks (Russian name
 * alias, transliteration, or ЙЦУКЕН→QWERTY layout) so Russian input works against the
 * mostly-English winget catalog.
 */
export function useSearchPackages(
  providerId: string,
  text: string,
  enabled = true,
  sources: string[] | null = null,
) {
  const active = enabled && providerId.length > 0 && text.length >= SEARCH_MIN_CHARS;
  return useQuery<SearchPackagesResult>({
    queryKey: queryKeys.search(providerId, text, sources),
    queryFn: async ({ signal }) => {
      const run = (searchText: string) =>
        api.searchPackages({
          provider: providerId,
          query: { text: searchText, sources, limit: SEARCH_LIMIT, exact_id: false },
        });
      const original = await run(text);
      // Already at the limit: the query is broad enough and needs no fallback.
      if (original.truncated || signal.aborted) return original;

      let best: { result: SearchResultDto; text: string } = { result: original, text };
      for (const candidate of searchFallbackQueries(text)) {
        if (signal.aborted) break;
        let result: SearchResultDto;
        try {
          result = await run(candidate.text);
        } catch {
          // A fallback failure must not hide the original result.
          continue;
        }
        if (signal.aborted) break;
        if (result.hits.length === 0) continue;
        if (candidate.kind === "alias") {
          return { ...result, resolvedText: candidate.text };
        }
        if (result.hits.length > 0 && isBetterSearchResult(result, best.result)) {
          best = { result, text: candidate.text };
        }
      }
      return best.text === text ? original : { ...best.result, resolvedText: best.text };
    },
    enabled: active,
    placeholderData: keepPreviousData,
    // Changing the query text or the source filter always triggers a fresh search
    // (returning to a cached filter shows its results immediately and revalidates).
    staleTime: 0,
  });
}

/** Full package details for the Discover detail pane. */
export function usePackageDetails(
  providerId: string | null,
  pkg: PackageRefDto | null,
  enabled = true,
) {
  return useQuery({
    queryKey: queryKeys.details(providerId ?? "", pkg ? packageKey(pkg) : ""),
    queryFn: () => api.getPackageDetails(providerId ?? pkg?.provider ?? "", pkg as PackageRefDto),
    enabled: enabled && !!providerId && !!pkg,
    staleTime: 60_000,
  });
}

/**
 * Job log tail. Polls every `JOB_LOG_POLL_MS` while the panel is open AND the job is
 * still active; logs never arrive through events.
 */
export function useJobLog(jobId: string, open: boolean, active: boolean) {
  return useQuery({
    queryKey: queryKeys.jobLog(jobId),
    queryFn: () => api.getJobLog(jobId, JOB_LOG_TAIL_BYTES),
    enabled: open && jobId.length > 0,
    staleTime: 0,
    gcTime: 60_000,
    refetchInterval: open && active ? JOB_LOG_POLL_MS : false,
  });
}
