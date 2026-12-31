// TanStack Query configuration and cache key conventions.

import { QueryClient } from "@tanstack/react-query";
import type { DataScopeDto } from "../bindings";

/** Central registry of query keys (all cache access goes through these helpers). */
export const queryKeys = {
  settings: () => ["settings"] as const,
  installed: (provider: string | null) => ["installed", provider] as const,
  upgrades: (provider: string | null) => ["upgrades", provider] as const,
  sources: (provider: string | null) => ["sources", provider] as const,
  search: (provider: string, text: string, sources: readonly string[] | null = null) =>
    ["search", provider, text, sources ?? null] as const,
  details: (provider: string, packageKey: string) => ["details", provider, packageKey] as const,
  history: (filters?: unknown) => ["history", filters ?? null] as const,
  jobLog: (jobId: string) => ["jobLog", jobId] as const,
};

export type QueryKey = readonly unknown[];

export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        retry: false,
        refetchOnWindowFocus: false,
        staleTime: 30_000,
        gcTime: 5 * 60_000,
      },
      mutations: {
        retry: false,
      },
    },
  });
}

/**
 * Maps a `data_changed` scope to the query-key prefixes that must be invalidated.
 * `providers` intentionally maps to no query keys: the bootstrap hook refreshes the
 * `app_snapshot` (providers live in the session store, not in TanStack Query).
 */
export function scopeToQueryKeys(scope: DataScopeDto): QueryKey[] {
  switch (scope) {
    case "installed":
      return [["installed"]];
    case "upgrades":
      return [["upgrades"]];
    case "history":
      return [["history"]];
    case "sources":
      return [["sources"]];
    case "providers":
      return [];
    default:
      return [];
  }
}

/** Invalidates every cache entry associated with a `data_changed` scope. */
export function invalidateScope(queryClient: QueryClient, scope: DataScopeDto): void {
  for (const queryKey of scopeToQueryKeys(scope)) {
    void queryClient.invalidateQueries({ queryKey });
  }
}

/** Invalidates every cached query (used after `resync_required`). */
export function invalidateAll(queryClient: QueryClient): void {
  void queryClient.invalidateQueries();
}
