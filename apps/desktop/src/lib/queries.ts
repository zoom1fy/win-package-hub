// Shared TanStack Query hooks for server state (catalog, installed, upgrades, logs).
// Jobs/batches live in the Zustand jobs store instead.

import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import type {
  InstalledPackageDto,
  PackageRefDto,
  ProviderSnapshotDto,
} from "../bindings";
import { api } from "./ipc";
import { queryKeys } from "./queryClient";
import { packageKey } from "./format";

/** Maximum number of tail bytes requested for the job log viewer. */
export const JOB_LOG_TAIL_BYTES = 32768;
/** Poll interval (ms) for the log of an active job while its panel is open. */
export const JOB_LOG_POLL_MS = 300;

export const SEARCH_LIMIT = 50;
export const SEARCH_MIN_CHARS = 2;
/**
 * Progressive preview cap for the first installed-list fetch. winget has no pagination:
 * the preview call returns the first N raw catalog entries, which are filtered down to
 * winget-managed packages client-side (~30 visible rows for N=80); the final uncapped
 * call fills and caches the complete list.
 */
export const INSTALLED_PREVIEW_LIMITS = [80] as const;

/** Catalog requests need a provider that is at least partially usable. */
export function isCatalogUsable(provider: ProviderSnapshotDto | null): boolean {
  if (!provider) return false;
  return provider.status.state === "ready" || provider.status.state === "degraded";
}

/**
 * Installed packages of a provider (`null` = aggregate across all providers).
 *
 * On a cold load (no cached rows) the first preview limits are rendered as they arrive
 * via `setQueryData`, so rows appear before winget has finished correlating the whole
 * list; the final uncapped call replaces the preview with the complete cached result.
 */
export function useInstalled(providerId: string | null, enabled = true) {
  const queryClient = useQueryClient();
  return useQuery({
    queryKey: queryKeys.installed(providerId),
    queryFn: async () => {
      const key = queryKeys.installed(providerId);
      const existing = queryClient.getQueryData<InstalledPackageDto[]>(key);
      const canPreview = !existing || existing.length === 0;
      if (canPreview) {
        for (const limit of INSTALLED_PREVIEW_LIMITS) {
          const preview = await api.listInstalled({ provider: providerId, limit });
          if (preview.length > 0) queryClient.setQueryData(key, preview);
        }
      }
      // Not consuming `signal` is deliberate: navigating away (Discover -> Installed) must
      // not cancel the in-flight progressive fetch, so previews continue and the full list
      // is cached for the next observer.
      return api.listInstalled({ provider: providerId });
    },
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

/**
 * Package search; disabled below `SEARCH_MIN_CHARS` characters. `sources` is the optional
 * source-name filter (`null` = all sources); it is part of the query key so changing the
 * source filter starts a new search.
 */
export function useSearchPackages(
  providerId: string,
  text: string,
  enabled = true,
  sources: string[] | null = null,
) {
  const active = enabled && providerId.length > 0 && text.length >= SEARCH_MIN_CHARS;
  return useQuery({
    queryKey: queryKeys.search(providerId, text, sources),
    queryFn: () =>
      api.searchPackages({
        provider: providerId,
        query: { text, sources, limit: SEARCH_LIMIT, exact_id: false },
      }),
    enabled: active,
    placeholderData: keepPreviousData,
    // Search hits change slowly; keeping them fresh for a minute makes repeat queries
    // and source-filter toggles instant while a new query still goes to winget.
    staleTime: 60_000,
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
