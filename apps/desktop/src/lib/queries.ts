// Shared TanStack Query hooks for server state (catalog, installed, upgrades, logs).
// Jobs/batches live in the Zustand jobs store instead.

import { keepPreviousData, useQuery } from "@tanstack/react-query";
import type { PackageRefDto, ProviderSnapshotDto } from "../bindings";
import { api } from "./ipc";
import { queryKeys } from "./queryClient";
import { packageKey } from "./format";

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

/** Package search; disabled below `SEARCH_MIN_CHARS` characters. */
export function useSearchPackages(providerId: string, text: string, enabled = true) {
  const active = enabled && providerId.length > 0 && text.length >= SEARCH_MIN_CHARS;
  return useQuery({
    queryKey: queryKeys.search(providerId, text),
    queryFn: () =>
      api.searchPackages({
        provider: providerId,
        query: { text, sources: null, limit: SEARCH_LIMIT, exact_id: false },
      }),
    enabled: active,
    placeholderData: keepPreviousData,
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
